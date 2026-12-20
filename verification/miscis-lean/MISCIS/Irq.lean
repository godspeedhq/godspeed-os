/-
  MISCIS/Irq.lean - I, interrupt routing: which endpoint each vector reaches, and when that changes.

  Phase 7's model. The kernel's table maps a vector to an endpoint id (`IRQ_TABLE`, `interrupt/route.rs`), with no
  generation, so the order of a death's steps carries the whole of INT-L3: a dying task's routes must go before its
  endpoint id returns to the free list, or the id's next owner receives the old one's interrupts. The kill path
  releases routes (`unregister_endpoint`, `task/scheduler.rs:3107-3108`) before it frees the ids (3149, 3263), and the
  failed-spawn path does the same (`task/mod.rs:1458-1459`, 1482-1483).

  Each line is masked at the controller unless a driver holds its route and has acknowledged its last interrupt:
  `deliver` masks, `register` and `IrqUnmask` (only the route's owner) unmask, `unregister_endpoint` masks.
-/
import MISCIS.State

namespace MISCIS

/-- A task's life, as interrupt routing sees it: no task; live; dying (killed, routes not yet released); gone
(routes released, ids being freed). -/
inductive IStage where
  | none
  | live
  | dying
  | gone
  deriving DecidableEq

/-- A vector. -/
abbrev Vec := Nat

structure Irq where
  route  : Vec → Option ResId
  masked : Vec → Bool
  owner  : ResId → Option TaskId
  stage  : TaskId → IStage

def Irq.boot : Irq := ⟨fun _ => none, fun _ => true, fun _ => none, fun _ => .none⟩

inductive IrqStep : Irq → Irq → Prop
  /-- A spawn gives task `t` a free endpoint id (its own, or its reply endpoint). -/
  | alloc {s : Irq} {t : TaskId} {e : ResId} (hs : s.stage t = .none ∨ s.stage t = .live) (hf : s.owner e = none) :
      IrqStep s { s with owner := upd s.owner e (some t), stage := upd s.stage t .live }
  /-- `route::register`, at a driver's spawn: the vector routes to its endpoint, and the line opens. A route held
  by another endpoint is overwritten, and said (SEC-16). -/
  | register {s : Irq} {v : Vec} {e : ResId} {t : TaskId} (ho : s.owner e = some t) (hl : s.stage t = .live) :
      IrqStep s { s with route := upd s.route v (some e), masked := upd s.masked v false }
  /-- `route::deliver`: an interrupt on a routed vector masks the line (and notifies the endpoint). -/
  | deliver {s : Irq} {v : Vec} {e : ResId} (hr : s.route v = some e) :
      IrqStep s { s with masked := upd s.masked v true }
  /-- `IrqUnmask` (36): only the task owning the vector's route may reopen it. Live, or dying: the code's gate is
  that the route names the caller's endpoint (`handle_irq_unmask`), with no liveness check, so a task marked dead
  but still on its core may reopen its line until `unregister_endpoint` ends the route (refinement finding 3). -/
  | unmask {s : Irq} {v : Vec} {e : ResId} {t : TaskId} (hr : s.route v = some e) (ho : s.owner e = some t)
      (hl : s.stage t = .live ∨ s.stage t = .dying) :
      IrqStep s { s with masked := upd s.masked v false }
  /-- A task dies. -/
  | kill {s : Irq} {t : TaskId} (hl : s.stage t = .live) :
      IrqStep s { s with stage := upd s.stage t .dying }
  /-- `unregister_endpoint` for each of its endpoints: every vector routed to one is unrouted and masked. -/
  | release {s : Irq} {t : TaskId} (hd : s.stage t = .dying) :
      IrqStep s { s with
        route := fun v => match s.route v with
          | some e => if s.owner e = some t then none else some e
          | none => none,
        masked := fun v => match s.route v with
          | some e => if s.owner e = some t then true else s.masked v
          | none => s.masked v,
        stage := upd s.stage t .gone }
  /-- `free_endpoint_id`: a gone task's id returns to the free list. -/
  | freeId {s : Irq} {e : ResId} {t : TaskId} (ho : s.owner e = some t) (hg : s.stage t = .gone) :
      IrqStep s { s with owner := upd s.owner e none }
  /-- The slot is reused once the task owns no id. -/
  | reap {s : Irq} {t : TaskId} (hg : s.stage t = .gone) (hno : ∀ e, s.owner e ≠ some t) :
      IrqStep s { s with stage := upd s.stage t .none }

inductive IrqStar : Irq → Irq → Prop
  | refl (s : Irq) : IrqStar s s
  | tail {a b c : Irq} : IrqStar a b → IrqStep b c → IrqStar a c

def IrqReachable (s : Irq) : Prop := IrqStar Irq.boot s

end MISCIS
