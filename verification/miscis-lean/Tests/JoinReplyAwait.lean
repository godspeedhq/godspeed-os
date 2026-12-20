/-
  Tests/JoinReplyAwait.lean: the agreement on who awaits a reply is about a call in flight, and its frame rules a
  step out.

  1. In the run of `Tests/JoinReplyCap.lean`, while the supervisor's call to the child is in flight, IPC has the
     supervisor awaiting the child's endpoint, and the agreement names the reply side's call 0, to that endpoint.
  2. A life step that wakes the supervisor while the child is still alive, and leaves the reply side holding the
     call, is not a frame: without the frame, it would be a step, and the two sides would disagree.
-/
import Tests.JoinReplyCap
import MISCIS.Proofs.JoinReplyAwait

namespace MISCIS.Tests.JoinReplyAwait
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReply MISCIS.Tests.JoinReplyCap

/-- The supervisor is awaiting the child's endpoint, and the reply side holds call 0, to it. -/
theorem in_flight : awaitingSet c3.k.i T0 = some 101 ∧
    ∃ n c, c3.r.await T0 = some n ∧ c3.r.calls n = some c ∧ c.tgt.1 = 101 :=
  ⟨by decide, (j3_await_agree (j3c_base_reachable reach_c3)).ipc T0 101 (by decide)⟩

/-- Waking the supervisor with the child alive and the call still held is not a frame. -/
theorem early_wake_breaks : ¬ AwFrame c3.k.i c3.r (c3.k.i.readyAt T0) c3.r := by
  intro ⟨h1, _⟩
  rcases h1 T0 101 (by decide) (by decide) with h | h
  · revert h; decide
  · revert h; decide

end MISCIS.Tests.JoinReplyAwait
