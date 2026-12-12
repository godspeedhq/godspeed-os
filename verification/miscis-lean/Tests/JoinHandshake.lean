/-
  Tests/JoinHandshake.lean: the handshake, seen by the scheduler model.

  1. The kernel's code: the core claims `n` while the killer kills `p`, and frees it once the core has finished
     leaving `p`. Every state of that run is a scheduler state reached from boot; at the end core 0 is on `n` and
     slot `tP` is released.
  2. The code without the re-read (`Tests/Handshake.lean`, `no_recheck`): the killer frees `n` and the core
     switches into it anyway. Read as a scheduler state, core 0 is on a released slot, which no run of the
     scheduler model reaches: the scheduler model refuses the run the handshake's re-read exists to prevent.
-/
import Tests.Handshake
import MISCIS.Proofs.JoinHandshake

namespace MISCIS.Tests.JoinHandshake
open MISCIS MISCIS.Handshake MISCIS.Tests.Handshake

/-! ## 1. The kernel frees `p` after the core has left it -/

def hGood : H := ⟨.dead, .running, some .n, none, .settled, .freed, .p⟩

theorem good_run : HStar Code.kernel (H.init .p) hGood :=
  .tail (.tail (.tail (.tail (.tail (.tail (.tail (.tail (.tail (.refl _)
    (.cas rfl rfl))
    (.rel1 rfl rfl))
    (.mark rfl (by decide)))
    (.rel2 rfl rfl))
    (.pass rfl rfl))
    (.enter rfl))
    (.settle rfl))
    (.load1 rfl (by decide)))
    (.load2 rfl (by decide))

theorem good_reachable : SchReachable hGood.sch := handshake_sch_reachable good_run

theorem good_state : hGood.sch.cur 0 = some tN ∧ hGood.sch.st tN = .running ∧ hGood.sch.valid tP = false := by
  refine ⟨by simp [H.sch, hGood, curA, usesN, tid], by simp [sch_st_n, H.stA, H.st, hGood, curA, usesN],
    by simp [sch_valid_p, H.gone, hGood]⟩

/-! ## 2. Without the re-read, the scheduler model refuses the run -/

def hBad : H := ⟨.running, .dead, some .n, some .p, .switching, .freed, .n⟩

theorem bad_run : HStar noRecheck (H.init .n) hBad :=
  .tail (.tail (.tail (.tail (.tail (.tail (.tail (.refl _)
    (.cas rfl rfl))
    (.mark rfl (by decide)))
    (.load1 rfl (by decide)))
    (.load2 rfl (by decide)))
    (.rel1 rfl rfl))
    (.rel2 rfl rfl))
    (.pass' rfl rfl)

/-- Read as the scheduler sees it, the end of that run has core 0 on slot `tN`, which is released. -/
theorem bad_state : hBad.sch.cur 0 = some tN ∧ hBad.sch.valid tN = false := by
  refine ⟨by simp [H.sch, hBad, curA, usesN, tid], by simp [sch_valid_n, H.gone, hBad]⟩

/-- No run of the scheduler model reaches it. -/
theorem bad_unreachable : ¬ SchReachable hBad.sch := by
  intro hr
  have := (cur_valid (schInv_reachable hr) bad_state.1).1
  rw [bad_state.2] at this; cases this

end MISCIS.Tests.JoinHandshake
