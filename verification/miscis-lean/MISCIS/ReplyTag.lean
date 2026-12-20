/-
  MISCIS/ReplyTag.lean - the reply side of `Call` as the kernel does it from 2026-12-08 (`docs/reply-design.md`).

  `MISCIS/Reply.lean` models the kernel at `d30c6dc7`, which matched a reply by WHO SENT IT, and its tests show three
  runs where a `Call` returned something other than its own reply. `MISCIS/Mailbox.lean` shows a fourth: a reply
  refused by a full mailbox, lost for good. The operator chose both repairs, and this file models the kernel after
  them (paths relative to `kernel/src/`):

  - `Call` requires its reply cap to be a `ONCE` cap to the mailbox it waits on, and stamps the cap with a number:
    `begin_call` records that number as the one the mailbox's owner awaits (`ipc/routing.rs`, `awaited_call`), and
    the cap carries it (`Capability::call`). Here every call's number is its index, which is unique; the kernel's
    are per mailbox and 32 bits, unique among a mailbox's calls until the counter wraps.
  - A send on the cap carries the number, whoever sends it - the server, or a worker the cap was moved to - and goes
    to the mailbox's REPLY PLACE, never its queue, only while that number is the one awaited and the place is free
    (`place_reply_locked`). Otherwise it is refused, with `ReplyDead` to its sender, and changes nothing.
  - The call returns what is in the place (`call_dequeue` step 1), or `ReplyDead` when the place is empty and the
    called incarnation is over (step 2). Every exit ends the call (`end_call`): nothing is awaited after it, and a
    reply that landed in the same instant is discarded.

  The stamp of who sent a message is still kept (`RMsg.src`), and nothing here reads it. A message's `ans` is now
  the number the KERNEL reads, not a ghost: the two models differ in exactly that.

  Simplifications, as in `MISCIS/Reply.lean`, each allowing more behaviour: queues are unbounded (the queue is not
  where a reply goes any more), a request's reply cap is held by the target's owner from the moment the request is
  queued, and capability checks are taken as passed.
-/
import MISCIS.Reply

namespace MISCIS

/-- The reply-side state after the repair: `Rp` plus, per mailbox, the call awaited and the reply place. -/
structure Rt where
  live     : ResId → Bool
  gen      : ResId → Nat
  nextGen  : Nat
  own      : TaskId → Option ResId
  q        : ResId → List RMsg
  calls    : Nat → Option CallRec
  nextCall : Nat
  cap      : Nat → Option TaskId
  await    : TaskId → Option Nat
  /-- The call this mailbox's owner awaits (`RoutingEntry::awaited_call`), or none. -/
  awaited  : ResId → Option Nat
  /-- The reply place (`RoutingEntry::reply`): at most the one reply to the awaited call. -/
  place    : ResId → Option RMsg
  /-- GHOST. The call a task's most recent `Call` returned from, and what it was given. -/
  last     : TaskId → Option (Nat × RMsg)

def Rt.alive (s : Rt) (i : Inc) : Prop := s.live i.1 = true ∧ s.gen i.1 = i.2

def TStamp (s : Rt) (u : TaskId) (src : Option Inc) : Prop :=
  (∃ e, s.own u = some e ∧ s.live e = true ∧ src = some (e, s.gen e)) ∨ (s.own u = none ∧ src = none)

def Rt.init : Rt :=
  ⟨fun _ => false, fun _ => 0, 0, fun _ => none, fun _ => [], fun _ => none, 0, fun _ => none,
   fun _ => none, fun _ => none, fun _ => none, fun _ => none⟩

