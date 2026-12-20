// SPDX-License-Identifier: GPL-2.0-only
//! Decoding a `SpawnImage` (52) request: the pure half of `dispatch::handle_spawn_image`.
//!
//! Everything here reads bytes the caller supplied and decides whether they are well formed. Nothing here
//! reads user memory, looks up a capability, logs or spawns: the handler does those, in the same order as
//! before this file existed, so a request is refused at the same point and with the same code.
//!
//! It is a file of its own so that `tests/kani` can compile it as it ships and prove it total for every input
//! (`tests/kani/src/harnesses.rs`, the `spawn_` harnesses). The 65-to-128-byte name panic the MISCIS-Lean
//! discovery report found (section 12, item 1; backlog/90 D30) was in this code, and a harness over it would have
//! found it.

use crate::task::{MAX_SEND_PEERS, PEER_NAME_BYTES};

/// What a spawner tells the kernel about the task it wants started.
///
/// Fixed layout, fetched ONCE (see `handle_spawn_image`), and VERSIONED so a mismatch is a loud
/// refusal rather than a misparse. Every field is here because step C or step D needs it, even where
/// the kernel does not honour it yet: the ABI is the expensive thing to change, so it is shaped for
/// the end state now and the interim is a REFUSAL, never a silent ignore
/// (`docs/service-ownership.md`, "design C's spawn ABI for the end state").
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SpawnRequest {
    /// Must equal `SPAWN_REQUEST_VERSION`. A spawner built against a different kernel is refused.
    pub version:      u32,
    /// bit0 has_recv_endpoint, bit1 has_console_read, bit2 strict core, bit3 peers with GRANT,
    /// bit4 watched (the `SPAWN_FLAG_*` constants below).
    pub flags:        u32,
    pub image_ptr:    u64,
    pub image_len:    u64,
    pub name_ptr:     u64,
    pub name_len:     u32,
    /// The core the task is placed on, chosen by the spawner (9.2); one that is not ready, `u32::MAX` among them, is
    /// refused with `PlacementInvalid`.
    pub core:         u32,
    pub memory_limit: u64,
    /// Privilege bitmask (SPAWN, CONSOLE_PUSH, INTROSPECT, SERVICE_CONTROL, RESOURCE_MINT, REBOOT,
    /// ACQUIRE_ANY, ...; `task::privbits`). Honoured: each bit must be one the CALLER may delegate
    /// (`privileges_caller_lacks`), or the request is refused.
    pub privileges:   u32,
    /// The DEVICE CLASS this service drives (`task::hw_class_of`), or 0 for none.
    ///
    /// A CLASS rather than raw MMIO/DMA addresses, and that is not a shortcut: the kernel keeps a
    /// PERMANENT PHYSICAL DMA RESERVATION PER DEVICE, reused across restarts so a respawned driver
    /// gets the same arena its controller may still be pointing at. That is per-device kernel state,
    /// so the request has to identify the DEVICE - an address cannot express it. The kernel resolves
    /// the class to what its own bus scan found; moving the SCAN is step D.
    pub hw_flags:     u32,
    /// Device MMIO window. REFUSED unless 0: the kernel resolves the window from the class.
    pub mmio_base:    u64,
    pub mmio_len:     u64,
    /// DMA arena size in pages (honoured for every class and required for a device that DMAs, at most
    /// `MAX_DMA_PAGES`), PCI BDF (honoured for a PCI
    /// class), and IRQ lines (REFUSED unless `irq_count` is 0: vectors come from the class).
    pub dma_pages:    u32,
    pub bdf:          u32,
    pub irq_count:    u32,
    pub irqs:         [u8; 4],
    /// NUL-separated peer names, resolved through the kernel name directory exactly as a contract's
    /// `send_peers` are: the caller supplies the LIST, never the authority.
    pub peers_ptr:    u64,
    pub peers_len:    u32,
    /// Caller-provided caps to install into the child, as `[label_len][label][slot_lo][slot_hi]`
    /// repeated - the SAME encoding `SpawnWithCaps` already uses, deliberately, so there is one wire
    /// format for this and not two.
    pub installs_ptr:   u64,
    pub installs_count: u32,
    /// The service's MODE. Named `probe_mode` in `ServiceConfig` because probes were its first user,
    /// but it is a general mode selector: `observe` reads it to choose one-shot / live / foreground,
    /// and picks the LIVE LOOP when it is 0. Omitting it made `observe-now` spin at 100% CPU flooding
    /// the console until the shell blocked on a send - a service that moved, spawned, ran, and did
    /// the WRONG THING.
    pub probe_mode:     u32,
    /// The clock rate, in Hz, to start for a device kind whose grant starts a clock (the Pis' audio PWM); 0 for
    /// every other spawn. The spawner's choice, from the driver's contract: the kernel chose the divider until
    /// 2026-12-14 (26.10, backlog/fixed/130).
    pub hw_clock_hz:    u32,
}

