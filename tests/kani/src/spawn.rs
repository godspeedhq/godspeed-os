// SPDX-License-Identifier: GPL-2.0-only
//! Kani proof harnesses over the decoding of a `SpawnImage` (52) request (`kernel/src/syscall/spawn_request.rs`).
//!
//! The request comes from the supervisor, the one task holding `IMAGE_SPAWN`, but its bytes are still input:
//! a supervisor with a bug is exactly what the kernel must not panic on (CLAUDE.md 22, fuzz F1: the kernel never
//! panics on user-controllable input). MISCIS-Lean's discovery report found a panic here by reading (section 12,
//! item 1: a 65-to-128-byte name passed the length check and overran a 64-byte buffer; backlog/90 D30). These
//! harnesses are the mechanical form of that reading, so the next such mismatch fails a check instead.
//!
//! Each harness says its bound. Within it the answer is a proof. What none of them establishes: that the handler
//! calls these functions on the bytes it read (review of `dispatch::handle_spawn_image`), or anything about the
//! spawn itself.

use crate::syscall::spawn_request::{
    self, PeerRefusal, SpawnRequest, INSTALL_ENTRY_MAX, SPAWN_PAYLOAD_MAX, SPAWN_REQUEST_BYTES,
};
use crate::task::{MAX_SEND_PEERS, PEER_NAME_BYTES};

fn u32_le(b: &[u8; SPAWN_REQUEST_BYTES], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn u64_le(b: &[u8; SPAWN_REQUEST_BYTES], o: usize) -> u64 {
    u64::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3], b[o + 4], b[o + 5], b[o + 6], b[o + 7]])
}

/// Every 128-byte request decodes without panicking, and each field is read at the offset the wire layout states.
/// No bound: every value of all 128 bytes.
#[kani::proof]
fn spawn_request_decode_reads_each_field_at_its_offset() {
    let b: [u8; SPAWN_REQUEST_BYTES] = kani::any();
    let r = SpawnRequest::decode(&b);
    assert_eq!(r.version, u32_le(&b, 0));
    assert_eq!(r.flags, u32_le(&b, 4));
    assert_eq!(r.image_ptr, u64_le(&b, 8));
    assert_eq!(r.image_len, u64_le(&b, 16));
    assert_eq!(r.name_ptr, u64_le(&b, 24));
    assert_eq!(r.name_len, u32_le(&b, 32));
    assert_eq!(r.core, u32_le(&b, 36));
    assert_eq!(r.memory_limit, u64_le(&b, 40));
    assert_eq!(r.privileges, u32_le(&b, 48));
    assert_eq!(r.hw_flags, u32_le(&b, 52));
    assert_eq!(r.mmio_base, u64_le(&b, 56));
    assert_eq!(r.mmio_len, u64_le(&b, 64));
    assert_eq!(r.dma_pages, u32_le(&b, 72));
    assert_eq!(r.bdf, u32_le(&b, 76));
    assert_eq!(r.irq_count, u32_le(&b, 80));
    assert_eq!(r.irqs, [b[84], b[85], b[86], b[87]]);
    assert_eq!(r.peers_ptr, u64_le(&b, 88));
    assert_eq!(r.peers_len, u32_le(&b, 96));
    assert_eq!(r.installs_ptr, u64_le(&b, 104));
    assert_eq!(r.installs_count, u32_le(&b, 112));
    assert_eq!(r.probe_mode, u32_le(&b, 120));
    assert_eq!(r.hw_clock_hz, u32_le(&b, 124));
}

/// The length rule: `name_len_ok` admits exactly 1..=`PEER_NAME_BYTES`, and the kernel's name buffer is
/// `PEER_NAME_BYTES` long, so no admitted length exceeds it. A check looser than the buffer was the D30 panic. No
/// bound: every `u32`. With the two harnesses after it, and the unit test `decode_name_at_the_d30_lengths` at 64, 65,
/// 128 and 129 bytes, this is the whole D30 property; the solver could not finish `from_utf8` over a symbolic
/// length past 8, so the long lengths are checked concretely there.
#[kani::proof]
fn spawn_name_len_matches_the_buffer() {
    let len: u32 = kani::any();
    match spawn_request::name_len_ok(len) {
        None => assert!(len == 0 || len as usize > PEER_NAME_BYTES),
        Some(n) => assert!(n >= 1 && n <= PEER_NAME_BYTES && n == len as usize),
    }
}

/// Any bytes at all, up to 8 of them: an accepted name is exactly the bytes that were sent, and bytes that are not
/// UTF-8 are refused rather than panicking.
#[kani::proof]
#[kani::unwind(10)]
fn spawn_name_decode_copies_exactly() {
    const K: usize = 8;
    let bytes: [u8; K] = kani::any();
    let n: usize = kani::any();
    kani::assume(n >= 1 && n <= K);
    let mut buf = [0u8; PEER_NAME_BYTES];
    if let Some(s) = spawn_request::decode_name(&bytes[..n], &mut buf) {
        assert_eq!(s.as_bytes(), &bytes[..n]);
    }
}

