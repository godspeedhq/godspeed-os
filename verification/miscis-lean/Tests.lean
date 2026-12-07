/-
  Tests: the model is not empty, and the invariant is not trivial.

  A theorem of the form "every reachable state satisfies P" proves nothing if no interesting state is reachable,
  or if P is true of every state anyway. These checks rule both out (the brief's "no vacuous proofs"):

  1. boot -> the kernel creates the supervisor -> the supervisor spawns a child, each a real `Step`, so the
     states where the theorems bite are reachable: a supervisor holding IMAGE_SPAWN, a child holding a valid
     capability;
  2. a state that breaks `Inv` exists (a non-supervisor holding IMAGE_SPAWN), so `Inv` rules something out.
-/
import MISCIS
import Tests.IPC
import Tests.Reply

namespace MISCIS.Tests
open MISCIS Rights

def T0 : TaskId := ⟨0, by decide⟩
def T1 : TaskId := ⟨1, by decide⟩
def S0 : Slot := ⟨0, by decide⟩
def S1 : Slot := ⟨1, by decide⟩
def S2 : Slot := ⟨2, by decide⟩

/-! ## 1. Boot, then the supervisor -/

/-- A supervisor table: SPAWN in slot 0 and IMAGE_SPAWN in slot 1, both WRITE (a subset of the catalogue). -/
def supTable : Slot → Option Cap := fun k =>
  if k.val = 0 then some ⟨SPAWN, WRITE, 0⟩ else if k.val = 1 then some ⟨IMAGE_SPAWN, WRITE, 0⟩ else none

def st1 : State :=
  { tasks   := upd init.tasks T0 ⟨true, true, supTable, [], some 100⟩
    res     := upd init.res 100 (some ⟨init.counter, .alive⟩)
    counter := init.counter + 1
    dir     := upd init.dir SUPERVISOR_NAME (some 100)
    owner   := init.owner }

theorem step1 : Step init st1 := by
  apply Step.supervisor
  · intro v h; simp [init, Task.empty] at h
  · rfl
  · refine ⟨by decide, Or.inl (by decide), ?_⟩
    intro v h; simp [init, Task.empty] at h
  · decide
  · intro k c h
    unfold supTable at h
    split at h
    · cases h; exact Or.inr (Or.inl rfl)
    · split at h
      · cases h; exact Or.inr (Or.inr (Or.inl rfl))
      · cases h

theorem reach1 : Reachable st1 := Star.tail (Star.refl _) step1

/-- The supervisor holds IMAGE_SPAWN in a reachable state - so the confinement theorem is not about an empty
set of holders. -/
theorem sup_holds_image : Holds st1 T0 IMAGE_SPAWN WRITE :=
  ⟨by decide, S1, ⟨IMAGE_SPAWN, WRITE, 0⟩, by decide, rfl, by decide⟩

theorem sup_spawn_valid : Valid st1 T0 S0 WRITE ⟨SPAWN, WRITE, 0⟩ :=
  ⟨by decide, by decide, ⟨0, .alive⟩, by decide, rfl, rfl, by decide⟩

/-! ## 2. The supervisor spawns a child -/

def childTable : Slot → Option Cap := fun k => if k.val = 0 then some ⟨LOG_WRITE, WRITE, 0⟩ else none

def st2 : State :=
  { tasks   := upd (upd st1.tasks T1 ⟨true, false, childTable, [], some 101⟩) T0
                 { st1.tasks T0 with caps := upd (st1.tasks T0).caps S2 (some ⟨101, SEND ||| GRANT, st1.counter⟩) }
    res     := upd st1.res 101 (some ⟨st1.counter, .alive⟩)
    counter := st1.counter + 1
    dir     := upd st1.dir 1 (some 101)
    owner   := st1.owner }

theorem step2 : Step st1 st2 := by
  apply Step.spawn st1 T0 T1 S0 S2 ⟨SPAWN, WRITE, 0⟩ 101 1 [] [] childTable
  · exact sup_spawn_valid
  · rfl
  · exact sup_holds_image
  · decide
  · decide
  · refine ⟨by decide, Or.inl (by decide), ?_⟩
    intro v h
    by_cases hv : v = T0
    · subst hv; decide
    · simp [st1, upd, hv, init, Task.empty] at h
  · decide
  · decide
  · intro p hp; cases hp
  · intro k c h
    unfold childTable at h
    split at h
    · cases h; exact Or.inl rfl
    · cases h
  · decide

theorem reach2 : Reachable st2 := Star.tail reach1 step2

/-- A task that is NOT the supervisor holds a capability that passes the kernel's check, in a reachable state. -/
theorem child_valid : Valid st2 T1 S0 WRITE ⟨LOG_WRITE, WRITE, 0⟩ :=
  ⟨by decide, by decide, ⟨0, .alive⟩, by decide, rfl, rfl, by decide⟩

theorem child_not_sup : (st2.tasks T1).isSup = false := by decide

/-- And the theorem applies to it: the child cannot hold IMAGE_SPAWN. -/
example : ¬ Holds st2 T1 IMAGE_SPAWN WRITE := fun h => by
  have := only_supervisor_holds_image_spawn reach2 h
  rw [child_not_sup] at this; cases this

/-! ## 3. `Inv` rules something out -/

/-- A state in which an ordinary task holds IMAGE_SPAWN. It is not reachable - which is the theorem. -/
def bad : State :=
  { init with tasks := upd init.tasks T0 ⟨true, false, fun _ => some ⟨IMAGE_SPAWN, WRITE, 0⟩, [], none⟩ }

theorem bad_breaks_inv : ¬ Inv bad := by
  intro h
  have := (h.imgSpawn T0 (by decide) S0 ⟨IMAGE_SPAWN, WRITE, 0⟩ (by decide) rfl).1
  revert this; decide

theorem bad_unreachable : ¬ Reachable bad := fun h => bad_breaks_inv (inv_reachable h)

end MISCIS.Tests
