// SPDX-License-Identifier: MIT OR Apache-2.0
//! A network card, as the driver of one gives it to the system.
//!
//! The driver knows its card: how a frame is sent, where one that has arrived is. This module does the rest. [`serve`] answers
//! the system's `nic-driver`, which stands between the driver and the network stack, so the stack, `net` and the choice between
//! cable and WiFi are the same whoever drives the card (`docs/network-card-package.md`).
//!
//! ```ignore
//! struct Mine { regs: gs::driver::Registers, /* its rings */ }
//!
//! impl gs::driver::net::Card for Mine {
//!     fn address(&mut self) -> [u8; 6] { .. }
//!     fn link(&mut self) -> bool { .. }
//!     fn send(&mut self, frame: &[u8]) -> bool { .. }
//!     fn receive(&mut self, into: &mut [u8]) -> usize { .. }
//! }
//!
//! gs::driver::net::serve(&ctx, &mut card)
//! ```
//!
//! The contract says `net_frames = true` and has `ipc_receive`. The operator is asked about it by a question of its own: a
//! network card's driver sees everything the machine sends and receives.

/// The most bytes in one frame: 14 of header, a VLAN tag, 1500 of content. The card adds and checks the checksum itself.
pub const FRAME_MAX: usize = 1518;
/// The fewest: a header. The card pads a short frame.
pub const FRAME_MIN: usize = 14;
/// The most frames in one answer to [`BATCH`].
pub const BATCH_FRAMES: usize = 8;

/// The card's address, and whether a cable is in: `[INFO, UNANSWERED, address(6), link]`. The second byte is 0 for no card, and
/// [`UNANSWERED`] from a driver that also takes a [`SEND`] nobody waits for.
pub const INFO: u8 = 0x10;
/// A frame to send, after this byte: `[SEND, 1]` when it was given to the card, `[SEND, 0]` when not. Sent without a reply
/// capability it is given to the card and not answered: several can wait in the driver's queue, and no time is spent between them.
pub const SEND: u8 = 0x11;
/// One frame that has arrived: `[RECEIVE, length(2), frame]`, the length 0 for none.
pub const RECEIVE: u8 = 0x12;
/// Those that have arrived: `[BATCH, count, (length(2), frame) x count]`.
pub const BATCH: u8 = 0x13;

/// What INFO says second when this driver takes a [`SEND`] without a reply capability.
pub const UNANSWERED: u8 = 2;

/// What a network card can do. None of these waits for the network, but [`Card::send`] for a place in a full queue.
pub trait Card {
    /// The card's own address.
    fn address(&mut self) -> [u8; 6];
    /// Is a cable in, with something at the other end? Read from the card each time, never remembered.
    fn link(&mut self) -> bool;
    /// Give the card one frame, [`FRAME_MIN`] to [`FRAME_MAX`] bytes. False when it could not take it.
    ///
    /// **Wait for a place when the card's queue is full**, a few milliseconds at most ([`crate::driver::wait::until_paced`]). A frame
    /// answered with false is lost: nobody sends it again until TCP misses it, and TCP slows down for a loss. It shows on a slow
    /// link, where the queue fills.
    fn send(&mut self, frame: &[u8]) -> bool;
    /// Copy the oldest frame that has arrived into `into`, which has room for [`FRAME_MAX`], and say how long it is. 0 for none.
    fn receive(&mut self, into: &mut [u8]) -> usize;
}

/// The answer to `request`, written into `out`: how many bytes of it. An unknown request is answered with one byte, 0, so whoever
/// sent it is not left waiting.
pub fn answer(card: &mut impl Card, request: &[u8], out: &mut [u8]) -> usize {
    let Some(&op) = request.first() else { return 0 };
    // The longest answer that has a fixed length is INFO's, and a buffer is a whole message.
    if out.len() < 9 { return 0; }
    out[0] = op;
    match op {
        INFO => {
            out[1] = UNANSWERED;
            out[2..8].copy_from_slice(&card.address());
            out[8] = card.link() as u8;
            9
        }
        SEND => {
            let frame = &request[1..];
            out[1] = ((FRAME_MIN..=FRAME_MAX).contains(&frame.len()) && card.send(frame)) as u8;
            2
        }
        RECEIVE => {
            let n = take(card, out, 1).unwrap_or(0);
            if n == 0 { out[1] = 0; out[2] = 0; }
            3 + n
        }
        BATCH => {
            let (mut at, mut count) = (2, 0);
            while count < BATCH_FRAMES {
                match take(card, out, at) { Some(n) if n > 0 => { at += 2 + n; count += 1; } _ => break }
            }
            out[1] = count as u8;
            at
        }
        _ => { out[0] = 0; 1 }
    }
}

