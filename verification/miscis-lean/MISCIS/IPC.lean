/-
  MISCIS/IPC.lean - endpoints, their bounded queues, and the tasks waiting on them.

  The second responsibility modelled (discovery report, section 7.2). Its state is the routing table's part of
  the kernel: which endpoints are alive, what each queue holds, which tasks are blocked and on what. Capability
  checks are the capability model's (MISCIS/Capabilities.lean); this model takes them as passed, and asks what
  the queue and the waits do afterwards. Joining the two is recorded in docs/limitations.md.

  Paths are relative to `kernel/src/`, at GodspeedOS d30c6dc7 plus the fix branch `fix/discovery-defects`.
-/
import MISCIS.State

namespace MISCIS

/-- `QUEUE_DEPTH`, `ipc/queue.rs`: sixteen messages per endpoint, fixed (CLAUDE.md 8.5). -/
def QUEUE_DEPTH : Nat := 16

/-- A message. Its bytes do not matter to any property here, only which message it is, so a message is a number.
(Carried capabilities ride in it in the kernel; their transfer is the capability model's `transfer`.) -/
abbrev Msg := Nat

/-- What a task is doing, as far as IPC goes (`TaskState`, `task/state.rs`, with the endpoint each wait is on).

- `ready`: on a run queue or running. Only a ready task makes a syscall.
- `sending e`: `BlockedOnSend` - its message did not fit `e`'s full queue, and it waits for room
  (`ipc/routing.rs`, the `PENDING` record).
- `receiving e`: `BlockedOnRecv` on its own endpoint `e`, whose queue was empty.
- `awaiting e`: blocked in `Call`, its request delivered to `e`, waiting for the reply (CLAUDE.md 8.2;
  `CALL_AWAIT_EP`, `ipc/routing.rs`).
- `dead`: no task in this slot. -/
inductive Run where
  | ready
  | sending (e : ResId)
  | receiving (e : ResId)
  | awaiting (e : ResId)
  | dead
  deriving DecidableEq

/-- The endpoint a wait is on, if the task is waiting. -/
def Run.ep : Run → Option ResId
  | .sending e | .receiving e | .awaiting e => some e
  | _ => none

/-- The IPC state.

- `live`: the routing entry is valid and Alive (`RoutingEntry.liveness`).
- `q`: each endpoint's queue, oldest first (`ipc/queue.rs`). A list, so order is exact.
- `blk`: per task, its blocked send - the endpoint and the message it could not yet enqueue (`PENDING.by_task`,
  one record per task, the D1 fix).
- `run`: what each task is doing.
- `seq`, `next`: when each blocked send began, from one counter that only goes up (`PendingSend.seq`,
  `PendingSends::next_seq`). A receive serves the blocked sender with the smallest (`take_oldest`). `seq` means
  something only while the task holds a record. The per-entry `waiting` count `take_oldest` reads first is not
  modelled: every path that adds or removes a record moves it with the record (`block_sender`, `take_oldest`,
  `take_blocked_sender`, the two withdrawals) and registration of an entry resets both, so it equals the number of
  records on the endpoint. -/
structure Ipc where
  live : ResId → Bool
  q    : ResId → List Msg
  blk  : TaskId → Option (ResId × Msg)
  run  : TaskId → Run
  seq  : TaskId → Nat
  next : Nat
  /-- The routing entry's generation (`RoutingEntry.generation`): what a send's capability is checked against
  (`check_live`, `ipc/routing.rs`). Seeded at registration from the value the spawn chose, bumped by one at death
  (`kill_endpoint`). The capability check reads the OTHER copy, in the resource table; discovery report 7.2. -/
  gen  : ResId → Nat

/-- Every task whose wait is on `e` is made ready (its syscall returns `EndpointDead` or `ReplyDead`). -/
def wakeOn (e : ResId) (r : Run) : Run := if r.ep = some e then .ready else r

/-- A blocked-send record on `e` is dropped. -/
def dropOn (e : ResId) (o : Option (ResId × Msg)) : Option (ResId × Msg) :=
  match o with
  | some (e', m) => if e' = e then none else some (e', m)
  | none => none

/-- A receiver blocked on `e` is made ready: a message has arrived (`enqueue` returns the receiver for the caller
to wake, `scheduler::wake_by_slot`). -/
def wakeRecv (e : ResId) (r : Run) : Run := if r = .receiving e then .ready else r

/-- Nobody is in a slot, and no endpoint is registered: the state before the kernel spawns anything. -/
def Ipc.init : Ipc := ⟨fun _ => false, fun _ => [], fun _ => none, fun _ => .dead, fun _ => 0, 0, fun _ => 0⟩

/-- One kernel action on the IPC state. Each constructor names the code it models; a constructor's hypotheses
are the conditions under which the kernel takes that path.

The capability check every syscall makes first is assumed passed: a send here is a send the capability model
allowed. A syscall the check refuses changes nothing, so it needs no constructor. -/
inductive IpcStep : Ipc → Ipc → Prop
  /-- `try_register` / `register` (`ipc/routing.rs`), at a spawn: a dead id comes back to life with an empty
  queue. Any blocked-send record still naming it is cleared and its task is woken with `EndpointDead`
  (`take_stale_waiters`, D36's fix); theorem `register_finds_none` shows there is never one to find. -/
  | register {s : Ipc} {e : ResId} {g : Nat} (hdead : s.live e = false) :
      IpcStep s { s with
                  live := upd s.live e true, q := upd s.q e [],
                  blk := fun u => dropOn e (s.blk u),
                  run := fun u => if (s.blk u).map Prod.fst = some e then .ready else s.run u,
                  gen := upd s.gen e g }
  /-- `send` / `try_send` into a queue with room (`routing::enqueue`): appended, and a receiver blocked on the
  endpoint woken. -/
  | sendRoom {s : Ipc} {t : TaskId} {e : ResId} {m : Msg}
      (hr : s.run t = .ready) (hl : s.live e = true) (hroom : (s.q e).length < QUEUE_DEPTH) :
      IpcStep s { s with q := upd s.q e (s.q e ++ [m]), run := fun u => wakeRecv e (s.run u) }
  /-- A message the KERNEL makes and queues, with no sender and no capability: an interrupt event to the driver
  holding the vector's route (`route::deliver`, `try_notify`, which keeps half the queue in reserve and drops past
  it), or a death notice to the supervisor's endpoint. Appended like a send, and a blocked receiver woken. -/
  | kernelSend {s : Ipc} {e : ResId} {m : Msg} (hl : s.live e = true) (hroom : (s.q e).length < QUEUE_DEPTH) :
      IpcStep s { s with q := upd s.q e (s.q e ++ [m]), run := fun u => wakeRecv e (s.run u) }
  /-- `send` into a FULL queue (`dispatch.rs`, `QueueFull` then `BlockedOnSend`): the message waits in the task's
  record, and the task blocks. -/
  | sendFull {s : Ipc} {t : TaskId} {e : ResId} {m : Msg}
      (hr : s.run t = .ready) (hl : s.live e = true) (hfull : (s.q e).length = QUEUE_DEPTH) :
      IpcStep s { s with blk := upd s.blk t (some (e, m)), run := upd s.run t (.sending e),
                         seq := upd s.seq t s.next, next := s.next + 1 }
  /-- `Call` (syscall 41) whose request fits: enqueued as `sendRoom`, and the caller waits for the reply. -/
  | call {s : Ipc} {t : TaskId} {e : ResId} {m : Msg}
      (hr : s.run t = .ready) (hl : s.live e = true) (hroom : (s.q e).length < QUEUE_DEPTH) :
      IpcStep s { s with q := upd s.q e (s.q e ++ [m]),
                         run := upd (fun u => wakeRecv e (s.run u)) t (.awaiting e) }
  /-- The reply arrives (`call_dequeue`): the caller is ready again. -/
  | reply {s : Ipc} {t : TaskId} {e : ResId} (ha : s.run t = .awaiting e) :
      IpcStep s { s with run := upd s.run t .ready }
  /-- `recv` on an empty queue: the receiver blocks. -/
  | recvEmpty {s : Ipc} {t : TaskId} {e : ResId}
      (hr : s.run t = .ready) (hl : s.live e = true) (he : s.q e = []) :
      IpcStep s { s with run := upd s.run t (.receiving e) }
  /-- `recv` takes the oldest message, and no sender is blocked on the endpoint. -/
  | recvNone {s : Ipc} {t : TaskId} {e : ResId} {m : Msg} {rest : List Msg}
      (hr : s.run t = .ready) (hq : s.q e = m :: rest)
      (hnone : ∀ u, (s.blk u).map Prod.fst ≠ some e) :
      IpcStep s { s with q := upd s.q e rest }
  /-- `recv` takes the oldest message, and a sender `u` blocked on the endpoint has its message moved INTO the
  queue and is woken with success (`routing::dequeue`, the D1 fix: "woken with 0 when its message has been
  moved into the queue"). The sender promoted is the OLDEST blocked on the endpoint, the smallest `seq`
  (`take_oldest`). -/
  | recvPromote {s : Ipc} {t u : TaskId} {e : ResId} {m m' : Msg} {rest : List Msg}
      (hr : s.run t = .ready) (hq : s.q e = m :: rest) (hb : s.blk u = some (e, m'))
      (hold : ∀ v m'', s.blk v = some (e, m'') → s.seq u ≤ s.seq v) :
      IpcStep s { s with q := upd s.q e (rest ++ [m']), blk := upd s.blk u none, run := upd s.run u .ready }
  /-- An endpoint dies (`routing::kill_endpoint`, from the kill path): its queue is drained, and EVERY task
  waiting on it - blocked sending, blocked receiving, or awaiting a reply from it - is woken with `EndpointDead`
  or `ReplyDead` (CLAUDE.md 8.6). -/
  | killEp {s : Ipc} {e : ResId} :
      IpcStep s { s with
                  live := upd s.live e false, q := upd s.q e [],
                  blk := fun u => dropOn e (s.blk u), run := fun u => wakeOn e (s.run u),
                  gen := upd s.gen e (s.gen e + 1) }
  /-- A task dies (`kill_task`): its slot is dead and its blocked-send record is dropped (D3's fix). -/
  | killTask {s : Ipc} {t : TaskId} :
      IpcStep s { s with blk := upd s.blk t none, run := upd s.run t .dead }
  /-- A task is spawned into a dead slot. -/
  | spawnTask {s : Ipc} {t : TaskId} (hd : s.run t = .dead) :
      IpcStep s { s with run := upd s.run t .ready }

/-- Zero or more steps. -/
inductive IpcStar : Ipc → Ipc → Prop
  | refl (s : Ipc) : IpcStar s s
  | tail {a b c : Ipc} : IpcStar a b → IpcStep b c → IpcStar a c

/-- A state the kernel can reach from boot. -/
def IpcReachable (s : Ipc) : Prop := IpcStar Ipc.init s

end MISCIS
