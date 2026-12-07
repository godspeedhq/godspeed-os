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
#print axioms seqInv_reachable
#print axioms seq_distinct
#print axioms oldest_exists
#print axioms promote_enabled
#print axioms no_overtaking
#print axioms no_duplication
#print axioms rInv_reachable
#print axioms call_returns_called_incarnation
#print axioms replyDead_final
#print axioms join_cap_reachable
#print axioms join_ipc_reachable
#print axioms join_coupled
#print axioms join_follows_cap_step
#print axioms authorised_target_live
#print axioms message_needs_send_cap
#print axioms blocked_needs_send_cap
#print axioms send_outcome_exhaustive
#print axioms send_outcome_exclusive
#print axioms delivers_step
#print axioms blocks_step
#print axioms only_kill_ends
#print axioms death_reclaims
#print axioms without_sub
#print axioms narrowRecv_sub
#print axioms derive_sub
#print axioms resourceMint_sub
#print axioms provenance_step
#print axioms provenance_init
#print axioms no_privilege_escalation
#print axioms once_step
#print axioms spent_sends_nothing
#print axioms MISCIS.Tests.reach2
#print axioms MISCIS.Tests.child_valid
#print axioms MISCIS.Tests.bad_unreachable
#print axioms MISCIS.Tests.IPC.blocked_reachable
#print axioms MISCIS.Tests.IPC.promoted_delivered
#print axioms MISCIS.Tests.IPC.old_kill_breaks_inv
#print axioms MISCIS.Tests.Reply.reply_wins_over_death
#print axioms MISCIS.Tests.Reply.k4_final
#print axioms MISCIS.Tests.Reply.late_reply_returned
#print axioms MISCIS.Tests.Reply.notice_returned
#print axioms MISCIS.Tests.Reply.worker_reply_never_returned
#print axioms MISCIS.Tests.Reply.reach_d6
#print axioms MISCIS.Tests.Reply.reach_l7
#print axioms MISCIS.Tests.Reply.reach_n5
#print axioms MISCIS.Tests.Reply.reach_w6
#print axioms MISCIS.Tests.Join.reach_j3
#print axioms MISCIS.Tests.Join.sent
#print axioms MISCIS.Tests.Join.nobody_sends_100
#print axioms MISCIS.Tests.Join.half_death_uncoupled
#print axioms MISCIS.Tests.IPC.servedB_reachable
#print axioms MISCIS.Tests.IPC.a_cannot_overtake
#print axioms MISCIS.Tests.Provenance.child_never_gets_image
#print axioms MISCIS.Tests.Once.reach_d4
#print axioms MISCIS.Tests.Once.no_duplicate
#print axioms MISCIS.Tests.Join.sup_delivers
#print axioms MISCIS.Tests.Join.child_refused
#print axioms MISCIS.Tests.IPC.seven_once
#print axioms MISCIS.Tests.Join.child_death_reclaims
