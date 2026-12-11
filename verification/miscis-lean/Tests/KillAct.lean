/-
  Tests/KillAct.lean: a death needs a running cause, and that rules a death out.

  In the reachable state of `Tests/JoinSchedAct.lean` where the supervisor is alive and no core has picked anything,
  no step of the joined kernel with actors ends the supervisor: nothing is running that could fault, exit or `Kill`.
  The capability model alone lets it die there: `Step.kill` asks only that the task be live.
-/
import Tests.JoinSchedAct
import MISCIS.Proofs.KillAct

namespace MISCIS.Tests.KillAct
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReplyCap MISCIS.Tests.JoinSched
open MISCIS.Tests.JoinSchedAct

/-- Before any core runs a task, no step ends the supervisor. -/
theorem no_death_unscheduled {s' : Sys5} {o : Option TaskId} (h : Sys5aStep u1 s' o) :
    (s'.k4.k3.k.c.tasks T0).live = true := by
  cases hd : (s'.k4.k3.k.c.tasks T0).live with
  | true => rfl
  | false =>
    obtain ⟨a, _, ⟨c, hc⟩, _⟩ := j5a_death_by h (t := T0) (by decide) hd
    simp [u1, h2, h1, h0, Sch.boot] at hc

end MISCIS.Tests.KillAct
