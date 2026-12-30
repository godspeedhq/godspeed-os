// SPDX-License-Identifier: GPL-2.0-only
//! The life of an attachment's place, over the real `kernel/src/ipc/attach.rs` (docs/attachment-design.md, "The rules").
//! One test: the places are one table for the machine, so scenarios in two threads would take each other's.
use host_ipc::ipc::attach::{claim, size, take, taken, task_gone, Half, ATTACH_MAX, PLACES};
use host_ipc::ipc::message::IpcError;

const CALLER: usize = 3;
const SERVER: usize = 7;
const EP: u64 = 140;

/// A call number `n` of CALLER that sent `sent` bytes and has `room`, its request on its way.
fn call(n: u32, sent: usize, room: usize) -> host_ipc::ipc::attach::Held {
    let (held, c) = take(CALLER, sent, room).unwrap();
    assert_eq!((c.off(), c.len()), (0, sent));
    c.done(true);
    held.open(EP, n);
    held
}

#[test]
fn the_life_of_a_place() {
    // A whole exchange: read what was sent in two pieces, answer in two, collect exactly what was written.
    let h = call(1, 5000, 9000);
    assert_eq!((size(EP, 1, Half::Sent), size(EP, 1, Half::Answer)), (Ok(5000), Ok(9000)));
    for (off, want, got) in [(0, 4096, 4096), (4096, 4096, 904), (5000, 10, 0)] {
        let c = claim(EP, 1, SERVER, Half::Sent, off, want).unwrap();
        assert_eq!((c.off(), c.len()), (off, got), "reading stops at the end of what was sent");
        c.done(true);
    }
    for (off, n) in [(0, 4096), (4096, 100)] { claim(EP, 1, SERVER, Half::Answer, off, n).unwrap().done(true); }
    let c = h.collect().unwrap();
    assert_eq!(c.len(), 4196, "the caller gets what was written, not its room");
    c.done(true);
    drop(h);
    assert_eq!(taken(), 0);

    // Nobody is shown bytes an earlier call left: no read past what was sent, no gap in an answer, nothing past the room, and a copy
    // that failed counts for nothing.
    let h = call(2, 100, 200);
    let refused = Err(IpcError::MessageTooLarge);
    assert_eq!(claim(EP, 2, SERVER, Half::Sent, 101, 1).map(|_| ()), refused);
    assert_eq!(claim(EP, 2, SERVER, Half::Answer, 1, 1).map(|_| ()), refused, "a gap");
    assert_eq!(claim(EP, 2, SERVER, Half::Answer, 0, 201).map(|_| ()), refused, "past the room");
    assert_eq!(claim(EP, 2, SERVER, Half::Answer, 0, usize::MAX).map(|_| ()), refused);
    claim(EP, 2, SERVER, Half::Answer, 0, 200).unwrap().done(false);
    assert_eq!(h.collect().map(|c| { let n = c.len(); c.done(true); n }), Ok(0));

    // One at a time, and only this call's number on this call's endpoint.
    let c = claim(EP, 2, SERVER, Half::Sent, 0, 10).unwrap();
    assert_eq!(claim(EP, 2, 9, Half::Sent, 0, 10).map(|_| ()), Err(IpcError::QueueFull));
    assert_eq!(h.collect().map(|_| ()), Err(IpcError::ReplyDead), "an answer still being written is not whole");
    c.done(true);
    for (ep, n) in [(EP, 1), (EP, 3), (EP + 1, 2), (EP, 0)] {
        assert_eq!(size(ep, n, Half::Sent), Err(IpcError::ReplyDead));
        assert_eq!(claim(ep, n, SERVER, Half::Sent, 0, 1).map(|_| ()), Err(IpcError::ReplyDead));
    }
    drop(h);
    assert_eq!(claim(EP, 2, SERVER, Half::Sent, 0, 1).map(|_| ()), Err(IpcError::ReplyDead), "the call is over");

    // A place whose request has not left is nobody's to read, not even by asking for call 0.
    let (h, c) = take(CALLER, 10, 0).unwrap();
    assert_eq!(size(0, 0, Half::Sent), Err(IpcError::ReplyDead));
    c.done(true);
    drop(h);

    // The caller gives up while the server copies: the place stays taken until that copy is over.
    let h = call(4, 100, 100);
    let c = claim(EP, 4, SERVER, Half::Answer, 0, 100).unwrap();
    drop(h);
    assert_eq!(taken(), 1);
    assert_eq!(size(EP, 4, Half::Sent), Err(IpcError::ReplyDead));
    c.done(true);
    assert_eq!(taken(), 0);

    // The server dies in a copy: the claim comes back, the caller's call goes on, and the lost copy counts for nothing.
    let h = call(5, 100, 100);
    std::mem::forget(claim(EP, 5, SERVER, Half::Answer, 0, 100).unwrap());
    task_gone(SERVER);
    assert_eq!(h.collect().map(|c| { let n = c.len(); c.done(true); n }), Ok(0));
    drop(h);
    assert_eq!(taken(), 0);

    // The caller gives up in the middle of the server's copy, and then the server dies in it.
    let h = call(6, 100, 100);
    std::mem::forget(claim(EP, 6, SERVER, Half::Sent, 0, 100).unwrap());
    drop(h);
    assert_eq!(taken(), 1);
    task_gone(SERVER);
    assert_eq!(taken(), 0);

    // The caller dies: before its bytes are in, while it waits, and while the server copies.
    std::mem::forget(take(CALLER, 100, 0).unwrap());
    task_gone(CALLER);
    assert_eq!(taken(), 0, "in its own copy in");
    std::mem::forget(call(7, 100, 100));
    task_gone(CALLER);
    assert_eq!(taken(), 0, "waiting");
    std::mem::forget(call(8, 100, 100));
    let c = claim(EP, 8, SERVER, Half::Sent, 0, 100).unwrap();
    task_gone(CALLER);
    assert_eq!(taken(), 1, "the server is still copying out of it");
    c.done(true);
    assert_eq!(taken(), 0);

    // Too much is refused, all of it is not, and with every place taken the next call is refused and nothing is lost.
    assert_eq!(take(CALLER, ATTACH_MAX + 1, 0).map(|_| ()), refused);
    assert_eq!(take(CALLER, 0, ATTACH_MAX + 1).map(|_| ()), refused);
    let all: Vec<_> = (0..PLACES).map(|i| take(i, ATTACH_MAX, ATTACH_MAX).unwrap()).collect();
    assert_eq!(take(CALLER, 1, 1).map(|_| ()), Err(IpcError::QueueFull));
    for (h, c) in all { c.done(true); drop(h); }
    assert_eq!(taken(), 0);
}
