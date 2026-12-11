/-
  MISCIS/JoinReplyCap.lean - the reply cap of `Call` as a capability of the capability model.

  `MISCIS/JoinReply.lean` runs the reply side inside the joined kernel, and records three things it does not tie
  (docs/limitations.md item 19): (a) the reply side's reply cap is not the capability model's capability, so a
  reply is checked against ANY SEND capability for the caller's mailbox; (b) no joined run where a reply lands is
  built; (d) an ordinary send on a numbered reply cap is allowed into the caller's queue, which the kernel never
  does. This file ties all three, by keeping, for each call, WHERE its reply cap is in the capability tables.

  - `Call` MOVES the caller's reply cap to the task that owns the target endpoint, made one-shot (`onceIf true`),
    as the capability model's `transfer` does, in the same step as IPC's call and the reply side's (`do_call`).
    The call's number is recorded against the slot the cap lands in (`loc`).
  - A reply LANDS only through that slot: the replier holds there a valid SEND capability for the caller's mailbox
    that carries ONCE, and the landing spends it, leaving only ONCE (`spend_once`). The slot is no longer the
    call's.
  - The cap MOVES to a worker only as the capability model's `transfer` of that slot, and the record follows it.
  - An ordinary send, `send`'s blocking form, or a `Call` may not go out through a slot that holds a call's reply
    cap: a numbered send goes to the reply place or is refused with `ReplyDead`, never to a queue
    (`place_reply_locked`).

  `loc` is a GHOST: the kernel keeps the number in the capability itself (`Capability::call`), and `loc` is the
  model's record of which capability that is. It changes nothing the kernel does.

  Where the model allows more than the kernel, each only adding runs, so every safety claim still holds of the
  kernel's runs (docs/limitations.md item 24):
  - a capability step of the other kinds (a remove, an ordinary transfer, a spend) may act on a call's slot without
    the record changing; the record then names a slot that no longer holds the cap, and no reply can land through
    it, which only removes replies (the kernel's own transfer of a reply cap is this file's `move`);
  - a slot the record names may come to hold a different capability with SEND and ONCE for the same mailbox, and a
    reply may land through it, while the call is the one awaited.
-/
import MISCIS.JoinReply

namespace MISCIS
open Rights

/-! ## The IPC steps, each with the slot that authorised it -/

