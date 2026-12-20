/-
  MISCIS/JoinIrq.lean - interrupt routing, run inside the joined kernel.

  `MISCIS/Irq.lean` models the interrupt table on its own: which endpoint each vector reaches, the line masks, and
  the order a death releases routes before ids go back to the free list. This file puts it beside the joined
  kernel with its reply side (`MISCIS/JoinReply.lean`):

  - A step that changes which endpoints are alive - a spawn, a death - brings the interrupt model's life steps
    with it (`IrqLife`: an id allocated; a task killed, its routes released, its ids freed, its slot reaped), and
    must leave every route naming an endpoint IPC holds alive, or one whose task is still dying (`RoutesLive`).
  - Any other step of the joined kernel leaves the interrupt table alone.
  - `route::register` (at a driver's spawn) routes a vector to a LIVE endpoint its task owns, and opens the line.
  - `route::deliver`: the line is masked and the kernel's interrupt event is queued at the routed endpoint - the
    interrupt model's step and IPC's `kernelSend` together.
  - `IrqUnmask`: the route's owner reopens the line.

  A route's owner, while live, is the capability model's live task whose own endpoint the route names
  (`MISCIS/Proofs/JoinIrqOwn.lean`), so the model's owner check on `IrqUnmask` is the kernel's (the caller's own
  endpoint, `dispatch.rs:630`). Not tied, recorded in docs/limitations.md: the interrupt model's life steps are
  required to keep routes on live endpoints, not to match the capability model's spawn and death one for one.
-/
import MISCIS.JoinReply
import MISCIS.Irq

namespace MISCIS

inductive IrqLife : Irq → Irq → Prop
  | alloc {s : Irq} {t : TaskId} {e : ResId} (hs : s.stage t = .none ∨ s.stage t = .live) (hf : s.owner e = none) :
      IrqLife s { s with owner := upd s.owner e (some t), stage := upd s.stage t .live }
  | kill {s : Irq} {t : TaskId} (hl : s.stage t = .live) :
      IrqLife s { s with stage := upd s.stage t .dying }
  | release {s : Irq} {t : TaskId} (hd : s.stage t = .dying) :
      IrqLife s { s with
        route := fun v => match s.route v with
          | some e => if s.owner e = some t then none else some e
          | none => none,
        masked := fun v => match s.route v with
          | some e => if s.owner e = some t then true else s.masked v
          | none => s.masked v,
        stage := upd s.stage t .gone }
  | freeId {s : Irq} {e : ResId} {t : TaskId} (ho : s.owner e = some t) (hg : s.stage t = .gone) :
      IrqLife s { s with owner := upd s.owner e none }
  | reap {s : Irq} {t : TaskId} (hg : s.stage t = .gone) (hno : ∀ e, s.owner e ≠ some t) :
      IrqLife s { s with stage := upd s.stage t .none }

inductive IrqLifeStar : Irq → Irq → Prop
  | refl (s : Irq) : IrqLifeStar s s
  | tail {a b c : Irq} : IrqLifeStar a b → IrqLife b c → IrqLifeStar a c

/-- Every route names an endpoint IPC holds alive, or one whose task is dying and has not yet released it. -/
def RoutesLive (i : Ipc) (q : Irq) : Prop :=
  ∀ v e, q.route v = some e → i.live e = true ∨ ∃ t, q.owner e = some t ∧ q.stage t = .dying

structure Sys4 where
  k3 : Sys3
  q  : Irq

def Sys4.init : Sys4 := ⟨Sys3.init, Irq.boot⟩

/-- `IRQ_NOTIFY_RESERVE`, `interrupt/route.rs`: an interrupt event is queued only below half the queue. -/
def IRQ_NOTIFY_RESERVE : Nat := QUEUE_DEPTH / 2

inductive Sys4Step : Sys4 → Sys4 → Prop
  /-- A step of the joined kernel that changes no endpoint's liveness: the interrupt table is left alone. -/
  | quiet {s : Sys4} {k3' : Sys3} (h : Sys3Step s.k3 k3') (hl : k3'.k.i.live = s.k3.k.i.live) :
      Sys4Step s ⟨k3', s.q⟩
  /-- A step that changes liveness, with the interrupt model's life steps, leaving every route on a live
  endpoint or a dying task's. -/
  | life {s : Sys4} {k3' : Sys3} {q' : Irq} (h : Sys3Step s.k3 k3') (hq : IrqLifeStar s.q q')
      (hr : RoutesLive k3'.k.i q') :
      Sys4Step s ⟨k3', q'⟩
  /-- `route::register`: a vector routed to a live endpoint its live task owns; the line opens. The endpoint is the
  task's own, in the capability model too: the spawn registers `hw_irqs` to the endpoint it just made for the task
  (`task/mod.rs:1835`). -/
  | register {s : Sys4} {v : Vec} {e : ResId} {t : TaskId} (ho : s.q.owner e = some t) (hlt : s.q.stage t = .live)
      (hle : s.k3.k.i.live e = true) (hct : (s.k3.k.c.tasks t).live = true)
      (hep : (s.k3.k.c.tasks t).ep = some e) :
      Sys4Step s ⟨s.k3, { s.q with route := upd s.q.route v (some e), masked := upd s.q.masked v false }⟩
  /-- `route::deliver`: the line masked, and the interrupt event queued at the routed endpoint - only below half
  the queue (`IRQ_NOTIFY_RESERVE`), so a flood of interrupts leaves the other half to the driver's clients. -/
  | deliver {s : Sys4} {v : Vec} {e : ResId} {m : Msg} (hr : s.q.route v = some e)
      (hl : s.k3.k.i.live e = true) (hroom : (s.k3.k.i.q e).length < IRQ_NOTIFY_RESERVE) :
      Sys4Step s ⟨⟨⟨s.k3.k.c, { s.k3.k.i with q := upd s.k3.k.i.q e (s.k3.k.i.q e ++ [m]),
                                                run := fun u => wakeRecv e (s.k3.k.i.run u) }⟩, s.k3.r⟩,
                  { s.q with masked := upd s.q.masked v true }⟩
  /-- `route::deliver` at or above the reserve: the line is masked and nothing is queued; the notice is owed
  (`note_missed`). The tick pays it (`retry_missed`) as a later `deliver` of the same vector, which this model allows
  whenever the route stands: the owed bit itself is not modelled, so the model's retries are a superset of the
  tick's. That an owed notice is paid once, and dropped with its route, is the host test's (`t14`). -/
  | miss {s : Sys4} {v : Vec} {e : ResId} (hr : s.q.route v = some e)
      (hfull : IRQ_NOTIFY_RESERVE ≤ (s.k3.k.i.q e).length) :
      Sys4Step s ⟨s.k3, { s.q with masked := upd s.q.masked v true }⟩
  /-- `IrqUnmask`: the route's owner reopens the line, live or dying (as `Irq.unmask`). -/
  | unmask {s : Sys4} {v : Vec} {e : ResId} {t : TaskId} (hr : s.q.route v = some e) (ho : s.q.owner e = some t)
      (hlt : s.q.stage t = .live ∨ s.q.stage t = .dying) :
      Sys4Step s ⟨s.k3, { s.q with masked := upd s.q.masked v false }⟩

inductive Sys4Star : Sys4 → Sys4 → Prop
  | refl (s : Sys4) : Sys4Star s s
  | tail {a b c : Sys4} : Sys4Star a b → Sys4Step b c → Sys4Star a c

def Sys4Reachable (s : Sys4) : Prop := Sys4Star Sys4.init s

end MISCIS
