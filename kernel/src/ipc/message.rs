// SPDX-License-Identifier: GPL-2.0-only
//! IPC message format - §8.5.
//!
//! Maximum size: 4 KiB (one page). Copy semantics: kernel copies sender →
//! receiver. Zero-copy is permanently rejected (§2.5).
//! Embedded capabilities are transferred with GRANT and removed from the
//! sender's cap table on enqueue.

use crate::capability::cap::{Capability, CapError};

pub const MAX_MESSAGE_SIZE: usize = 4096;
pub const MAX_EMBEDDED_CAPS: usize = 4;

/// A kernel IPC message.
#[derive(Copy, Clone)]
pub struct Message {
    /// Raw payload bytes; length is tracked separately.
    pub payload: [u8; MAX_MESSAGE_SIZE],
    pub payload_len: usize,
    /// Capabilities embedded in this message (transferred via GRANT).
    pub caps: [Option<Capability>; MAX_EMBEDDED_CAPS],
    pub cap_count: usize,
    /// Delegated-resource badge (§7.10, file-as-capability). Set **only** by the kernel's
    /// `ResourceInvoke` handler, after it validates the caller's cap - `0` for every ordinary
    /// `send`/`try_send`. This is what lets the owning service trust that a badged message is a
    /// kernel-validated invocation of a real cap, not a payload a client forged over a plain send:
    /// the normal send path cannot set it. `badge_id` is the delegated `ResourceId`; `badge_right`
    /// is the cap right the kernel validated for this invocation (the owner enforces op ≤ right).
    pub badge_id: u64,
    pub badge_right: u8,
    /// Whether the task that SENT this held `SERVICE_CONTROL` with WRITE when it sent it (backlog/fixed/118),
    /// stamped by the kernel's one user send funnel and never by a payload; `false` for a message the kernel made.
    /// It reaches the receiver beside the badge (`LastRecvBadge`, bit 40), so a service that acts for others, the
    /// supervisor, can refuse a command its sender could not have given itself. It says what the sender HELD,
    /// never who it is (invariant 3).
    pub sender_controls: bool,
    /// Whether the sender held `PACKAGE_CONTROL` with WRITE when it sent it, stamped the same way (bit 41): the
    /// narrower authority the supervisor takes for a package's install, uninstall or handover, and for nothing else.
    pub sender_packages: bool,
    /// The PRIMARY endpoint id of the task that SENT this message, stamped by the kernel's syscall
    /// send paths (`0` = kernel-generated or unstamped). It was how a blocked `Call` found its REPLY:
    /// `call_dequeue` matched `sender_ep == target`. Since 2026-12-08 a reply is found by its `call`
    /// number instead (below; `docs/reply-design.md`), because the sender cannot tell a late reply, or
    /// a notice from the server, from the answer, and is the wrong task when a worker answers. The id alone cannot tell incarnations apart - endpoint ids are reused, LIFO,
    /// so a respawn usually takes its predecessor's id back - which is why `sender_gen` exists. Before this existed, `call` returned whatever
    /// message reached the queue head first: observed on hardware as `fs` receiving a shell REQUEST as
    /// block-driver's read "reply" ("MALFORMED reply (3 bytes, first 14) - protocol desync"), and -
    /// the undetectable case - a stale 513-byte read-reply accepted as a DIFFERENT block's data, which
    /// is how a healthy root record repeatedly "failed its CRC". Kernel-internal: never crosses to
    /// userspace (the SDK sees payload + badge only), so no ABI change.
    pub sender_ep: u64,
    /// The GENERATION of `sender_ep` when this was sent (`0` with `sender_ep` 0). A reply matches a
    /// Call only if its id AND generation are the target's NOW, so a late reply from a dead
    /// incarnation, or a request from a dead client whose id a new task took, is never taken as the
    /// reply (backlog/90 D5).
    pub sender_gen: u32,
    /// The call this message answers, or 0: the `call` number of the capability it was sent on, stamped
    /// by the kernel's send paths (`Capability::call`). A message carrying a number goes to its
    /// endpoint's reply place, never the queue, and only while the owner awaits exactly that call
    /// (`ipc::routing::begin_call`). Kernel-internal, like `sender_ep`: never crosses to user space.
    pub call: u32,
}

impl core::fmt::Debug for Message {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Message {{ payload_len: {}, cap_count: {} }}", self.payload_len, self.cap_count)
    }
}

#[cfg(creusot)]
use creusot_std::macros::logic;

impl Message {
    /// Says no more than it can hold. Compiled only for the proofs (`tests/creusot`), as [`Message::same`] is.
    #[cfg(creusot)]
    #[logic(open)]
    pub fn sound(self) -> bool {
        pearlite! { self.payload_len@ <= MAX_MESSAGE_SIZE@ }
    }

