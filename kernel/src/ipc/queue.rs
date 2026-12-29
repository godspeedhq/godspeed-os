// SPDX-License-Identifier: GPL-2.0-only
//! Bounded per-endpoint message queue - §8.5.
//!
//! Fixed depth: 16 messages per endpoint (worst-case 64 KiB per queue).
//! Not configurable per endpoint in v1; per-endpoint depth is v2 work.
//!
//! The queue lives in the endpoint's routing-table entry (`routing::TABLE`), which
//! every core reaches under the one table lock; a cross-core wake is an IPI
//! (`scheduler::wake_by_slot`).

use crate::ipc::message::Message;

pub const QUEUE_DEPTH: usize = 16;

/// A fixed-depth FIFO queue of IPC messages.
///
/// Derives Copy so that `RoutingEntry` (which embeds one) can be used in a
/// const-initialised static array. Copying a queue is only done at static
/// init time (all fields are zeroed); never copy a live queue.
#[derive(Copy, Clone)]
pub struct MessageQueue {
    slots: [Message; QUEUE_DEPTH],
    head: usize,
    len: usize,
}

#[cfg(creusot)]
use creusot_std::{logic::Int, macros::{logic, pearlite}};

impl MessageQueue {
    /// Creusot's view of the contents: the message `i` places from the head, round the ring. Compiled only for
    /// the proofs (`tests/creusot`); the kernel's build never sees it.
    #[cfg(creusot)]
    #[logic(open(self))]
    pub fn at(self, i: Int) -> Message {
        pearlite! { self.slots@[(self.head@ + i) % QUEUE_DEPTH@] }
    }

    /// Every place within the length holds a sound message, one that says no more than it can hold. `new` starts
    /// with none to hold; `enqueue` and `dequeue` keep it (proved below). Compiled only for the proofs.
    #[cfg(creusot)]
    #[logic(open(self))]
    pub fn filled(self) -> bool {
        pearlite! { forall<i> 0 <= i && i < self.len@ ==> self.at(i).sound() }
    }

    pub const fn new() -> Self {
        Self {
            slots: [Message::empty(); QUEUE_DEPTH],
            head: 0,
            len: 0,
        }
    }

    #[cfg_attr(creusot, creusot_std::macros::ensures(result == (self.len@ == QUEUE_DEPTH@)))]
    pub fn is_full(&self) -> bool {
        self.len == QUEUE_DEPTH
    }

    /// How many messages are waiting. Used by the teardown path to say how many were DISCARDED when
    /// an endpoint died - a message queued onto a service that then dies is lost, and silently until
    /// this could be counted.
    pub fn len(&self) -> usize {
        self.len
    }

    #[cfg_attr(creusot, creusot_std::macros::ensures(result == (self.len@ == 0)))]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Does any waiting message carry a capability to `id` in its life `gen`? (`ResourceHeld`, CLAUDE.md 7.10)
    pub fn carries(&self, id: crate::capability::cap::ResourceId, gen: crate::capability::generation::Generation) -> bool {
        (0..self.len).any(|i| self.slots[(self.head + i) % QUEUE_DEPTH].carries(id, gen))
    }

    /// Enqueue a copy of `msg`. `false` if the queue is full, and nothing changed.
    ///
    /// The bounds and the count are proved by Creusot over this function (`tests/creusot`): from a queue
    /// whose head and length are in range, they stay in range, the head does not move, and the length
    /// grows by one or the queue was full and is unchanged. And the contents: every message already queued
    /// keeps its place (`at`), untouched, and the new one is last, the same message (`Message::same`); a queue with
    /// a sound message in every place within its length (`filled`) still has one.
    #[cfg_attr(creusot, creusot_std::macros::requires((*self).head@ < QUEUE_DEPTH@ && (*self).len@ <= QUEUE_DEPTH@))]
    #[cfg_attr(creusot, creusot_std::macros::ensures((^self).head@ < QUEUE_DEPTH@ && (^self).len@ <= QUEUE_DEPTH@))]
    #[cfg_attr(creusot, creusot_std::macros::ensures((^self).head == (*self).head))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result == ((*self).len@ < QUEUE_DEPTH@)))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result ==> (^self).len@ == (*self).len@ + 1))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(!result ==> ^self == *self))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result ==> forall<i> 0 <= i && i < (*self).len@ ==> (^self).at(i) == (*self).at(i)))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result && msg.sound() ==> (^self).at((*self).len@).same(*msg)))]
    #[cfg_attr(creusot, creusot_std::macros::ensures((*self).filled() ==> (^self).filled()))]
    pub fn enqueue(&mut self, msg: &Message) -> bool {
        if self.is_full() {
            return false;
        }
        let tail = (self.head + self.len) % QUEUE_DEPTH;
        self.slots[tail].copy_from(msg);
        self.len += 1;
        true
    }