/-- One kernel action on the reply side, after the repair. -/
inductive TStep : Rt → Rt → Prop
  /-- A task is spawned with a fresh endpoint; its mailbox starts awaiting nothing, its place empty. -/
  | spawn {s : Rt} {t : TaskId} {e : ResId} (hown : s.own t = none) (hdead : s.live e = false) :
      TStep s { s with live := upd s.live e true, gen := upd s.gen e s.nextGen, nextGen := s.nextGen + 1,
                       own := upd s.own t (some e), q := upd s.q e [],
                       awaited := upd s.awaited e none, place := upd s.place e none }
  /-- A task dies: its endpoint dies with its queue AND its reply place (`kill_endpoint`); its call is over;
  any reply cap it held goes with its table. -/
  | kill {s : Rt} {t : TaskId} {e : ResId} (hown : s.own t = some e) (hl : s.live e = true) :
      TStep s { s with live := upd s.live e false, gen := upd s.gen e (s.gen e + 1), own := upd s.own t none,
                       q := upd s.q e [], await := upd s.await t none,
                       awaited := upd s.awaited e none, place := upd s.place e none,
                       cap := fun n => if s.cap n = some t then none else s.cap n }
  /-- An ordinary send (no number) by a running task to a live endpoint: it is queued. -/
  | send {s : Rt} {u : TaskId} {d : ResId} {src : Option Inc}
      (hr : s.await u = none) (hs : TStamp s u src) (hd : s.live d = true) :
      TStep s { s with q := upd s.q d (s.q d ++ [⟨src, none⟩]) }
  /-- `Call` from `t`, awaiting on its own mailbox `mb`, to `u`'s endpoint `e`: the call takes the next number,
  recorded as awaited on `mb` (`begin_call`, which also empties the place), and the request is queued at `e`. -/
  | call {s : Rt} {t u : TaskId} {mb e : ResId}
      (hr : s.await t = none) (hmb : s.own t = some mb) (hlm : s.live mb = true)
      (hu : s.own u = some e) (hl : s.live e = true) :
      TStep s { s with q := upd s.q e (s.q e ++ [⟨some (mb, s.gen mb), none⟩]),
                       calls := upd s.calls s.nextCall (some ⟨t, mb, (e, s.gen e)⟩),
                       nextCall := s.nextCall + 1,
                       cap := upd s.cap s.nextCall (some u),
                       await := upd s.await t (some s.nextCall),
                       awaited := upd s.awaited mb (some s.nextCall),
                       place := upd s.place mb none }
  /-- The holder of a reply cap moves it to another task, "so a server can hand a request to a worker" (8.2). -/
  | move {s : Rt} {n : Nat} {u u' : TaskId} (hc : s.cap n = some u) (hr : s.await u = none) :
      TStep s { s with cap := upd s.cap n (some u') }
  /-- Whoever holds call `n`'s reply cap replies on it. It lands in the mailbox's place - whatever the queue holds -
  only while call `n` is the one awaited there and the place is free; the `ONCE` cap is then spent. Any other
  reply is refused and changes nothing, so it is no step at all. -/
  | reply {s : Rt} {n : Nat} {u : TaskId} {c : CallRec} {src : Option Inc}
      (hc : s.cap n = some u) (hr : s.await u = none) (hn : s.calls n = some c)
      (hs : TStamp s u src) (hm : s.live c.mbox = true)
      (haw : s.awaited c.mbox = some n) (hp : s.place c.mbox = none) :
      TStep s { s with place := upd s.place c.mbox (some ⟨src, some n⟩), cap := upd s.cap n none }
  /-- A `CallDeadline` passes its deadline: the call ends (`end_call`) - nothing awaited, the place emptied. -/
  | timeout {s : Rt} {t : TaskId} {n : Nat} {c : CallRec} (ha : s.await t = some n) (hn : s.calls n = some c) :
      TStep s { s with await := upd s.await t none, awaited := upd s.awaited c.mbox none,
                       place := upd s.place c.mbox none }
  /-- The call returns what is in the place (`call_dequeue` step 1), and ends. -/
  | ret {s : Rt} {t : TaskId} {n : Nat} {c : CallRec} {m : RMsg}
      (ha : s.await t = some n) (hn : s.calls n = some c) (hm : s.live c.mbox = true)
      (hq : s.place c.mbox = some m) :
      TStep s { s with place := upd s.place c.mbox none, await := upd s.await t none,
                       awaited := upd s.awaited c.mbox none, last := upd s.last t (some (n, m)) }
  /-- `ReplyDead`: the place is empty and the called incarnation is over (`call_dequeue` step 2); the call ends. -/
  | dead {s : Rt} {t : TaskId} {n : Nat} {c : CallRec}
      (ha : s.await t = some n) (hn : s.calls n = some c)
      (hgone : ¬ s.alive c.tgt) (hq : s.place c.mbox = none) :
      TStep s { s with await := upd s.await t none, awaited := upd s.awaited c.mbox none }
  /-- An ordinary receive takes the oldest queued message; the place is not the queue. -/
  | recv {s : Rt} {t : TaskId} {mb : ResId} {m : RMsg} {rest : List RMsg}
      (hr : s.await t = none) (hmb : s.own t = some mb) (hq : s.q mb = m :: rest) :
      TStep s { s with q := upd s.q mb rest }

inductive TStar : Rt → Rt → Prop
  | refl (s : Rt) : TStar s s
  | tail {a b c : Rt} : TStar a b → TStep b c → TStar a c

def TReachable (s : Rt) : Prop := TStar Rt.init s

end MISCIS
