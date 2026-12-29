// SPDX-License-Identifier: MIT OR Apache-2.0
//! The received-frame queue between a radio and `nic-driver`: frames a pull read off the chip, held until
//! the stack asks for them. Every radio has one; only how a pull fills it is the chip's.

use godspeed::memory::{AllocError, Region};
use godspeed::ServiceContext;

/// The largest ethernet frame handed up - `nic-driver`'s own `FRAME_MAX`, so a reply always fits its
/// buffer and a 4 KiB message.
pub const FRAME_MAX: usize = 1600;
/// One slot of a queue's store: the frame's length, two bytes little-endian, then room for [`FRAME_MAX`].
pub const SLOT: usize = 2 + FRAME_MAX;
/// Frames the serve loop's queue holds. What does not fit before a read stays in the chip for the next pull;
/// what does not fit from a burst already read (a superframe's sub-frames, the AIC8800's whole queue) is turned
/// away and counted in `full`.
///
/// **64, since 2026-12-21 (`backlog/fixed/136`): one whole superframe.** A Broadcom superframe can carry up to
/// `MAX_SUBS` (64) sub-frames in its 64 KiB, and a window larger than 32 KiB lets the access point send one
/// that full; at 32 slots the rest of it would be turned away before anything got faster. It was 32 from
/// 2026-10-22 and 8 before that, one `nic-driver` batch: on the VisionFive a 10 MB download over the AIC8800
/// turned away 136 frames against 459 handed up, in bursts, and the data waited up to 161 s behind the gaps
/// they left (37-45 KiB/s).
pub const RX_SLOTS: usize = 64;

/// Where a queue keeps its slots: a fixed array for a small queue held inside another structure, or a
/// [`Region`] asked for once for the serve loop's ([`RxQueue::alloc`]), about 100 KiB that the loop's stack
/// no longer carries.
pub trait Slots {
    fn store(&self) -> &[u8];
    fn store_mut(&mut self) -> &mut [u8];
}

impl<const B: usize> Slots for [u8; B] {
    fn store(&self) -> &[u8] {
        self
    }
    fn store_mut(&mut self) -> &mut [u8] {
        self
    }
}

impl Slots for Region {
    fn store(&self) -> &[u8] {
        self.bytes()
    }
    fn store_mut(&mut self) -> &mut [u8] {
        self.bytes_mut()
    }
}

/// A bounded ring of received ethernet frames, oldest first, `cap` of them, in a store of `cap` slots.
pub struct RxQueue<S: Slots = Region> {
    store: S,
    cap: usize,
    head: usize,
    count: usize,
    /// Frames queued and handed up over the driver's life. Kept for diagnostics: `handed` is said beside `full`
    /// by the serve loop (`note_full`); `queued` is reported nowhere yet, and `wifi debug stats` reads neither.
    pub queued: u32,
    pub handed: u32,
    /// Frames dropped for size: one larger than a slot (`FRAME_MAX`) offered to `push`, or a queued one larger
    /// than the buffer `pop` was given.
    pub too_big: u32,
    /// Frames turned away because every slot was taken. A radio that reads a burst at once - a Broadcom
    /// superframe, the AIC8800's whole queue - can hold more than this queue does, and those frames are
    /// gone; the serve loop says how many (`serve.rs`), so a slow link can be told from a lossy one.
    pub full: u32,
}

impl RxQueue<Region> {
    /// The serve loop's queue: [`RX_SLOTS`] frames in a region asked for ONCE, by the caller of `serve`, before
    /// its loop - a region is returned only when the program ends (CLAUDE.md 10.5), so one asked for on every
    /// entry to `serve` would be one leaked per entry.
    pub fn alloc(ctx: &ServiceContext) -> Result<Self, AllocError> {
        Region::alloc(ctx, RX_SLOTS * SLOT).map(|r| RxQueue::over(r, RX_SLOTS))
    }
}

impl<const B: usize> RxQueue<[u8; B]> {
    /// A queue in a fixed array of `B` bytes: `B / SLOT` frames (`[u8; N * SLOT]` holds N).
    pub fn new() -> Self {
        RxQueue::over([0; B], B / SLOT)
    }
}

impl<S: Slots> RxQueue<S> {
    /// A queue of `cap` frames in `store`, which must hold `cap` slots.
    fn over(store: S, cap: usize) -> Self {
        assert!(cap > 0 && store.store().len() >= cap * SLOT, "a receive queue's store is smaller than its slots");
        RxQueue { store, cap, head: 0, count: 0, queued: 0, handed: 0, too_big: 0, full: 0 }
    }

    /// How many frames it holds when full.
    pub fn capacity(&self) -> usize {
        self.cap
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The length of the oldest frame, without taking it, so a caller filling one message with several stops
    /// before a frame that does not fit rather than losing it.
    pub fn next_len(&self) -> Option<usize> {
        let slot = &self.store.store()[self.head * SLOT..];
        (self.count > 0).then(|| u16::from_le_bytes([slot[0], slot[1]]) as usize)
    }

    pub fn has_room(&self) -> bool {
        self.count < self.cap
    }

    /// Forget what is queued - on `leave`, on `radio off`, and on a fresh join, because a frame from the
    /// old link handed to the stack on the new one is a frame from nowhere.
    pub fn clear(&mut self) {
        self.head = 0;
        self.count = 0;
    }

    pub fn push(&mut self, frame: &[u8]) -> bool {
        if !self.has_room() {
            self.full = self.full.wrapping_add(1);
            return false;
        }
        if frame.len() > FRAME_MAX {
            self.too_big = self.too_big.wrapping_add(1);
            return false;
        }
        let at = ((self.head + self.count) % self.cap) * SLOT;
        let slot = &mut self.store.store_mut()[at..at + SLOT];
        slot[..2].copy_from_slice(&(frame.len() as u16).to_le_bytes());
        slot[2..2 + frame.len()].copy_from_slice(frame);
        self.count += 1;
        self.queued = self.queued.wrapping_add(1);
        true
    }

    /// The oldest frame, copied into `out`; 0 when nothing is queued.
    ///
    /// A head frame `out` cannot hold is DROPPED and counted in [`RxQueue::too_big`], and 0 returned:
    /// it used to stay at the head, so every later call returned 0 and the queue never moved again
    /// (`backlog/fixed/80` S8).
    pub fn pop(&mut self, out: &mut [u8]) -> usize {
        if self.count == 0 {
            return 0;
        }
        let at = self.head * SLOT;
        let slot = &self.store.store()[at..at + SLOT];
        let n = u16::from_le_bytes([slot[0], slot[1]]) as usize;
        self.head = (self.head + 1) % self.cap;
        self.count -= 1;
        if n > out.len() {
            self.too_big = self.too_big.wrapping_add(1);
            return 0;
        }
        out[..n].copy_from_slice(&slot[2..2 + n]);
        self.handed = self.handed.wrapping_add(1);
        n
    }
}
