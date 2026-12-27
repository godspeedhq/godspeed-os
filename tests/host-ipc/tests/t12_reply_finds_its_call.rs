// SPDX-License-Identifier: GPL-2.0-only
// INVARIANT I-CALL (CLAUDE.md 8.2, `docs/reply-design.md`): a `Call` returns only the reply to THAT call,
// and that reply is never lost to a full mailbox.
//
// Before 2026-12-08 a reply was matched by its SENDER (endpoint and generation), not by the call it
// answers. MISCIS-Lean showed three reachable runs from that (its reply model) and one more from the
// mailbox model; each is a test here (they need the new calls, so none was run on the old code):
//   t12a  a reply that comes after its call gave up answered the NEXT call to the same server;
//   t12b  an ordinary message from the server was taken as the answer;
//   t12c  a reply sent by a worker the reply cap was moved to was never taken;
//   t12d  a reply to a mailbox full of other traffic was refused and lost.
// FIXED 2026-12-08: a `Call` stamps its reply cap with a number (`begin_call`), the reply carries it, and
// it goes to the endpoint's one reply place, never the queue. dispatch.rs is not host-compiled, so these
// make the routing calls `do_call` makes, in its order. Shown to bite: with the number not checked at
// `place_reply_locked`, t12a fails.
use host_ipc::*;
use host_ipc::ipc::{routing, message::IpcError, queue::QUEUE_DEPTH};

#[test]
fn t12a_a_late_reply_does_not_answer_the_next_call() {
    let s = ep(400); let rc = ep(401); // caller C = slot 80
    routing::register(s, 0, g(5));
    routing::register(rc, 0, g(6));
    // Call #1 gives up before S answers.
    let first = routing::begin_call(rc, g(6)).unwrap();
    assert!(matches!(host_ipc::by_value::call_dequeue(rc, g(6), s, g(5), 80), Err(IpcError::QueueEmpty)));
    routing::withdraw_receiver(rc, 80);
    routing::clear_call_await(80);
    routing::end_call(rc);
    // S answers call #1 late: refused, its sender told ReplyDead, and nothing is left behind.
    assert!(matches!(host_ipc::by_value::enqueue(rc, answer(first, 0x01, 400, 5), g(6), None), Err(IpcError::ReplyDead)));
    // Call #2 to the same S finds nothing yet - not call #1's answer.
    let second = routing::begin_call(rc, g(6)).unwrap();
    assert_ne!(first, second);
    assert!(matches!(host_ipc::by_value::call_dequeue(rc, g(6), s, g(5), 80), Err(IpcError::QueueEmpty)),
        "I-CALL violated: call #2 took a message before S answered it");
    // S answers call #2, and that is what call #2 returns.
    assert_eq!(host_ipc::by_value::enqueue(rc, answer(second, 0x02, 400, 5), g(6), None).unwrap(), Some(80));
    let (m, _) = host_ipc::by_value::call_dequeue(rc, g(6), s, g(5), 80).unwrap();
    assert_eq!(m.payload_bytes()[0], 0x02);
}

#[test]
fn t12b_an_ordinary_message_from_the_server_is_not_the_answer() {
    let s = ep(402); let rc = ep(403); // caller C = slot 81
    routing::register(s, 0, g(5));
    routing::register(rc, 0, g(6));
    let call = routing::begin_call(rc, g(6)).unwrap();
    // S sends C a notice on an ordinary cap (no call number), stamped as S's own.
    host_ipc::by_value::enqueue(rc, reply(0x4E /* notice */, 402, 5), g(6), None).unwrap();
    assert!(matches!(host_ipc::by_value::call_dequeue(rc, g(6), s, g(5), 81), Err(IpcError::QueueEmpty)),
        "I-CALL violated: the server's notice was taken as the answer");
    host_ipc::by_value::enqueue(rc, answer(call, 0x41, 402, 5), g(6), None).unwrap();
    let (m, _) = host_ipc::by_value::call_dequeue(rc, g(6), s, g(5), 81).unwrap();
    assert_eq!(m.payload_bytes()[0], 0x41);
    // The notice is still there for the ordinary receive, in order.
    routing::end_call(rc);
    assert_eq!(drain_tags(rc, g(6)), vec![0x4E]);
}

