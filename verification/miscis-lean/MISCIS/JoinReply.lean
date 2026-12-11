/-
  MISCIS/JoinReply.lean - the repaired reply path, run inside the joined kernel.

  `MISCIS/Join.lean` runs the capability model and the IPC model as one kernel. `MISCIS/ReplyTag.lean` models the
  reply side after the 2026-12-08 repair on its own, and proves a `Call` returns its own reply and a reply always
  lands. This file puts the third beside the other two: a joined state is the joined kernel plus the reply state,
  and each step moves exactly the parts the kernel moves.

  - A LIFE step (a capability step with its IPC life-cycle steps) brings the reply side's own life steps with it:
    an endpoint registered at a spawn, killed at a death (`RtLife`). The reply side must then agree with IPC on
    which endpoints are alive.
  - An IPC step that is neither a call nor a reply (a send, a receive, a kernel message) leaves the reply side
    alone, and may not change liveness or who awaits a reply.
  - `Call` is IPC's call and the reply side's call together: the same caller, the same target endpoint.
  - A call RETURNS, or gives up (`CallDeadline`), or ends with `ReplyDead`: the reply side's step, and IPC's
    caller made ready.
  - A reply LANDS in the caller's reply place: the reply side's step, after the replier's capability check - a
    valid SEND capability for the caller's mailbox (`do_call`'s reply cap, `current_task_lookup_cap`). The other
    two models do not change.
  - A reply cap MOVES to a worker: the reply side's step alone (the capability model's `transfer` is its own step).

  What this does NOT tie, recorded in docs/limitations.md: the reply cap of the reply side is not the capability
  model's capability (the check above is on a SEND capability for the mailbox, not on the numbered cap itself).
  A life step's effect on who awaits a reply is framed (`AwFrame`), so the two sides agree on it in every reachable
  state (`MISCIS/Proofs/JoinReplyAwait.lean`).
-/
import MISCIS.Join
import MISCIS.ReplyTag

namespace MISCIS
open Rights

/-! ## The reply side's steps, as functions -/

def Rt.spawnAt (s : Rt) (t : TaskId) (e : ResId) : Rt :=
  { s with live := upd s.live e true, gen := upd s.gen e s.nextGen, nextGen := s.nextGen + 1,
           own := upd s.own t (some e), q := upd s.q e [],
           awaited := upd s.awaited e none, place := upd s.place e none }

def Rt.killAt (s : Rt) (t : TaskId) (e : ResId) : Rt :=
  { s with live := upd s.live e false, gen := upd s.gen e (s.gen e + 1), own := upd s.own t none,
           q := upd s.q e [], await := upd s.await t none,
           awaited := upd s.awaited e none, place := upd s.place e none,
           cap := fun n => if s.cap n = some t then none else s.cap n }

def Rt.callAt (s : Rt) (t u : TaskId) (mb e : ResId) : Rt :=
  { s with q := upd s.q e (s.q e ++ [⟨some (mb, s.gen mb), none⟩]),
           calls := upd s.calls s.nextCall (some ⟨t, mb, (e, s.gen e)⟩),
           nextCall := s.nextCall + 1,
           cap := upd s.cap s.nextCall (some u),
           await := upd s.await t (some s.nextCall),
           awaited := upd s.awaited mb (some s.nextCall),
           place := upd s.place mb none }

def Rt.landAt (s : Rt) (n : Nat) (c : CallRec) (src : Option Inc) : Rt :=
  { s with place := upd s.place c.mbox (some ⟨src, some n⟩), cap := upd s.cap n none }

def Rt.retAt (s : Rt) (t : TaskId) (n : Nat) (c : CallRec) (m : RMsg) : Rt :=
  { s with place := upd s.place c.mbox none, await := upd s.await t none,
           awaited := upd s.awaited c.mbox none, last := upd s.last t (some (n, m)) }

def Rt.timeoutAt (s : Rt) (t : TaskId) (c : CallRec) : Rt :=
  { s with await := upd s.await t none, awaited := upd s.awaited c.mbox none,
           place := upd s.place c.mbox none }

def Rt.deadAt (s : Rt) (t : TaskId) (c : CallRec) : Rt :=
  { s with await := upd s.await t none, awaited := upd s.awaited c.mbox none }

/-- The reply side's life steps: an endpoint registered at a spawn, killed at a death. -/
inductive RtLife : Rt → Rt → Prop
  | spawn {s : Rt} {t : TaskId} {e : ResId} (hown : s.own t = none) (hdead : s.live e = false) :
      RtLife s (s.spawnAt t e)
  | kill {s : Rt} {t : TaskId} {e : ResId} (hown : s.own t = some e) (hl : s.live e = true) :
      RtLife s (s.killAt t e)

inductive RtLifeStar : Rt → Rt → Prop
  | refl (s : Rt) : RtLifeStar s s
  | tail {a b c : Rt} : RtLifeStar a b → RtLife b c → RtLifeStar a c

/-- IPC's caller made ready: what a return, a timeout or a `ReplyDead` does to the IPC side. -/
def Ipc.readyAt (s : Ipc) (t : TaskId) : Ipc := { s with run := upd s.run t .ready }

/-! ## The joined kernel with its reply side -/

structure Sys3 where
  k : Sys
  r : Rt

def Sys3.init : Sys3 := ⟨Sys.init, Rt.init⟩

/-- Which tasks await a reply, as IPC sees it. -/
def awaitingSet (i : Ipc) (t : TaskId) : Option ResId :=
  match i.run t with
  | .awaiting e => some e
  | _ => none