    /// Dequeue the oldest message into `out`. `false` if there is none, and `out` is untouched.
    ///
    /// Proved by Creusot as `enqueue` is: an empty queue gives nothing and is unchanged; otherwise the head
    /// moves on by one, round the ring, and the length falls by one; `out` is the same message as the first
    /// (`at(0)`), and every other moves up one place. From a `filled` queue it stays `filled`.
    #[cfg_attr(creusot, creusot_std::macros::requires((*self).head@ < QUEUE_DEPTH@ && (*self).len@ <= QUEUE_DEPTH@))]
    #[cfg_attr(creusot, creusot_std::macros::ensures((^self).head@ < QUEUE_DEPTH@ && (^self).len@ <= QUEUE_DEPTH@))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result == ((*self).len@ > 0)))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(!result ==> ^self == *self && ^out == *out))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result ==> (^self).len@ == (*self).len@ - 1 && (^self).head@ == ((*self).head@ + 1) % QUEUE_DEPTH@))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result && (*self).at(0).sound() ==> (^out).same((*self).at(0))))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(result ==> forall<i> 0 <= i && i < (^self).len@ ==> (^self).at(i) == (*self).at(i + 1)))]
    #[cfg_attr(creusot, creusot_std::macros::ensures((*self).filled() ==> (^self).filled()))]
    pub fn dequeue(&mut self, out: &mut Message) -> bool {
        if self.is_empty() {
            return false;
        }
        out.copy_from(&self.slots[self.head]);
        self.head = (self.head + 1) % QUEUE_DEPTH;
        self.len -= 1;
        true
    }

    pub fn depth(&self) -> usize {
        self.len
    }

    /// Dequeue the oldest message whose `sender_ep` matches, leaving every other message queued in
    /// FIFO order. `false` if no queued message matches, and `out` is untouched.
    ///
    /// This is the primitive behind reply correlation in `Call` (§8.2): the caller's own endpoint
    /// receives BOTH unrelated client requests and the awaited reply, and taking the plain queue head
    /// handed a blocked `Call` whichever arrived first - observed on hardware as `fs` receiving a
    /// shell request as its block-driver read "reply", then every later reply off-by-one (the
    /// "MALFORMED reply / protocol desync" line), including the undetectable case where a stale
    /// 513-byte read-reply was accepted as a different block's data. Bounded: one pass over at most
    /// `QUEUE_DEPTH` (16) slots; the compaction shift preserves arrival order for the untouched rest.
    ///
    /// A message matches only if BOTH its sender's endpoint id and that endpoint's generation are the
    /// ones asked for: ids are reused, so the id alone matched a dead incarnation's reply (D5).
    pub fn dequeue_matching(&mut self, sender_ep: u64, sender_gen: u32, out: &mut Message) -> bool {
        for i in 0..self.len {
            let idx = (self.head + i) % QUEUE_DEPTH;
            let matches = self.slots[idx].sender_ep == sender_ep && self.slots[idx].sender_gen == sender_gen;
            if !matches { continue; }
            out.copy_from(&self.slots[idx]);
            // Close the gap: shift every later message back one slot, keeping FIFO order.
            for j in i..self.len - 1 {
                let from = (self.head + j + 1) % QUEUE_DEPTH;
                let to   = (self.head + j) % QUEUE_DEPTH;
                self.slots[to] = self.slots[from];
            }
            self.len -= 1;
            return true;
        }
        false
    }

    /// Drain all messages without delivering them (called on endpoint death - §8.6).
    pub fn drain(&mut self) {
        self.reset();
    }