/-- `SysStep`, every constructor but the life step's capability side, tagged with the (task, slot) whose capability
was checked for a SEND, or `none` where no send capability is used. -/
inductive IpcVia : Sys → Sys → Option (TaskId × Slot) → Prop
  /-- A capability step that keeps the agreement, as `SysStep.life`. -/
  | life {s : Sys} {c' : State} {i' : Ipc} (h : Step s.c c') (hi : LifeStar s.i i') (hc : Coupled ⟨c', i'⟩) :
      IpcVia s ⟨c', i'⟩ none
  | sendRoom {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hroom : (s.i.q e).length < QUEUE_DEPTH) :
      IpcVia s ⟨s.c, { s.i with q := upd s.i.q e (s.i.q e ++ [m]), run := fun u => wakeRecv e (s.i.run u) }⟩
        (some (t, k))
  | kernelSend {s : Sys} {e : ResId} {m : Msg} (hl : s.i.live e = true) (hroom : (s.i.q e).length < QUEUE_DEPTH) :
      IpcVia s ⟨s.c, { s.i with q := upd s.i.q e (s.i.q e ++ [m]), run := fun u => wakeRecv e (s.i.run u) }⟩ none
  | sendFull {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hfull : (s.i.q e).length = QUEUE_DEPTH) :
      IpcVia s ⟨s.c, { s.i with blk := upd s.i.blk t (some (e, m)), run := upd s.i.run t (.sending e),
                                 seq := upd s.i.seq t s.i.next, next := s.i.next + 1 }⟩ (some (t, k))
  | call {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hroom : (s.i.q e).length < QUEUE_DEPTH) :
      IpcVia s ⟨s.c, { s.i with q := upd s.i.q e (s.i.q e ++ [m]),
                                 run := upd (fun u => wakeRecv e (s.i.run u)) t (.awaiting e) }⟩ (some (t, k))
  | reply {s : Sys} {t : TaskId} {e : ResId} (ha : s.i.run t = .awaiting e) :
      IpcVia s ⟨s.c, { s.i with run := upd s.i.run t .ready }⟩ none
  | recvEmpty {s : Sys} {t : TaskId} {e : ResId} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k RECV cp) (he : cp.rid = e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hq : s.i.q e = []) :
      IpcVia s ⟨s.c, { s.i with run := upd s.i.run t (.receiving e) }⟩ none
  | recvNone {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {rest : List Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k RECV cp) (he : cp.rid = e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hq : s.i.q e = m :: rest) (hnone : ∀ u, (s.i.blk u).map Prod.fst ≠ some e) :
      IpcVia s ⟨s.c, { s.i with q := upd s.i.q e rest }⟩ none
  | recvPromote {s : Sys} {t u : TaskId} {e : ResId} {m m' : Msg} {rest : List Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k RECV cp) (he : cp.rid = e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hq : s.i.q e = m :: rest) (hb : s.i.blk u = some (e, m'))
      (hold : ∀ v m'', s.i.blk v = some (e, m'') → s.i.seq u ≤ s.i.seq v) :
      IpcVia s ⟨s.c, { s.i with q := upd s.i.q e (rest ++ [m']), blk := upd s.i.blk u none,
                                 run := upd s.i.run u .ready }⟩ none

/-! ## The joined kernel, its reply side, and where each call's reply cap is -/

structure Sys3c where
  k   : Sys
  r   : Rt
  /-- GHOST. Where call `n`'s reply cap is: a task and a slot of its table, or none once it is spent or gone. -/
  loc : Nat → Option (TaskId × Slot)

def Sys3c.init : Sys3c := ⟨Sys.init, Rt.init, fun _ => none⟩

/-- The kernel with its reply side, forgetting where the reply caps are. -/
def Sys3c.base (s : Sys3c) : Sys3 := ⟨s.k, s.r⟩

/-- After a life step: a call whose reply cap the reply side no longer gives to anyone (its holder died) has no
slot either. -/
def keepLoc (r : Rt) (loc : Nat → Option (TaskId × Slot)) : Nat → Option (TaskId × Slot) :=
  fun n => if r.cap n = none then none else loc n

/-- No call's reply cap is in slot `k` of task `t`. -/
def NotNumbered (loc : Nat → Option (TaskId × Slot)) (t : TaskId) (k : Slot) : Prop := ∀ n, loc n ≠ some (t, k)

inductive Sys3cStep : Sys3c → Sys3c → Prop
  /-- A life step, as `Sys3Step.life`. -/
  | life {s : Sys3c} {c' : State} {i' : Ipc} {r' : Rt} (h : Step s.k.c c') (hi : LifeStar s.k.i i')
      (hc : Coupled ⟨c', i'⟩) (hr : RtLifeStar s.r r') (hlive : r'.live = i'.live)
      (hframe : AwFrame s.k.i s.r i' r') :
      Sys3cStep s ⟨⟨c', i'⟩, r', keepLoc r' s.loc⟩
  /-- Any other joined step that is not a call or a reply, as `Sys3Step.ipcOnly`, and never through a slot holding
  a call's reply cap. -/
  | ipcOnly {s : Sys3c} {k' : Sys} {o : Option (TaskId × Slot)} (h : IpcVia s.k k' o)
      (hnum : ∀ t k, o = some (t, k) → NotNumbered s.loc t k)
      (hlive : k'.i.live = s.k.i.live) (haw : awaitingSet k'.i = awaitingSet s.k.i) :
      Sys3cStep s ⟨k', s.r, s.loc⟩
  /-- `Call`: IPC's call and the reply side's, as `Sys3Step.call`, not through a numbered slot; and the caller's
  reply cap for its mailbox `mb` (slot `i`, held with GRANT) MOVES, one-shot, to slot `j` of the target's owner. -/
  | call {s : Sys3c} {t u : TaskId} {mb e : ResId} {m : Msg} {k i j : Slot} {cp g : Cap}
      (hv : Valid s.k.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.k.i.gen e = cp.gen)
      (hr : s.k.i.run t = .ready) (hl : s.k.i.live e = true) (hroom : (s.k.i.q e).length < QUEUE_DEPTH)
      (hra : s.r.await t = none) (hmb : s.r.own t = some mb) (hlm : s.r.live mb = true) (hu : s.r.own u = some e)
      (hle : s.r.live e = true) (hnk : NotNumbered s.loc t k)
      (hgv : Valid s.k.c t i GRANT g) (hgr : g.rid = mb) (hik : i ≠ k)
      (hul : (s.k.c.tasks u).live = true) (hue : (s.k.c.tasks u).ep = some e)
      (hj : ((s.k.c.setCap t i none).tasks u).caps j = none) :
      Sys3cStep s ⟨⟨(s.k.c.setCap t i none).setCap u j (some (narrowRecv (onceIf true g))),
                    { s.k.i with q := upd s.k.i.q e (s.k.i.q e ++ [m]),
                                 run := upd (fun x => wakeRecv e (s.k.i.run x)) t (.awaiting e) }⟩,
                   s.r.callAt t u mb e, upd s.loc s.r.nextCall (some (u, j))⟩
  /-- A reply lands, through the slot that holds call `n`'s reply cap: a valid SEND capability for the caller's
  mailbox that carries ONCE. It is spent. -/
  | land {s : Sys3c} {n : Nat} {u : TaskId} {j : Slot} {c : CallRec} {src : Option Inc} {cp : Cap}
      (hloc : s.loc n = some (u, j)) (hv : Valid s.k.c u j SEND cp) (he : cp.rid = c.mbox)
      (ho : Rights.has cp.rights ONCE)
      (hc : s.r.cap n = some u) (hr : s.r.await u = none) (hn : s.r.calls n = some c)
      (hs : TStamp s.r u src) (hm : s.r.live c.mbox = true)
      (haw : s.r.awaited c.mbox = some n) (hp : s.r.place c.mbox = none) :
      Sys3cStep s ⟨⟨s.k.c.setCap u j (some { cp with rights := ONCE }), s.k.i⟩, s.r.landAt n c src,
                   upd s.loc n none⟩
  /-- The holder of call `n`'s reply cap hands it to a worker `u'`: the capability model's transfer of that slot,
  sent through a slot `k` that is not itself a call's. -/
  | move {s : Sys3c} {n : Nat} {u u' : TaskId} {j k j' : Slot} {e g : Cap}
      (hloc : s.loc n = some (u, j)) (hc : s.r.cap n = some u) (hr : s.r.await u = none)
      (hv : Valid s.k.c u k SEND e) (hnk : NotNumbered s.loc u k) (hgv : Valid s.k.c u j GRANT g) (hjk : j ≠ k)
      (hl' : (s.k.c.tasks u').live = true) (he' : (s.k.c.tasks u').ep = some e.rid)
      (hj' : ((s.k.c.setCap u j none).tasks u').caps j' = none) :
      Sys3cStep s ⟨⟨(s.k.c.setCap u j none).setCap u' j' (some (narrowRecv (onceIf false g))), s.k.i⟩,
                   { s.r with cap := upd s.r.cap n (some u') }, upd s.loc n (some (u', j'))⟩
  | ret {s : Sys3c} {t : TaskId} {n : Nat} {c : CallRec} {m : RMsg}
      (ha : s.r.await t = some n) (hn : s.r.calls n = some c) (hm : s.r.live c.mbox = true)
      (hq : s.r.place c.mbox = some m) :
      Sys3cStep s ⟨⟨s.k.c, if awaitingSet s.k.i t = none then s.k.i else s.k.i.readyAt t⟩, s.r.retAt t n c m,
                   s.loc⟩
  | timeout {s : Sys3c} {t : TaskId} {n : Nat} {c : CallRec} {e : ResId}
      (hi : s.k.i.run t = .awaiting e) (ha : s.r.await t = some n) (hn : s.r.calls n = some c) :
      Sys3cStep s ⟨⟨s.k.c, s.k.i.readyAt t⟩, s.r.timeoutAt t c, s.loc⟩
  | dead {s : Sys3c} {t : TaskId} {n : Nat} {c : CallRec}
      (ha : s.r.await t = some n) (hn : s.r.calls n = some c)
      (hgone : ¬ s.r.alive c.tgt) (hq : s.r.place c.mbox = none) :
      Sys3cStep s ⟨⟨s.k.c, if awaitingSet s.k.i t = none then s.k.i else s.k.i.readyAt t⟩, s.r.deadAt t c,
                   s.loc⟩

inductive Sys3cStar : Sys3c → Sys3c → Prop
  | refl (s : Sys3c) : Sys3cStar s s
  | tail {a b c : Sys3c} : Sys3cStar a b → Sys3cStep b c → Sys3cStar a c

def Sys3cReachable (s : Sys3c) : Prop := Sys3cStar Sys3c.init s

end MISCIS