/-- What a life step may do to who awaits a reply, as the kernel's death path does it. IPC takes a caller out of
awaiting a target only when that target has died (`wakeOn`) or when the reply side ends the caller's call too (the
caller has died: `kill_task_by_slot` clears `CALL_AWAIT_EP`); and the reply side ends a call only for a caller IPC no
longer has awaiting. A step that changes neither side meets it (`awFrame_refl`). -/
def AwFrame (i : Ipc) (r : Rt) (i' : Ipc) (r' : Rt) : Prop :=
  (∀ t e, awaitingSet i t = some e → awaitingSet i' t ≠ some e → i'.live e = false ∨ r'.await t = none) ∧
  (∀ t, r.await t ≠ none → r'.await t = none → awaitingSet i' t = none)

inductive Sys3Step : Sys3 → Sys3 → Prop
  /-- A life step, the reply side's life steps with it, agreeing with IPC on what is alive. -/
  | life {s : Sys3} {c' : State} {i' : Ipc} {r' : Rt} (h : Step s.k.c c') (hi : LifeStar s.k.i i')
      (hc : Coupled ⟨c', i'⟩) (hr : RtLifeStar s.r r') (hlive : r'.live = i'.live)
      (hframe : AwFrame s.k.i s.r i' r') :
      Sys3Step s ⟨⟨c', i'⟩, r'⟩
  /-- Any other joined step that is not a call or a reply: it changes neither liveness nor who awaits a reply,
  and leaves the reply side alone. -/
  | ipcOnly {s : Sys3} {k' : Sys} (h : SysStep s.k k') (hlive : k'.i.live = s.k.i.live)
      (haw : awaitingSet k'.i = awaitingSet s.k.i) :
      Sys3Step s ⟨k', s.r⟩
  /-- `Call`: IPC's call (after the SEND check on the target) and the reply side's, the same caller and target. -/
  | call {s : Sys3} {t u : TaskId} {mb e : ResId} {m : Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.k.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.k.i.gen e = cp.gen)
      (hr : s.k.i.run t = .ready) (hl : s.k.i.live e = true) (hroom : (s.k.i.q e).length < QUEUE_DEPTH)
      (hra : s.r.await t = none) (hmb : s.r.own t = some mb) (hlm : s.r.live mb = true) (hu : s.r.own u = some e)
      (hle : s.r.live e = true) :
      Sys3Step s ⟨⟨s.k.c, { s.k.i with q := upd s.k.i.q e (s.k.i.q e ++ [m]),
                                       run := upd (fun x => wakeRecv e (s.k.i.run x)) t (.awaiting e) }⟩,
                  s.r.callAt t u mb e⟩
  /-- A reply lands in the caller's place, after the replier's SEND check on the caller's mailbox. -/
  | land {s : Sys3} {n : Nat} {u : TaskId} {c : CallRec} {src : Option Inc} {k : Slot} {cp : Cap}
      (hv : Valid s.k.c u k SEND cp) (he : cp.rid = c.mbox)
      (hc : s.r.cap n = some u) (hr : s.r.await u = none) (hn : s.r.calls n = some c)
      (hs : TStamp s.r u src) (hm : s.r.live c.mbox = true)
      (haw : s.r.awaited c.mbox = some n) (hp : s.r.place c.mbox = none) :
      Sys3Step s ⟨s.k, s.r.landAt n c src⟩
  /-- The holder of a reply cap hands it to a worker. -/
  | move {s : Sys3} {n : Nat} {u u' : TaskId} (hc : s.r.cap n = some u) (hr : s.r.await u = none) :
      Sys3Step s ⟨s.k, { s.r with cap := upd s.r.cap n (some u') }⟩
  /-- The call returns what is in the place, and IPC's caller is ready. If the reply landed and the target then
  died, IPC woke the caller already (`wakeOn`): it returns the reply all the same (`call_dequeue` takes the place
  before it looks for `ReplyDead`). -/
  | ret {s : Sys3} {t : TaskId} {n : Nat} {c : CallRec} {m : RMsg}
      (ha : s.r.await t = some n) (hn : s.r.calls n = some c) (hm : s.r.live c.mbox = true)
      (hq : s.r.place c.mbox = some m) :
      Sys3Step s ⟨⟨s.k.c, if awaitingSet s.k.i t = none then s.k.i else s.k.i.readyAt t⟩, s.r.retAt t n c m⟩
  /-- A `CallDeadline` gives up, and IPC's caller is ready. -/
  | timeout {s : Sys3} {t : TaskId} {n : Nat} {c : CallRec} {e : ResId}
      (hi : s.k.i.run t = .awaiting e) (ha : s.r.await t = some n) (hn : s.r.calls n = some c) :
      Sys3Step s ⟨⟨s.k.c, s.k.i.readyAt t⟩, s.r.timeoutAt t c⟩
  /-- `ReplyDead`: the reply side's call ends. IPC woke the caller already at the target's death, or does it now. -/
  | dead {s : Sys3} {t : TaskId} {n : Nat} {c : CallRec}
      (ha : s.r.await t = some n) (hn : s.r.calls n = some c)
      (hgone : ¬ s.r.alive c.tgt) (hq : s.r.place c.mbox = none) :
      Sys3Step s ⟨⟨s.k.c, if awaitingSet s.k.i t = none then s.k.i else s.k.i.readyAt t⟩, s.r.deadAt t c⟩

inductive Sys3Star : Sys3 → Sys3 → Prop
  | refl (s : Sys3) : Sys3Star s s
  | tail {a b c : Sys3} : Sys3Star a b → Sys3Step b c → Sys3Star a c

def Sys3Reachable (s : Sys3) : Prop := Sys3Star Sys3.init s

end MISCIS
