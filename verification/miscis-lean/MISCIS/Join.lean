/-
  MISCIS/Join.lean - the capability model and the IPC model as ONE kernel.

  Until now each model assumed the other away. The capability model's `refuse` step stood for every IPC step,
  which is sound only if no IPC step changes capability state (assumption A9). The IPC model took every capability
  check as passed, which is sound only if a send happens only where the capability model allows it (CAP-L6). This
  file runs both at once, so neither assumption is needed.

  A joined state is a pair: the capability state and the IPC state. A joined step is one of:

  - a capability step, with the IPC steps that keep the two models agreeing about which tasks are alive and which
    endpoints are alive (`life`). For most capability steps that is no IPC step at all. For a death it is the
    endpoint's death and the task's (`kill_task_by_slot` does both); for a spawn it is the task and its endpoint's
    registration (`spawn_service_with_image`).
  - an IPC step, gated by the capability check the kernel makes first (`current_task_lookup_cap`): a send or a
    call needs a valid SEND capability for the target endpoint, a receive a valid RECV capability for the endpoint
    it reads; a reply arriving needs none, because the replier's send was the gated step. The capability state does
    not change. A send that carries a capability, or spends a ONCE one, is modelled as the send and then the
    capability step (`transfer`, `spendOnce`) as two joined steps: the kernel does them under different locks.

  `Coupled` is what "agreeing" means, and `life` asks for it. The joined model therefore allows every pairing that
  keeps the two in agreement, including some the kernel never makes (an endpoint killed and registered again with
  no capability step between); that only makes the model allow more. Proofs/Join.lean shows the other direction:
  every capability step the capability model allows has an IPC side that keeps the agreement, so the join never
  blocks one.
-/
import MISCIS.Capabilities
import MISCIS.IPC

namespace MISCIS
open Rights

/-! ## The four IPC steps a capability step can bring with it, as functions -/

/-- `IpcStep.register`'s result. -/
def Ipc.regAt (s : Ipc) (e : ResId) (g : Nat) : Ipc :=
  { s with
    live := upd s.live e true, q := upd s.q e [], blk := fun u => dropOn e (s.blk u),
    run := fun u => if (s.blk u).map Prod.fst = some e then .ready else s.run u,
    gen := upd s.gen e g }

/-- `IpcStep.killEp`'s result. -/
def Ipc.killEpAt (s : Ipc) (e : ResId) : Ipc :=
  { s with
    live := upd s.live e false, q := upd s.q e [], blk := fun u => dropOn e (s.blk u),
    run := fun u => wakeOn e (s.run u), gen := upd s.gen e (s.gen e + 1) }

/-- `IpcStep.killTask`'s result. -/
def Ipc.killTaskAt (s : Ipc) (t : TaskId) : Ipc := { s with blk := upd s.blk t none, run := upd s.run t .dead }

/-- `IpcStep.spawnTask`'s result. -/
def Ipc.spawnAt (s : Ipc) (t : TaskId) : Ipc := { s with run := upd s.run t .ready }

/-- The IPC steps of a task's life: an endpoint registered or killed, a task killed or spawned. -/
inductive LifeStep : Ipc → Ipc → Prop
  | register {s : Ipc} {e : ResId} {g : Nat} (h : s.live e = false) : LifeStep s (s.regAt e g)
  | killEp {s : Ipc} {e : ResId} : LifeStep s (s.killEpAt e)
  | killTask {s : Ipc} {t : TaskId} : LifeStep s (s.killTaskAt t)
  | spawnTask {s : Ipc} {t : TaskId} (hd : s.run t = .dead) : LifeStep s (s.spawnAt t)

inductive LifeStar : Ipc → Ipc → Prop
  | refl (s : Ipc) : LifeStar s s
  | tail {a b c : Ipc} : LifeStar a b → LifeStep b c → LifeStar a c

/-! ## The joined kernel -/

/-- The whole of the state the two models describe. -/
structure Sys where
  c : State
  i : Ipc

def Sys.init : Sys := ⟨MISCIS.init, Ipc.init⟩

/-- The two models agree on what is alive.

