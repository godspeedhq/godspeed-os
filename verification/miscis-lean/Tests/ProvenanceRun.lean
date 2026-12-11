/-
  Tests/ProvenanceRun.lean: the run-level origin is about real states, and names the step it should.

  In the capability tests' boot run, the child's log capability and the supervisor's SEND|GRANT for the child's
  endpoint each have an origin; the second's origin is the spawn step itself, where the endpoint was fresh.
-/
import MISCIS.Proofs.ProvenanceRun
import Tests.Join

namespace MISCIS.Tests.ProvenanceRun
open MISCIS MISCIS.Tests MISCIS.Tests.Join Rights

/-- The child's log capability, in a reachable state, has an origin. -/
theorem child_log_origin : Origin st2 ⟨LOG_WRITE, WRITE, 0⟩ :=
  provenance_run reach2 (t := T1) (i := S0) (by decide) (by decide)

/-- The supervisor's capability for the child's endpoint has an origin too, and one is the spawn step: a fresh
endpoint, minted at the counter's generation, from the reachable state before it. -/
theorem to_child_origin : Origin st2 ⟨101, SEND ||| GRANT, st1.counter⟩ :=
  provenance_run reach2 (t := T0) (i := S2) (by decide) (by decide)

theorem to_child_origin_is_spawn : Origin st2 ⟨101, SEND ||| GRANT, st1.counter⟩ :=
  ⟨st1, st2, ⟨101, SEND ||| GRANT, st1.counter⟩, reach1, step2, Star.refl _,
   Minted.freshEndpoint free101 (Or.inr rfl), rfl, rfl, sub_or_once _⟩

end MISCIS.Tests.ProvenanceRun