    /// Reset to empty in-place, without creating a large stack temporary.
    ///
    /// Call this instead of `queue = MessageQueue::new()` when re-initialising
    /// an existing entry: the new() form constructs a ~67 KiB temporary on the
    /// caller's stack, which overflows the 64 KiB SYSCALL kernel stack.
    /// The indices are the whole of it: a slot outside them holds no message, whatever bytes are left in it.
    pub fn reset(&mut self) {
        self.head = 0;
        self.len  = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::message::Message;
    use proptest::prelude::*;

    /// The queue by value, for the tests: what it was asked to hold, and what it gave back.
    trait ByValue {
        fn put(&mut self, m: Message) -> Result<(), Message>;
        fn take(&mut self) -> Option<Message>;
        fn take_matching(&mut self, ep: u64, gen: u32) -> Option<Message>;
    }
    impl ByValue for MessageQueue {
        fn put(&mut self, m: Message) -> Result<(), Message> { if self.enqueue(&m) { Ok(()) } else { Err(m) } }
        fn take(&mut self) -> Option<Message> { let mut m = Message::empty(); self.dequeue(&mut m).then_some(m) }
        fn take_matching(&mut self, ep: u64, gen: u32) -> Option<Message> {
            let mut m = Message::empty();
            self.dequeue_matching(ep, gen, &mut m).then_some(m)
        }
    }

    fn msg(byte: u8) -> Message {
        Message::new(&[byte]).unwrap()
    }

    #[test]
    fn new_queue_is_empty() {
        let q = MessageQueue::new();
        assert!(q.is_empty());
        assert!(!q.is_full());
        assert_eq!(q.depth(), 0);
    }

    #[test]
    fn enqueue_dequeue_single() {
        let mut q = MessageQueue::new();
        q.put(msg(42)).unwrap();
        assert_eq!(q.depth(), 1);
        let out = q.take().unwrap();
        assert_eq!(out.payload_bytes(), &[42]);
    }

    #[test]
    fn fifo_order_preserved() {
        let mut q = MessageQueue::new();
        for i in 0..8u8 {
            q.put(msg(i)).unwrap();
        }
        for i in 0..8u8 {
            let out = q.take().unwrap();
            assert_eq!(out.payload_bytes(), &[i]);
        }
    }

    #[test]
    fn full_queue_rejects_enqueue() {
        let mut q = MessageQueue::new();
        for i in 0..QUEUE_DEPTH as u8 {
            q.put(msg(i)).unwrap();
        }
        assert!(q.is_full());
        assert_eq!(q.depth(), QUEUE_DEPTH);
        let extra = msg(99);
        assert!(q.put(extra).is_err());
    }

    #[test]
    fn empty_queue_dequeue_returns_none() {
        let mut q = MessageQueue::new();
        assert!(q.take().is_none());
    }

    #[test]
    fn depth_tracks_enqueue_dequeue() {
        let mut q = MessageQueue::new();
        q.put(msg(1)).unwrap();
        q.put(msg(2)).unwrap();
        assert_eq!(q.depth(), 2);
        q.take();
        assert_eq!(q.depth(), 1);
        q.take();
        assert_eq!(q.depth(), 0);
    }

    #[test]
    fn drain_empties_queue() {
        let mut q = MessageQueue::new();
        for i in 0..10u8 { q.put(msg(i)).unwrap(); }
        q.drain();
        assert!(q.is_empty());
        assert_eq!(q.depth(), 0);
    }

    #[test]
    fn wraparound_preserves_fifo() {
        // Fill then drain half, fill again - exercises the head/tail wrap.
        let mut q = MessageQueue::new();
        for i in 0..8u8 { q.put(msg(i)).unwrap(); }
        for _ in 0..8 { q.take(); }
        for i in 10..18u8 { q.put(msg(i)).unwrap(); }
        for i in 10..18u8 {
            assert_eq!(q.take().unwrap().payload_bytes(), &[i]);
        }
    }

    #[test]
    fn queue_head_tail_invariant_depth_le_capacity() {
        let mut q = MessageQueue::new();
        for i in 0..QUEUE_DEPTH as u8 {
            q.put(msg(i)).unwrap();
            assert!(q.depth() <= QUEUE_DEPTH);
        }
        for _ in 0..QUEUE_DEPTH {
            q.take();
            assert!(q.depth() <= QUEUE_DEPTH);
        }
    }

    #[test]
    fn reset_clears_without_drain() {
        let mut q = MessageQueue::new();
        for i in 0..5u8 { q.put(msg(i)).unwrap(); }
        q.drain(); // drain first so slots are None
        q.reset();
        assert!(q.is_empty());
        // Re-use after reset works correctly.
        q.put(msg(77)).unwrap();
        assert_eq!(q.take().unwrap().payload_bytes(), &[77]);
    }

    #[test]
    fn reset_empties_a_queue_that_was_not_drained() {
        let mut q = MessageQueue::new();
        for i in 0..5u8 { q.put(msg(i)).unwrap(); }
        q.reset();
        assert!(q.is_empty());
        assert_eq!(q.len(), 0);
        q.put(msg(77)).unwrap();
        assert_eq!(q.take().unwrap().payload_bytes(), &[77]);
    }

    #[test]
    fn len_is_the_number_waiting() {
        let mut q = MessageQueue::new();
        assert_eq!(q.len(), 0);
        for i in 0..3u8 { q.put(msg(i)).unwrap(); }
        assert_eq!(q.len(), 3);
        q.take();
        assert_eq!(q.len(), 2);
    }

    // --- reply correlation: dequeue_matching (§8.2 Call) ----------------------

    fn from(sender_ep: u64, byte: u8) -> Message {
        let mut m = msg(byte);
        m.sender_ep = sender_ep;
        m
    }

    /// The awaited reply is taken from the middle of the queue; the requests around it stay, in order.
    #[test]
    fn dequeue_matching_takes_the_reply_and_keeps_the_rest_in_order() {
        let mut q = MessageQueue::new();
        q.put(from(1, 10)).unwrap();
        q.put(from(2, 20)).unwrap();
        q.put(from(1, 11)).unwrap();
        q.put(from(3, 30)).unwrap();
        let got = q.take_matching(2, 0).unwrap();
        assert_eq!((got.sender_ep, got.payload_bytes()), (2, &[20][..]));
        assert_eq!(q.len(), 3);
        for (ep, b) in [(1, 10), (1, 11), (3, 30)] {
            let m = q.take().unwrap();
            assert_eq!((m.sender_ep, m.payload_bytes()), (ep, &[b][..]));
        }
        assert!(q.is_empty());
    }

    /// Two from the same sender: the OLDER one is taken.
    #[test]
    fn dequeue_matching_takes_the_oldest_match() {
        let mut q = MessageQueue::new();
        q.put(from(5, 1)).unwrap();
        q.put(from(5, 2)).unwrap();
        assert_eq!(q.take_matching(5, 0).unwrap().payload_bytes(), &[1]);
        assert_eq!(q.take_matching(5, 0).unwrap().payload_bytes(), &[2]);
        assert!(q.take_matching(5, 0).is_none());
    }

    /// Same endpoint id, another generation: a different incarnation, never the reply (D5).
    #[test]
    fn dequeue_matching_needs_the_generation_too() {
        let mut q = MessageQueue::new();
        let mut late = from(7, 1);
        late.sender_gen = 5; // the dead incarnation of endpoint 7
        let mut now = from(7, 2);
        now.sender_gen = 9;  // its successor, same id
        q.put(late).unwrap();
        q.put(now).unwrap();
        assert_eq!(q.take_matching(7, 9).unwrap().payload_bytes(), &[2]);
        assert!(q.take_matching(7, 9).is_none(), "the dead incarnation's message is not the reply");
        assert_eq!(q.len(), 1);
    }

    /// No match leaves the queue exactly as it was.
    #[test]
    fn dequeue_matching_without_a_match_changes_nothing() {
        let mut q = MessageQueue::new();
        q.put(from(1, 1)).unwrap();
        q.put(from(2, 2)).unwrap();
        assert!(q.take_matching(9, 0).is_none());
        assert_eq!(q.len(), 2);
        assert_eq!(q.take().unwrap().payload_bytes(), &[1]);
        assert_eq!(q.take().unwrap().payload_bytes(), &[2]);
        assert!(MessageQueue::new().take_matching(0, 0).is_none());
    }

    /// A FULL queue: the slot past the tail is the head, so a shift that ran one step too far would move
    /// the oldest message into the tail. Every message but the reply must come out once, in order.
    #[test]
    fn dequeue_matching_in_a_full_queue() {
        for head in [0usize, 5] {
            let mut q = MessageQueue::new();
            for _ in 0..head { q.put(msg(0)).unwrap(); q.take(); }
            for b in 0..QUEUE_DEPTH as u8 { q.put(from(if b == 6 { 9 } else { 1 }, b)).unwrap(); }
            assert!(q.is_full());
            assert_eq!(q.take_matching(9, 0).unwrap().payload_bytes(), &[6]);
            for b in (0..QUEUE_DEPTH as u8).filter(|&b| b != 6) {
                assert_eq!(q.take().unwrap().payload_bytes(), &[b]);
            }
            assert!(q.is_empty());
        }
    }

    /// Across the wrap: head near the end of the slot array, the match past it, the shift crossing it.
    #[test]
    fn dequeue_matching_across_the_wrap() {
        let mut q = MessageQueue::new();
        for i in 0..(QUEUE_DEPTH - 2) as u8 { q.put(msg(i)).unwrap(); }
        for _ in 0..(QUEUE_DEPTH - 2) { q.take(); }
        // head is now QUEUE_DEPTH - 2; these four occupy the last two slots and the first two.
        for (ep, b) in [(1, 1), (1, 2), (7, 3), (1, 4)] { q.put(from(ep, b)).unwrap(); }
        assert_eq!(q.take_matching(7, 0).unwrap().payload_bytes(), &[3]);
        for b in [1u8, 2, 4] { assert_eq!(q.take().unwrap().payload_bytes(), &[b]); }
        assert!(q.is_empty());
    }

    // --- property tests (§22 P6) --------------------------------------------

    #[derive(Debug, Clone)]
    enum Op { Enq(u8), Deq }

    #[derive(Debug, Clone)]
    enum COp { Enq(u64, u8), Deq, Match(u64) }

    fn call_ops() -> impl Strategy<Value = Vec<COp>> {
        proptest::collection::vec(
            prop_oneof![
                (0u64..4, any::<u8>()).prop_map(|(e, b)| COp::Enq(e, b)),
                Just(COp::Deq),
                (0u64..5).prop_map(COp::Match),
            ],
            0..96,
        )
    }

    fn ops() -> impl Strategy<Value = Vec<Op>> {
        proptest::collection::vec(
            prop_oneof![
                any::<u8>().prop_map(Op::Enq),
                Just(Op::Deq),
            ],
            0..64,
        )
    }

    fn apply(q: &mut MessageQueue, op: &Op) {
        match op {
            Op::Enq(b) => { let _ = q.put(msg(*b)); }
            Op::Deq    => { let _ = q.take(); }
        }
    }

    proptest! {
        /// depth never exceeds QUEUE_DEPTH under any enqueue/dequeue sequence (§8.5, P6).
        #[test]
        fn depth_never_exceeds_capacity(sequence in ops()) {
            let mut q = MessageQueue::new();
            for op in &sequence {
                apply(&mut q, op);
                prop_assert!(q.depth() <= QUEUE_DEPTH);
            }
        }

        /// is_full and is_empty are always consistent with depth (§8.5, P6).
        #[test]
        fn full_and_empty_flags_consistent_with_depth(sequence in ops()) {
            let mut q = MessageQueue::new();
            for op in &sequence {
                apply(&mut q, op);
                prop_assert_eq!(q.is_full(),  q.depth() == QUEUE_DEPTH);
                prop_assert_eq!(q.is_empty(), q.depth() == 0);
            }
        }

        /// FIFO order is preserved for any partial fill up to capacity (§8.1).
        #[test]
        fn fifo_order_preserved_for_any_fill(
            items in proptest::collection::vec(any::<u8>(), 1..=QUEUE_DEPTH),
        ) {
            let mut q = MessageQueue::new();
            for &b in &items { q.put(msg(b)).unwrap(); }
            for &b in &items {
                let msg = q.take().unwrap();
                prop_assert_eq!(msg.payload_bytes(), &[b]);
            }
        }

        /// The queue under enqueue, dequeue and dequeue_matching behaves exactly as a plain ordered
        /// list, wrap included: same answer from every operation, same contents after it (§8.2, §8.5).
        #[test]
        fn queue_matches_a_list_model_under_reply_correlation(sequence in call_ops()) {
            let mut q = MessageQueue::new();
            let mut model: std::collections::VecDeque<(u64, u8)> = std::collections::VecDeque::new();
            for op in &sequence {
                match *op {
                    COp::Enq(e, b) => {
                        let full = model.len() == QUEUE_DEPTH;
                        prop_assert_eq!(q.put(from(e, b)).is_err(), full);
                        if !full { model.push_back((e, b)); }
                    }
                    COp::Deq => {
                        let got = q.take().map(|m| (m.sender_ep, m.payload_bytes()[0]));
                        prop_assert_eq!(got, model.pop_front());
                    }
                    COp::Match(e) => {
                        let got = q.take_matching(e, 0).map(|m| (m.sender_ep, m.payload_bytes()[0]));
                        let want = model.iter().position(|&(s, _)| s == e).and_then(|i| model.remove(i));
                        prop_assert_eq!(got, want);
                    }
                }
                prop_assert_eq!(q.len(), model.len());
            }
            while let Some(want) = model.pop_front() {
                let m = q.take().unwrap();
                prop_assert_eq!((m.sender_ep, m.payload_bytes()[0]), want);
            }
            prop_assert!(q.is_empty());
        }

        /// drain always yields an empty queue regardless of prior state (§8.6).
        #[test]
        fn drain_always_yields_empty(sequence in ops()) {
            let mut q = MessageQueue::new();
            for op in &sequence { apply(&mut q, op); }
            q.drain();
            prop_assert!(q.is_empty());
            prop_assert_eq!(q.depth(), 0);
        }
    }
}
