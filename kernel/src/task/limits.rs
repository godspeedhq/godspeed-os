// SPDX-License-Identifier: GPL-2.0-only
//! The size limits a spawn request is checked against. A file of their own, and nothing else, so that
//! `tests/kani` can compile the kernel's real values beside `syscall/spawn_request.rs` instead of a copy
//! of them: the name-buffer panic (MISCIS-Lean discovery, section 12, item 1) was these two numbers
//! disagreeing with a buffer sized by hand.

/// Maximum named send peers per service.
/// Send peers a service may be wired with.
///
/// RAISED 4 -> 6 (2026-08-29). The shell legitimately needs five (`fs`, `block-driver`, `time`,
/// `console`, `events`), and at four the fifth was dropped SILENTLY - the contract declared it, the
/// service never got the cap, and the only symptom was a peer that behaved as though it did not exist.
/// The cap itself is right (a fixed array, §26.6); the silence was the bug, and the loud reject below
/// is the other half of this fix.
pub const MAX_SEND_PEERS:  usize = 6;
/// Maximum bytes per name the kernel holds: a task's, a send-peer's in ServiceContextData, a directory entry's.
/// 128 since 2026-10-18 (was 24 for a peer, 32 for a task): an installed package runs under its
/// `publisher/name`, which may be 128 bytes, and a name the kernel cuts short is one nobody can reach.
pub const PEER_NAME_BYTES: usize = 128;
