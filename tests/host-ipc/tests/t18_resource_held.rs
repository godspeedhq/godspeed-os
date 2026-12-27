// SPDX-License-Identifier: GPL-2.0-only
//! t18: `ResourceHeld`'s look in the messages on their way (CLAUDE.md 7.10; backlog/fixed/142), over the real routing
//! table. The rule is one-sided: "none" must never be said while a capability exists; "held" may be late.
//!
//! The scheduler's tables are not here, so a scenario says where the receiver is: between a dequeue and `landed` is
//! exactly the moment the capability is in no queue and perhaps in no table.

use host_ipc::capability::cap::{Capability, ResourceId};
use host_ipc::capability::delegated;
use host_ipc::capability::generation::Generation;
use host_ipc::capability::rights::Rights;
use host_ipc::ipc::message::Message;
use host_ipc::ipc::routing;
use host_ipc::{ep, g};

const R: ResourceId = ResourceId(delegated::DELEGATED_BASE + 7);
const LIFE: Generation = Generation(3);

fn carrying(id: ResourceId, gen: Generation) -> Message {
    let mut m = Message::new(b"x").unwrap();
    m.caps[0] = Some(Capability { resource_id: id, rights: Rights::READ | Rights::GRANT, generation: gen, call: 0 });
    m.cap_count = 1;
    m
}

fn held() -> bool { routing::in_flight(R, LIFE) }

// One test, because the routing table is one static and every look reads all of it.
#[test]
fn t18_a_capability_on_its_way_is_never_missed() {
    let (a, b) = (ep(900), ep(901));
    routing::register(a, 0, g(1));
    routing::register(b, 0, g(1));
    assert!(!held(), "nothing sent, nothing on its way");

    // Queued, behind other messages, and in an endpoint other than the first.
    host_ipc::by_value::enqueue(b, Message::new(b"plain").unwrap(), g(1), None).unwrap();
    host_ipc::by_value::enqueue(b, carrying(R, LIFE), g(1), None).unwrap();
    assert!(held(), "queued");
    assert!(!routing::in_flight(ResourceId(R.0 + 1), LIFE), "another resource");
    assert!(!routing::in_flight(R, LIFE.bump()), "the same id in a later life");

    // The plain message lands nothing; the one behind it does, from its dequeue until `landed`.
    let (m, _) = host_ipc::by_value::dequeue(b, g(1), None).unwrap();
    assert!(!routing::lands(&m));
    assert!(held(), "still queued");
    let (m, _) = host_ipc::by_value::dequeue(b, g(1), None).unwrap();
    assert!(routing::lands(&m));
    assert!(held(), "out of the queue and not yet installed: the moment that must not be missed");
    routing::landed(b);
    assert!(!held(), "in the receiver's table now, which the caller looks in next");

    // A reply capability is an endpoint's, not a delegated resource's: its receive marks nothing.
    host_ipc::by_value::enqueue(b, carrying(ResourceId(900), g(1)), g(1), None).unwrap();
    let (m, _) = host_ipc::by_value::dequeue(b, g(1), None).unwrap();
    assert!(!routing::lands(&m) && !held(), "an ordinary capability is not marked");

    // In a reply place, and landing from there: how a file or a connection really travels.
    let call = routing::begin_call(a, g(1)).unwrap();
    let mut answer = carrying(R, LIFE);
    answer.call = call;
    host_ipc::by_value::enqueue(a, answer, g(1), None).unwrap();
    assert_eq!(routing::endpoint_queue_depth(a), 0, "a reply is not queued");
    assert!(held(), "in the reply place");
    host_ipc::by_value::call_dequeue(a, g(1), b, g(1), 5).unwrap();
    routing::end_call(a);
    assert!(held(), "taken from the reply place and not yet installed, and the call's end does not clear it");
    routing::landed(a);
    assert!(!held());

    // The receiver dies between the two: nothing will ever clear the mark but its death.
    host_ipc::by_value::enqueue(b, carrying(R, LIFE), g(1), None).unwrap();
    host_ipc::by_value::dequeue(b, g(1), None).unwrap();
    assert!(held());
    routing::kill_endpoint(b);
    assert!(!held(), "a mark left behind would answer yes for ever");
    routing::landed(b); // the killed task's syscall may still finish
    routing::register(b, 0, g(9));
    assert!(!held());

    // And one queued to an endpoint that dies goes with it.
    host_ipc::by_value::enqueue(b, carrying(R, LIFE), g(9), None).unwrap();
    assert!(held());
    routing::kill_endpoint(b);
    assert!(!held());
}
