// SPDX-License-Identifier: Apache-2.0
//! What was sent and has to be sent again: which pieces the peer says it holds past a hole (SACK, RFC 2018), which of the
//! others are lost, and which go next (RFC 6675). Arithmetic over sequence numbers and nothing else, so it is tested on the host.
//!
//! Without it a sender learns of one hole a round trip, and after a timeout of none until the timer runs out again
//! (`backlog/212`).

/// Ranges remembered. A peer tells three or four at a time; one there is no room for is sent again needlessly, and no more.
const RANGES: usize = 16;

fn before(a: u32, b: u32) -> bool { (a.wrapping_sub(b) as i32) < 0 }
fn later(a: u32, b: u32) -> u32 { if before(a, b) { b } else { a } }
fn earlier(a: u32, b: u32) -> u32 { if before(a, b) { a } else { b } }

#[derive(Clone, Copy)]
pub struct Resend {
    /// What the peer holds past the first hole: apart from each other, in order.
    held: [(u32, u32); RANGES],
    n: usize,
    /// All before this that was lost has been sent again.
    next: u32,
    /// What is before this, and the peer does not hold, is lost.
    lost_to: u32,
    /// Since a timeout, and until this is acknowledged: everything sent before it goes again.
    after_timeout: Option<u32>,
}

impl Resend {
    pub const fn none() -> Self { Resend { held: [(0, 0); RANGES], n: 0, next: 0, lost_to: 0, after_timeout: None } }

    /// A connection whose first unacknowledged byte is `una`.
    pub const fn at(una: u32) -> Self { Resend { next: una, lost_to: una, ..Resend::none() } }

    /// Everything before `una` is acknowledged.
    pub fn advanced(&mut self, una: u32) {
        let mut n = 0;
        for k in 0..self.n {
            let (from, to) = self.held[k];
            if before(una, to) {
                self.held[n] = (later(from, una), to);
                n += 1;
            }
        }
        self.n = n;
        self.next = later(self.next, una);
        self.lost_to = later(self.lost_to, una);
        if self.after_timeout.is_some_and(|until| !before(una, until)) { self.after_timeout = None; }
    }

    /// The peer holds `from..to`. Only what lies between `una` and `sent` can be true. Measured from `una`, so that no pair of numbers passes by
    /// going round: these are the peer's own words, and what is sent again is cut from the buffer by them.
    pub fn hold(&mut self, una: u32, sent: u32, from: u32, to: u32) {
        let (a, b) = (from.wrapping_sub(una), to.wrapping_sub(una));
        if a == 0 || a >= b || b > sent.wrapping_sub(una) { return; }
        let (mut from, mut to) = (from, to);
        // Join it with every range it touches, and put the one that makes in its place.
        let (mut kept, mut n) = ([(0, 0); RANGES + 1], 0);
        let mut placed = false;
        for k in 0..self.n {
            let (a, b) = self.held[k];
            if before(b, from) {
                kept[n] = (a, b);
            } else if before(to, a) {
                if !placed {
                    kept[n] = (from, to);
                    n += 1;
                    placed = true;
                }
                kept[n] = (a, b);
            } else {
                (from, to) = (earlier(a, from), later(b, to));
                continue;
            }
            n += 1;
        }
        if !placed {
            kept[n] = (from, to);
            n += 1;
        }
        if n > RANGES { return; }
        self.held[..n].copy_from_slice(&kept[..n]);
        self.n = n;
    }

    /// Call lost what the peer has been told past: more than two segments' worth, or three ranges, held above it. Is anything?
    pub fn judge(&mut self, una: u32, segment: u32) -> bool {
        let mut above = 0u32;
        for k in (0..self.n).rev() {
            let (from, to) = self.held[k];
            above = above.saturating_add(to.wrapping_sub(from));
            if above > 2 * segment || self.n - k >= 3 {
                self.lost_to = later(self.lost_to, from);
                break;
            }
        }
        before(una, self.lost_to)
    }

    /// The first segment is lost, whatever is held above it.
    pub fn first_is_lost(&mut self, una: u32, segment: u32, sent: u32) {
        self.lost_to = later(self.lost_to, earlier(una.wrapping_add(segment), sent));
    }

    /// Nothing came back in time: all of it is lost, and what the peer said it held is not relied on (RFC 2018 8).
    pub fn timed_out(&mut self, una: u32, sent: u32) {
        *self = Resend { lost_to: sent, after_timeout: Some(sent), ..Resend::at(una) };
    }

    pub fn is_after_timeout(&self) -> bool { self.after_timeout.is_some() }

    /// How much of `una..sent` is still on its way: neither held, nor lost and not yet sent again.
    pub fn on_its_way(&self, una: u32, sent: u32) -> u32 {
        let gone = |from: u32, to: u32| if before(from, to) { to.wrapping_sub(from) } else { 0 };
        let lost = later(self.next, una);
        let mut n = sent.wrapping_sub(una).wrapping_sub(gone(lost, self.lost_to));
        for &(from, to) in &self.held[..self.n] {
            // Held, and not already counted as lost.
            n = n.wrapping_sub(gone(from, to)).wrapping_add(gone(later(from, lost), earlier(to, self.lost_to)));
        }
        n
    }

