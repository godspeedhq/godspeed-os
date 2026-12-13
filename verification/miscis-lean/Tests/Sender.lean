/-
  Tests/Sender.lean: the sender's stamp, in reachable states, and what the invariant rules out.

  From boot, the kernel queues a message of its own (a death notice) for endpoint 7, and task T0 takes it: T0's
  last-received flag is clear, and the state is reachable. A forged state, where T1's flag is set though nobody ever
  held SERVICE_CONTROL, breaks `SInv`, so `sinv_reachable` says no run reaches it.
-/
import Tests.Capabilities
import MISCIS.Proofs.Sender

namespace MISCIS.Tests.Sender
open MISCIS MISCIS.Tests

/-- The kernel queues a death notice (message 1) for endpoint 7, as if from T1. -/
def k1 : SState := { SState.init SERVICE_CONTROL with
  q := upd (SState.init SERVICE_CONTROL).q 7 ((SState.init SERVICE_CONTROL).q 7 ++ [⟨1, false, T1⟩]) }
/-- T0 receives it. -/
def k2 : SState := { k1 with q := upd k1.q 7 ([] ++ []), last := upd k1.last T0 false,
                             lastFrom := upd k1.lastFrom T0 T1 }

theorem reach_k2 : SReach SERVICE_CONTROL k2 :=
  SReach.step (SReach.step SReach.init (SStep.kernelSend (SState.init SERVICE_CONTROL) 7 1 T1))
    (SStep.recv k1 T0 7 [] [] ⟨1, false, T1⟩ (by simp [k1, SState.init]))

/-- A message the kernel made is never read as a command from a holder. -/
theorem k2_clear : k2.last T0 = false := by simp [k2, upd]

/-- A forged flag: T1's is set, and nobody has ever held SERVICE_CONTROL. -/
def forged : SState := { SState.init SERVICE_CONTROL with
  last := upd (SState.init SERVICE_CONTROL).last T1 true, ever := fun _ => False }

theorem forged_breaks : ¬ SInv SERVICE_CONTROL forged := by
  intro ⟨_, _, h3⟩
  exact h3 T1 (by simp [forged, upd])

theorem forged_unreachable : ¬ SReach SERVICE_CONTROL forged := fun h => forged_breaks (sinv_reachable h)

end MISCIS.Tests.Sender
