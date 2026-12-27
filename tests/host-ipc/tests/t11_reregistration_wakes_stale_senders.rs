// SPDX-License-Identifier: GPL-2.0-only
// INVARIANT (CLAUDE.md 8.6; MISCIS-Lean discovery report, section 12, item 7): a task the routing table
// records as blocked sending is later handed back for waking - by a dequeue, by its endpoint's death, or,
// when the id is registered again without either, by the registration.
//
// FAILED before 2026-12-06: `register`/`try_register` cleared such a record (`clear_waiters_for`) and woke
// nobody, so the sender stayed in BlockedOnSend for ever. Now the cleared senders are owed a wake
// (`take_stale_waiters`), which the spawn path gives as EndpointDead.
use host_ipc::*;
use host_ipc::ipc::{routing, message::IpcError, queue::QUEUE_DEPTH};

#[test]
fn t11_a_reregistered_id_hands_back_its_stale_blocked_sender() {
    let e = ep(240);
    routing::register(e, 0, g(1));
    for i in 0..QUEUE_DEPTH { host_ipc::by_value::enqueue(e, msg(i as u8, 300), g(1), None).unwrap(); }
    // Task 17 blocks sending: the queue is full.
    assert!(matches!(host_ipc::by_value::enqueue(e, msg(0xC7, 401), g(1), Some(17)), Err(IpcError::QueueFull)));
    assert!(routing::is_blocked_sending(17), "control: the sender is recorded blocked");
    // The id is registered again with no death in between (the drain that should have run was missed).
    routing::register(e, 0, g(2));
    assert!(!routing::is_blocked_sending(17), "the stale record is cleared");
    let mut owed = Vec::new();
    routing::take_stale_waiters(|slot| owed.push(slot));
    assert_eq!(owed, vec![17], "the cleared sender must be handed back for waking, once");
    let mut again = Vec::new();
    routing::take_stale_waiters(|slot| again.push(slot));
    assert!(again.is_empty(), "and only once");
}
