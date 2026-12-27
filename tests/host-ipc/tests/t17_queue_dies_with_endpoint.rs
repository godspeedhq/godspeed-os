// SPDX-License-Identifier: GPL-2.0-only
//! t17: what an endpoint holds dies with it, `routing::kill_endpoint` as it ships.
//!
//! MISCIS-Lean's `discard` (`MISCIS/Flight.lean`): a queued message, and any capability riding in it, is dropped
//! when its endpoint dies, never installed later. t12f shows it for the reply place; this is the queue. A message
//! queued before the death, a capability among them, must not reach the task that next owns the reused id, and
//! that task starts with the whole queue (CLAUDE.md 8.5) free.
//!
//! Two things keep it so: `kill_endpoint` drains the queue at the death, and `register` / `try_register` reset
//! the indices at reuse. Either alone keeps the old messages from the new owner, so t17a also reads the depth
//! between the death and the reuse: the model drops the message at the death, not at some later reuse. Shown to
//! bite: with the drain removed from `kill_endpoint`, t17a fails there.
use host_ipc::*;
use host_ipc::capability::cap::{Capability, ResourceId};
use host_ipc::capability::rights::Rights;
use host_ipc::ipc::{routing, message::IpcError, queue::QUEUE_DEPTH};

#[test]
fn t17a_queued_messages_and_their_caps_die_with_the_endpoint() {
    let e = ep(600);
    routing::register(e, 0, g(3));
    host_ipc::by_value::enqueue(e, msg(1, 601), g(3), None).unwrap();
    let mut carrying = msg(2, 601);
    carrying.caps[0] = Some(Capability {
        resource_id: ResourceId(602), rights: Rights::SEND | Rights::GRANT, generation: g(0), call: 0,
    });
    carrying.cap_count = 1;
    host_ipc::by_value::enqueue(e, carrying, g(3), None).unwrap();
    host_ipc::by_value::enqueue(e, msg(3, 601), g(3), None).unwrap();

    // The owner dies with three unread messages; its id is reused by a new task.
    routing::kill_endpoint(e);
    assert_eq!(routing::endpoint_queue_depth(e), 0,
        "the dead endpoint still holds its messages: they were not dropped at the death");
    assert!(routing::try_register(e, 0, g(4)));

    // Nothing the dead owner was sent reaches the new one, the capability included (`discard`).
    assert!(matches!(host_ipc::by_value::dequeue(e, g(4), None), Err(IpcError::QueueEmpty)),
        "a message queued to the dead owner was delivered to the task that reused its id");
}

#[test]
fn t17b_a_full_queue_is_empty_for_the_next_owner() {
    let e = ep(610);
    routing::register(e, 0, g(7));
    for i in 0..QUEUE_DEPTH {
        host_ipc::by_value::enqueue(e, msg(i as u8, 611), g(7), None).unwrap();
    }
    assert!(host_ipc::by_value::enqueue(e, msg(99, 611), g(7), None).is_err(), "the queue holds QUEUE_DEPTH");

    routing::kill_endpoint(e);
    assert!(routing::try_register(e, 0, g(8)));

    // The new owner has the whole queue: QUEUE_DEPTH messages fit, in order, and none is the old owner's.
    for i in 0..QUEUE_DEPTH {
        host_ipc::by_value::enqueue(e, msg(100 + i as u8, 612), g(8), None)
            .unwrap_or_else(|_| panic!("message {i} refused: the dead owner's messages still fill the queue"));
    }
    for i in 0..QUEUE_DEPTH {
        let (m, _) = host_ipc::by_value::dequeue(e, g(8), None).unwrap();
        assert_eq!((m.payload[0], m.sender_ep), (100 + i as u8, 612));
    }
}
