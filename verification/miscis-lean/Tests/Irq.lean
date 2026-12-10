/-
  Tests/Irq.lean: interrupt routing, the kernel's order and the wrong one.

  Driver A owns endpoint 100 and vector 40. A dies.
  1. The kernel's order: routes released, then the id freed. B takes id 100 and holds no route: vector 40 reaches
     nobody until a driver registers it.
  2. The other order: id 100 freed while vector 40 still routes to it. B takes the id and receives A's interrupts
     without ever registering the vector - what INT-L3 forbids, and what `freed_id_unrouted` shows the kernel's
     order cannot do.
-/
import MISCIS

namespace MISCIS.Tests.Irq
open MISCIS

def A : TaskId := ⟨0, by decide⟩
def B : TaskId := ⟨1, by decide⟩

def allocI (s : Irq) (t : TaskId) (e : ResId) : Irq :=
  { s with owner := upd s.owner e (some t), stage := upd s.stage t .live }
def registerI (s : Irq) (v : Vec) (e : ResId) : Irq :=
  { s with route := upd s.route v (some e), masked := upd s.masked v false }
def killI (s : Irq) (t : TaskId) : Irq := { s with stage := upd s.stage t .dying }
def releaseI (s : Irq) (t : TaskId) : Irq :=
  { s with
    route := fun v => match s.route v with
      | some e => if s.owner e = some t then none else some e
      | none => none,
    masked := fun v => match s.route v with
      | some e => if s.owner e = some t then true else s.masked v
      | none => s.masked v,
    stage := upd s.stage t .gone }
def freeI (s : Irq) (e : ResId) : Irq := { s with owner := upd s.owner e none }

def i1 : Irq := allocI Irq.boot A 100
def i2 : Irq := registerI i1 40 100
def i3 : Irq := killI i2 A

/-! ## 1. The kernel's order -/

def k4 : Irq := releaseI i3 A
def k5 : Irq := freeI k4 100
def k6 : Irq := allocI k5 B 100

theorem reach_k6 : IrqReachable k6 :=
  IrqStar.tail (IrqStar.tail (IrqStar.tail (IrqStar.tail (IrqStar.tail (IrqStar.tail (IrqStar.refl _)
    (IrqStep.alloc (s := Irq.boot) (t := A) (e := 100) (Or.inl rfl) rfl))
    (IrqStep.register (s := i1) (v := 40) (e := 100) (t := A) (by decide) (by decide)))
    (IrqStep.kill (s := i2) (t := A) (by decide)))
    (IrqStep.release (s := i3) (t := A) (by decide)))
    (IrqStep.freeId (s := k4) (e := 100) (t := A) (by decide) (by decide)))
    (IrqStep.alloc (s := k5) (t := B) (e := 100) (Or.inl (by decide)) (by decide))

/-- B owns id 100 and vector 40 reaches nobody, masked. -/
theorem new_owner_unrouted : k6.owner 100 = some B ∧ k6.route 40 = none ∧ k6.masked 40 = true := by decide

/-! ## 2. The id freed before the routes -/

def w4 : Irq := freeI i3 100
def w5 : Irq := allocI w4 B 100

/-- B, which registered nothing, receives vector 40. -/
theorem early_free_hands_line : w5.owner 100 = some B ∧ w5.route 40 = some 100 ∧ w5.masked 40 = false := by decide

/-- That free is not a step of the kernel: A is dying, its routes not yet released. -/
theorem early_free_not_a_step : i3.stage A = .dying ∧ i3.route 40 = some 100 := by decide

end MISCIS.Tests.Irq