/// `decode_name` refuses rather than panics on a slice longer than a name, should a caller ever pass one (the
/// handler cannot: it reads exactly the checked length). Concrete: one byte too long.
#[kani::proof]
fn spawn_name_decode_refuses_an_oversized_slice() {
    let bytes = [b'a'; PEER_NAME_BYTES + 1];
    let mut buf = [0u8; PEER_NAME_BYTES];
    assert!(spawn_request::decode_name(&bytes, &mut buf).is_none());
    assert!(spawn_request::decode_name(&[], &mut buf).is_none());
}

/// The buffer the symbolic split harnesses use: the kernel's code, at a size the solver can finish
/// (`split_peers` takes its size as a parameter for this; the kernel passes `SPAWN_PAYLOAD_MAX`).
const SMALL: usize = 16;

/// Check one split: within the bound, every name is non-empty and free of the separator.
fn check_split(bytes: &[u8]) -> Result<usize, PeerRefusal> {
    let mut buf = [0u8; SMALL];
    let mut peers: [&str; MAX_SEND_PEERS] = [""; MAX_SEND_PEERS];
    let r = spawn_request::split_peers(bytes, &mut buf, &mut peers);
    if let Ok(np) = r {
        assert!(np <= MAX_SEND_PEERS);
        for p in peers.iter().take(np) {
            assert!(!p.is_empty());
            assert!(!p.as_bytes().contains(&0));
        }
    }
    r
}

/// Every pattern of names and separators up to 9 bytes splits without panicking into at most `MAX_SEND_PEERS`
/// non-empty names free of the separator. Each byte is a separator or a letter: the shape of the list is fully
/// symbolic, while the letters are held to one so the solver does not decode UTF-8 at every position (the harness
/// below takes arbitrary bytes). Thirteen positions ran the solver out of memory, so the refusal of a seventh name,
/// which needs 13 bytes, is the concrete harness after this one.
#[kani::proof]
#[kani::unwind(11)]
fn spawn_peers_split_is_bounded() {
    const K: usize = 9;
    let mut bytes = [0u8; K];
    for b in bytes.iter_mut() {
        if kani::any() { *b = b'a'; }
    }
    let n: usize = kani::any();
    kani::assume(n <= K);
    assert!(check_split(&bytes[..n]) != Err(PeerRefusal::TooLong));
}

/// Seven names, the fewest bytes that hold them, are refused as too many rather than overrunning the six slots.
#[kani::proof]
#[kani::unwind(15)]
fn spawn_peers_refuses_a_seventh_name() {
    assert_eq!(check_split(b"a\0b\0c\0d\0e\0f\0g"), Err(PeerRefusal::TooMany));
}

/// Any bytes at all, up to 4 of them, split without panicking: not UTF-8 is refused, and a multi-byte character
/// beside a separator splits on the separator alone.
#[kani::proof]
#[kani::unwind(6)]
fn spawn_peers_split_any_bytes_is_total() {
    const K: usize = 4;
    let bytes: [u8; K] = kani::any();
    let n: usize = kani::any();
    kani::assume(n <= K);
    let r = check_split(&bytes[..n]);
    assert!(r != Err(PeerRefusal::TooLong) && r != Err(PeerRefusal::TooMany));
}

/// A peer list one byte over `SPAWN_PAYLOAD_MAX` is refused as too long, not copied. Concrete.
#[kani::proof]
#[kani::unwind(2)]
fn spawn_peers_refuses_an_oversized_list() {
    let bytes = [b'a'; SPAWN_PAYLOAD_MAX + 1];
    let mut buf = [0u8; SPAWN_PAYLOAD_MAX];
    let mut peers: [&str; MAX_SEND_PEERS] = [""; MAX_SEND_PEERS];
    assert_eq!(spawn_request::split_peers(&bytes, &mut buf, &mut peers), Err(PeerRefusal::TooLong));
}

/// The install read length never overflows and never exceeds what `MAX_SEND_PEERS` entries can need, whatever the
/// count. No bound.
#[kani::proof]
fn spawn_installs_read_len_is_bounded() {
    let count: usize = kani::any();
    let n = spawn_request::installs_read_len(count);
    assert!(n <= MAX_SEND_PEERS * INSTALL_ENTRY_MAX);
    if count <= MAX_SEND_PEERS {
        assert_eq!(n, count * INSTALL_ENTRY_MAX);
    }
}

/// Parsing install entries from any buffer of up to 10 bytes, `MAX_SEND_PEERS` times as the handler may, never
/// panics; every accepted entry has a label of 1..=`PEER_NAME_BYTES` bytes copied from the buffer, and the cursor
/// moves forward and stays inside the buffer. Ten bytes holds two short entries, so a second entry is reached.
#[kani::proof]
#[kani::unwind(12)]
fn spawn_install_parse_is_total() {
    const K: usize = 10;
    let bytes: [u8; K] = kani::any();
    let n: usize = kani::any();
    kani::assume(n <= K);
    let buf = &bytes[..n];
    let mut p = 0usize;
    for _ in 0..MAX_SEND_PEERS {
        let before = p;
        match spawn_request::next_install(buf, &mut p) {
            Some(e) => {
                let l = e.name_len as usize;
                assert!(l >= 1 && l <= PEER_NAME_BYTES);
                assert_eq!(&e.name[..l], &buf[before + 1..before + 1 + l]);
                assert!(p == before + 1 + l + 2 && p <= n);
            }
            None => break,
        }
    }
}
