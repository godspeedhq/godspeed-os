/-
  Tests/JoinIrqOwn.lean: the route-owner agreement is about a route that exists.

  In the run of `Tests/JoinIrq.lean`, the child's vector 5 is routed to its endpoint 101 and an interrupt is
  delivered on it. The agreement names the child: live in the capability model, with 101 its own endpoint, which is
  what the kernel's `IrqUnmask` check reads.
-/
import Tests.JoinIrq
import MISCIS.Proofs.JoinIrqOwn

namespace MISCIS.Tests.JoinIrqOwn
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReply MISCIS.Tests.JoinIrq

/-- The route's owner is the child, a live task whose own endpoint is the routed one. -/
theorem route_is_childs_own : (w3.k3.k.c.tasks T1).live = true ∧ (w3.k3.k.c.tasks T1).ep = some 101 :=
  j4_route_owner_task reach_w3 5 101 T1 (by decide) (by decide) (by decide)

/-- After the interrupt is delivered, the route still names the own endpoint of a live task (or a dying one's). -/
theorem still_owned : ∃ t, w4.q.owner 101 = some t ∧
    (((w4.k3.k.c.tasks t).live = true ∧ (w4.k3.k.c.tasks t).ep = some 101) ∨ w4.q.stage t = .dying) :=
  j4_route_is_own_or_dying reach_w4 (v := 5) (by decide)

end MISCIS.Tests.JoinIrqOwn