#[test]
fn t12c_a_worker_s_reply_is_taken() {
    let s = ep(404); let w = ep(405); let rc = ep(406); // caller C = slot 82; S hands the cap to worker W
    routing::register(s, 0, g(5));
    routing::register(w, 0, g(7));
    routing::register(rc, 0, g(6));
    let call = routing::begin_call(rc, g(6)).unwrap();
    assert!(matches!(host_ipc::by_value::call_dequeue(rc, g(6), s, g(5), 82), Err(IpcError::QueueEmpty)));
    // W answers on the moved cap: the number travels with it, though the stamp says W, not S.
    assert_eq!(host_ipc::by_value::enqueue(rc, answer(call, 0x57, 405, 7), g(6), None).unwrap(), Some(82));
    let (m, _) = host_ipc::by_value::call_dequeue(rc, g(6), s, g(5), 82)
        .expect("I-CALL violated: the worker's reply was not taken");
    assert_eq!(m.payload_bytes()[0], 0x57);
}

#[test]
fn t12d_a_reply_is_not_lost_to_a_full_mailbox() {
    let s = ep(407); let rc = ep(408); // caller C = slot 83, awaiting on the endpoint it also serves
    routing::register(s, 0, g(5));
    routing::register(rc, 0, g(6));
    let call = routing::begin_call(rc, g(6)).unwrap();
    for i in 0..QUEUE_DEPTH { host_ipc::by_value::enqueue(rc, msg(i as u8, 999), g(6), None).unwrap(); }
    assert!(matches!(host_ipc::by_value::enqueue(rc, msg(0xEE, 999), g(6), None), Err(IpcError::QueueFull)),
        "the queue must be full for this test to mean anything");
    assert!(matches!(host_ipc::by_value::call_dequeue(rc, g(6), s, g(5), 83), Err(IpcError::QueueEmpty)));
    host_ipc::by_value::enqueue(rc, answer(call, 0x52, 407, 5), g(6), None)
        .expect("I-CALL violated: the reply was refused because the mailbox was full of other traffic");
    let (m, _) = host_ipc::by_value::call_dequeue(rc, g(6), s, g(5), 83).unwrap();
    assert_eq!(m.payload_bytes()[0], 0x52);
    // The sixteen others are untouched.
    routing::end_call(rc);
    assert_eq!(drain_tags(rc, g(6)).len(), QUEUE_DEPTH);
}

#[test]
fn t12e_a_second_reply_to_one_call_is_refused() {
    let s = ep(409); let rc = ep(410);
    routing::register(s, 0, g(5));
    routing::register(rc, 0, g(6));
    let call = routing::begin_call(rc, g(6)).unwrap();
    host_ipc::by_value::enqueue(rc, answer(call, 0x01, 409, 5), g(6), None).unwrap();
    assert!(matches!(host_ipc::by_value::enqueue(rc, answer(call, 0x02, 409, 5), g(6), None), Err(IpcError::ReplyDead)));
    let (m, _) = host_ipc::by_value::call_dequeue(rc, g(6), s, g(5), 84).unwrap();
    assert_eq!(m.payload_bytes()[0], 0x01);
}

#[test]
fn t12f_the_reply_place_dies_with_its_endpoint() {
    let s = ep(411); let rc = ep(412);
    routing::register(s, 0, g(5));
    routing::register(rc, 0, g(6));
    let call = routing::begin_call(rc, g(6)).unwrap();
    host_ipc::by_value::enqueue(rc, answer(call, 0x01, 411, 5), g(6), None).unwrap();
    // C dies with the reply unread; its id is reused by a new task.
    routing::kill_endpoint(rc);
    assert!(routing::try_register(rc, 0, g(9)));
    // The new owner's first call does not inherit the dead caller's reply.
    let _ = routing::begin_call(rc, g(9)).unwrap();
    assert!(matches!(host_ipc::by_value::call_dequeue(rc, g(9), s, g(5), 85), Err(IpcError::QueueEmpty)),
        "I-CALL violated: a new owner of the endpoint took its dead predecessor's reply");
}