/// Wire size of a `SpawnRequest`, in bytes. Every field at a fixed little-endian offset:
///
/// ```text
///   0 version u32     36 core         u32     72 dma_pages u32
///   4 flags   u32     40 memory_limit u64     76 bdf       u32
///   8 image_ptr u64   48 privileges   u32     80 irq_count u32
///  16 image_len u64   52 hw_flags     u32     84 irqs      [u8;4]
///  24 name_ptr  u64   56 mmio_base    u64     88 peers_ptr u64
///  32 name_len  u32   64 mmio_len     u64     96 peers_len u32
///                                            100 reserved  u32
///                                            104 installs_ptr   u64
///                                            112 installs_count u32
///                                            116 reserved       u32
///                                            120 probe_mode     u32
///                                            124 hw_clock_hz    u32
/// ```
///
/// These are exactly the offsets a `repr(C)` layout of the SDK's matching struct produces on both
/// 32- and 64-bit targets (every `u64` lands 8-aligned), so the two agree by construction - but the
/// KERNEL's copy is the definition, and it reads each field at a stated offset rather than trusting
/// that agreement.
pub const SPAWN_REQUEST_BYTES: usize = 128;

impl SpawnRequest {
    /// Decode the request from its wire bytes.
    ///
    /// EXPLICIT rather than a `repr(C)` reinterpret, deliberately. Casting the buffer to a struct
    /// would make the ABI depend on two separate crates agreeing about padding and alignment, and it
    /// would need `unsafe` in `syscall/`, which is one of 18.5's grandfathered floors - growable only
    /// by amendment. Reading each field at a stated offset costs a few lines, needs no `unsafe`, and
    /// makes the wire format something you can read off the source instead of infer from a layout.
    /// Total: every offset read is a constant below `SPAWN_REQUEST_BYTES`, and the type says the buffer is that
    /// long (Kani: `spawn_request_decode_reads_each_field_at_its_offset`).
    pub fn decode(b: &[u8; SPAWN_REQUEST_BYTES]) -> Self {
        let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let u64_at = |o: usize| u64::from_le_bytes([
            b[o], b[o + 1], b[o + 2], b[o + 3], b[o + 4], b[o + 5], b[o + 6], b[o + 7]]);
        Self {
            version:      u32_at(0),
            flags:        u32_at(4),
            image_ptr:    u64_at(8),
            image_len:    u64_at(16),
            name_ptr:     u64_at(24),
            name_len:     u32_at(32),
            core:         u32_at(36),
            memory_limit: u64_at(40),
            privileges:   u32_at(48),
            hw_flags:     u32_at(52),
            mmio_base:    u64_at(56),
            mmio_len:     u64_at(64),
            dma_pages:    u32_at(72),
            bdf:          u32_at(76),
            irq_count:    u32_at(80),
            irqs:         [b[84], b[85], b[86], b[87]],
            peers_ptr:    u64_at(88),
            peers_len:    u32_at(96),
            installs_ptr:   u64_at(104),
            installs_count: u32_at(112),
            probe_mode:     u32_at(120),
            hw_clock_hz:    u32_at(124),
        }
    }
}

