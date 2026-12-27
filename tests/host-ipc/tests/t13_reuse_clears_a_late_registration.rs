// SPDX-License-Identifier: GPL-2.0-only
// INVARIANT I-REUSE (backlog/90 D37; MISCIS-Lean discovery item 28, `Sched.lean` `reserve` with `fixed = true`):
// a task slot begins its next life with no IPC record left from its last one.
//
// The kill path clears the dying task's call record and blocked send early (`kill_task_by_slot`), then waits for
// its core to let it go. A task killed in the middle of a system call on another core finishes that call first,
// and can register either record again AFTER the kill's clear. Before D37 nothing cleared them later, so the
// slot's next task inherited them. `reserve_task_slot` now clears both where every life begins.
//
// `scheduler.rs` is not host-compiled, so `killed`, `reserved` and the late registrations below are the routing
// calls those paths make, in their order. Each test runs the sequence with the reserve-time clear (passes) and
// says what the record would do without it.
use host_ipc::*;
use host_ipc::ipc::{routing, message::IpcError, queue::QUEUE_DEPTH};

/// The kill path's early clears (`kill_task_by_slot`).
fn killed(slot: usize) {
    routing::clear_call_await(slot);
    routing::forget_blocked_sender(slot);
}

/// The clears where the slot's next life begins (`reserve_task_slot`, D37).
fn reserved(slot: usize) {
    routing::clear_call_await(slot);
    routing::forget_blocked_sender(slot);
}

#[test]
fn t13a_a_call_registered_after_the_kill_is_cleared_at_reuse() {
    let target = ep(400); let mailbox = ep(401);
    routing::register(target, 0, g(3));
    routing::register(mailbox, 0, g(4));
    killed(90);
    // The dying task's Call, still running on its own core, registers the call it awaits after the clear.
    assert!(matches!(host_ipc::by_value::call_dequeue(mailbox, g(4), target, g(3), 90), Err(IpcError::QueueEmpty)));
    assert_eq!(routing::call_await_endpoint(90), target.0, "the late registration is the D37 window");
    reserved(90);
    // A new task now lives in slot 90. The dead task's target dies: nobody is awaiting it.
    routing::kill_endpoint(target);
    assert_eq!(routing::take_call_waiter(target), None,
        "I-REUSE violated: slot 90's new task would be woken with ReplyDead for a call it never made");
}

#[test]
fn t13b_a_blocked_send_registered_after_the_kill_is_cleared_at_reuse() {
    let ex = ep(402);
    routing::register(ex, 0, g(5));
    for i in 0..QUEUE_DEPTH { host_ipc::by_value::enqueue(ex, msg(i as u8, 300), g(5), None).unwrap(); }
    killed(91);
    // The dying task's send, still running on its own core, blocks on the full queue after the clear.
    assert!(matches!(host_ipc::by_value::enqueue(ex, msg(0x91, 403), g(5), Some(91)), Err(IpcError::QueueFull)));
    reserved(91);
    // A new task lives in slot 91. ex's owner drains its queue: the dead task's never-accepted message is not
    // promoted, and nobody is woken for it.
    let (_m, w) = host_ipc::by_value::dequeue(ex, g(5), None).unwrap();
    assert_eq!(w, None, "I-REUSE violated: slot 91's new task would be woken for the dead task's send");
    assert!(!drain_tags(ex, g(5)).contains(&0x91), "the dead task's message is delivered");
}