    /// The next lost piece to send again, before `end`: where it begins and its length, a segment at most.
    pub fn piece(&self, end: u32, segment: u32) -> Option<(u32, u32)> {
        let end = earlier(self.lost_to, end);
        let mut at = self.next;
        for &(from, to) in &self.held[..self.n] {
            if before(at, from) { return self.cut(at, earlier(from, end), segment); }
            at = later(at, to);
        }
        self.cut(at, end, segment)
    }

    fn cut(&self, at: u32, end: u32, segment: u32) -> Option<(u32, u32)> {
        before(at, end).then(|| (at, end.wrapping_sub(at).min(segment)))
    }

    /// The piece at `una` goes again, though it has before.
    pub fn again_from(&mut self, una: u32) { self.next = una; }

    /// Everything lost before `to` has been sent again.
    pub fn sent(&mut self, to: u32) { self.next = later(self.next, to); }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that pass zero on the way, as a connection's may.
    const UNA: u32 = 0xFFFF_FE00;
    fn s(k: u32) -> u32 { UNA.wrapping_add(k * 100) }

    #[test]
    fn what_is_held_is_kept_in_order_and_joined() {
        let mut r = Resend::at(UNA);
        for (a, b) in [(9, 10), (3, 4), (5, 7), (4, 5)] { r.hold(UNA, s(20), s(a), s(b)); }
        assert_eq!(&r.held[..r.n], &[(s(3), s(7)), (s(9), s(10))]);
        // Not past what was sent, not what is acknowledged, not backwards.
        for (a, b) in [(19, 21), (0, 2), (12, 11)] { r.hold(UNA, s(20), s(a), s(b)); }
        assert_eq!(r.n, 2);
        r.advanced(s(5));
        assert_eq!(&r.held[..r.n], &[(s(5), s(7)), (s(9), s(10))]);
    }

    #[test]
    fn a_range_that_goes_round_is_not_believed() {
        let step = [0, 1, 50, 100, 999, 1000, 1001, 0x7FFF_0000, 0x7FFF_FFFF, 0x8000_0000, 0x8000_0001, 0xFFFF_0000, 0xFFFF_FFFF];
        for a in step {
            for len in step {
                let mut r = Resend::at(UNA);
                let from = UNA.wrapping_add(a);
                r.hold(UNA, s(10), from, from.wrapping_add(len));
                assert_eq!(r.n == 1, a > 0 && len > 0 && a as u64 + len as u64 <= 1000, "{a:x} {len:x}");
                r.judge(UNA, 1);
                while let Some((at, len)) = r.piece(s(10), 100) {
                    assert!(at.wrapping_sub(UNA) as u64 + len as u64 <= 1000);
                    r.sent(at.wrapping_add(len));
                }
            }
        }
    }

    #[test]
    fn a_table_that_is_full_keeps_what_it_has() {
        let mut r = Resend::at(UNA);
        for k in 0..40 { r.hold(UNA, s(100), s(2 * k + 1), s(2 * k + 2)); }
        assert_eq!((r.n, r.held[15]), (RANGES, (s(31), s(32))));
        r.hold(UNA, s(100), s(1), s(60));
        assert_eq!((r.n, r.held[0]), (1, (s(1), s(60))));
    }

    #[test]
    fn only_a_hole_told_past_is_lost() {
        let mut r = Resend::at(UNA);
        r.hold(UNA, s(20), s(1), s(3));
        assert!(!r.judge(UNA, 100), "two segments may only have overtaken it");
        r.hold(UNA, s(20), s(3), s(4));
        assert!(r.judge(UNA, 100));
        assert_eq!(r.piece(s(20), 100), Some((UNA, 100)));
        // 3 held, 1 lost, the 16 after them on their way.
        assert_eq!(r.on_its_way(UNA, s(20)), 1600);
        r.sent(s(1));
        assert_eq!((r.on_its_way(UNA, s(20)), r.piece(s(20), 100)), (1700, None));
    }

    #[test]
    fn every_hole_goes_once_and_what_is_held_does_not() {
        let mut r = Resend::at(UNA);
        for k in [1, 3, 4, 6, 7, 8, 9] { r.hold(UNA, s(10), s(k), s(k + 1)); }
        assert!(r.judge(UNA, 100));
        let mut went = [0; 4];
        let mut n = 0;
        while let Some((at, len)) = r.piece(s(10), 100) {
            assert_eq!(len, 100);
            went[n] = at;
            n += 1;
            r.sent(at.wrapping_add(len));
        }
        assert_eq!((n, &went[..3]), (3, &[s(0), s(2), s(5)][..]));
        assert_eq!(r.on_its_way(UNA, s(10)), 300);
    }

    #[test]
    fn after_a_timeout_all_goes_again_until_the_peer_says_what_it_has() {
        let mut r = Resend::at(UNA);
        r.hold(UNA, s(10), s(5), s(6));
        r.timed_out(UNA, s(10));
        assert_eq!((r.on_its_way(UNA, s(10)), r.piece(s(10), 100)), (0, Some((UNA, 100))));
        r.sent(s(1));
        r.advanced(s(1));
        r.hold(s(1), s(10), s(2), s(9));
        assert_eq!(r.piece(s(10), 100), Some((s(1), 100)));
        r.sent(s(2));
        assert_eq!(r.piece(s(10), 100), Some((s(9), 100)));
        assert!(r.is_after_timeout());
        r.advanced(s(10));
        assert!(!r.is_after_timeout() && r.on_its_way(s(10), s(10)) == 0);
    }
}