/// Upper bound on the name payload (`name` + NUL-separated peer names). It was 64, which held a
/// name alone; a peer list needs more. Bounded and small (26.6) - the longest real payload is
/// well under half of this.
/// A spawn request's peer list, NUL-joined: every peer at the longest a name may be.
pub const SPAWN_PAYLOAD_MAX: usize = MAX_SEND_PEERS * (PEER_NAME_BYTES + 1);

/// The name's length, if it is one a request may carry: 1..=`PEER_NAME_BYTES`.
pub fn name_len_ok(len: u32) -> Option<usize> {
    let n = len as usize;
    if n == 0 || n > PEER_NAME_BYTES { None } else { Some(n) }
}

/// The name, copied into `buf`, if it is valid UTF-8 of an allowed length. `None` otherwise: a length outside
/// `name_len_ok` (the handler checks first, so this is the second guard, not the first) or bytes that are not
/// UTF-8. The buffer is sized by the same bound `name_len_ok` checks, which is what the panic lacked.
pub fn decode_name<'a>(bytes: &[u8], buf: &'a mut [u8; PEER_NAME_BYTES]) -> Option<&'a str> {
    let n = bytes.len();
    if n == 0 || n > PEER_NAME_BYTES { return None; }
    buf[..n].copy_from_slice(bytes);
    core::str::from_utf8(&buf[..n]).ok()
}

/// Why a peer list was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerRefusal {
    /// Longer than the buffer: `SPAWN_PAYLOAD_MAX` in the kernel.
    TooLong,
    /// Not UTF-8.
    NotUtf8,
    /// More than `MAX_SEND_PEERS` non-empty names.
    TooMany,
}

/// Split a NUL-separated peer list into at most `MAX_SEND_PEERS` names, skipping empty ones. The names borrow
/// `buf`, which the bytes are copied into; a list longer than `buf` is refused. Returns how many names were filled
/// in. The kernel passes a `SPAWN_PAYLOAD_MAX` buffer. The size is a parameter only so the Kani harnesses can run
/// this same code on a small one: on 774 bytes the solver cannot finish `from_utf8`'s loop.
pub fn split_peers<'a, const N: usize>(bytes: &[u8], buf: &'a mut [u8; N],
                                       peers: &mut [&'a str; MAX_SEND_PEERS]) -> Result<usize, PeerRefusal> {
    let n = bytes.len();
    if n > N { return Err(PeerRefusal::TooLong); }
    buf[..n].copy_from_slice(bytes);
    let s = core::str::from_utf8(&buf[..n]).map_err(|_| PeerRefusal::NotUtf8)?;
    // Split on the NUL byte by index, not with `str::split`: a NUL is never inside a multi-byte character, so the
    // names are the same, and the loop is one a model checker can follow (`str::split`'s searcher took the Kani
    // harness past 11 GB on four bytes).
    let mut np = 0usize;
    let mut start = 0usize;
    for i in 0..=n {
        if i < n && s.as_bytes()[i] != 0 { continue; }
        if i > start {
            if np >= MAX_SEND_PEERS { return Err(PeerRefusal::TooMany); }
            peers[np] = &s[start..i];
            np += 1;
        }
        start = i + 1;
    }
    Ok(np)
}

/// The bytes of a capability install entry at most: a length byte, a name, a two-byte slot, and one byte the
/// read has always allowed beside them.
pub const INSTALL_ENTRY_MAX: usize = 2 + PEER_NAME_BYTES + 2;

/// How many bytes to read for `count` install entries (the handler refuses more than `MAX_SEND_PEERS` first).
pub fn installs_read_len(count: usize) -> usize {
    count.saturating_mul(INSTALL_ENTRY_MAX).min(MAX_SEND_PEERS * INSTALL_ENTRY_MAX)
}

/// One install entry as it was encoded: `[label_len][label][slot_lo][slot_hi]`.
#[derive(Clone, Copy)]
pub struct InstallEntry {
    pub name:     [u8; PEER_NAME_BYTES],
    pub name_len: u8,
    pub slot:     usize,
}

