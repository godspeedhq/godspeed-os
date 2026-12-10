/-
  Tests/Handshake.lean: each of the four choices the handshake rests on, reversed, frees a task a core is on.

  `handshake_safe` would hold of a model in which nothing interleaves, so these show it is about one in which they
  do. Each run is an interleaving the model allows, and each ends with the killer past its free while the switching
  core is still executing on the task it freed:

  - `store_order`: `core_release_current` publishing CORE_CURRENT before CORE_LEAVING. A killer of `p` reads
    CORE_CURRENT (already `n`) and then CORE_LEAVING (not yet `p`), and frees `p` under the core.
  - `load_order`: `core_still_using` reading CORE_LEAVING before CORE_CURRENT. The killer reads CORE_LEAVING
    before the core stores it, then CORE_CURRENT after the core moves it, and frees `p` the same way. The code
    comments say the store order matters; this is the same fact on the other side, and nothing said it.
  - `old_abort`: the abort before backlog/90 D7, which claimed leaving whatever CORE_CURRENT held. After the
    publish that is `n`, so the core claims leaving `n` while it stands on `p`, and a kill of `p` frees it.
  - `no_recheck`: no re-read after the publish. A kill of `n` lands between the CAS and the publish, sees the core
    on `p`, frees `n`, and the core switches into it.

  And two runs of the kernel itself: the last race above, where the re-read sends the core to the scheduler
  instead (`recheck_saves`), and a kill of `p` that frees it once the core has finished leaving (`frees_after`).
-/
import MISCIS

namespace MISCIS.Tests.Handshake
open MISCIS.Handshake

def storeOrder : Code := { Code.kernel with leavingFirst := false }
def loadOrder  : Code := { Code.kernel with curFirst := false }
def oldAbort   : Code := { Code.kernel with abortPrev := false }
def noRecheck  : Code := { Code.kernel with recheck := false }

theorem store_order : ∃ h : H, HStar storeOrder (H.init .p) h ∧ ¬ Safe h :=
  ⟨_, .tail (.tail (.tail (.tail (.tail (.refl _)
      (.cas rfl rfl))
      (.rel1' rfl rfl))
      (.mark rfl (by decide)))
      (.load1 rfl (by decide)))
      (.load2 rfl (by decide)),
   by decide⟩

theorem load_order : ∃ h : H, HStar loadOrder (H.init .p) h ∧ ¬ Safe h :=
  ⟨_, .tail (.tail (.tail (.tail (.tail (.tail (.refl _)
      (.mark rfl (by decide)))
      (.load1 rfl (by decide)))
      (.cas rfl rfl))
      (.rel1 rfl rfl))
      (.rel2 rfl rfl))
      (.load2 rfl (by decide)),
   by decide⟩

theorem old_abort : ∃ h : H, HStar oldAbort (H.init .p) h ∧ ¬ Safe h :=
  ⟨_, .tail (.tail (.tail (.tail (.tail (.tail (.tail (.tail (.tail (.tail (.refl _)
      (.cas rfl rfl))
      (.rel1 rfl rfl))
      (.rel2 rfl rfl))
      .other)
      (.fail rfl rfl (by decide)))
      (.abortN' rfl rfl))
      (.abort2 (.inr rfl)))
      (.mark rfl (by decide)))
      (.load1 rfl (by decide)))
      (.load2 rfl (by decide)),
   by decide⟩

theorem no_recheck : ∃ h : H, HStar noRecheck (H.init .n) h ∧ ¬ Safe h :=
  ⟨_, .tail (.tail (.tail (.tail (.tail (.tail (.tail (.refl _)
      (.cas rfl rfl))
      (.mark rfl (by decide)))
      (.load1 rfl (by decide)))
      (.load2 rfl (by decide)))
      (.rel1 rfl rfl))
      (.rel2 rfl rfl))
      (.pass' rfl rfl),
   by decide⟩

/-- The kernel, the same race as `no_recheck`: the killer has freed `n` and the core has published, and the
re-read sends it to the scheduler. -/
theorem recheck_saves : ∃ h : H, HStar Code.kernel (H.init .n) h ∧ h.kpc = .freed ∧ h.cpc = .abortN :=
  ⟨_, .tail (.tail (.tail (.tail (.tail (.tail (.tail (.refl _)
      (.cas rfl rfl))
      (.mark rfl (by decide)))
      (.load1 rfl (by decide)))
      (.load2 rfl (by decide)))
      (.rel1 rfl rfl))
      (.rel2 rfl rfl))
      (.fail rfl rfl (by decide)),
   rfl, rfl⟩

/-- The kernel frees `p` once the core is on `n` and has finished leaving `p`. -/
theorem frees_after : ∃ h : H, HStar Code.kernel (H.init .p) h ∧ h.kpc = .freed ∧ h.cpc = .settled :=
  ⟨_, .tail (.tail (.tail (.tail (.tail (.tail (.tail (.tail (.tail (.refl _)
      (.cas rfl rfl))
      (.rel1 rfl rfl))
      (.mark rfl (by decide)))
      (.rel2 rfl rfl))
      (.pass rfl rfl))
      (.enter rfl))
      (.settle rfl))
      (.load1 rfl (by decide)))
      (.load2 rfl (by decide)),
   rfl, rfl⟩

end MISCIS.Tests.Handshake
