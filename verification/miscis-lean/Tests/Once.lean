/-
  Tests/Once.lean: a ONCE capability is not copied, in a reachable state.

  From `st2` (the supervisor holds SEND|GRANT for the child's endpoint in slot 2), the supervisor makes a one-shot
  copy in slot 3 (`DeriveCap` with the ONCE flag) and then removes the original. It now holds the ONE-SHOT only.
  `once_step` then shows that no step at all can produce a state where it also holds the same one-shot in slot 4:
  the only one-shot in the system is in slot 3, and there is no capability without ONCE left to make another from.
-/
import Tests.Capabilities

namespace MISCIS.Tests.Once
open MISCIS MISCIS.Tests Rights

def S3 : Slot := ⟨3, by decide⟩
def S4 : Slot := ⟨4, by decide⟩

def toChild : Cap := ⟨101, SEND ||| GRANT, st1.counter⟩
def oneShot : Cap := { toChild with rights := toChild.rights ||| ONCE }

/-- The supervisor derives a one-shot into slot 3 ... -/
def d3 : State := st2.setCap T0 S3 (some oneShot)
/-- ... and removes the original. -/
def d4 : State := d3.setCap T0 S2 none

theorem step_d3 : Step st2 d3 :=
  Step.derive st2 T0 S2 S3 toChild true
    ⟨by decide, by decide, ⟨st1.counter, .alive⟩, by decide, rfl, rfl, by decide⟩ (by decide) (by decide)

theorem step_d4 : Step d3 d4 := Step.remove d3 T0 S2 (by decide)

theorem reach_d4 : Reachable d4 := Star.tail (Star.tail reach2 step_d3) step_d4

/-- The supervisor holds the one-shot, and nothing else for endpoint 101. -/
theorem d4_holds : (d4.tasks T0).caps S3 = some oneShot ∧ (d4.tasks T0).caps S2 = none := by decide

/-- Every capability the supervisor holds in `d4` is either for another resource or carries ONCE. -/
theorem t0_caps (j : Slot) : ((d4.tasks T0).caps j).all (fun c0 => c0.rid != 101 || decide (Rights.has c0.rights ONCE))
    = true := by
  revert j; decide

/-- And the only one of them for 101 is in slot 3. -/
theorem t0_where (j : Slot) : ((d4.tasks T0).caps j).all (fun c0 => c0.rid != 101 || decide (j = S3)) = true := by
  revert j; decide

/-- The child holds nothing for endpoint 101. -/
theorem t1_caps (j : Slot) : ((d4.tasks T1).caps j).all (fun c0 => c0.rid != 101) = true := by
  revert j; decide

theorem t0_ne_t1 : T0 ≠ T1 := by decide

theorem others_dead (u : TaskId) (h0 : u ≠ T0) (h1 : u ≠ T1) : (d4.tasks u).live = false := by
  simp [d4, d3, st2, st1, State.setCap, upd, h0, h1, init, Task.empty]

/-- A second copy of the one-shot, in slot 4. -/
def dup : State := d4.setCap T0 S4 (some oneShot)

/-- No step from `d4` reaches it. -/
theorem no_duplicate : ¬ Step d4 dup := by
  intro h
  have hl : (dup.tasks T0).live = true := by decide
  have hc : (dup.tasks T0).caps S4 = some oneShot := by decide
  have ho : Rights.has oneShot.rights ONCE := by decide
  rcases once_step h hl hc ho with ⟨_, h1⟩ | ⟨h2, _⟩ | ⟨j, c0, hv, hno, hc0⟩ | ⟨u, j, c0, b, hv, hc0, hw⟩
  · -- kept: slot 4 was empty
    revert h1; decide
  · -- spent in place: its rights are more than ONCE
    revert h2; decide
  · -- made one-shot: from a capability for 101 without ONCE - the supervisor holds none
    have hrid : c0.rid = 101 := by rw [← show oneShot.rid = 101 from rfl, hc0]
    have := t0_caps j
    rw [hv.2.1] at this
    simp [hrid, hno] at this
  · -- moved: from the one-shot's only slot, which is still full afterwards
    have hrid : c0.rid = 101 := by
      have := congrArg Cap.rid hc0
      rw [narrowRecv_rid] at this; exact this.symm
    by_cases hu0 : u = T0
    · subst hu0
      have hj : j = S3 := by
        have := t0_where j
        rw [hv.2.1] at this
        simpa [hrid] using this
      subst hj
      rcases hw with ⟨_, hj4⟩ | hnone
      · exact absurd hj4 (by decide)
      · revert hnone; decide
    · by_cases hu1 : u = T1
      · subst hu1
        have := t1_caps j
        rw [hv.2.1] at this
        simp [hrid] at this
      · have := hv.1; rw [others_dead u hu0 hu1] at this; cases this

/-- `Call`'s reply cap: the copy that travels carries ONCE whatever the caller held, so the server that receives it
cannot `DeriveCap` a second copy (`derive` needs a capability without ONCE). The rid and generation are the
caller's: the cap still names the caller's endpoint. -/
theorem call_copy_is_one_shot :
    Rights.has (narrowRecv (onceIf true toChild)).rights ONCE ∧
    (narrowRecv (onceIf true toChild)).rid = toChild.rid ∧ (narrowRecv (onceIf true toChild)).gen = toChild.gen ∧
    ¬ Rights.has toChild.rights ONCE := by
  decide

end MISCIS.Tests.Once
