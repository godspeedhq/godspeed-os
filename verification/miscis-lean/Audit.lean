/-
  Audit: which axioms each milestone theorem rests on. Run with `lake env lean Audit.lean`.
  The accepted list is in docs/assumptions.md ("Trusted axioms"); CI fails on anything else.
-/
import MISCIS
import Tests
open MISCIS

#print axioms inv_reachable
#print axioms stale_never_valid
#print axioms ended_never_valid
#print axioms only_supervisor_holds_image_spawn
#print axioms at_most_one_supervisor
#print axioms stable_fixed
#print axioms ipcInv_reachable
#print axioms queue_bounded
#print axioms blocked_sender_not_orphaned
#print axioms no_wait_on_dead
#print axioms no_lost_wakeup
#print axioms reregister_finds_no_sender
#print axioms without_sub
#print axioms narrowRecv_sub
#print axioms derive_sub
#print axioms resourceMint_sub
#print axioms MISCIS.Tests.reach2
#print axioms MISCIS.Tests.child_valid
#print axioms MISCIS.Tests.bad_unreachable
#print axioms MISCIS.Tests.IPC.blocked_reachable
#print axioms MISCIS.Tests.IPC.promoted_delivered
#print axioms MISCIS.Tests.IPC.old_kill_breaks_inv