/// One frame and its length at `at`. `None` when `out` might not hold it: a frame taken from the card and not passed on is lost,
/// so the card is not asked. A length the card cannot mean is no frame.
fn take(card: &mut impl Card, out: &mut [u8], at: usize) -> Option<usize> {
    let room = out.get_mut(at + 2..at + 2 + FRAME_MAX)?;
    let n = card.receive(room);
    if n == 0 || n > FRAME_MAX { return Some(0); }
    out[at..at + 2].copy_from_slice(&(n as u16).to_le_bytes());
    Some(n)
}

/// Answer for `card` until the machine stops. It gives up the core whenever nobody asks.
#[cfg(not(test))]
pub fn serve(ctx: &crate::ServiceContext, card: &mut impl Card) -> ! {
    let mut out = [0u8; crate::ipc::MAX_BYTES];
    loop {
        let request = crate::ipc::recv(ctx);
        // Taken before the card is asked: the next message replaces it.
        let Some(reply) = crate::ipc::take_sent_cap(ctx) else {
            // Nobody waits for an answer, so only a frame to send means anything: to receive one now would lose it.
            if request.payload_bytes().first() == Some(&SEND) { answer(card, request.payload_bytes(), &mut out); }
            continue;
        };
        let n = answer(card, request.payload_bytes(), &mut out);
        // Never waited for: whoever asked may have stopped listening, and asks again.
        let _ = crate::ipc::reply(ctx, reply, &crate::ipc::Message::from_bytes(&out[..n]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake { arrived: [usize; 12], next: usize, sent: usize }
    impl Card for Fake {
        fn address(&mut self) -> [u8; 6] { [2, 0, 0, 0, 0, 9] }
        fn link(&mut self) -> bool { true }
        fn send(&mut self, frame: &[u8]) -> bool { self.sent += frame.len(); true }
        fn receive(&mut self, into: &mut [u8]) -> usize {
            let n = self.arrived.get(self.next).copied().unwrap_or(0);
            if n == 0 { return 0; }
            self.next += 1;
            if n <= into.len() { into[..n].fill(self.next as u8); }
            n
        }
    }
    fn card(frames: &[usize]) -> Fake {
        let mut arrived = [0; 12];
        arrived[..frames.len()].copy_from_slice(frames);
        Fake { arrived, next: 0, sent: 0 }
    }

    #[test]
    fn says_who_it_is() {
        let mut out = [0u8; 4096];
        assert_eq!(answer(&mut card(&[]), &[INFO], &mut out), 9);
        assert_eq!(out[..9], [INFO, UNANSWERED, 2, 0, 0, 0, 0, 9, 1]);
    }

    #[test]
    fn sends_a_frame_and_no_other_length() {
        let (mut c, mut out, mut req) = (card(&[]), [0u8; 4096], [0u8; 1 + FRAME_MAX + 1]);
        req[0] = SEND;
        for (n, ok) in [(FRAME_MIN - 1, 0), (FRAME_MIN, 1), (FRAME_MAX, 1), (FRAME_MAX + 1, 0)] {
            assert_eq!(answer(&mut c, &req[..1 + n], &mut out), 2);
            assert_eq!(out[1], ok, "{n} bytes");
        }
        assert_eq!(c.sent, FRAME_MIN + FRAME_MAX);
    }

    #[test]
    fn a_batch_loses_no_frame() {
        // Two of the longest fill the message: the third stays with the card, and is in the next answer.
        let (mut c, mut out) = (card(&[FRAME_MAX, FRAME_MAX, FRAME_MAX, 60]), [0u8; 4096]);
        assert_eq!(answer(&mut c, &[BATCH], &mut out), 2 + 2 * (2 + FRAME_MAX));
        assert_eq!((out[1], c.next), (2, 2));
        answer(&mut c, &[BATCH], &mut out);
        assert_eq!((out[1], c.next), (2, 4));
        // Short ones stop at the count.
        let mut c = card(&[60; 12]);
        answer(&mut c, &[BATCH], &mut out);
        assert_eq!((out[1] as usize, c.next), (BATCH_FRAMES, BATCH_FRAMES));
    }

    #[test]
    fn nothing_arrived_and_nothing_known_are_answers() {
        let mut out = [9u8; 4096];
        assert_eq!(answer(&mut card(&[]), &[RECEIVE], &mut out), 3);
        assert_eq!(out[..3], [RECEIVE, 0, 0]);
        assert_eq!((answer(&mut card(&[]), &[BATCH], &mut out), out[1]), (2, 0));
        assert_eq!((answer(&mut card(&[]), &[0x77, 1], &mut out), out[0]), (1, 0));
        assert_eq!(answer(&mut card(&[]), &[], &mut out), 0);
        // A length no frame has is not passed on.
        assert_eq!((answer(&mut card(&[5000]), &[RECEIVE], &mut out), out[1]), (3, 0));
    }
}