    /// The same message: every field, and every payload byte within the length. The bytes past it are no part of a
    /// message, and nothing reads them.
    #[cfg(creusot)]
    #[logic(open)]
    pub fn same(self, o: Message) -> bool {
        pearlite! {
            self.payload_len == o.payload_len
                && (forall<i> 0 <= i && i < o.payload_len@ ==> self.payload@[i] == o.payload@[i])
                && self.caps == o.caps && self.cap_count == o.cap_count
                && self.badge_id == o.badge_id && self.badge_right == o.badge_right
                && self.sender_controls == o.sender_controls && self.sender_packages == o.sender_packages
                && self.sender_ep == o.sender_ep && self.sender_gen == o.sender_gen && self.call == o.call
        }
    }

    /// A message holding nothing. What a queue place, a reply place and a receiver's buffer start as.
    pub const fn empty() -> Self {
        Self {
            payload: [0u8; MAX_MESSAGE_SIZE], payload_len: 0, caps: [None; MAX_EMBEDDED_CAPS], cap_count: 0,
            badge_id: 0, badge_right: 0, sender_controls: false, sender_packages: false, sender_ep: 0, sender_gen: 0, call: 0,
        }
    }

    /// Become a copy of `src`, copying only the bytes it SAYS it carries.
    ///
    /// **Why not assignment.** `*self = *src` moves all 4 KiB whatever the length, and a message was moved that
    /// way five or six times between a sender and a receiver: a ONE-byte message cost about 45 us to send and
    /// receive on the VisionFive, against 4 us to find a queue empty. What is left behind past `payload_len` is
    /// never read: `payload_bytes` is the only way to a payload, and it stops there.
    ///
    /// Every field is named, so a new one that is not copied is a compile error.
    ///
    /// Proved by Creusot (`tests/creusot`): the copy never says it holds more than it can, and is the same message.
    #[cfg_attr(creusot, creusot_std::macros::ensures((^self).sound()))]
    #[cfg_attr(creusot, creusot_std::macros::ensures(src.sound() ==> (^self).same(*src)))]
    pub fn copy_from(&mut self, src: &Message) {
        let Message { payload, payload_len, caps, cap_count, badge_id, badge_right, sender_controls, sender_packages,
                      sender_ep, sender_gen, call } = src;
        let n = if *payload_len < MAX_MESSAGE_SIZE { *payload_len } else { MAX_MESSAGE_SIZE };
        let (to, from): (&mut [u8], &[u8]) = (&mut self.payload, payload);
        to[..n].copy_from_slice(&from[..n]);
        self.payload_len = n;
        self.caps = *caps;
        self.cap_count = *cap_count;
        self.badge_id = *badge_id;
        self.badge_right = *badge_right;
        self.sender_controls = *sender_controls;
        self.sender_packages = *sender_packages;
        self.sender_ep = *sender_ep;
        self.sender_gen = *sender_gen;
        self.call = *call;
    }

    /// Hold `bytes` and nothing else: no capability, badge, sender or call.
    pub fn set_payload(&mut self, bytes: &[u8]) -> Result<(), IpcError> {
        if bytes.len() > MAX_MESSAGE_SIZE {
            return Err(IpcError::MessageTooLarge);
        }
        self.payload[..bytes.len()].copy_from_slice(bytes);
        self.payload_len = bytes.len();
        self.caps = [None; MAX_EMBEDDED_CAPS];
        self.cap_count = 0;
        self.badge_id = 0;
        self.badge_right = 0;
        self.sender_controls = false;
        self.sender_packages = false;
        self.sender_ep = 0;
        self.sender_gen = 0;
        self.call = 0;
        Ok(())
    }

    pub fn new(payload: &[u8]) -> Result<Self, IpcError> {
        if payload.len() > MAX_MESSAGE_SIZE {
            return Err(IpcError::MessageTooLarge);
        }
        let mut msg = Self {
            payload: [0u8; MAX_MESSAGE_SIZE],
            payload_len: payload.len(),
            caps: [None; MAX_EMBEDDED_CAPS],
            cap_count: 0,
            badge_id: 0,
            badge_right: 0,
            sender_controls: false,
            sender_packages: false,
            sender_ep: 0,
            sender_gen: 0,
            call: 0,
        };
        msg.payload[..payload.len()].copy_from_slice(payload);
        Ok(msg)
    }

    /// Does this message carry a capability to the resource `id` in its life `gen`? (`ResourceHeld`, CLAUDE.md 7.10)
    pub fn carries(&self, id: crate::capability::cap::ResourceId, gen: crate::capability::generation::Generation) -> bool {
        self.caps.iter().flatten().any(|c| c.names(id, gen))
    }

