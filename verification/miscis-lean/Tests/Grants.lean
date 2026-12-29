/-
  Tests/Grants.lean: who can hold a privilege, in a reachable state, and what the invariant rules out.

  From boot the kernel creates the supervisor, holding POWER_OFF only to pass on (GRANT); it spawns the shell from
  the shell's row, naming POWER_OFF, and the shell holds it with WRITE. So `only_shell_powers_off` is not about an
  empty set of holders. A forged state, where a task of `observe`'s row holds POWER_OFF with WRITE, breaks
  `PrivHeld`, so no run reaches it; and a spawn from `observe`'s row may not name POWER_OFF at all.
-/
import Tests.Capabilities
import MISCIS.Proofs.Grants

namespace MISCIS.Tests.Grants
open MISCIS MISCIS.Tests Rights

/-- The supervisor: SPAWN and IMAGE_SPAWN to use, POWER_OFF only to pass on. -/
def supTable : Slot → Option Cap := fun k =>
  if k.val = 0 then some ⟨SPAWN, WRITE, 0⟩ else if k.val = 1 then some ⟨IMAGE_SPAWN, WRITE, 0⟩
  else if k.val = 2 then some ⟨POWER_OFF, GRANT, 0⟩ else none

def g0 : GState := ⟨init, fun _ => .installed⟩

def g1 : GState :=
  { g0 with cap := { tasks   := upd init.tasks T0 ⟨true, true, supTable, [], some 100⟩
                     res     := upd init.res 100 (some ⟨init.counter, .alive⟩)
                     counter := init.counter + 1
                     dir     := upd init.dir SUPERVISOR_NAME (some 100)
                     owner   := init.owner } }

theorem gstep1 : GStep g0 g1 := by
  apply GStep.supervisor g0 T0 100 supTable
  · intro v h; simp [g0, init, Task.empty] at h
  · rfl
  · refine ⟨by decide, Or.inl (by decide), ?_⟩
    intro v h; simp [g0, init, Task.empty] at h
  · decide
  · intro k c h
    unfold supTable at h
    split at h
    · cases h; exact Or.inr (Or.inl rfl)
    · split at h
      · cases h; exact Or.inr (Or.inr (Or.inl rfl))
      · split at h
        · cases h; exact Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inr ⟨POWER_OFF, Or.inl (by decide), rfl⟩)))))))
        · cases h

/-- The shell's table: the log, and POWER_OFF with WRITE. -/
def shellTable : Slot → Option Cap := fun k =>
  if k.val = 0 then some ⟨LOG_WRITE, WRITE, 0⟩ else if k.val = 1 then some ⟨POWER_OFF, WRITE, 0⟩ else none

/-- A slot the supervisor's spawn cap lands in, free in `g1`. -/
def S3 : Slot := ⟨3, by decide⟩

/-- The supervisor has spawned the shell, from the shell's row. -/
def g2 : GState :=
    { cap := { tasks   := upd (upd g1.cap.tasks T1 ⟨true, false, shellTable, [], some 101⟩) T0
                            { g1.cap.tasks T0 with
                              caps := upd (g1.cap.tasks T0).caps S3 (some ⟨101, SEND ||| GRANT, g1.cap.counter⟩) }
               res     := upd g1.cap.res 101 (some ⟨g1.cap.counter, .alive⟩)
               counter := g1.cap.counter + 1
               dir     := upd g1.cap.dir 1 (some 101)
               owner   := g1.cap.owner }
      row := upd g1.row T1 .shell }

theorem gstep2 : GStep g1 g2 := by
  apply GStep.spawn g1 .shell T0 T1 S0 S3 ⟨SPAWN, WRITE, 0⟩ 101 1 [] [POWER_OFF] shellTable
  · exact ⟨by decide, by decide, ⟨0, .alive⟩, by decide, rfl, rfl, by decide⟩
  · rfl
  · exact ⟨by decide, S1, ⟨IMAGE_SPAWN, WRITE, 0⟩, by decide, rfl, by decide⟩
  · decide
  · decide
  · refine ⟨by decide, Or.inl (by decide), ?_⟩
    intro v h
    by_cases hv : v = T0
    · subst hv; decide
    · simp [g1, g0, upd, hv, init, Task.empty] at h
  · decide
  · decide
  · intro p hp
    simp only [List.mem_singleton] at hp; subst hp
    exact ⟨Or.inl (by decide), by decide, S2, ⟨POWER_OFF, GRANT, 0⟩, by decide, rfl, by decide⟩
  · intro k c h
    unfold shellTable at h
    split at h
    · cases h; exact Or.inl rfl
    · split at h
      · cases h; exact Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inl ⟨POWER_OFF, by simp, by simp [privRight]; decide⟩)))))
      · cases h
  · decide
  · intro p hp; simp only [List.mem_singleton] at hp; subst hp; decide

theorem reach_shell : GReach g2 := GReach.step (GReach.step (GReach.init _) gstep1) gstep2

/-- The shell holds POWER_OFF with WRITE in a reachable state, and the theorem names its row. -/
example : g2.row T1 ∈ [.shell, .remote_shell] :=
  only_shell_powers_off (t := T1) reach_shell ⟨by decide, S1, ⟨POWER_OFF, WRITE, 0⟩, by decide, rfl, by decide⟩

/-- The restriction bites: a spawn from `observe`'s row may not name POWER_OFF. -/
theorem observe_cannot_name_power_off : ¬ (∀ p ∈ [POWER_OFF], p ∈ pinned .observe) := by decide

/-- A forged state: a task of `observe`'s row holds POWER_OFF with WRITE. -/
def forged : GState :=
  { cap := { init with tasks := upd init.tasks T1 ⟨true, false, fun _ => some ⟨POWER_OFF, WRITE, 0⟩, [], none⟩ }
    row := fun _ => .observe }

theorem forged_breaks : ¬ PrivHeld forged.cap forged.row := by
  intro h
  have := (h T1 S0 ⟨POWER_OFF, WRITE, 0⟩ (by decide) (by decide) (by decide) (Or.inr (by decide))).2.2 (by decide)
  revert this; decide

theorem forged_unreachable : ¬ GReach forged := fun h => forged_breaks (privHeld_reach h)

end MISCIS.Tests.Grants