- `ep`: an endpoint is alive for IPC exactly when the capability model has its record Alive (the routing entry's
  liveness and the resource record's are the same fact in the kernel: `kill_endpoint` and `mark_dead_resource`
  run together on the death path, `try_register` and the record's registration together at spawn).
- `task`: a task slot is live for capabilities exactly when IPC does not see it dead. -/
structure Coupled (s : Sys) : Prop where
  ep   : ∀ e, s.i.live e = true ↔ (isEndpoint e ∧ ∃ rec, s.c.res e = some rec ∧ rec.live = .alive)
  task : ∀ t, (s.c.tasks t).live = true ↔ s.i.run t ≠ .dead
  /-- Discovery report 7.2: while an endpoint is alive, its routing generation and its resource record's are the
  same number. -/
  gen  : ∀ e, s.i.live e = true → ∃ rec, s.c.res e = some rec ∧ rec.gen = s.i.gen e

/-- One step of the joined kernel. -/
inductive SysStep : Sys → Sys → Prop
  /-- A capability step, with the life-cycle IPC steps that keep the two models agreeing. -/
  | life {s : Sys} {c' : State} {i' : Ipc} (h : Step s.c c') (hi : LifeStar s.i i') (hc : Coupled ⟨c', i'⟩) :
      SysStep s ⟨c', i'⟩
  /-- `send` / `try_send` into room, after the SEND check. -/
  | sendRoom {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hroom : (s.i.q e).length < QUEUE_DEPTH) :
      SysStep s ⟨s.c, { s.i with q := upd s.i.q e (s.i.q e ++ [m]), run := fun u => wakeRecv e (s.i.run u) }⟩
  /-- A message the kernel makes - an interrupt event, a death notice - queued with no capability behind it. -/
  | kernelSend {s : Sys} {e : ResId} {m : Msg} (hl : s.i.live e = true) (hroom : (s.i.q e).length < QUEUE_DEPTH) :
      SysStep s ⟨s.c, { s.i with q := upd s.i.q e (s.i.q e ++ [m]), run := fun u => wakeRecv e (s.i.run u) }⟩
  /-- `send` into a full queue, after the SEND check: the sender blocks with its message recorded. -/
  | sendFull {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hfull : (s.i.q e).length = QUEUE_DEPTH) :
      SysStep s ⟨s.c, { s.i with blk := upd s.i.blk t (some (e, m)), run := upd s.i.run t (.sending e),
                                 seq := upd s.i.seq t s.i.next, next := s.i.next + 1 }⟩
  /-- `Call`, after the SEND check on the target. -/
  | call {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hroom : (s.i.q e).length < QUEUE_DEPTH) :
      SysStep s ⟨s.c, { s.i with q := upd s.i.q e (s.i.q e ++ [m]),
                                 run := upd (fun u => wakeRecv e (s.i.run u)) t (.awaiting e) }⟩
  /-- The reply arrives. -/
  | reply {s : Sys} {t : TaskId} {e : ResId} (ha : s.i.run t = .awaiting e) :
      SysStep s ⟨s.c, { s.i with run := upd s.i.run t .ready }⟩
  /-- `recv` on an empty queue, after the RECV check. -/
  | recvEmpty {s : Sys} {t : TaskId} {e : ResId} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k RECV cp) (he : cp.rid = e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hq : s.i.q e = []) :
      SysStep s ⟨s.c, { s.i with run := upd s.i.run t (.receiving e) }⟩
  /-- `recv` takes the oldest message, no sender blocked, after the RECV check. -/
  | recvNone {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {rest : List Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k RECV cp) (he : cp.rid = e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hq : s.i.q e = m :: rest) (hnone : ∀ u, (s.i.blk u).map Prod.fst ≠ some e) :
      SysStep s ⟨s.c, { s.i with q := upd s.i.q e rest }⟩
  /-- `recv` takes the oldest message and promotes a blocked sender's, after the RECV check. -/
  | recvPromote {s : Sys} {t u : TaskId} {e : ResId} {m m' : Msg} {rest : List Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k RECV cp) (he : cp.rid = e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hq : s.i.q e = m :: rest) (hb : s.i.blk u = some (e, m'))
      (hold : ∀ v m'', s.i.blk v = some (e, m'') → s.i.seq u ≤ s.i.seq v) :
      SysStep s ⟨s.c, { s.i with q := upd s.i.q e (rest ++ [m']), blk := upd s.i.blk u none,
                                 run := upd s.i.run u .ready }⟩

inductive SysStar : Sys → Sys → Prop
  | refl (s : Sys) : SysStar s s
  | tail {a b c : Sys} : SysStar a b → SysStep b c → SysStar a c

/-- A state the joined kernel can reach from boot. -/
def SysReachable (s : Sys) : Prop := SysStar Sys.init s

end MISCIS