    pub fn payload_bytes(&self) -> &[u8] {
        &self.payload[..self.payload_len]
    }

    /// Build an interrupt-event message carrying the IRQ number (§12.2).
    ///
    /// Used exclusively by the kernel IDT routing path. No capability is
    /// involved - the kernel is the sender. Payload is one byte: the IRQ number.
    pub fn interrupt_event(irq: u8) -> Self {
        let mut msg = Self {
            payload:     [0u8; MAX_MESSAGE_SIZE],
            payload_len: 1,
            caps:        [None; MAX_EMBEDDED_CAPS],
            cap_count:   0,
            badge_id:    0,
            badge_right: 0,
            sender_controls: false,
            sender_packages: false,
            sender_ep:   0,   // kernel-generated: no sending task, never matches a Call's replier
            sender_gen:  0,
            call:        0,
        };
        msg.payload[0] = irq;
        msg
    }
}

/// Errors returned by IPC syscalls - §8.6.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(creusot, derive(creusot_std::model::DeepModel))]
pub enum IpcError {
    /// The endpoint no longer exists (service died or was restarted).
    EndpointDead,
    /// The queue is full and the caller used `try_send` (or blocking send should block).
    QueueFull,
    /// The queue is empty and the caller should block on `recv`.
    QueueEmpty,
    /// Payload exceeds 4 KiB.
    MessageTooLarge,
    /// A caller blocked in a synchronous CALL was woken because the endpoint it sent the request to
    /// (the would-be replier) died before replying (§8.6). The reply-side twin of `EndpointDead`:
    /// the same generation/liveness mechanism, surfaced on the *reply* wait rather than the *send*.
    /// Lets a synchronous request/reply wait on truth (the peer's liveness) without hanging
    /// (Commandment VIII); the kernel never learns "request/reply" - only that a reply cap's holder
    /// died with an outstanding call.
    ReplyDead,
    /// Capability error during send.
    Cap(CapError),
}

impl From<CapError> for IpcError {
    fn from(e: CapError) -> Self {
        IpcError::Cap(e)
    }
}

/// Bit 40 of what `LastRecvBadge` returns: the sender of the message just received held `SERVICE_CONTROL` with
/// WRITE when it sent it (`Message::sender_controls`, backlog/fixed/118). The SDK's `SENDER_CONTROLS` is the same bit.
pub const SENDER_CONTROLS: u64 = 1 << 40;
/// Bit 41: the sender held `PACKAGE_CONTROL` with WRITE (`Message::sender_packages`). The SDK's `SENDER_PACKAGES`.
pub const SENDER_PACKAGES: u64 = 1 << 41;

