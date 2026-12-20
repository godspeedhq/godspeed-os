/-
  MISCIS/Reply.lean - the reply side of `Call`: which message a blocked caller is given back.

  Discovery report obligation IPC-L5. The phase-4 model (MISCIS/IPC.lean) says a caller is woken by "the reply";
  this one asks WHICH message that is, because the kernel has to pick it out of a mailbox that also holds other
  traffic. Its state is the part of the routing table the choice reads: endpoint generations, each task's own
  endpoint (the kernel stamps every message with it), the mailbox queues, and the calls in flight.

  How the kernel picks, read from the code (paths relative to `kernel/src/`):

  - Every message a task sends is stamped with the sender's PRIMARY endpoint and its generation
    (`build_message`, `syscall/dispatch.rs`; `Message.sender_ep` / `sender_gen`, `ipc/message.rs`).
  - A caller blocked in `Call` to endpoint `e` at generation `g` takes the OLDEST message in its own mailbox
    stamped `(e, g)`, and leaves every other message queued (`call_dequeue`, `dequeue_reply_locked`,
    `MessageQueue::dequeue_matching`).
  - If there is none and `(e, g)` is no longer the live incarnation of `e`, the call fails with `ReplyDead`.
  - A `CallDeadline` past its deadline returns `Timeout` and forgets the call; the reply cap it sent stays with
    whoever holds it (`do_call`).

  So the kernel matches a reply by WHO SENT IT, not by the reply cap it travelled on. The model keeps both: the
  stamp is what the kernel reads, and a ghost field records which call, if any, a message was sent to answer -
  information the kernel does not have, kept so the proofs and tests can say when the two differ.

  Simplifications, each on the side of allowing MORE behaviour, so a safety theorem here is not weakened by it:
  queues are unbounded (the phase-4 model proves the bound), a request's reply cap is held by the target's owner
  from the moment the request is queued, and capability checks are taken as passed (the capability model's job).
-/
import MISCIS.State

namespace MISCIS

/-- An INCARNATION of an endpoint: its id and the generation it was registered at. Endpoint ids are reused
(LIFO, so a respawn usually takes its predecessor's id back); the pair is what names one life of it. -/
abbrev Inc := ResId × Nat

/-- A message as the reply path sees it.

- `src`: the kernel's stamp - the sending task's endpoint and generation - or `none` when the sender has no
  endpoint (stamped 0, which matches no call).
- `ans`: GHOST. `some n` when the message was sent on call `n`'s reply cap; `none` for an ordinary send. The
  kernel never reads it; it is how a theorem can ask whether the message a call returned was its answer. -/
structure RMsg where
  src : Option Inc
  ans : Option Nat
  deriving DecidableEq

/-- One `Call`, as the kernel records it: who made it, the mailbox it awaits on, and the incarnation it called
(`target_ep` and the generation of the caller's cap, `target_cap.generation`). -/
structure CallRec where
  caller : TaskId
  mbox   : ResId
  tgt    : Inc
  deriving DecidableEq

/-- The reply-side state.

- `live`, `gen`: each endpoint's liveness and generation (`RoutingEntry`).
- `nextGen`: the next generation the kernel hands out at registration (`capability::next_generation`, one
  counter for the whole kernel, so a re-registered id never gets back a generation it had).
- `own`: each task's primary endpoint, the one its sends are stamped with (`TASK_ENDPOINT`).
- `q`: each endpoint's queue, oldest first.
- `calls`: every call ever made, by number; `nextCall` numbers the next. Ghost bookkeeping.
- `cap`: who holds call `n`'s reply cap while it is unspent (`ONCE`, CLAUDE.md 8.2).
- `await`: the call a task is blocked in (`CALL_AWAIT_EP`, with the generation the kernel checks beside it).
- `last`: GHOST. The call a task's most recent `Call` returned from, and the message it was given. -/
structure Rp where
  live     : ResId → Bool
  gen      : ResId → Nat
  nextGen  : Nat
  own      : TaskId → Option ResId
  q        : ResId → List RMsg
  calls    : Nat → Option CallRec
  nextCall : Nat
  cap      : Nat → Option TaskId
  await    : TaskId → Option Nat
  last     : TaskId → Option (Nat × RMsg)

/-- Incarnation `i` is the live one: its endpoint is alive at exactly that generation. -/
def Rp.alive (s : Rp) (i : Inc) : Prop := s.live i.1 = true ∧ s.gen i.1 = i.2

/-- The stamp the kernel puts on a message task `u` sends: its endpoint, alive, at its current generation; or
nothing, when `u` has no endpoint. -/
def Stamp (s : Rp) (u : TaskId) (src : Option Inc) : Prop :=
  (∃ e, s.own u = some e ∧ s.live e = true ∧ src = some (e, s.gen e)) ∨ (s.own u = none ∧ src = none)

/-- The oldest message stamped `i`, and the queue without it, others in order (`dequeue_matching`). -/
def takeFrom (i : Inc) : List RMsg → Option (RMsg × List RMsg)
  | [] => none
  | m :: ms =>
    if m.src = some i then some (m, ms) else
      match takeFrom i ms with
      | some (r, rest) => some (r, m :: rest)
      | none => none

/-- How many messages in a queue carry stamp `i`. -/
def countFrom (i : Inc) (l : List RMsg) : Nat := l.countP (fun m => decide (m.src = some i))

/-- Boot: nothing registered, no task, no call. -/
def Rp.init : Rp :=
  ⟨fun _ => false, fun _ => 0, 0, fun _ => none, fun _ => [], fun _ => none, 0, fun _ => none,
   fun _ => none, fun _ => none⟩

/-- One kernel action on the reply-side state. -/
inductive RStep : Rp → Rp → Prop
  /-- A task is spawned with its endpoint `e`, registered at a fresh generation (`try_register`, the spawn path
  taking `capability::next_generation()`). -/
  | spawn {s : Rp} {t : TaskId} {e : ResId} (hown : s.own t = none) (hdead : s.live e = false) :
      RStep s { s with live := upd s.live e true, gen := upd s.gen e s.nextGen, nextGen := s.nextGen + 1,
                       own := upd s.own t (some e), q := upd s.q e [] }
  /-- A task dies: its endpoint is killed - Dead, generation bumped, queue drained (`kill_endpoint`) - its call
  in flight is forgotten, and any reply cap it held goes with its table. A caller awaiting this endpoint is not
  changed here: the kernel wakes it and it re-runs `call_dequeue`, which is the `ret` or `dead` step below. -/
  | kill {s : Rp} {t : TaskId} {e : ResId} (hown : s.own t = some e) (hl : s.live e = true) :
      RStep s { s with live := upd s.live e false, gen := upd s.gen e (s.gen e + 1), own := upd s.own t none,
                       q := upd s.q e [], await := upd s.await t none,
                       cap := fun n => if s.cap n = some t then none else s.cap n }
  /-- An ordinary send by a running task to a live endpoint, stamped by the kernel. -/
  | send {s : Rp} {u : TaskId} {d : ResId} {src : Option Inc}
      (hr : s.await u = none) (hs : Stamp s u src) (hd : s.live d = true) :
      RStep s { s with q := upd s.q d (s.q d ++ [⟨src, none⟩]) }
  /-- `Call` from task `t`, whose own endpoint `mb` is its mailbox, to `u`'s live endpoint `e`: the request is
  queued, stamped `t`, carrying a reply cap that `u` now holds; `t` blocks awaiting incarnation `(e, gen e)`. -/
  | call {s : Rp} {t u : TaskId} {mb e : ResId}
      (hr : s.await t = none) (hmb : s.own t = some mb) (hlm : s.live mb = true)
      (hu : s.own u = some e) (hl : s.live e = true) :
      RStep s { s with q := upd s.q e (s.q e ++ [⟨some (mb, s.gen mb), none⟩]),
                       calls := upd s.calls s.nextCall (some ⟨t, mb, (e, s.gen e)⟩),
                       nextCall := s.nextCall + 1,
                       cap := upd s.cap s.nextCall (some u),
                       await := upd s.await t (some s.nextCall) }
  /-- The holder of a reply cap MOVES it to another task - which CLAUDE.md 8.2 (amendment 2026-11-01) allows
  "so a server can hand a request to a worker". -/
  | move {s : Rp} {n : Nat} {u u' : TaskId} (hc : s.cap n = some u) (hr : s.await u = none) :
      RStep s { s with cap := upd s.cap n (some u') }
  /-- The holder of call `n`'s reply cap replies on it: a send into the caller's mailbox, stamped with the
  REPLIER's own endpoint, after which the `ONCE` cap is spent. -/
  | reply {s : Rp} {n : Nat} {u : TaskId} {c : CallRec} {src : Option Inc}
      (hc : s.cap n = some u) (hr : s.await u = none) (hn : s.calls n = some c)
      (hs : Stamp s u src) (hm : s.live c.mbox = true) :
      RStep s { s with q := upd s.q c.mbox (s.q c.mbox ++ [⟨src, some n⟩]), cap := upd s.cap n none }
  /-- A `CallDeadline` passes its deadline: the caller returns `Timeout` and stops awaiting. The reply cap is
  left where it is, and a reply sent on it later still arrives in the mailbox. -/
  | timeout {s : Rp} {t : TaskId} {n : Nat} (ha : s.await t = some n) :
      RStep s { s with await := upd s.await t none }
  /-- The call returns: the oldest message in the mailbox stamped with the called incarnation is taken
  (`call_dequeue` step 1). A queued reply wins even if the replier has since died. -/
  | ret {s : Rp} {t : TaskId} {n : Nat} {c : CallRec} {m : RMsg} {rest : List RMsg}
      (ha : s.await t = some n) (hn : s.calls n = some c) (hm : s.live c.mbox = true)
      (hq : takeFrom c.tgt (s.q c.mbox) = some (m, rest)) :
      RStep s { s with q := upd s.q c.mbox rest, await := upd s.await t none,
                       last := upd s.last t (some (n, m)) }
  /-- The call fails with `ReplyDead`: nothing from the called incarnation is queued, and it is no longer the
  live one (`call_dequeue` step 2). -/
  | dead {s : Rp} {t : TaskId} {n : Nat} {c : CallRec}
      (ha : s.await t = some n) (hn : s.calls n = some c)
      (hgone : ¬ s.alive c.tgt) (hq : takeFrom c.tgt (s.q c.mbox) = none) :
      RStep s { s with await := upd s.await t none }
  /-- An ordinary receive on a task's own endpoint takes the oldest message, whatever it is. -/
  | recv {s : Rp} {t : TaskId} {mb : ResId} {m : RMsg} {rest : List RMsg}
      (hr : s.await t = none) (hmb : s.own t = some mb) (hq : s.q mb = m :: rest) :
      RStep s { s with q := upd s.q mb rest }

/-- Zero or more steps. -/
inductive RStar : Rp → Rp → Prop
  | refl (s : Rp) : RStar s s
  | tail {a b c : Rp} : RStar a b → RStep b c → RStar a c

/-- A state the kernel can reach from boot. -/
def RReachable (s : Rp) : Prop := RStar Rp.init s

end MISCIS