/// The entry starting at `*p` in `buf`, advancing `*p` past it, or `None` if it is malformed: no length byte, a
/// label of length 0 or over `PEER_NAME_BYTES`, or an entry running past the end of the buffer.
pub fn next_install(buf: &[u8], p: &mut usize) -> Option<InstallEntry> {
    if *p >= buf.len() { return None; }
    let label_len = buf[*p] as usize;
    *p += 1;
    if label_len == 0 || label_len > PEER_NAME_BYTES || *p + label_len + 2 > buf.len() {
        return None;
    }
    let mut name = [0u8; PEER_NAME_BYTES];
    name[..label_len].copy_from_slice(&buf[*p..*p + label_len]);
    *p += label_len;
    let slot = (buf[*p] as usize) | ((buf[*p + 1] as usize) << 8);
    *p += 2;
    Some(InstallEntry { name, name_len: label_len as u8, slot })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The byte split gives exactly the names `str::split` would, on every string of up to 6 bytes drawn from a
    /// separator, a letter and the two bytes of a two-byte character (4,096 strings of length 6, and every shorter
    /// one), including the ones that are not UTF-8 and the ones with more than `MAX_SEND_PEERS` names.
    #[test]
    fn split_peers_is_str_split() {
        let alphabet = [0u8, b'a', 0xC3, 0xA9];
        for len in 0..=6usize {
            for code in 0..alphabet.len().pow(len as u32) {
                let mut bytes = [0u8; 6];
                let mut c = code;
                for b in bytes.iter_mut().take(len) {
                    *b = alphabet[c % alphabet.len()];
                    c /= alphabet.len();
                }
                let bytes = &bytes[..len];
                let mut buf = [0u8; SPAWN_PAYLOAD_MAX];
                let mut peers: [&str; MAX_SEND_PEERS] = [""; MAX_SEND_PEERS];
                let got = split_peers(bytes, &mut buf, &mut peers);
                let want: Result<Vec<&str>, PeerRefusal> = match core::str::from_utf8(bytes) {
                    Err(_) => Err(PeerRefusal::NotUtf8),
                    Ok(s) => {
                        let v: Vec<&str> = s.split('\0').filter(|p| !p.is_empty()).collect();
                        if v.len() > MAX_SEND_PEERS { Err(PeerRefusal::TooMany) } else { Ok(v) }
                    }
                };
                match (got, want) {
                    (Ok(np), Ok(v)) => assert_eq!(&peers[..np], &v[..], "{:?}", bytes),
                    (g, w) => assert_eq!(g.err(), w.err(), "{:?}", bytes),
                }
            }
        }
        let seven = b"a\0b\0c\0d\0e\0f\0g";
        let mut buf = [0u8; SPAWN_PAYLOAD_MAX];
        let mut peers: [&str; MAX_SEND_PEERS] = [""; MAX_SEND_PEERS];
        assert_eq!(split_peers(seven, &mut buf, &mut peers), Err(PeerRefusal::TooMany));
    }

    /// At the lengths D30 was about: 64 was the old buffer, 65 the first length that overran it, 128 the most
    /// `name_len_ok` admits. Each is admitted and decodes to its length; 129 is refused by both guards.
    #[test]
    fn decode_name_at_the_d30_lengths() {
        let bytes = [b'a'; PEER_NAME_BYTES + 1];
        for n in [1usize, 64, 65, PEER_NAME_BYTES] {
            assert_eq!(name_len_ok(n as u32), Some(n));
            let mut buf = [0u8; PEER_NAME_BYTES];
            assert_eq!(decode_name(&bytes[..n], &mut buf).map(|s| s.len()), Some(n));
        }
        assert_eq!(name_len_ok(PEER_NAME_BYTES as u32 + 1), None);
        let mut buf = [0u8; PEER_NAME_BYTES];
        assert!(decode_name(&bytes, &mut buf).is_none());
    }
}