/// What `LastRecvBadge` returns for a message: the delegated-resource badge in bits 0-39 (`badge_id` in 0-31, its
/// right in 32-39; all zero for an unbadged message), [`SENDER_CONTROLS`] and [`SENDER_PACKAGES`]. Pure, so the
/// host tests below pin it; `deliver` stores it through `scheduler::set_last_recv_badge`.
pub const fn pack_last_recv(badge_id: u64, badge_right: u8, sender_controls: bool, sender_packages: bool) -> u64 {
    let badge = if badge_id == 0 { 0 } else { ((badge_right as u64) << 32) | badge_id };
    let c = if sender_controls { SENDER_CONTROLS } else { 0 };
    let p = if sender_packages { SENDER_PACKAGES } else { 0 };
    badge | c | p
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A message prints as its lengths, never its payload: a panic or a log line showing one must not
    /// spill up to 4 KiB of another task's data.
    #[test]
    fn debug_shows_the_lengths_not_the_payload() {
        let m = Message::new(b"SECRET-PAYLOAD").unwrap();
        let s = format!("{:?}", m);
        assert_eq!(s, "Message { payload_len: 14, cap_count: 0 }");
        assert!(!s.contains("SECRET"));
    }

    /// A message with something in every field, none of it another's.
    fn full(byte: u8, len: usize) -> Message {
        use crate::capability::{cap::{Capability, ResourceId}, generation::Generation, rights::Rights};
        let mut m = Message::new(&vec![byte; len]).unwrap();
        let b = byte as u64;
        m.caps[0] = Some(Capability { resource_id: ResourceId(b), rights: Rights::SEND, generation: Generation(b as u32), call: 0 });
        m.cap_count = 1;
        m.badge_id = b + 1;
        m.badge_right = byte;
        m.sender_controls = true;
        m.sender_packages = true;
        m.sender_ep = b + 2;
        m.sender_gen = b as u32 + 3;
        m.call = b as u32 + 4;
        m
    }

    fn fields(m: &Message) -> (Vec<u8>, bool, usize, u64, u8, bool, bool, u64, u32, u32) {
        (m.payload_bytes().to_vec(), m.caps[0].is_some(), m.cap_count, m.badge_id, m.badge_right, m.sender_controls,
         m.sender_packages, m.sender_ep, m.sender_gen, m.call)
    }

    /// A long message's place taken by a short one: the short one is all there is to read, and nothing of the
    /// long one - a byte, a capability, a badge, a sender - comes with it.
    #[test]
    fn copy_from_leaves_nothing_of_what_was_there() {
        let mut place = Message::empty();
        place.copy_from(&full(7, MAX_MESSAGE_SIZE));
        assert_eq!(fields(&place), fields(&full(7, MAX_MESSAGE_SIZE)));
        let short = Message::new(b"ab").unwrap();
        place.copy_from(&short);
        assert_eq!(fields(&place), fields(&short));
        place.copy_from(&full(9, 3));
        place.copy_from(&Message::empty());
        assert_eq!(fields(&place), fields(&Message::empty()));
    }

    /// `set_payload` is a fresh message, and a refused one changes nothing.
    #[test]
    fn set_payload_holds_the_bytes_and_nothing_else() {
        let mut m = full(7, 100);
        assert_eq!(m.set_payload(&vec![0; MAX_MESSAGE_SIZE + 1]), Err(IpcError::MessageTooLarge));
        assert_eq!(fields(&m), fields(&full(7, 100)));
        m.set_payload(b"xyz").unwrap();
        assert_eq!(fields(&m), fields(&Message::new(b"xyz").unwrap()));
    }

    /// The largest message there is arrives whole, its last byte too.
    #[test]
    fn copy_from_copies_the_last_byte() {
        let mut m = Message::empty();
        m.copy_from(&full(5, MAX_MESSAGE_SIZE));
        assert_eq!(m.payload_bytes()[MAX_MESSAGE_SIZE - 1], 5);
    }

    // --- property tests (§8.5 size enforcement) -----------------------------

    proptest! {
        /// Any payload at or below MAX_MESSAGE_SIZE is accepted (§8.5).
        #[test]
        fn new_accepts_any_payload_within_limit(len in 0usize..=MAX_MESSAGE_SIZE) {
            let payload = vec![0u8; len];
            prop_assert!(Message::new(&payload).is_ok());
        }

        /// Any payload exceeding MAX_MESSAGE_SIZE is rejected (§8.5).
        #[test]
        fn new_rejects_oversized_payload(extra in 1usize..=MAX_MESSAGE_SIZE) {
            let payload = vec![0u8; MAX_MESSAGE_SIZE + extra];
            prop_assert!(Message::new(&payload).is_err());
        }

        /// payload_bytes round-trips arbitrary data without corruption.
        #[test]
        fn payload_bytes_round_trips(
            data in proptest::collection::vec(any::<u8>(), 0..=64usize),
        ) {
            let msg = Message::new(&data).unwrap();
            prop_assert_eq!(msg.payload_bytes(), data.as_slice());
        }
    }

    #[test]
    fn last_recv_packs_the_badge_and_both_sender_bits_apart() {
        // Nothing to say: zero, so nothing from an earlier receive is read as this one's.
        assert_eq!(pack_last_recv(0, 0, false, false), 0);
        // An unbadged message keeps the right out too: the badge is all or nothing.
        assert_eq!(pack_last_recv(0, 0x3, false, false), 0);
        // The badge in 0-39: the id in 0-31, its right in 32-39.
        assert_eq!(pack_last_recv(7, 0x3, false, false), (0x3u64 << 32) | 7);
        // Each sender bit is its own, and neither reaches the badge's bits or the other's.
        assert_eq!(pack_last_recv(0, 0, true, false), SENDER_CONTROLS);
        assert_eq!(pack_last_recv(0, 0, false, true), SENDER_PACKAGES);
        assert_eq!(pack_last_recv(7, 0xFF, true, true), (0xFFu64 << 32) | 7 | SENDER_CONTROLS | SENDER_PACKAGES);
        assert_eq!(SENDER_CONTROLS & SENDER_PACKAGES, 0);
        assert_eq!((SENDER_CONTROLS | SENDER_PACKAGES) & 0xFF_FFFF_FFFF, 0, "both sit above the badge's 40 bits");
        // The SDK reads them at these places (`service_context::SENDER_CONTROLS`, `SENDER_PACKAGES`).
        assert_eq!(SENDER_CONTROLS, 1 << 40);
        assert_eq!(SENDER_PACKAGES, 1 << 41);
    }
}
