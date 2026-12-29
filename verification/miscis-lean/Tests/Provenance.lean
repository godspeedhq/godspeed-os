/-
  Tests/Provenance.lean: CAP-L1 rules something out.

  In the reachable state `st2` (the supervisor has spawned a child), the capability IMAGE_SPAWN/WRITE has no origin
  the child could take it from: the supervisor holds it, but without GRANT; it is not a privilege a spawn may
  delegate; it names no endpoint the directory could resolve; and the catalogue mints only while no supervisor
  lives. So by `provenance_step`, NO step from `st2`, whatever it is, puts it in the child's table.
-/
import Tests.Capabilities

namespace MISCIS.Tests.Provenance
open MISCIS MISCIS.Tests Rights

def imageCap : Cap := ⟨IMAGE_SPAWN, WRITE, 0⟩

theorem t0_ne_t1 : T0 ≠ T1 := by decide

/-- No live task in `st2` holds a capability on IMAGE_SPAWN that the child could have been given. -/
theorem not_copied : ¬ Copied st2 T1 imageCap := by
  rintro ⟨u, j, c0, hl, hc, hr, _, _, hwho⟩
  by_cases h0 : u = T0
  · subst h0
    have : (st2.tasks T0).caps j = upd supTable S2 (some ⟨101, SEND ||| GRANT, st1.counter⟩) j := rfl
    rw [this] at hc
    by_cases hj : j = S2
    · subst hj; rw [upd_same] at hc; cases hc; exact absurd hr (by decide)
    · rw [upd_other _ _ hj] at hc
      unfold supTable at hc
      split at hc
      · cases hc; exact absurd hr (by decide)
      · split at hc
        · cases hc
          rcases hwho with h | h
          · exact t0_ne_t1 h
          · exact write_no_grant h
        · cases hc
  · by_cases h1 : u = T1
    · subst h1
      have : (st2.tasks T1).caps j = childTable j := by simp [st2, upd, Ne.symm t0_ne_t1]
      rw [this] at hc
      unfold childTable at hc
      split at hc
      · cases hc; exact absurd hr (by decide)
      · cases hc
    · have : (st2.tasks u).live = false := by simp [st2, st1, upd, h0, h1, init, Task.empty]
      rw [this] at hl; cases hl

/-- And no mint site makes it in `st2`. -/
theorem not_minted : ¬ Minted st2 imageCap := by
  intro hm
  generalize hc : imageCap = c at hm
  cases hm with
  | logWrite => exact absurd (congrArg Cap.rid hc) (by decide)
  | devicePower => exact absurd (congrArg Cap.rid hc) (by decide)
  | devicePort => exact absurd (congrArg Cap.rid hc) (by decide)
  | freshEndpoint hfree _ =>
    have := congrArg Cap.rid hc; simp only [imageCap] at this; subst this
    exact image_spawn_not_endpoint hfree.1
  | delegated hp _ =>
    have := congrArg Cap.rid hc; simp only [imageCap] at this; subst this
    rcases hp with hp | hp
    · exact image_spawn_not_delegatable hp
    · exact absurd hp (by decide)
  | directory hd _ _ =>
    have := congrArg Cap.rid hc; simp only [imageCap] at this; subst this
    exact image_spawn_not_endpoint ((inv_reachable reach2).dirAlive _ _ hd).1
  | resource hdel _ _ _ =>
    have := congrArg Cap.rid hc; simp only [imageCap] at this; subst this
    exact image_spawn_not_delegated hdel
  | catalogue hnone _ _ =>
    have := hnone T0 (by decide)
    revert this; decide

/-- So no step from `st2` gives the child IMAGE_SPAWN. -/
theorem child_never_gets_image (s' : State) (h : Step st2 s') (i : Slot) (hl : (s'.tasks T1).live = true) :
    (s'.tasks T1).caps i ≠ some imageCap := by
  intro hc
  rcases provenance_step h hl hc with hcp | hm
  · exact not_copied hcp
  · exact not_minted hm

end MISCIS.Tests.Provenance
