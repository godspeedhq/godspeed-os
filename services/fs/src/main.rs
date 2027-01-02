// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! `fs` - userspace filesystem service (persistence, v2; §15, docs/persistence.md).
//!
//! **GSFS0008 - checksummed scalable format with extent lists (docs/persistence.md §6.4 +
//! §6.6 + §6.12).** Three on-disk
//! structures for the tree (beside the fixed journal region, a backup superblock at the last LBA, and
//! one extent block per fragmented file): a **superblock**, a **free bitmap** (1 bit/block, read on
//! demand - the only global structure, a free *map* not a file index), and the
//! **directory tree** of **self-describing `file_record` entries** (`{type, name, size,
//! first_block, block_count}` - no inode table, no inode number, no global file cap). The
//! directory tree *is* the index (walk a path from root); the bitmap is the allocation
//! map; reclamation is intrinsic (`delete`/overwrite free bits). Directories **grow**
//! (reallocate a bigger extent when full) so there is no per-directory entry cap either.
//! The only ceiling is the disk. (`fs_index`, the deferred global enumeration cache, is
//! §6.5 - not built; built when a `find`/search need pulls it in.)
//!
//! `fs` is the single owner of the filesystem (§8): it serves one IPC request at a time,
//! so every mutation is serialized - no concurrency to reconcile. All disk I/O goes through
//! `block-driver` over IPC; this service touches no hardware. Raw-tolerant: a bad magic is
//! a loud refusal, never an auto-format (§3.12).

#![no_std]
#![no_main]

use godspeed as gs;
use gs::{Error, ServiceContext};
use gs::cap::AcquireFailure;
use gs::ipc::Message;

mod crc32;
mod install;
mod upgrade;
use crc32::crc32;
mod holds;
use holds::parts;
use holds::{Holds, BLOCK};

// ── On-disk format - MUST match `osdev format_superblock` (persistence.md §6.6/§6.10/§6.15). ──
// GSFS0008: every block self-verifies with a CRC32 - the superblock (CRC @136), each
// directory block (CRC trailer @448), and each **file-data block** (508-byte payload +
// CRC32 @508). Corruption is a loud refusal (§3.12), never silent. The format reserves a
// fixed journal region (Phase-C crash-consistency) so the on-disk geometry is baked once.
//
// **The magic is FROZEN at "GSFS0008" (§6.15, Phase L).** Versioning moved off the magic and onto
// three FEATURE-MASK words so the format can evolve WITHOUT a reformat-only bump: a newer feature
// is a bit in one of the masks, set on disk only when actually used, and the mount policy decides
// what an older build does with a bit it doesn't recognise (see `mount`). The magic answers only
// "is this GSFS?"; the masks answer "what does this disk use?".
const SB_MAGIC: &[u8; 8] = b"GSFS0008";
const SB_VERSION: u32 = 8;
const BITS_PER_BMBLOCK: u64 = (BLOCK as u64) * 8; // 4096 bits per bitmap block

// Superblock feature masks (GSFS0008, §6.15). Three u32 words after the journal geometry, under
// the widened superblock CRC (now @136 over [0..136)). Each bit is a feature the disk USES:
//   compat    - an older build that doesn't know the bit may still mount READ-WRITE (safe to ignore)
//   ro_compat - ... may mount READ-ONLY (reading is safe; writing could corrupt the feature)
//   incompat  - ... must REFUSE to mount (the on-disk structure is fundamentally different)
const FEAT_COMPAT_OFF: usize = 124;    // u32
const FEAT_RO_COMPAT_OFF: usize = 128; // u32
const FEAT_INCOMPAT_OFF: usize = 132;  // u32
const SB_CRC_OFF: usize = 136;         // u32 CRC32 over [0..136) - moved from @124, covers the masks

// Defined feature bits + what THIS build understands. A disk bit outside the KNOWN_* set drives the
// mount policy above. (As features are added post-0008, define a bit here - never a new magic.)
const FEAT_COMPAT_BACKUP_SB: u32 = 0x1; // a backup superblock sits at the last LBA (Phase F)
const FEAT_INCOMPAT_EXTENTS: u32 = 0x1; // some file is fragmented (extent list, Phase I) - needed to read it
const KNOWN_COMPAT: u32 = FEAT_COMPAT_BACKUP_SB;
/// Some file on this volume is SEALED (Phase O). `ro_compat`, deliberately: a build that does not
/// know this bit mounts READ-ONLY (§6.15, Phase L), so it cannot write to a sealed file, cannot
/// unseal one, and cannot allocate over the bit's storage. The one thing it would get wrong is
/// cosmetic - it would report a nonsense SIZE for a sealed entry, because the flag rides the size
/// field's top bit - and it would do that on a mount that cannot change anything.
///
/// Not `incompat`: refusing to mount a whole volume because one file is read-only forever is a
/// punishment out of all proportion to the risk, and read-only is the honest middle the feature-flag
/// policy was built to express.
const FEAT_RO_COMPAT_SEALED: u32 = 0x1;
const KNOWN_RO_COMPAT: u32 = FEAT_RO_COMPAT_SEALED;
const KNOWN_INCOMPAT: u32 = FEAT_INCOMPAT_EXTENTS;

// Extent lists (GSFS0008). A file is normally a single contiguous extent (`ITYPE_FILE`:
// first_block..first_block+block_count is the data - the fast path). When no contiguous run is
// free, the file becomes FRAGMENTED (`ITYPE_FILE_FRAG`): its `first_block` points to a single
// CRC'd **extent block** and `block_count` = 1. The extent block lists the data runs, so a big
// file can be stored across scattered free space. Bounded (§26.6): one extent block, so up to
// EXT_MAX runs - a file fragmented into more pieces than that is refused loudly.
const EXT_N_OFF: usize = 0;        // u32: number of {start,len} extents
const EXT_ENTRIES_OFF: usize = 8;  // {start:u64, len:u64} pairs
const EXT_ENTRY_SIZE: usize = 16;
const EXT_CRC_OFF: usize = 508;    // u32 CRC32 over [0..508)
const EXT_MAX: usize = (EXT_CRC_OFF - EXT_ENTRIES_OFF) / EXT_ENTRY_SIZE; // 31 runs per extent block

// File-data block: 508 bytes of payload + a 4-byte CRC32 trailer @508 (GSFS0008). A file of N
// bytes spans ceil(N/508) data blocks; each carries the CRC of its own payload, verified on
// every read. (Directory blocks use a different split - 448 records + CRC. The superblock carries its
// CRC @136, an extent block and a journal commit record theirs @508; bitmap blocks carry none - the
// bitmap is a derived view `drives check` rebuilds from the tree - and staged journal blocks are
// verified by the commit record's payload CRC.)
const DATA_PAYLOAD: usize = 508;
const DATA_CRC_OFF: usize = DATA_PAYLOAD; // 508 - u32 CRC32 of the 508-byte payload

// file_record entry: 64 bytes. GSFS0008 fits 7 per 512-byte directory block and reserves
// the last 64 bytes as a trailer holding the block's CRC32 (over the 448-byte record
// region). The record layout itself is unchanged from GSFS0003 - names stay 38 bytes.
const REC_SIZE: usize = 64;
const RECS_PER_BLOCK: usize = 7; // 7×64 = 448 bytes of records + a 64-byte CRC trailer

/// Bytes of header on a `LIST_DIR` reply, before the first entry: `[FS_OK, count, more, next:u32]`.
/// Named because nine call sites in the shell used to open with a bare `let mut i = 3usize`, and a
/// wire format whose size is a literal in ten places is a wire format that changes in nine.
const DIR_HDR: usize = 7;
const DIR_REC_REGION: usize = RECS_PER_BLOCK * REC_SIZE; // 448 - CRC covers [0..448)
const DIR_CRC_OFF: usize = DIR_REC_REGION; // 448 - u32 CRC32 of the record region

// ---- TIMESTAMPS (Phase O), in the 60 bytes every directory block already wasted ----
//
// A 64-byte record is FULL: type @0, name_len @1, name[38] @2, size @40, first @48, count @56.
// There is not one spare byte in it, so times could not go there without shrinking `NAME_MAX` or
// doubling the record and halving how many entries a directory block holds.
//
// They did not have to. Seven 64-byte records are 448 bytes and the CRC is a u32 at 448, so a
// 512-byte directory block has carried **60 unused bytes at 452 since the format was written**.
// Two u32 times for each of seven records is 56 of them.
//
// **The placement is what makes this additive rather than a reformat, and it needs no feature bit
// at all.** The record CRC still covers exactly `[0..448)` and still lives at 448, so a build that
// predates times reads the directory perfectly and never looks past the CRC it knows about. The
// times get their OWN CRC, so a build that DOES know them, reading a volume that has none, sees the
// mismatch and reports the times as UNKNOWN rather than inventing 1970 - a wrong date being worse
// than an absent one. The magic stays `GSFS0008` (§6.15): this is not a version, and there is no
// `GSFS0009` on any disk.
//
// u32 epoch seconds: good to 2106, four bytes instead of eight, and the difference is what let both
// times fit beside a CRC. Recorded rather than left to be discovered.
const DIR_TIMES_OFF: usize = 452;      // 7 x (mtime:u32, ctime:u32)
const DIR_TIME_PAIR: usize = 8;
const DIR_TIMES_REGION: usize = RECS_PER_BLOCK * DIR_TIME_PAIR; // 56
const DIR_TIMES_CRC_OFF: usize = DIR_TIMES_OFF + DIR_TIMES_REGION; // 508
const _: () = assert!(DIR_TIMES_CRC_OFF + 4 <= BLOCK,
    "the times region and its CRC must fit inside one block");
const _: () = assert!(DIR_TIMES_OFF >= DIR_CRC_OFF + 4,
    "the times region must start after the record CRC, or it would corrupt what 0008 reads");

/// `time` telling `fs` what the wall clock says: `[FS_CLOCK_PUSH, epoch:i64]`, ONE WAY.
///
/// **`fs` must never ASK for the clock, and this is why it is a push.** Two independent reasons, and
/// either alone would settle it:
///
/// 1. `time` already sends to `fs` (it persists `/system/services/time/floor`). A synchronous call the other way is
///    the mutual-send shape §8.9 forbids, which the kernel will neither detect nor recover.
/// 2. `fs` serves its clients on the very endpoint it would have to await the reply on, so a
///    request/reply wait here could DEQUEUE A CLIENT'S REQUEST and mistake it for the answer. That
///    is not hypothetical - it is `backlog/fixed/31`, one service over, and it cost days.
///
/// A push has neither problem: nothing is awaited, so nothing can be eaten and nothing can block.
/// It arrives with no reply capability, which is what distinguishes it from every real request and
/// is the same shape `net-stack` already uses for `time`'s sync nudge.
const FS_CLOCK_PUSH: u8 = 0xC1;

/// How long a pushed clock reading is carried forward on the monotonic counter before `fs` stops
/// trusting it. `time` pushes far more often than this; the bound exists so that a `time` which has
/// died cannot leave `fs` stamping files from an ever-staler reading forever.
const CLOCK_MAX_AGE_S: i64 = 300;

/// SEALED rides the top bit of a record's 64-bit `size`.
///
/// **The record is full - there was no spare byte, and each obvious candidate was worse.** A high bit
/// in `name_len` makes readers skip the entry (`nl > NAME_MAX`), so a sealed file would VANISH from
/// its own listing. A high bit in `itype` matches neither `ITYPE_FILE` nor `ITYPE_DIR`, so the entry
/// becomes unclassifiable. Growing the record to 128 bytes would halve how many entries a directory
/// block holds, for one bit.
///
/// The size field has room that no file can ever reach: 2^63 bytes is eight exabytes. The cost is
/// that a build which does not know this feature would display a nonsense size - which is why the
/// volume also carries `FEAT_RO_COMPAT_SEALED`, so such a build mounts READ-ONLY and can neither act
/// on that wrong number nor change anything.
///
/// Every read of a size goes through `rec_size`, which masks it off, so the flag cannot leak into
/// arithmetic. That is the whole reason these are functions rather than an inline `& !BIT`.
const REC_SEALED_BIT: u64 = 1 << 63;

/// A time this volume does not record. Displayed as "unknown", never as an epoch date.
const TIME_UNKNOWN: u32 = 0;
const NAME_MAX: usize = 38; // entry: type u8 @0, name_len u8 @1, name[38] @2, size @40, first @48, count @56

// Crash-consistency journal region (GSFS0008 geometry). Fixed size, bounded (§26.6): a
// transaction larger than this is refused loudly, never partially applied.
const JOURNAL_BLOCKS: u64 = 64; // 64 × 512 B = 32 KiB
// One commit/header block + up to TXN_CAP data blocks must fit the journal region.
const TXN_CAP: usize = 56; // max structural blocks one transaction may stage
/// A file whose space is marked in more blocks of the free-space map than this has it marked outside the transaction that
/// names it (`mark_direct`): about 32 MB of a file. Two such files and a folder that grows fit in one transaction, so a
/// smaller file is still made, replaced or deleted in one.
const MAP_STAGED_MAX: u64 = if cfg!(feature = "large-file-test") { 0 } else { 16 };
const JOURNAL_MAGIC: u32 = 0x474A_3034; // "GJ04" - marks a committed transaction
// Commit record: magic @0, n @4, n home LBAs (u64) @8, payload CRC (u32) @8+n*8, and the record's
// own CRC32 over [0..12+n*8) at @508 (`commit_txn`, `recover`).
const COMMIT_CRC_OFF: usize = 508;

// Recursive-delete depth cap (§26.6). Paths are capped well below this by the wire
// `path_len` (u8) and the shell's PATH_MAX (120), so this is a backstop, not the binding
// limit - a too-deep tree is refused loudly rather than risking the service stack.
const MAX_TREE_DEPTH: u32 = 64;

/// Why a write that had to look in a directory first was refused. Under 64 bytes, which is what the shell shows.
const DIR_UNREAD: &str = "the directory could not be read; nothing was changed";
/// How long the `crash-window` build holds the commit-to-checkpoint window open, in seconds.
/// Long enough to reach for a plug and short enough that an accidental arm is not a wedge.
#[cfg(feature = "crash-window")]
const CRASH_WINDOW_SECS: u64 = 10;
const LABEL_MAX: usize = 31; // superblock: label_len u8 @76, label[31] @77

const ITYPE_FREE: u8 = 0;
const ITYPE_FILE: u8 = 1;      // inline single contiguous extent (first_block, block_count)
const ITYPE_DIR: u8 = 2;
const ITYPE_FILE_FRAG: u8 = 3; // fragmented file: first_block → extent block, block_count = 1

// Per-message data chunk: the most file payload bytes that travel in one IPC message - exactly
// 7 data-block payloads, so a streaming WRITE_AT chunk is always whole blocks (no read-modify-
// write) and its byte offset stays block-aligned. NOT a file-size cap (large files cross many
// of these via WRITE_NEW/WRITE_AT/READ_AT). 7×508 + a few header bytes ≤ MAX_PAYLOAD (4096).
// The shell's IO_CHUNK must equal this.
const MAX_FILE_BYTES: usize = 7 * DATA_PAYLOAD; // 3556 - streaming chunk size (7 data blocks)
/// Upper bound on a buffered reply (see `serve`). One IPC message is 4 KiB (CLAUDE.md §8.5), and the
/// largest reply is a streaming read: a 5-byte header plus `MAX_FILE_BYTES`. Sized to the message limit
/// so buffering can never truncate an answer that a direct send would have carried.
const SERVE_REPLY_MAX: usize = 4096;
/// `out_len` sentinel meaning "this arm already sent its own reply, do not send another" - used by the
/// one arm (`OP_OPEN`) whose reply carries a capability and therefore cannot be buffered as bytes.
const REPLY_SENT_DIRECTLY: usize = usize::MAX;

// Block IPC protocol (fs <-> block-driver). MUST match `services/block-driver`. Every request and
// every reply is prefixed by a one-byte correlation tag that the driver echoes (`block_rpc`).
const OP_READ_BLOCK: u8 = 1;
const OP_WRITE_BLOCK: u8 = 2;
const OP_CAPACITY: u8 = 3;
const OP_WRITE_ZEROS: u8 = 4; // [op, lba:u64, count:u64] - zero a run of blocks (fast format)
const OP_FLUSH: u8 = 5;       // [op] - make prior writes durable on the medium (see `block_flush`)
const OP_WRITE_BLOCKS: u8 = 6; // [op, lba:u64, count:u8, count x 512] - a run of consecutive blocks
/// The most blocks one `OP_WRITE_BLOCKS` carries - a streamed chunk's seven (`IO_CHUNK`, 7 x 508) - which
/// keeps the request, 3,595 bytes with its tag, inside one message. `block-driver` refuses more.
const WRITE_RUN_MAX: usize = 7;
/// Read a run: `[op, lba:u64, count:u8]` -> `[status, count x 512]`, 1 to `READ_RUN_MAX` consecutive
/// blocks in one request (`block-driver`'s `OP_READ_BLOCKS`). For the walks that read long stretches:
/// `check`'s pass over the whole free bitmap was 7,634 single-block round trips on a 16 GB stick.
const OP_READ_BLOCKS: u8 = 7;
/// The most blocks one read run answers: tag + status + 7 x 512 is 3,586 bytes, inside one message.
const READ_RUN_MAX: usize = 7;
/// The most blocks one request reads when they come beside the reply (CLAUDE.md 8.5): 32 KiB, what one disk command moves, and the stack it costs here.
const READ_BESIDE: usize = 64;
const BLK_DISC: u8 = 8;
const BLK_DISC_READ: u8 = 9;
const BLK_DISK: u8 = 10;
/// [op, which]: that disk is the one in use, and the only one written to.
const BLK_USE: u8 = 11;
/// Beside the drive's number in a request: it is for the one in use. A driver that started again answers it with `BLK_UNNAMED` until it is told.
const BLK_IN_USE: u8 = 0x80;
const BLK_UNNAMED: u8 = 5;
/// The most disks `block-driver` has (its own `DISKS_MAX`).
const DISKS_MAX: u8 = 8;
const BLK_BUSY: u8 = 4; // on a disc's read: ask again
const BLK_OK: u8 = 0;
const BLK_ERR: u8 = 1;        // the driver's STATUS_ERR - it answered, and said the operation failed
const BLK_LOST: u8 = 3;        // on a flush: writes the USB host had said were done may not be on the disk
const BLK_UNREACHABLE: u8 = 2; // on a flush: the driver answered, but reached no device (its USB host was
                               // silent or had no disk bound) - `backlog/fixed/57`

// fs file API (client <-> fs). `[op, path_len, path, (WriteFile: data | Rename/Move: tail)]`.
const OP_WRITE_FILE: u8 = 10;
const OP_READ_FILE: u8 = 11;
const OP_STAT_FILE: u8 = 12;
const OP_MKDIR: u8 = 13;
const OP_LIST_DIR: u8 = 14;
const OP_RENAME: u8 = 15;
const OP_DELETE: u8 = 16;
const OP_MOVE: u8 = 17;
const OP_MKDIR_P: u8 = 18; // mkdir creating any missing parent directories
const OP_DELETE_TREE: u8 = 19; // delete a file or a WHOLE subtree (recursive)
// drives API.
const OP_DRIVES_INFO: u8 = 20;
const OP_FLASH: u8 = 21;
/// The standard tree a format lays down (`docs/filesystem-layout.md`, L1). These are the only
/// folder names `fs` knows; every folder under them belongs to its owner, who creates it.
const LAYOUT: [&[u8]; 5] = [
    b"/system/services", b"/system/utilities", b"/system/shared", b"/system/scratch", b"/users/default",
];
const OP_LABEL: u8 = 22;
const OP_RESET: u8 = 23;

/// Who is calling `serve_once`: a client's request through the serve loop, or `protocol_selftest`'s
/// walk of every opcode, which must never reach an arm that writes the disk (`backlog/34`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Caller { Client, Probe }

// Large-file streaming (offset-addressed; stateless - each request is self-contained, §8).
// A big file = WRITE_NEW (allocate the whole extent, size it) then a sequence of WRITE_AT
// chunks; read it back with STAT (for the size) + a sequence of READ_AT chunks.
const OP_WRITE_NEW: u8 = 24; // [op, plen, path, total:u64] - create/truncate `path` sized `total`
const OP_WRITE_AT: u8 = 25;  // [op, plen, path, offset:u64, chunk…] - write chunk at byte offset
const OP_READ_AT: u8 = 26;   // [op, plen, path, offset:u64, len:u32] → [FS_OK, n:u32, bytes]
const OP_CHECK: u8 = 27;     // fsck: rebuild bitmap+free from the tree, report CRC failures →
                             // [FS_OK, files:u32, dirs:u32, bad:u32, used:u64, free:u64]
const OP_WRITE_AT_J: u8 = 28; // [op, plen, path, offset:u64, chunk…] - like WRITE_AT but the
                             // chunk's data blocks are JOURNALED (Phase J): the chunk is applied
                             // atomically (crash → fully replayed or fully discarded, never torn).
                             // Bounded to one chunk (≤7 blocks) by the journal; default WRITE_AT
                             // stays direct. Opt-in per write - the caller chooses the guarantee.
const OP_SCRUB: u8 = 29;      // scrub (Phase K): READ-ONLY integrity sweep - walk the tree, verify
                             // every block's CRC, report → [FS_OK, files:u32, dirs:u32, bad:u32,
                             // scanned:u64]. Writes nothing (unlike CHECK, which repairs the bitmap).
/// Seal a file: `[op, plen, path]`. Content frozen permanently - see `Fs::seal`.
const OP_SEAL: u8 = 31;
/// Quiesce for a shutdown (`docs/shutdown.md` 4.3): `[op, 0]` -> `[FS_OK, durable:u8]`; `[op, 0, 1]` ends a quiesce
/// early, for a shutdown cancelled after its tidy-up, -> `[FS_OK]`. Answered after the request in
/// hand (this service serves one at a time), it flushes the device and then refuses every write for
/// `QUIESCE_SECS`, so nothing changes between the flush and the power going off. BOUNDED, so a shutdown that never
/// comes - its caller died between the two - leaves a filesystem that takes writes again by itself.
const OP_QUIESCE: u8 = 32;
/// `[op, 0, flush:u8]` -> `[FS_OK, epoch:u64]`. Has anything this volume accepted been lost? `epoch` changes
/// whenever that may have happened: a driver that held writes failed or was replaced, or `fs` itself was. With
/// `flush` 1 the device is made to finish every write first. A program notes it before it writes a file in
/// chunks and asks again after: the same number means every chunk is on the disk, another means write the file
/// again (`gs::fs::Fs::mark`, `settle`).
const OP_SETTLE: u8 = 33;
/// The disc in a CD or DVD drive, passed on to `block-driver`, which has it beside the disk (`backlog/fixed/272`). `fs` knows nothing of what is on it; it is
/// asked because it is the one service `block-driver` takes requests from. Read only, and answered with no volume mounted.
/// [op, 0] -> [FS_OK, and what `block-driver`'s OP_DISC answers]
const OP_DISC: u8 = 34;
/// [op, 0, which:u32, block:u32] -> [FS_OK, 1, 2048 bytes], or [FS_OK, 0] to ask again
const OP_DISC_READ: u8 = 35;
/// One disk, whatever is on it, and nothing is written to it: what it is (`block-driver`'s `OP_DISK`), and what it holds. Disk 0 is the one in use.
/// [op, 0, which:u8] -> [FS_OK, kind:u8 (0 none there, 1 SATA, 2 USB; and 0x80 when it was pulled out), turns:u16, sectors:u64, model: 40, holds:u8, free:u64 (sectors, all ones is not known),
/// name length:u8, name], the name being the label of a GSFS disk, and what another system's holds.
const OP_DISK: u8 = 36;
/// [op, 0, which:u8]: put that disk in use, which marks it and takes the mark from any other. Nothing else on them is changed.
const OP_USE: u8 = 37;
/// [tag, OP_ON, which:u8, tag, op, ...] - the request after it is for that drive (`gs::fs::request`), which is opened beside the one in use.
const OP_ON: u8 = 38;
/// [op, 0, which:u8] -> [FS_OK, how many:u8, and for each: sectors:u64 (0 is a place in the table that is not on the drive), ours:u8, name length:u8, name]: the
/// parts of a drive in the order of its own table, and nothing is written to it. The name is the label of a GSFS part, and what another system's holds.
const OP_PARTS: u8 = 39;
/// Put the running system on this drive, a piece at a time (`install`): `[40, path length, path, at:u32, version]` -> `[FS_OK, at:u32, written:u32, of:u32]`.
/// Only for a sender that holds `service_control`: whoever can change what the machine starts can do anything on it.
const OP_INSTALL: u8 = 40;
/// [op, 0, which:u8] -> [FS_OK, versions]: the GodspeedOS that a PC starts from that drive, then an end of line and the other one it has; nothing after `FS_OK` when it has none.
const OP_SYSTEM: u8 = 41;
/// Put the system in a release file beside the one that the drive in use has, a piece at a time (`upgrade`): `[42, path length, path, at:u32, older:u8]`, the path
/// of the file, answered as `OP_INSTALL` is. For the same senders.
const OP_UPGRADE: u8 = 42;
/// [op, 0, version]: that one of the two on the drive in use starts from now on. For the same senders.
const OP_CHOOSE: u8 = 43;
/// In a superblock's flags: this is the drive in use. `drives use` puts it there, and formatting does not (`backlog/282`).
const FLAG_IN_USE: u32 = 1;
/// It is to be the one in use from the next start: `drives use` while another is in use. It counts only when the drive in use names this one
/// (`SB_IDS`), since anybody can write it on a stick.
const FLAG_NEXT: u32 = 2;
/// Two numbers of eight bytes after the superblock's sum, with a sum of their own at `SB_IDS_CRC`: which volume this is, and which is to be in use
/// after it. A volume from before they were there has neither, and is given the first when it is next in use (`backlog/fixed/288`).
const SB_IDS: usize = 140;
const SB_IDS_CRC: usize = 156;

/// Which volume a superblock says it is, and which is to follow it. 0 is none.
fn ids_of(sb: &[u8; BLOCK]) -> (u64, u64) {
    if u32_at(sb, SB_IDS_CRC) == crc32(&sb[SB_IDS..SB_IDS_CRC]) { (u64_at(sb, SB_IDS), u64_at(sb, SB_IDS + 8)) } else { (0, 0) }
}

fn put_ids(sb: &mut [u8; BLOCK], id: u64, then: u64) {
    sb[SB_IDS..SB_IDS + 8].copy_from_slice(&id.to_le_bytes());
    sb[SB_IDS + 8..SB_IDS_CRC].copy_from_slice(&then.to_le_bytes());
    let sum = crc32(&sb[SB_IDS..SB_IDS_CRC]).to_le_bytes();
    sb[SB_IDS_CRC..SB_IDS_CRC + 4].copy_from_slice(&sum);
}

/// A number for a volume that has none: the processor's count of ticks, stirred. It is no secret kept with a cipher. It need only differ from every
/// other volume's, and be one that whoever prepares a stick elsewhere does not know.
fn new_id(ctx: &Disk) -> u64 {
    let mut x = gs::driver::wait::ticks(ctx).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ x >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ x >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    (x ^ x >> 31).max(1)
}
/// How long a quiesce refuses writes. The power-off follows within about three seconds (`power` starts its tidy-up
/// three out); ten is the margin, and a cancelled shutdown ends it at once (`[op, 0, 1]`).
const QUIESCE_SECS: i64 = 10;
const OP_OPEN: u8 = 30;       // file-as-capability (§7.10, P2): [op, plen, path, rights:u8] → mint a
                             // delegated resource for the file, reply [FS_OK] + the embedded FILE CAP.
                             // The client then operates the file by INVOKING that cap (no fs name in
                             // hand), the kernel badges the request with the resource id + right.
const FS_OK: u8 = 0;
const FS_ERR: u8 = 1;
/// How much of a failure's REASON rides back with `FS_ERR` (see `send_res!`). Bounded (§26.6):
/// every reason is a `&'static str` in this file, and the longest is well under this.
const FS_ERR_REASON_MAX: usize = 64;

/// Reply `FS_OK`, or `FS_ERR` **with the reason**: `send_res!(send, expr)`.
///
/// `fs` has always known why a mutating op failed - "file is sealed", "no space", "path is a
/// directory" - and has always thrown it away at the reply, sending a bare `FS_ERR`. The client then
/// guessed, and the guess was often wrong in the way that costs the most time: writing to a file you
/// had just sealed answered `write: failed (bad path, or parent missing?)`, sending the operator
/// hunting for a typo in a path that was perfectly correct. A failure that MISDIRECTS is worse than
/// one that says nothing (§26.7, invariant 12), and the reason was already in hand.
///
/// `[FS_ERR, reason bytes...]`, so this is purely additive: byte 0 is unchanged and every existing
/// consumer reads the same answer it always did. The reply closure is passed in because each serve
/// function owns its own.
macro_rules! send_res {
    ($send:expr, $r:expr) => {{
        match $r {
            Ok(()) => $send(&[FS_OK]),
            Err(e) => {
                let mut eb = [0u8; 1 + FS_ERR_REASON_MAX];
                // A path that is not there is FS_NOTFOUND whatever the operation, with the reason
                // still carried: a mutating op answered FS_ERR for it while a read answered
                // FS_NOTFOUND, so a client could not tell "absent" from "refused" (`backlog/fixed/80` V2).
                eb[0] = if walk_miss(e) { FS_NOTFOUND } else { FS_ERR };
                let n = e.len().min(FS_ERR_REASON_MAX);
                eb[1..1 + n].copy_from_slice(&e.as_bytes()[..n]);
                $send(&eb[..1 + n]);
            }
        }
    }};
}
const FS_NOTFOUND: u8 = 2;
const FS_NOFS: u8 = 3;
const FS_UNAVAIL: u8 = 4;   // present-but-unreadable storage: do NOT flash (data may be intact),
                            // distinct from FS_NOFS (a blank/raw disk that SHOULD be flashed to format)
const FS_DENIED: u8 = 5;     // op requires a right the file cap lacks (non-escalation, §7.3) - a
                             // DISTINCT value from FS_UNAVAIL(4): a file-cap client must tell "storage
                             // unavailable" apart from "permission denied" (they never shared a code
                             // path, but a shared value invited a future confusion; audit L2)
const FS_DAMAGED: u8 = 7;    // the file is THERE and a block of it failed its CRC (or could not be read):
                             // damaged, not missing. Answered FS_NOTFOUND until 2026-10-10, so a damaged
                             // file read as an absent one (`backlog/fixed/80` V2)
const FS_FOREIGN: u8 = 6;    // the disk carries someone else's partition table / boot sector. Refused
                             // rather than formatted - see `theirs`. Distinct from FS_ERR so the
                             // client can explain WHY and offer the deliberate override.

/// This service, and the part of the drive that holds its files (`parts`, `backlog/282`). Every block it names is counted from that part's first,
/// so nothing above the requests to `block-driver` knows there is anything else on the drive. A drive made before there were parts, or too small
/// for them, is files from block 0.
pub struct Disk {
    ctx: ServiceContext,
    part: core::cell::Cell<parts::Part>,
    /// Which disk of `block-driver`'s: 0, the one in use, but while another is being looked at (`beside`) or served (`Visit`).
    drive: core::cell::Cell<u8>,
    /// Was `drive` named to `block-driver` as the one in use (`turn_to`)? Nothing is written otherwise.
    named: core::cell::Cell<bool>,
    /// Has this start been settled on a drive, or on none? After that a drive that is marked for the next start is left for it.
    begun: core::cell::Cell<bool>,
    /// Is it another drive than the one in use that requests are for just now (`Visit`)?
    visiting: core::cell::Cell<bool>,
    /// For each drive closed with nothing lost, what `OP_SETTLE` answered for it: said again when it is opened again, or a copy to it would be made anew.
    settled: core::cell::Cell<[Option<u64>; DISKS_MAX as usize]>,
    /// How often `block-driver` has been found to have started again. It forgets every drive it was told of, so one opened before that is opened anew.
    restarts: core::cell::Cell<u32>,
    /// Which volume is the one in use (`ids_of`), to know it by when `block-driver` has started again.
    id: core::cell::Cell<u64>,
    /// Did whoever sent the request in hand hold `service_control`? The kernel's word (CLAUDE.md 14.4).
    controls: core::cell::Cell<bool>,
    /// The system that is being put on a drive.
    install: core::cell::Cell<Option<install::Install>>,
    /// The release that is being put beside one.
    upgrade: core::cell::Cell<Option<upgrade::Upgrade>>,
}

/// Where the requests of one volume go.
#[derive(Clone, Copy)]
struct Place { drive: u8, part: parts::Part, named: bool }

/// A drive that is open beside the one in use, for paths like `1:photos`. There are `VISITS` of them, so that a copy between two such drives opens each once.
/// A request for one more closes the one that was asked for longest ago, and what was open on it is opened again by whoever had it.
struct Visit { vol: Option<Fs>, at: Place, asked: u64, restarts: u32 }
const VISITS: usize = 2;

impl Visit {
    /// Close it, with what was written to it on the medium. What the drive said to that is the answer to nobody here: whoever wrote has asked (`OP_SETTLE`).
    fn close(&mut self, ctx: &Disk) {
        let home = ctx.go(self.at, true);
        if let Some(f) = self.vol.as_mut() {
            f.revoke_all_open(ctx);
            // A `block-driver` that started again knows nothing of this drive, and whether all of it arrived cannot be said.
            let known = self.restarts == ctx.restarts.get();
            if known { let _ = f.durable_or_warn(ctx); }
            let mut all = ctx.settled.get();
            if let Some(s) = all.get_mut(self.at.drive as usize) { *s = (known && !f.io_error_seen.get()).then_some(f.epoch.get()); }
            ctx.settled.set(all);
        }
        self.vol = None;
        ctx.go(home, false);
    }

    /// Turn to drive `n`, open unless it is to be erased. `Ok` is where requests went before, for `Disk::go`. On `Err` they go there again.
    fn open(&mut self, ctx: &Disk, n: u8, erase: bool, home: Option<&Fs>) -> Result<Place, &'static str> {
        if self.vol.as_ref().is_some_and(|f| n != self.at.drive || erase || self.restarts != ctx.restarts.get() || f.io_error_seen.get() || f.replay_owed.get()) { self.close(ctx); }
        let was = ctx.go(Place { drive: n, part: WHOLE, named: false }, true);
        if self.vol.is_some() { ctx.go(self.at, true); return Ok(was); }
        let done = if n >= DISKS_MAX { Err(E_NO_DRIVE) } else { ctx.turn_beside(n) }
            .and_then(|()| if erase { Ok(()) } else { Fs::mount_this(ctx, &mut self.vol) });
        self.at = ctx.place();
        self.restarts = ctx.restarts.get();
        if let Err(e) = done { self.vol = None; ctx.go(was, false); return Err(e); }
        if let (Some(f), Some(h)) = (self.vol.as_mut(), home) {
            f.clock.set(h.clock.get());
            f.quiesced_until = h.quiesced_until;
        }
        if let (Some(f), Some(Some(e))) = (self.vol.as_ref(), ctx.settled.get().get(n as usize)) { f.epoch.set(*e); }
        Ok(was)
    }
}

/// Which drives have a mark, a bit for each.
#[derive(Clone, Copy)]
struct Marks { now: u8, next: u8, unread: u8, ids: [(u64, u64); DISKS_MAX as usize] }

impl Marks {
    /// The drive that is to be in use from this start: the one the drive in use names. With none in use, as when the power went while one took over
    /// from another, any that was may name it.
    fn chosen(&self) -> Option<u8> {
        if self.now.count_ones() > 1 { return None; }
        let mut found = None;
        for m in 0..DISKS_MAX {
            if self.now != 0 && self.now != 1 << m { continue; }
            let then = self.ids[m as usize].1;
            if then == 0 { continue; }
            for n in (0..DISKS_MAX).filter(|&n| n != m && self.next & 1 << n != 0 && self.ids[n as usize].0 == then) {
                if found.replace(n).is_some_and(|was| was != n) { return None; }
            }
        }
        found
    }
}
const _: () = assert!(DISKS_MAX == 8);

/// The whole drive, whatever its size is: `blocks` is only asked of a part.
const WHOLE: parts::Part = parts::Part { first: 0, blocks: 0 };

impl core::ops::Deref for Disk {
    type Target = ServiceContext;
    fn deref(&self) -> &ServiceContext { &self.ctx }
}

impl Disk {
    /// The drive every request is for, as `block-driver` takes it.
    fn which(&self) -> u8 { self.drive.get() | if self.named.get() { BLK_IN_USE } else { 0 } }

    /// Where `count` blocks of the files are, as `block-driver` takes it. `None`, and said, when they are not all in the files' part.
    fn on_drive(&self, lba: u64, count: u64) -> Option<u64> {
        let at = self.part.get().on_drive(self.which(), lba, count);
        if at.is_none() { self.log_fmt(format_args!("fs: block {} is past the end of the drive's files - refused", lba)); }
        at
    }

    /// `f`, with every request for drive `n`, and its blocks counted from its own first. `f` only reads.
    fn beside<T>(&self, n: u8, f: impl FnOnce() -> T) -> T {
        let was = (self.drive.replace(n), self.part.replace(WHOLE), self.named.replace(false));
        let got = f();
        self.drive.set(was.0);
        self.part.set(was.1);
        self.named.set(was.2);
        got
    }

    fn place(&self) -> Place { Place { drive: self.drive.get(), part: self.part.get(), named: self.named.get() } }

    /// Every request from here on goes to `to`, which is another drive than the one in use when `visiting`. Returns where they went.
    fn go(&self, to: Place, visiting: bool) -> Place {
        let was = self.place();
        self.drive.set(to.drive);
        self.part.set(to.part);
        self.named.set(to.named);
        self.visiting.set(visiting);
        was
    }

    /// Every request from here on is for drive `n`, which may be written to beside the one in use.
    fn turn_beside(&self, n: u8) -> Result<(), &'static str> {
        self.drive.set(n);
        self.part.set(WHOLE);
        self.named.set(false);
        // Asking about the first is what makes the driver look for the others, and about this one whether it is still there.
        let _ = block_rpc(self, &[BLK_DISK, 0]);
        match block_rpc(self, &[BLK_DISK, n]) {
            Some(r) if r.body().len() == 52 && r.body()[0] == BLK_OK && r.body()[1] != 0 && r.body()[1] & 0x80 == 0 => {}
            Some(_) => return Err(E_NO_DRIVE),
            None => return Err(E_IO),
        }
        match block_rpc(self, &[BLK_USE, n, 1]) {
            Some(r) if r.body() == [BLK_OK] => { self.named.set(true); Ok(()) }
            _ => Err(E_IO),
        }
    }

    /// Every request from here on is for drive `n`, and it is the one that may be written to. Its blocks are counted from its own first until `look`.
    fn turn_to(&self, n: u8) -> Result<(), &'static str> {
        self.turn_away();
        match block_rpc(self, &[BLK_USE, n]) {
            Some(r) if r.body() == [BLK_OK] => { self.drive.set(n); self.named.set(true); Ok(()) }
            _ => Err(E_IO),
        }
    }

    /// No drive is in use: what is asked from here on is of drive 0, and nothing is written.
    fn turn_away(&self) {
        self.drive.set(0);
        self.part.set(WHOLE);
        self.named.set(false);
    }

    /// `block-driver` started again and was told of no drive, and it may not count them as the last one did. So the mark is looked for where it was
    /// before it is told that this is still the one in use. Requests of its own, since it is asked for in the middle of one.
    #[inline(never)]
    fn name_again(&self) -> bool {
        self.restarts.set(self.restarts.get().wrapping_add(1));
        // Another drive has no mark to know it by. The request fails, and the next one opens it anew.
        if self.visiting.get() { return false; }
        let n = self.drive.get();
        let mut r = [0u8; BLK_CALL_MAX];
        // Asking about the first is what makes the driver look for the others.
        if !matches!(block_exchange(self, &[BLK_DISK, 0], &mut r), Some(k) if k > 1 && r[1] == BLK_OK) { return false; }
        let Some(at) = self.part.get().on_drive(n, 0, 1) else { return false };
        let mut ask = [OP_READ_BLOCK; 9];
        ask[1..].copy_from_slice(&at.to_le_bytes());
        let mut sb = [0u8; BLOCK];
        match block_exchange(self, &ask, &mut r) {
            Some(k) if k == 2 + BLOCK && r[1] == BLK_OK => sb.copy_from_slice(&r[2..2 + BLOCK]),
            _ => return false,
        }
        // The mark alone is on every drive that is in use in some machine.
        let ours = Fs::sb_valid(&sb) && u32_at(&sb, 72) & FLAG_IN_USE != 0 && ids_of(&sb).0 == self.id.get()
            && matches!(block_exchange(self, &[BLK_USE, n], &mut r), Some(k) if k > 1 && r[1] == BLK_OK);
        self.log_fmt(format_args!("fs: block-driver started again, and drive {} {}", n, if ours { "is the one in use still" } else { "is not the one that was in use" }));
        ours
    }

    /// The superblock of drive `n` when it is one of ours, the copy at its end standing in for a bad first one. Nothing is mended. `Err` when it could not be read.
    #[inline(never)]
    fn superblock_of(&self, n: u8) -> Result<Option<[u8; BLOCK]>, ()> {
        self.beside(n, || {
            self.part.set(self.find()?.unwrap_or(WHOLE));
            let first = block_read(self, 0);
            if let Some(b) = first.filter(Fs::sb_valid) { return Ok(Some(b)); }
            if first.is_some_and(|b| holds::by_first_block(&b).is_some()) { return Ok(None); }
            let size = block_capacity(self).ok_or(())?;
            let copy = (size > 1).then(|| block_read(self, size - 1)).flatten().filter(Fs::sb_valid);
            if copy.is_none() && first.is_none() { Err(()) } else { Ok(copy) }
        })
    }

    /// Every drive that is plugged in, by its number. `Err` when the driver did not say which there are.
    fn each(&self, mut f: impl FnMut(u8)) -> Result<(), ()> {
        for n in 0..DISKS_MAX {
            match block_rpc(self, &[BLK_DISK, n]) {
                Some(r) if r.body().len() == 52 && r.body()[0] == BLK_OK => match r.body()[1] { 0 => break, k if k & 0x80 == 0 => f(n), _ => {} },
                _ => return Err(()),
            }
        }
        Ok(())
    }

    /// Which drives have a mark: `FLAG_IN_USE` in the first, `FLAG_NEXT` in the second, a bit for each drive. And whether any could not be read, drive
    /// 0 apart from the others: another that cannot be read keeps nothing waiting, and is looked at again when somebody asks for the list.
    #[inline(never)]
    fn marks(&self) -> Marks {
        let mut m = Marks { now: 0, next: 0, unread: 0, ids: [(0, 0); DISKS_MAX as usize] };
        let asked = self.each(|n| match self.superblock_of(n) {
            Ok(Some(sb)) => {
                if let Some(at) = m.ids.get_mut(n as usize) { *at = ids_of(&sb); }
                if u32_at(&sb, 72) & FLAG_IN_USE != 0 { m.now |= 1 << n; }
                if u32_at(&sb, 72) & FLAG_NEXT != 0 { m.next |= 1 << n; }
            }
            Ok(None) => {}
            Err(()) => m.unread |= 1 << n,
        });
        if asked.is_err() { m.unread |= 1; }
        m
    }

    /// `f`, with blocks counted from the drive's own first.
    fn whole<T>(&self, f: impl FnOnce() -> T) -> T {
        let was = self.part.replace(WHOLE);
        let got = f();
        self.part.set(was);
        got
    }

    /// The part of the drive in the machine that holds the files, `None` when there is no such table, and `Err` when the drive did not say.
    #[inline(never)]
    fn find(&self) -> Result<Option<parts::Part>, ()> {
        let blocks = drive_blocks(self).ok_or(())?;
        let mut unread = false;
        let found = self.whole(|| parts::find(blocks, crc32::crc32_after, |at| { let b = block_read(self, at); unread |= b.is_none(); b }));
        if found.is_none() && unread { return Err(()); }
        Ok(found)
    }

    /// Use the part that holds the files, before a mount.
    fn look(&self) -> Result<(), ()> {
        let part = self.find()?.unwrap_or(WHOLE);
        if part != self.part.replace(part) && part != WHOLE {
            self.log_fmt(format_args!("fs: the drive has a partition table, and its files begin at block {}", part.first));
        }
        Ok(())
    }

    /// What the whole drive holds.
    fn holds(&self) -> Holds {
        match self.find() {
            Ok(Some(_)) => return Holds::Ours,
            Ok(None) => {}
            Err(()) => return Holds::Unread,
        }
        let Some(blocks) = drive_blocks(self) else { return Holds::Unread };
        self.whole(|| holds::holds(blocks, |at| block_read(self, at)))
    }

    /// Divide the drive for a new filesystem, and say how many blocks its files have.
    #[inline(never)]
    fn divide(&self) -> Result<u64, &'static str> {
        let blocks = drive_blocks(self).filter(|&n| n > 0).ok_or("the drive does not answer")?;
        let Some(part) = parts::layout(blocks) else { self.part.set(WHOLE); return Ok(blocks) };
        if !self.table(blocks, false) { return Err("the partition table could not be written"); }
        self.part.set(part);
        self.log_fmt(format_args!("fs: partition table written, and the files begin at block {}", part.first));
        Ok(part.blocks)
    }

    /// Write the drive's partition table, with the system's parts in it or without.
    fn table(&self, blocks: u64, system: bool) -> bool {
        // A name for this drive that differs from other drives': the clock and the processor's count, mixed. Nothing rests on it being secret.
        let mut id = [0u8; 16];
        let (now, count) = (gs::task::epoch_secs_monotonic(self), gs::driver::wait::ticks(self));
        for (i, four) in id.chunks_exact_mut(4).enumerate() {
            let mut from = [i as u8; 25];
            from[..8].copy_from_slice(&now.to_le_bytes());
            from[8..16].copy_from_slice(&count.to_le_bytes());
            from[16..24].copy_from_slice(&blocks.to_le_bytes());
            four.copy_from_slice(&crc32(&from).to_le_bytes());
        }
        id[7] = id[7] & 0x0F | 0x40; // the marks of a name made by chance (RFC 9562, version 4)
        id[8] = id[8] & 0x3F | 0x80;
        self.whole(|| parts::write(blocks, id, system, crc32::crc32_after, |at, b| block_write(self, at, b)))
    }

    /// Take away every mark by which the drive is known to hold files.
    fn wipe(&self) -> bool {
        let z = [0u8; BLOCK];
        let Some(blocks) = drive_blocks(self).filter(|&n| n > 1) else { return false };
        let part = self.part.get();
        // The files' own two first: with the table gone, nothing says where they are.
        (part == WHOLE || block_write(self, 0, &z) && block_write(self, part.blocks - 1, &z))
            && self.whole(|| (part == WHOLE || block_write(self, 1, &z)) && block_write(self, 0, &z) && block_write(self, blocks - 1, &z))
            && { self.part.set(WHOLE); true }
    }
}

/// What the disk holds that is another system's, if it does, so a refusal can say what it is protecting.
///
/// **Why this exists.** On the Raspberry Pi there is exactly ONE storage device, and it is the card the
/// machine boots from: its MBR and FAT boot partition hold the firmware and the kernel image. `fs` sees
/// the whole raw device, so formatting writes the GSFS superblock over LBA 0 - destroying the partition
/// table and leaving a board that cannot boot until the card is re-imaged from another machine. (On x86
/// the OS boots from USB and formats a separate disk, so the question never arose.) A confirmation
/// prompt is not enough protection. So refuse by default and make the override deliberate -
/// loud failure over silent destruction (26.7). A disk that did not answer is refused as well: what it holds is not known.
///
/// `None` when the disk may be erased, and otherwise the status that says why not.
#[inline(never)]
fn theirs(ctx: &Disk, to: &str) -> Option<u8> {
    match ctx.holds() {
        Holds::Theirs(name) => {
            ctx.log_fmt(format_args!("fs: REFUSED to {} - the disk holds {}. On a board that boots from it, it would not boot again. Force to override.", to, name.as_str()));
            Some(FS_FOREIGN)
        }
        Holds::Unread => {
            ctx.log_fmt(format_args!("fs: REFUSED to {} - the disk could not be read, so what it holds is not known. Force to override.", to));
            Some(FS_UNAVAIL)
        }
        Holds::Nothing | Holds::Ours | Holds::Unknown => None,
    }
}

/// `OP_DRIVES_INFO`, where nothing is mounted: what the disk holds in the place of the flags, and its name in the place of the label.
const DISK_BLANK: u8 = 0;
const DISK_THEIRS: u8 = 1;
const DISK_UNKNOWN: u8 = 2;
const DISK_OURS: u8 = 3;
const DISK_UNREAD: u8 = 4;
/// Only in `OP_DISK`: it is the one in use.
const DISK_MOUNTED: u8 = 5;
/// One of ours that is marked as in use and is not: another is marked too, or it cannot be mounted.
const DISK_MARKED: u8 = 6;
/// One of ours that will be in use from the next start.
const DISK_NEXT: u8 = 7;
const _: () = assert!(holds::TEXT <= LABEL_MAX);

// File-cap operations - the FIRST payload byte of a badged `ResourceInvoke` (§7.10). The kernel
// has already validated the cap holds the invoked right; fs enforces that the op needs ≤ that right.
const FOP_READ: u8 = 1;  // [FOP_READ, offset:u64, len:u32]      → [FS_OK, n:u32, bytes]   (needs READ)
const FOP_WRITE: u8 = 2; // [FOP_WRITE, offset:u64, chunk…]      → [FS_OK]                 (needs WRITE)
const FOP_STAT: u8 = 3;  // [FOP_STAT]                           → [FS_OK, size:u64]       (needs READ)
const FOP_CLOSE: u8 = 4; // [FOP_CLOSE]  → [FS_OK]; revoke the resource + free the open-file slot (any holder)

// Capability right bits - MUST match the kernel `Rights` bitfield (§7.4) and the SDK `RIGHT_*`.
const RIGHT_READ: u8 = 1 << 0;
const RIGHT_WRITE: u8 = 1 << 1;
/// Ask for an APPEND-ONLY capability. **A flag in the `fs` OPEN protocol, not a kernel right.**
///
/// The kernel's rights are fixed (`capability/rights.rs`): bits 0-5 are READ, WRITE, SEND, RECV,
/// GRANT and REVOKE. There is no spare bit meaning "append", and taking one would be worse than
/// useless - bit 2 is SEND, so a capability minted with it asks the kernel for something else
/// entirely. (Measured: minting APPEND as `1 << 2` made every invoke fail, including the one that
/// should have succeeded.)
///
/// So append-only is expressed where it belongs: as a property of the RESOURCE, which §7.10 puts in
/// the hands of the service that owns it. `fs` mints an ordinary WRITE capability - the kernel
/// validates it exactly as it validates any other - and records against that `ResourceId` that
/// writes through it may only EXTEND. A holder cannot escape the restriction by any route, because
/// the capability only ever reaches the file through `fs`, and `fs` is what is enforcing it.
///
/// **What the restriction actually is: a HIGH-WATER MARK, not `offset == size`.** The obvious rule -
/// only write at the end of the file - cannot be expressed here, because `write_at` demands
/// block-aligned offsets and `write_new` pre-allocates the whole extent, so a streamed file is its
/// final size from the first moment. `fs` therefore records the furthest offset written through the
/// resource and refuses anything at or below it: writes may only move FORWARD.
///
/// **`recorder` is the shape this is for**, though it does not yet ask for it. It streams a capture
/// file holding full `WRITE` - the authority to go back over and rewrite the very history it is
/// recording - so a capture's integrity rests on `recorder` being well-behaved rather than on what
/// it can do. A capability that cannot write backwards makes the log unrewritable by construction
/// (§7.3: rights narrow and never widen). Exercised today by the shell's `fcap` self-check, which
/// streams exactly as `recorder` does.
///
/// This bit never reaches the kernel: it is masked off before the mint.
const OPEN_APPEND_ONLY: u8 = 1 << 6;

const RIGHT_GRANT: u8 = 1 << 4;

// Open-file table (file-as-capability): maps a delegated `ResourceId` → the file path it names, so
// a badged invoke (which carries only the resource id) resolves to a file. Bounded (§26.6): at most
// MAX_OPEN files open at once; the path is re-walked per op (handles the file being moved/deleted -
// the walk simply fails then). Lives on `Fs` (owned state, not a static - §3.9), reset on mount (an
// fs restart kills all outstanding file caps, §14.3, so the table starts empty).
//
// NOTE - do not naively raise these: `Fs` is a stack local returned by value from `mount`/`format`
// (it already holds the 28 KiB `txn_blk`), so bumping the table to 128 (let alone 256) overflows
// fs's stack and kills it on boot. A bigger table needs `Fs` (or this table) OFF the stack first.
const MAX_OPEN: usize = 64;
const OPEN_PATH_MAX: usize = 112;
/// The longest path `drives check` names, which is the longest the library sends (`gs::fs::PATH_MAX`).
const PATH_MAX: usize = 120;
#[derive(Clone, Copy)]
struct OpenFile {
    rid: u64, // 0 = free slot
    plen: u8,
    /// Writes through this resource may only move FORWARD - see `OPEN_APPEND_ONLY`.
    append_only: bool,
    /// The high-water mark: one byte past the furthest write made through this resource. An
    /// append-only holder may not write below it, which is what makes the log unrewritable.
    write_hwm: u64,
    path: [u8; OPEN_PATH_MAX],
}

/// The superblock fields `persist_super` can actually change. Compared before writing so an
/// operation that alters none of them does no I/O at all - see `persist_super`.
#[derive(Clone, Copy, PartialEq, Eq)]
struct SbFields {
    root_first_block: u64,
    root_block_count: u64,
    free_blocks: u64,
    flags: u32,
    label_len: u8,
    label: [u8; LABEL_MAX],
    ids: (u64, u64),
    feat_compat: u32,
    feat_ro_compat: u32,
    feat_incompat: u32,
}

/// In-memory superblock view. No inode table - the tree lives on disk and is read on
/// demand; the bitmap likewise (this struct holds only geometry + the maintained free
/// count + the root's extent + drive label/flags).
struct Fs {
    total_blocks: u64,
    bitmap_start: u64,
    data_start: u64,
    journal_start: u64,
    journal_blocks: u64,
    root_first_block: u64,
    root_block_count: u64,
    free_blocks: u64,
    flags: u32,
    label: [u8; LABEL_MAX],
    label_len: u8,
    /// Which volume it is, and which is to be in use after it (`ids_of`).
    id: u64,
    then: u64,
    // Feature masks (GSFS0008, §6.15). Preserved across `persist_super`; `feat_incompat` gains
    // FEAT_INCOMPAT_EXTENTS the first time a file fragments. `read_only` is set at mount when the
    // disk carries an unknown `ro_compat` bit (mount degraded rather than refuse), and gates every
    // mutating op in `serve` (loud refusal, never a silent no-op).
    feat_compat: u32,
    feat_ro_compat: u32,
    feat_incompat: u32,
    read_only: bool,
    // Writes are refused until this monotonic second (`OP_QUIESCE`, a shutdown in progress). 0 = never quiesced.
    quiesced_until: i64,
    // Last directory block reported as CRC-failed, so one bad block is reported ONCE per mount
    // instead of once per read. A corrupt root produced 84 identical lines in a single selfcheck,
    // which is the letter of invariant 12 without its purpose: the failure was loud but said
    // nothing about what to do, and the repetition buried the one fact that mattered (they were
    // all the SAME block). Owned state on the struct, not a static - a service holds no global
    // mutable state (§3.9). `u64::MAX` = nothing reported yet.
    last_bad_dir_lba: core::cell::Cell<u64>,
    // Set once the backend has refused a durability request, so the warning is reported one time per
    // mount instead of on every commit. A device that does not implement SYNCHRONIZE CACHE must not
    // brick the filesystem - we cannot make it durable, but we can refuse to pretend otherwise.
    flush_warned: core::cell::Cell<bool>,
    /// What `OP_SETTLE` answers. Starts at the clock's tick count, so no two mounts share a value.
    epoch: core::cell::Cell<u64>,
    /// A chunk was accepted since the last durable flush: a loss is then worth a line in the log.
    chunks_owed: core::cell::Cell<bool>,
    // Set the moment a block operation reports a device I/O error. The driver can REVIVE a dead USB
    // device by resetting its port - which restores availability but discards whatever the device had
    // buffered, because a port reset clears its volatile cache and this device accepts no flush. So an
    // I/O error is not only "that request failed": it marks the point after which this mount's cached
    // geometry and free count may describe a disk that no longer matches. The serve loop re-mounts on
    // the next request rather than trusting them (§14.3 - reacquiring is necessary but not sufficient;
    // everything derived from the previous incarnation must be re-established too).
    io_error_seen: core::cell::Cell<bool>,
    // Set by a read that found the file and could not read a block of it (a CRC failure or an I/O
    // error), cleared by every read that starts. The reply then says FS_DAMAGED rather than
    // FS_NOTFOUND (`backlog/fixed/80` V2). Owned state on the struct, like the two cells above.
    read_damaged: core::cell::Cell<bool>,
    /// Consecutive failed block reads during a tree WALK (check / scrub). Reset by any success.
    ///
    /// A walk that keeps going after a read fails re-asks a device that has stopped answering once
    /// per block, and each of those costs `BLOCK_RPC_SECS` (30 s). Thirty-four blocks is seventeen
    /// minutes of a prompt that looks dead. Bounding the STREAK turns "the device is not answering"
    /// into one answer instead of one answer per block.
    io_fail_streak: core::cell::Cell<u32>,
    /// Read runs of this walk (`check`, `scrub`) that did not arrive whole and were read block by block.
    runs_refused: core::cell::Cell<u32>,
    /// Block operations issued while serving ONE client request. Reset at the top of `serve`, reported
    /// at the bottom. Counts the trips, not the time: the question "is a slow request thousands of
    /// block ops, or a handful of slow ones?" has completely different answers, and a count settles it
    /// without depending on a TSC that is not reliably calibrated on every board.
    blk_ops: core::cell::Cell<u32>,
    /// Raw cycles spent INSIDE those block operations. Paired with the whole-request cycle count it
    /// answers, without needing a calibrated clock, the only question left: is a slow request slow
    /// because the disk round-trip is slow, or because `fs` itself is doing slow work around it? The
    /// RATIO of the two is what matters, and a ratio needs no cycles-per-second - which is why it is
    /// measured this way on a board whose TSC calibration is not trustworthy.
    blk_cycles: core::cell::Cell<u64>,
    /// The cached wall clock: `(epoch_seconds, the monotonic second it was read)`. `Cell` because
    /// stamping happens on `&self` paths, and owned by `Fs` rather than a static (invariant 9).
    /// See `now_epoch` and `CLOCK_MAX_AGE_S`.
    clock: core::cell::Cell<(u32, i64)>,
    /// The last path `walk` resolved and what it found (`WalkCache`): a download writes one file in about
    /// 2,800 chunks, and each walked the path from the root, about three directory reads before seven
    /// data writes (`backlog/93` item 12).
    walk_cache: core::cell::Cell<WalkCache>,
    /// Set when a block operation got no usable ANSWER (desync, truncated reply, driver gone) as
    /// opposed to a refusal from the device. Kept apart from `io_error_seen` because they demand
    /// opposite responses: a device error re-mounts and degrades, a desync must be reported as itself
    /// and RETRIED - re-mounting on it acts on a report the hardware never made, and the re-mount
    /// fails the same way, which is how a healthy volume got degraded mid-write.
    transport_fail_seen: core::cell::Cell<bool>,
    /// The journal holds a committed transaction that is not, or may not be, wholly home. Set when a checkpoint
    /// write fails and when a mount could not finish its recovery. The next commit would write over that record,
    /// and with it the only copy of the blocks still missing, so `commit_txn` refuses while this is set and the
    /// serve loop re-mounts, which replays it, before the next request (backlog/155).
    replay_owed: core::cell::Cell<bool>,
    /// `lost-lookup-test` build: this transaction's second home block is not written.
    #[cfg(feature = "lost-lookup-test")]
    lose_checkpoint: bool,
    /// The mutable superblock fields as last successfully PERSISTED, or `None` if that is unknown
    /// (before the first persist of this mount). Purely a write-avoidance record: the in-memory
    /// fields remain the truth and this is derived from them, never consulted as a source (§26.4).
    /// Set only after a persist that succeeded, so a failed write can never be mistaken for a
    /// superblock already on disk.
    sb_persisted: Option<SbFields>,
    // Crash-consistency journal (Phase C). While `txn_active`, structural writes (directory,
    // bitmap, superblock) are STAGED here - with read-your-writes - instead of going to disk,
    // then committed atomically through the on-disk journal region (`commit_txn`). Data-block
    // writes bypass this and go direct. A staged set larger than `TXN_CAP` is refused loudly.
    txn_active: bool,
    txn_n: usize,
    txn_overflow: bool,
    txn_lba: [u64; TXN_CAP],
    txn_blk: [[u8; BLOCK]; TXN_CAP],
    // Test-only crash injection (set only by the `journal-crash-test` build): halt inside
    // `commit_txn` right after the commit record is durable but before the checkpoint, to
    // simulate a power loss at the worst moment. Always false in production.
    crash_after_commit: bool,
    /// `crash-window` build: this transaction touches a `/cutme…` path, so hold the
    /// commit-to-checkpoint window open. Set by the op dispatch, cleared when the window closes.
    crash_window_armed: bool,
    // Open-file table (file-as-capability, §7.10): delegated ResourceId → file path. `rid == 0`
    // is a free slot. Reset on mount (an fs restart invalidates all outstanding file caps).
    open_files: [OpenFile; MAX_OPEN],
}

/// `Fs` IS A STACK-RESIDENT VALUE, so its size is a stack budget and not an implementation detail.
///
/// It lives in `service_main`'s frame for the life of the service, and the kernel gives each service a
/// 256 KiB user stack (`USER_STACK_PAGES`, kernel/src/task/mod.rs). A field added here is paid for out
/// of the depth available to every call beneath it - and the bill arrives on hardware, as a service
/// that dies at a fixed pc before its first line runs.
///
/// It has been close: under chaos the deepest call reached 233,641 of 262,144 bytes, 89% of the stack
/// with 28 KiB spare, because this structure was being COPIED four times in one frame. The copies are
/// gone (`mount_into` / `format_into`), and this assertion is here so the size itself cannot quietly
/// take the space back. The build-time stack-fit gate in `scripts/arm_build.py` cannot catch it -
/// that bounds `service_main`'s own frame, not the depth of the calls below it.
///
/// Raising this number is a decision about the stack budget, so make it deliberately and with the
/// deepest-call figure in hand (`fs` prints it). The alternative CLAUDE.md 26.6.1 asks for first is to
/// change the representation - stream it, refer to it by span, give it a bounded arena.
const _: () = assert!(
    core::mem::size_of::<Fs>() <= 40 * 1024,
    "Fs exceeds its stack budget - see the note above this assertion before raising it"
);

/// The one path `Fs::walk` last resolved, and its entry.
///
/// **A derived view, and subordinate (26.4, Commandment III):** the directory tree on the disk is the truth,
/// and this is a copy of one lookup in it. It is forgotten at every metadata write (`tb_write`, through which
/// every directory, bitmap and superblock block goes), when a transaction begins or aborts, and with the `Fs`
/// itself at every mount; and it is neither read nor filled while a transaction is open, so a commit finds it
/// empty and it never holds a lookup of staged, uncommitted blocks. A file's data writes (`write_at`) change no directory block, which is
/// why a streamed file keeps its entry from one chunk to the next. A miss is a walk, so the worst a stale entry
/// could do is what these rules exist to rule out; a path longer than `WALK_CACHE_PATH` is never cached.
#[derive(Clone, Copy)]
struct WalkCache {
    len: usize,
    path: [u8; WALK_CACHE_PATH],
    entry: Option<Entry>,
}
const WALK_CACHE_PATH: usize = 256;
impl WalkCache {
    const EMPTY: WalkCache = WalkCache { len: 0, path: [0; WALK_CACHE_PATH], entry: None };
}

/// A decoded `file_record` plus where it lives, so it can be written back. `loc == None`
/// means the root directory (its extent lives in the superblock, it has no parent entry).
#[derive(Clone, Copy)]
struct Entry {
    itype: u8,
    /// Content frozen permanently (`REC_SEALED_BIT`). Carried on the Entry so that EVERY path which
    /// walks to a file - and every write path does - has the answer already, and no write route can
    /// be added later that forgets to ask.
    sealed: bool,
    size: u64,
    first_block: u64,
    block_count: u64,
    loc: Option<Loc>,
}
#[derive(Clone, Copy)]
struct Loc {
    block: u64,
    slot: usize,
}

/// What the walk of `drives check` has counted, and where in the tree it is.
struct CheckWalk {
    files: u32,
    dirs: u32,
    /// Files and directories with a block that could not be read or failed its CRC.
    bad: u32,
    /// Blocks the tree references.
    used: u64,
    /// Entries that share a name with an earlier one in their directory (backlog/fixed/75).
    same_name: u32,
    /// The path of the first of those, for the reply.
    first: [u8; PATH_MAX],
    first_len: usize,
    /// The record followed at each level, so a path can be read back when there is something to name, and
    /// costs the walk nothing when there is not.
    trail: [Loc; MAX_TREE_DEPTH as usize + 1],
}

impl CheckWalk {
    fn new(used: u64) -> Self {
        CheckWalk { files: 0, dirs: 0, bad: 0, used, same_name: 0, first: [0; PATH_MAX], first_len: 0,
                    trail: [Loc { block: 0, slot: 0 }; MAX_TREE_DEPTH as usize + 1] }
    }
    fn first_path(&self) -> &[u8] { &self.first[..self.first_len] }
}

/// `mount` error sentinel: the device itself was unreadable (a block read returned `None`), e.g.
/// a controller left wedged BSY by a `chaos max-carnage` soak. This is RETRYABLE - the
/// block-driver COMRESET (services/block-driver/src/ahci.rs) hard-resets the port so a re-attempt
/// mounts. It is distinct from a bad-magic / blank superblock (a never-formatted disk, which reads
/// fine and is legitimately raw). NEVER invite a reformat after this error: the data is intact and
/// `drives flash` would destroy it (§3.12, data-loss footgun). Matched by value in the retry loop.
const E_IO: &str = "storage unreadable (I/O error)";
const E_NO_DRIVE: &str = "there is no such drive - `drives` lists them";
const E_NONE: &str = "no drive is marked as in use: `drives use <drive>` chooses one";
const E_SEVERAL: &str = "more than one drive is marked as in use: `drives use <drive>` chooses one";

/// Bounded mount/capacity retry (Bug 2 / Commandment VIII's SECOND half - "the truth must include
/// failure"). block-driver's truth is what we wait on, but a wait that can never observe failure is
/// an infinite wait on time in disguise - which is exactly how a wedged disk hung fs forever. So the
/// no-answer retries are CAPPED. A running block-driver self-heals a wedged port (its recover_port
/// COMRESET) well within this, so it only ever fires as a safety floor against a genuinely dead
/// device - after which fs comes up DEGRADED (serving storage-unavailable), never wedged. Bounded
/// (§26.6); each attempt is a real block-driver IPC round-trip, so this is a meaningful interval.
/// A9-6: kept as a BACKSTOP only - the real bound is the clock (`MOUNT_MAX_MS`).
///
/// On its own this was the count-is-not-a-duration bug both sibling files in this stack already had
/// converted: each failed attempt returns almost instantly when the device is absent, so 1000 of them
/// measured how fast the loop spins, not how long the disk got.
const MOUNT_MAX_ATTEMPTS: u32 = 1000;
/// How long mount waits for a device to answer - a REAL duration, the same on any board.
const MOUNT_MAX_MS: u64 = 20_000;
/// Pause between capacity attempts, so the attempt budget spans the clock budget rather than
/// racing it. 1000 attempts * 20 ms > MOUNT_MAX_MS on every board, which is what keeps the CLOCK
/// the binding bound and the attempt count a backstop that never fires.
const MOUNT_RETRY_MS: u64 = 20;

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    let ctx = Disk { ctx, part: core::cell::Cell::new(WHOLE), drive: core::cell::Cell::new(0), named: core::cell::Cell::new(false), begun: core::cell::Cell::new(false), visiting: core::cell::Cell::new(false),
        settled: core::cell::Cell::new([None; DISKS_MAX as usize]), restarts: core::cell::Cell::new(0), id: core::cell::Cell::new(0), controls: core::cell::Cell::new(false), install: core::cell::Cell::new(None), upgrade: core::cell::Cell::new(None) };
    let mut visits = [const { Visit { vol: None, at: Place { drive: 0, part: WHOLE, named: false }, asked: 0, restarts: 0 } }; VISITS];
    let mut asked = 0u64;
    // Name this service in the trace ring. It cannot ask what it is called (identity is not ambient),
    // so a traced service says - see `sdk::trace` for why that costs nothing in trust.
    gs::trace::as_name(&ctx, "fs");
    // block-driver requests carry a correlation tag at byte 0 (`treq[0] = tag`), opcode at byte 1.
    ctx.trace_op_at("block-driver", 1);
    ctx.log("fs: starting");
    guard_selftest(&ctx);
    protocol_selftest(&ctx);

    // Wait on block-driver's TRUTH, never on a clock (Commandment VIII). `block_capacity` returns
    // None only while block-driver is not answering yet - still registering, or our cached cap went
    // stale after its restart (a chaos storm can restart it just before or alongside us). A `Some`
    // is its authoritative reply: a real sector count, or a true 0 = genuinely no disk. block-driver
    // serves requests only AFTER its own init (the AHCI COMRESET + IDENTIFY), so a `Some` reflects a
    // settled controller, never a phantom 0. Reacquire and retry until it answers - within a bound:
    // BOUNDED wait on block-driver's truth (Commandment VIII, and its second half). None means it is
    // still coming up OR our cached cap went stale (a chaos storm can restart it alongside us) OR the
    // reply mis-validated; we reacquire and retry. But we cap the retries: a persistent no-answer is
    // a failure-truth, not an infinite wait. After the bound, come up DEGRADED (capacity 0 -> the
    // mount below fails cleanly and we serve storage-unavailable) instead of spinning forever.
    let mut capacity = {
        let mut got = 0u64;
        // Bounded by the CLOCK, with the attempt count kept only as a runaway backstop (A9-6). Each
        // failed attempt returns almost instantly when the device is absent, so the count alone
        // measured loop speed, not how long the disk was given - it meant a different wait on every
        // board. 20 s is a real duration and covers a stick enumerating behind a hub.
        let started = gs::driver::wait::Since::now(&ctx);
        for attempt in 1..=MOUNT_MAX_ATTEMPTS {
            match block_capacity(&ctx) {
                Some(cap) => { got = cap; break; }
                None => {
                    let _ = gs::cap::reacquire(&ctx, "block-driver");
                    let out_of_time = started.passed(&ctx, gs::driver::wait::Budget::ms(MOUNT_MAX_MS));
                    if out_of_time || attempt == MOUNT_MAX_ATTEMPTS {
                        // SAY WHICH BOUND ENDED THE WAIT. They are not the same fact.
                        //
                        // This printed "within 20s" for both exits, and on the Pi 2 that was a false
                        // statement by three orders of magnitude: `fs: starting` at 10:00:57.063 and
                        // "did not report capacity within 20s" at 10:00:57.110 - FORTY-SEVEN
                        // MILLISECONDS. An operator reads that line, believes the device was given 20
                        // seconds, and concludes the disk is dead.
                        if out_of_time {
                            ctx.log("fs: block-driver did not report capacity within 20s - coming up storage-unavailable (data intact; do NOT run 'drives flash')");
                        } else {
                            ctx.log_fmt(format_args!(
                                "fs: gave up after {} attempts WELL INSIDE the 20s budget - the attempt backstop bound this wait, not the clock (data intact; do NOT run 'drives flash')",
                                attempt));
                        }
                        break;
                    }
                    // SLEEP, do not yield.
                    //
                    // `yield_cpu` does not wait - it hands the core back and leaves this task READY,
                    // so the scheduler returns immediately and the next attempt follows at loop speed.
                    // That is how 1000 attempts finished in 47 ms on ARM: the "backstop" became the
                    // binding constraint and the 20 s clock never got a say, which is the exact
                    // count-is-not-a-duration failure the comment above this loop warns about.
                    //
                    // A real sleep makes the attempt budget TRACK the clock instead of racing it:
                    // 1000 attempts * 20 ms exceeds the 20 s deadline on any board, so the clock binds
                    // everywhere and the count goes back to being what it claims to be - a runaway
                    // backstop that should never fire.
                    gs::task::sleep_ms(&ctx, MOUNT_RETRY_MS);
                }
            }
        }
        got
    };
    ctx.log_fmt(format_args!("fs: disk capacity = {} sectors ({} MiB)", capacity, capacity / 2048));

    // Self-reconciling mount, waiting on TRUTH not time (Commandment VIII). After thousands of
    // mid-command kills the AHCI controller can be left wedged BSY, so a superblock read can fail
    // with a device I/O error (E_IO) though the disk is intact; the block-driver COMRESET
    // (services/block-driver/src/ahci.rs) hard-resets the port the way a cold boot does, so a
    // re-attempt succeeds once the controller settles. On E_IO we reacquire and ask block-driver
    // itself (bounded by `MOUNT_MAX_ATTEMPTS` - see the `None` arm). If it has gone quiet (`block_capacity` None) it is restarting, so we
    // wait on its truth and retry the mount. If it ANSWERS, the read failed AFTER its own COMRESET +
    // retries, so the failure is authoritative - we serve raw, honestly, and NEVER invite a reformat
    // (§3.12, the data is intact). A genuine bad-magic / blank superblock is a legitimately raw
    // (never-formatted) disk and serves raw at once - no spin.
    // Distinguish the two degraded states so the shell can advise correctly: a present-but-unreadable
    // disk (I/O error - data may be intact, do NOT flash) vs a blank/raw disk (flash to format). Set on
    // the I/O-failure break paths below; left false for a genuinely blank disk (the FS_NOFS case).
    let mut storage_unreadable = false;
    // Replies that could not be delivered; owned here so no global state is needed (Commandment VI).
    let mut reply_fails = 0u32;
    // Owned here and threaded, exactly like `reply_fails` above (Commandment VI). Zero-sized unless
    // `lose-reply-test` is built in, so a shipping build cannot lose a reply.
    let mut lose = LoseReply::new();
    // Owned here and threaded exactly like `lose` above (Commandment VI). Zero-sized unless
    // `drop-request-test` is built in, so a shipping build cannot discard a request.
    let mut dropreq = DropRequest::new();
    // ONE `Fs`, DECLARED FIRST AND FILLED IN PLACE.
    //
    // This was an `if/else` EXPRESSION whose else-branch built the volume in a local called `mounted`
    // and yielded it. That is a second 36 KiB `Fs` alive at the same time as this one, for the length
    // of the function - the block's value has to be materialised somewhere before it can become `fs`.
    // Declaring the destination up front and mounting straight into it leaves exactly one.
    let mut fs: Option<Fs> = None;
    // With nothing to mount, how big drive 0 was when that was found: it is not looked for again on every request, but when that changes and when
    // the list is asked for.
    let mut settled: Option<u64> = None;
    if capacity == 0 {
        // No usable disk: block-driver reported 0 capacity after the bounded probe above (a genuinely
        // diskless boot - e.g. a Pi with no USB stick, whose SD card is never storage). There is nothing
        // to mount, and the loop below would probe LBA 0 up to MOUNT_MAX_ATTEMPTS times - each a
        // guaranteed-failing read that logs, a ~1000-line serial flood that drowns the console. "No
        // disk" is an authoritative truth, not an absence of answer (Commandment VIII): come up
        // storage-unavailable at once. Marked unreadable so the serve loop stays armed to re-mount if a
        // disk later appears - and that path re-checks capacity first, so it never re-probes an absent disk.
        storage_unreadable = true;
    } else {
        let mut io_attempts = 0u32;
        // The same CLOCK bound as the capacity wait above, for the same reason (`backlog/fixed/80` V7):
        // `yield_now` returns at once when nothing else is runnable, so 1000 of them measured loop
        // speed, not how long block-driver was given to come back.
        let io_started = gs::driver::wait::Since::now(&ctx);
        loop {
            match Fs::mount_into(&ctx, &mut fs) {
                Ok(()) => {
                    // Borrowed, not moved: the mount wrote straight into `fs`, and reading it
                    // through a reference is what keeps this path free of 36 KiB copies.
                    let Some(f) = fs.as_ref() else { break };
                    ctx.log_fmt(format_args!(
                        "fs: mounted GSFS0008 ({} blocks, bitmap {}..{}, root@{}, {} free)",
                        f.total_blocks, f.bitmap_start, f.data_start, f.root_first_block, f.free_blocks
                    ));
                    // Establish durability AT MOUNT, so the warning (if any) sits in the boot log
                    // beside the mount line. It was previously emitted by the first transaction to
                    // ask, which on a fresh prompt is the shell recording its history - so an
                    // operator's first `dir` answered with two lines about journal ordering before it
                    // answered with the directory. The fact is about the medium, not the command.
                    let _ = f.durable_or_warn(&ctx);
                    break;
                }
                Err(e) if e == E_IO => {
                    let _ = gs::cap::reacquire(&ctx, "block-driver");
                    match block_capacity(&ctx) {
                        // block-driver is not answering: it is restarting. Wait on its truth, retry -
                        // but BOUNDED (Commandment VIII's second half): a persistent I/O failure is a
                        // terminal truth, not an infinite wait. After the bound, come up degraded
                        // (serve storage-unavailable) rather than spinning forever on an unreadable disk.
                        None => {
                            io_attempts += 1;
                            let out_of_time = io_started.passed(&ctx, gs::driver::wait::Budget::ms(MOUNT_MAX_MS));
                            if out_of_time || io_attempts >= MOUNT_MAX_ATTEMPTS {
                                storage_unreadable = true;
                                ctx.log_fmt(format_args!(
                                    "fs: storage unreadable after {} - serving storage-unavailable (data intact; do NOT run 'drives flash', awaiting block-driver recovery)",
                                    if out_of_time { "20 s of mount attempts" } else { "the attempt backstop, inside the 20 s budget" }));
                                break;
                            }
                            gs::task::sleep_ms(&ctx, MOUNT_RETRY_MS);
                        }
                        // block-driver answered yet the read still failed (after its COMRESET + retries):
                        // authoritative. Serve raw, honestly - never invite a data-destroying flash.
                        Some(cap) => {
                            capacity = cap;
                            storage_unreadable = true;
                            ctx.log("fs: storage unreadable (I/O error) - not serving a filesystem; do NOT run 'drives flash' (data is intact, awaiting storage recovery)");
                            break;
                        }
                    }
                }
                Err(e) => {
                    // Nothing marked, or it cannot be mounted - the normal state of a machine nobody has set up.
                    ctx.log_fmt(format_args!("fs: no filesystem ({})", e));
                    settled = drive_blocks(&ctx);
                    break;
                }
            }
        }
    }

    // TEST builds only (`--features selftest`): exercises the tree + reboot survival by
    // WRITING to the disk. Never enabled in production (it would pollute a user's disk).
    #[cfg(feature = "selftest")]
    if let Some(ref mut f) = fs {
        self_test(&ctx, f);
    }

    #[cfg(feature = "journal-crash-test")]
    if let Some(ref mut f) = fs {
        journal_crash_test(&ctx, f);
    }

    #[cfg(feature = "frag-test")]
    if let Some(ref mut f) = fs {
        frag_test(&ctx, f);
    }

    #[cfg(feature = "data-journal-test")]
    if let Some(ref mut f) = fs {
        data_journal_test(&ctx, f);
    }

    // Path C (Phase 4): no self-registration - the kernel name-directory records "fs" at spawn
    // (refreshed on restart), so the shell reacquires us by name via the directory (§14.3).

    // Serve loop: block on the next request - wait on truth (an actual message), never a clock
    // (Commandment VIII). The mount above already self-reconciled on block-driver's truth, so we
    // come up either mounted or on a genuinely raw/unreadable disk; if block-driver restarts at run
    // time, `serve` reacquires it by name and the client retries (§14.3).
    let mut clock_push_seen = false;
    ctx.log("fs: serving file API");
    // PUBLISHED EVERY 32 REQUESTS, not every one. A metric that costs an IPC send per request would
    // double this service's traffic to measure it, and an observer that changes the thing it observes
    // is not an observer (the same rule that keeps a clock read off `trace_emit`). 32 bounds the
    // overhead as a FRACTION of load rather than as a rate, so a busy `fs` publishes often and an idle
    // one costs nothing - and `ctx.metric` is `try_send` with the result discarded, so a full sink
    // cannot slow this loop even at the moment it publishes.
    //
    // The consequence, stated rather than discovered: on a quiet system the numbers lag by up to 31
    // requests, and `events metrics` shows an `age_s` so that lag is visible instead of implied.
    const PUBLISH_EVERY: u64 = 32;
    let mut served = 0u64;
    loop {
        let msg = gs::ipc::recv(&ctx);
        served += 1;
        if served % PUBLISH_EVERY == 0 {
            gs::trace::metric(&ctx, "requests", served);
            gs::trace::metric(&ctx, "blk.outages", PEER_OUTAGES.load(core::sync::atomic::Ordering::Relaxed) as u64);
        }
        // LS1 self-heal: if we came up DEGRADED on a storage I/O error, re-attempt the mount when a
        // request arrives, before serving it. block-driver's AHCI disk detection can transiently miss
        // under a heavy restart-storm (a present disk reads sig=0xffffffff and is declared "no disk")
        // and recover on a later init; without this, fs latched "storage unavailable" forever - even
        // after the disk was back - until a manual `kill fs`. Request-driven, no hidden timer (§26.4);
        // one successful re-mount exits the degraded state and serves this very request normally.
        // `mount` fails fast on a still-down disk (`read_superblock` returns an error, no spin), so a
        // per-request attempt is cheap. Only the I/O-error degraded state re-mounts; a genuinely blank
        // disk (storage_unreadable == false) stays "no filesystem" until `drives flash`.
        // A mount that is UP but has seen an I/O error is re-established before the next request.
        //
        // The self-heal below covers the mount that never came up. This covers the other half, which
        // the USB revival created: the driver can bring a dead device back by resetting its port, so
        // I/O starts working again and `fs` stays `Some(..)` - while the reset has discarded whatever
        // the device had buffered. The cached superblock geometry and free count then describe a disk
        // that may no longer match, and nothing would ever re-read them. Observed as a file written
        // moments before a revival reading back EMPTY afterwards.
        //
        // §14.3 states the rule this implements: reacquiring is necessary but NOT sufficient - every
        // derived thing obtained from the previous incarnation must be re-established too. A dropped
        // mount is exactly that. Cheap: the flag is only ever set by a real device I/O error, so the
        // common path costs one `Cell` read per request.
        if let Some(f) = fs.as_ref() {
            if f.replay_owed.get() || f.io_error_seen.get() {
                ctx.log(if f.replay_owed.get() {
                    "fs: a committed write is not wholly in place - re-mounting before serving, which finishes it from the journal"
                } else { "fs: device I/O error seen - re-mounting before serving (a revival may have discarded buffered writes; cached geometry is not trusted across it)" });
                // A9-3: the caps this state handed out do not survive the state. Revoke before
                // replacing it, so holders get CapRevoked (recoverable) rather than FS_NOTFOUND.
                if let Some(old) = fs.as_mut() { old.revoke_all_open(&ctx); }
                match Fs::mount_into(&ctx, &mut fs) {
                    Ok(()) => {}
                    Err(e) => {
                        // Loud, and DEGRADE rather than serve from state we have just declared stale.
                        ctx.log_fmt(format_args!("fs: re-mount after I/O error FAILED ({}) - degrading", e));
                        // A10-5: `revoke_all_open` ran on the instance we are replacing, before the
                        // mount was attempted, so the caps are already stale here - noted so a reader
                        // does not add a second revoke against a moved-out value.
                        fs = None;
                        storage_unreadable = e == E_IO;
                    }
                }
            }
        }
        // Self-heal whenever there is NO MOUNT, whatever unmounted it.
        //
        // This was `fs.is_none() && storage_unreadable`, and the second condition made the recovery
        // unreachable from the path that most often unmounts: the drives-info handler drops the mount
        // when the device reports no capacity, and it never sets `storage_unreadable`. So a single
        // transient zero unmounted the filesystem permanently - `drives` then showed a non-zero size
        // with mounted false, which prints as "raw - not formatted", and nothing re-mounted it. Only
        // killing fs and block-driver fixed it, because a fresh instance mounts at startup. That is
        // precisely the symptom reported, and the user's own diagnosis pointed here.
        //
        // A dropped mount is a dropped mount. Gating recovery on WHICH code path dropped it means
        // every new drop path silently opts out of healing (§26.7 - a failed recovery must not be
        // quietly skipped; not attempting one is the quietest skip there is).
        if fs.is_none() {
            ctx.turn_away();
            let _ = gs::cap::reacquire(&ctx, "block-driver");
            // Never probe an absent disk: capacity 0 -> block_capacity None, so a cardless boot does
            // not re-flood LBA-0 reads on every request. Only attempt the re-mount once block-driver
            // reports a real capacity again (a disk is back) - this preserves the LS1 self-heal for a
            // present-but-transiently-unreadable disk while suppressing the no-disk flood.
            // A REAL capacity, not merely an answer. `block_capacity` returns `Some(0)` for a
            // driver that answered "no disk" - the comment below meant `None` and the code accepted
            // `Some(0)`, so a diskless machine attempted a mount on every request after all.
            // Nor are drives with nothing to mount looked through again on every request, saying so each time: 134 times in the first minutes beside
            // a Windows disk.
            let p = msg.payload_bytes();
            let asked = p.get(1).is_some_and(|op| op & 0x7F == OP_DISK) && p.get(3) == Some(&0);
            // One that was plugged in again is not read until the driver has been asked what it is.
            if asked { let _ = block_rpc(&ctx, &[BLK_DISK, 0]); }
            let size = drive_blocks(&ctx);
            if size == Some(0) { settled = None; } // one that is plugged in again is looked at
            if size.unwrap_or(0) > 0 && (size != settled || asked) {
                settled = size;
                let got = Fs::mount_into(&ctx, &mut fs);
                if got == Err(E_IO) { settled = None; }
                if got.is_ok() {
                    // `mount_into` has already stored it; read the facts back through a reference.
                    let total = fs.as_ref().map_or(0, |f| f.total_blocks);
                    ctx.log_fmt(format_args!(
                        "fs: storage recovered - re-mounted GSFS0008 ({} blocks, {} free)",
                        total, fs.as_ref().map_or(0, |f| f.free_blocks)
                    ));
                    capacity = total;
                    storage_unreadable = false;   // `mount_into` already stored the volume
                }
            }
        }
        // A delegated-resource badge (§7.10) is set ONLY by the kernel after it validated a real
        // file cap - so its presence means "this is a trusted file-cap invocation", impossible to
        // forge over the ordinary fs send-cap. No badge → a name-addressed request.
        let gs::ipc::Request { msg, reply, controls, badge } = gs::ipc::Request::of(&ctx, msg);
        ctx.controls.set(controls);

        let reply = match reply {
            Some(c) => c,
            None => {
                // NO REPLY CAPABILITY. A real request always carries one, so this is either the
                // clock `time` pushes (see `FS_CLOCK_PUSH`) or something that cannot be answered.
                let pl = msg.payload_bytes();
                if pl.len() >= 9 && pl[0] == FS_CLOCK_PUSH {
                    // SAY IT ONCE. Before this line there was no way to tell "the clock link works"
                    // from "every file is stamped unknown and nobody knows why" - and a file written
                    // before the first push legitimately HAS no date, so an operator needs to know
                    // when the link came up to read a listing correctly.
                    if !clock_push_seen {
                        clock_push_seen = true;
                        ctx.log("fs: wall clock received from `time` - entries written from now on carry a date");
                    }
                    let mut b = [0u8; 8];
                    b.copy_from_slice(&pl[1..9]);
                    for f in fs.iter().chain(visits.iter().filter_map(|v| v.vol.as_ref())) { f.clock_push(&ctx, i64::from_le_bytes(b)); }
                }
                continue;
            }
        };
        // DISCARD BEFORE SERVING, when the injector is built in. Placed here rather than inside
        // `serve` so the operation genuinely never runs - dropping the reply afterwards is what
        // `LoseReply` already does, and the whole point of this one is the other side of the commit.
        {
            let p = msg.payload_bytes();
            // Byte 0 is the correlation tag, byte 1 is the op - the split `serve` makes below.
            let op = if p.len() >= 2 { p[1] } else { 255 };
            if dropreq.discard(&ctx, op) { continue; }
        }
        // A CAPACITY THAT ARRIVES LATE. `capacity` is what block-driver reported when this service
        // mounted, and it was never asked again - so a stick that finishes enumerating AFTER `fs`
        // starts leaves it 0 forever, and `drives flash` then refuses a disk that is present and
        // serving. Measured on riscv64 (`backlog/34`), where the USB stack binds the stick after we
        // are already up:
        //     fs: drives-info - capacity 32768 sectors, mounted false
        //     fs: flash requested (capacity 0 sectors, forced false)
        //     fs: flash REFUSED - block-driver reports 0 capacity
        // Two of our own statements disagreeing four lines apart, because `OP_DRIVES_INFO` re-derives
        // and nothing else does.
        //
        // ONLY WHILE WE BELIEVE THERE IS NO DISK. Once a real capacity is known this costs nothing,
        // and read/write never pay an extra round trip for a question already answered.
        //
        // AND IT IS DONE HERE, AT THE CALLER, NOT INSIDE THE ARMS THAT NEED IT - which is the whole
        // reason this comment is long. `protocol_selftest` walks EVERY opcode 0..=255 through
        // `serve_once`, and 21 is `OP_FLASH`, 149 is `OP_FLASH | 0x80` (forced) and 23 is `OP_RESET`.
        // What stopped that selftest formatting the live disk on every boot was only the `capacity = 0`
        // it passes in. Re-deriving inside those arms overrode the injected zero and the selftest wiped
        // the machine's storage before the prompt appeared - measured, twice per boot, and it took
        // `fs-all` from 25 of 25 to 2 of 25 with no suite ever typing `flash`. Since 2026-12-11
        // `serve_once` refuses those ops outright when `Caller::Probe` calls it (`backlog/34`), so the
        // zero is no longer the only guard; re-deriving inside an arm is still wrong for that reason.
        if capacity == 0 {
            if let Some(n) = block_capacity(&ctx) {
                if n > 0 {
                    ctx.log_fmt(format_args!(
                        "fs: block-driver now reports {} sectors (it reported none at mount) - adopting it", n));
                    capacity = n;
                }
            }
        }
        let p = msg.payload_bytes();
        let op = match p.get(1).map_or(0, |o| o & 0x7F) { OP_ON => p.get(4).map_or(0, |o| o & 0x7F), op => op };
        // `drives use` writes marks to other drives, and a shutdown waits for nobody: neither leaves one open. Nor is one drive ever open twice, when the
        // one in use was away and is back.
        for v in visits.iter_mut().filter(|v| v.vol.is_some()) {
            if badge.is_none() && matches!(op, OP_USE | OP_QUIESCE) || fs.is_some() && v.at.drive == ctx.drive.get() { v.close(&ctx); }
        }
        asked += 1;
        let theirs = badge.and_then(|b| Some((visits.iter_mut().find(|v| v.vol.as_ref().is_some_and(|f| f.open_path(b.0).is_some()))?, b)));
        if let Some((visit, (rid, right))) = theirs {
            visit.asked = asked;
            let home = ctx.go(visit.at, true);
            serve_filecap(&ctx, &mut visit.vol, rid, right, false, p, reply, &mut reply_fails);
            visit.at = ctx.place();
            ctx.go(home, false);
            gs::cap::remove(&ctx, reply);
            continue;
        }
        if let Some((n, p)) = elsewhere(p).filter(|(n, _)| badge.is_none() && !(fs.is_some() && *n == ctx.drive.get())) {
            let at = (0..VISITS).min_by_key(|&i| (visits[i].at.drive != n || visits[i].vol.is_none(), visits[i].vol.is_some(), visits[i].asked)).unwrap_or(0);
            visits[at].asked = asked;
            serve_elsewhere(&ctx, &mut visits[at], fs.as_ref(), n, p, reply, &mut reply_fails, &mut lose);
            gs::cap::remove(&ctx, reply);
            continue;
        }
        // What names the drive in use is an ordinary request.
        let p = if badge.is_none() && p.get(1) == Some(&OP_ON) { p.get(3..).unwrap_or(&[]) } else { p };
        match badge {
            Some((rid, right)) => serve_filecap(&ctx, &mut fs, rid, right, storage_unreadable,
                                                p, reply, &mut reply_fails),
            None => serve(&ctx, &mut fs, capacity, storage_unreadable, p, reply,
                          &mut reply_fails, &mut lose),
        }
        gs::cap::remove(&ctx, reply);
    }
}

#[cfg(feature = "selftest")]
fn self_test(ctx: &Disk, fs: &mut Fs) {
    const GREET: &[u8] = b"/greeting";
    const GREET_DATA: &[u8] = b"hello, persistence!";
    const DIR: &[u8] = b"/etc";
    const NESTED: &[u8] = b"/etc/motd";
    const NESTED_DATA: &[u8] = b"godspeed scalable fs";
    let mut buf = [0u8; MAX_FILE_BYTES];

    // Data-integrity probe: if a host-baked `/probe.bin` exists, read it - exercising the
    // per-data-block CRC (GSFS0008). A corrupt block is refused loudly by `data_read`, so the
    // read fails rather than returning garbage. (Used by `osdev test fs-corrupt` case 3.)
    if let Ok(Some(_)) = fs.walk(ctx, b"/probe.bin") {
        match fs.read_path(ctx, b"/probe.bin", &mut buf).ok().flatten() {
            Some(n) => ctx.log_fmt(format_args!("fs: probe.bin read OK ({} bytes)", n)),
            None    => ctx.log("fs: probe.bin read FAILED (data integrity)"),
        }
    }

    if let Ok(Some(n)) = fs.read_path(ctx, GREET, &mut buf) {
        if &buf[..n] == GREET_DATA {
            ctx.log("fs: persisted file 'greeting' verified across boot");
            if let Ok(Some(m)) = fs.read_path(ctx, NESTED, &mut buf) {
                if &buf[..m] == NESTED_DATA {
                    ctx.log("fs: nested '/etc/motd' verified across boot");
                }
            }
            large_file_check(ctx, fs); // boot 2: verify the big file survived the reboot
            return;
        }
    }
    match fs.mkdir(ctx, DIR) {
        Ok(()) => ctx.log("fs: mkdir /etc OK"),
        Err(e) => ctx.log_fmt(format_args!("fs: mkdir /etc FAILED: {}", e)),
    }
    match fs.write_path(ctx, NESTED, NESTED_DATA) {
        Ok(()) => match fs.read_path(ctx, NESTED, &mut buf) {
            Ok(Some(n)) if &buf[..n] == NESTED_DATA => ctx.log("fs: nested file round-trip OK (/etc/motd)"),
            _ => ctx.log("fs: nested round-trip MISMATCH"),
        },
        Err(e) => ctx.log_fmt(format_args!("fs: nested write FAILED: {}", e)),
    }
    match fs.write_path(ctx, GREET, GREET_DATA) {
        Ok(()) => match fs.read_path(ctx, GREET, &mut buf) {
            Ok(Some(n)) if &buf[..n] == GREET_DATA => ctx.log("fs: file round-trip OK (greeting)"),
            _ => ctx.log("fs: file round-trip MISMATCH"),
        },
        Err(e) => ctx.log_fmt(format_args!("fs: write FAILED: {}", e)),
    }
    large_file_check(ctx, fs); // boot 1: write the big file (and verify the round-trip)
}

/// Large-file round-trip proof (selftest only): a 200 KiB file written/read in streaming
/// chunks via `write_new`/`write_at`/`read_at` - far past the one-message cap. The content
/// is a deterministic pattern generated and verified chunk-by-chunk, so no big buffer is
/// needed anywhere. Creates the file if absent (boot 1), then always verifies (boot 2 proves
/// it survived the reboot).
#[cfg(feature = "selftest")]
fn large_file_check(ctx: &Disk, fs: &mut Fs) {
    const BIG: &[u8] = b"/big.bin";
    const N: u64 = 200 * 1024; // 204800 bytes - ~57 chunks
    let pat = |k: u64| -> u8 { (k.wrapping_mul(131).wrapping_add(7) & 0xFF) as u8 };

    let present = matches!(fs.walk(ctx, BIG), Ok(Some(e)) if e.itype == ITYPE_FILE && e.size == N);
    if !present {
        if fs.write_new(ctx, BIG, N).is_err() { ctx.log("fs: large write_new FAILED"); return; }
        let mut chunk = [0u8; MAX_FILE_BYTES];
        let mut off = 0u64;
        while off < N {
            let len = (MAX_FILE_BYTES as u64).min(N - off) as usize;
            for i in 0..len { chunk[i] = pat(off + i as u64); }
            if fs.write_at(ctx, BIG, off, &chunk[..len], false).is_err() {
                ctx.log("fs: large write_at FAILED"); return;
            }
            off += len as u64;
        }
    }
    let mut buf = [0u8; MAX_FILE_BYTES];
    let mut off = 0u64;
    while off < N {
        let want = (MAX_FILE_BYTES as u64).min(N - off) as usize;
        match fs.read_at(ctx, BIG, off, want, &mut buf).ok().flatten() {
            Some(n) if n == want => {
                for i in 0..n {
                    if buf[i] != pat(off + i as u64) { ctx.log("fs: large-file MISMATCH"); return; }
                }
            }
            _ => { ctx.log("fs: large-file READ FAILED"); return; }
        }
        off += want as u64;
    }
    ctx.log_fmt(format_args!("fs: large-file {} B round-trip OK", N));
}

/// Crash-consistency proof (`journal-crash-test` build only). Two-boot, same binary, same
/// disk: on boot 1 the file is absent, so it writes `/jcrash.txt` through a transaction that
/// **halts right after the commit record is durable but before the checkpoint** (simulated
/// power loss). On boot 2 the file is absent on its home blocks, but `mount`'s recovery
/// replays the committed transaction from the journal - so the file is present with the right
/// bytes, proving the write was atomic and survived the crash.
#[cfg(feature = "journal-crash-test")]
fn journal_crash_test(ctx: &Disk, fs: &mut Fs) {
    const F: &[u8] = b"/jcrash.txt";
    const D: &[u8] = b"journal crash consistency proof";
    let mut buf = [0u8; MAX_FILE_BYTES];
    let found = match fs.read_path(ctx, F, &mut buf) {
        Ok(n) => n,
        Err(e) => {
            ctx.log_fmt(format_args!("fs: jcrash could not be read: {}", e));
            return;
        }
    };
    if let Some(n) = found {
        if &buf[..n] == D {
            ctx.log("fs: jcrash RECOVERED+VERIFIED across simulated crash");
        } else {
            ctx.log("fs: jcrash recovered but DATA MISMATCH");
        }
        return;
    }
    // Boot 1: file absent - write it, arming the crash so commit_txn halts post-commit.
    ctx.log("fs: jcrash boot1 - writing /jcrash.txt, will halt after commit record");
    fs.begin_txn();
    fs.crash_after_commit = true;
    let _ = fs.write_path(ctx, F, D);
    let _ = fs.commit_txn(ctx); // halts inside (armed) - control does not return
    ctx.log("fs: jcrash boot1 did NOT crash (unexpected)");
}

/// Extent-list / fragmentation proof (`frag-test` build only). Two-boot, same binary, same
/// disk. Boot 1: fill the disk with small files, then delete every other one so the only free
/// space left is scattered small gaps - no contiguous run survives. Write `/frag.bin`, a file
/// far bigger than any gap: contiguous allocation must FAIL and the fragmented
/// (`ITYPE_FILE_FRAG`) path engages, storing the data across the gaps via a CRC'd extent block.
/// Verify the read-back exactly. Boot 2: the same `/frag.bin` is re-read across the reboot,
/// proving the extent list persists. The disk is small (set by `osdev test fs-frag`).
#[cfg(feature = "frag-test")]
fn frag_test(ctx: &Disk, fs: &mut Fs) {
    const FRAG: &[u8] = b"/frag.bin";
    const NB: u64 = 20 * DATA_PAYLOAD as u64; // 20 data blocks - far larger than any gap
    let pat = |k: u64| -> u8 { (k.wrapping_mul(151).wrapping_add(13) & 0xFF) as u8 };

    // Boot 2: the proof file already exists - re-verify it survived the reboot.
    if let Ok(Some(e)) = fs.walk(ctx, FRAG) {
        let kind = if e.itype == ITYPE_FILE_FRAG { "FRAGMENTED" } else { "contiguous" };
        ctx.log_fmt(format_args!("fs: [frag] /frag.bin present after reboot ({}, {} B)", kind, e.size));
        if e.itype == ITYPE_FILE_FRAG && frag_verify(ctx, fs, FRAG, NB, pat) {
            ctx.log("fs: [frag] reboot re-read OK");
        } else {
            ctx.log("fs: [frag] reboot re-read FAILED");
        }
        return;
    }

    // Boot 1, step 1: fill the disk with 2-block files until no space remains.
    const FILL_BYTES: usize = 2 * DATA_PAYLOAD;
    let filler = [0xABu8; FILL_BYTES];
    let mut nm = [0u8; 12];
    let mut count = 0u32;
    loop {
        let path = frag_name(&mut nm, count);
        match fs.write_path(ctx, path, &filler) {
            Ok(()) => count += 1,
            Err(_) => break,
        }
        if count >= 4000 { break; } // safety bound (§26.6) - never reached on the test disk
    }
    ctx.log_fmt(format_args!("fs: [frag] filled {} files", count));

    // Step 2: delete every other file → free space becomes scattered ~2-block gaps.
    let mut i = 0u32;
    let mut deleted = 0u32;
    while i < count {
        let path = frag_name(&mut nm, i);
        if fs.delete(ctx, path).is_ok() { deleted += 1; }
        i += 2;
    }
    ctx.log_fmt(format_args!("fs: [frag] deleted {} files ({} free blocks scattered)", deleted, fs.free_blocks));

    // Step 3: write a 20-block file - no contiguous run that big exists, so it MUST fragment.
    if fs.write_new(ctx, FRAG, NB).is_err() { ctx.log("fs: [frag] write_new FAILED"); return; }
    let mut chunk = [0u8; MAX_FILE_BYTES];
    let mut off = 0u64;
    while off < NB {
        let len = (MAX_FILE_BYTES as u64).min(NB - off) as usize;
        for j in 0..len { chunk[j] = pat(off + j as u64); }
        if fs.write_at(ctx, FRAG, off, &chunk[..len], false).is_err() { ctx.log("fs: [frag] write_at FAILED"); return; }
        off += len as u64;
    }
    match fs.walk(ctx, FRAG).ok().flatten() {
        Some(e) if e.itype == ITYPE_FILE_FRAG =>
            ctx.log_fmt(format_args!("fs: [frag] /frag.bin is FRAGMENTED ({} B across an extent list)", e.size)),
        Some(e) =>
            ctx.log_fmt(format_args!("fs: [frag] NOT fragmented (itype {}) - a contiguous run existed", e.itype)),
        None => { ctx.log("fs: [frag] /frag.bin vanished"); return; }
    }
    if frag_verify(ctx, fs, FRAG, NB, pat) {
        ctx.log("fs: [frag] write+read round-trip OK");
    } else {
        ctx.log("fs: [frag] write+read round-trip FAILED");
    }
}

/// Read `n` bytes of `path` in streaming chunks and check the deterministic pattern.
#[cfg(feature = "frag-test")]
fn frag_verify(ctx: &Disk, fs: &Fs, path: &[u8], n: u64, pat: impl Fn(u64) -> u8) -> bool {
    let mut buf = [0u8; MAX_FILE_BYTES];
    let mut off = 0u64;
    while off < n {
        let want = (MAX_FILE_BYTES as u64).min(n - off) as usize;
        match fs.read_at(ctx, path, off, want, &mut buf).ok().flatten() {
            Some(m) if m == want => {
                for j in 0..m { if buf[j] != pat(off + j as u64) { return false; } }
            }
            _ => return false,
        }
        off += want as u64;
    }
    true
}

/// Build the path `/f<n>` into `buf` for the fill/delete loop (frag-test only).
#[cfg(feature = "frag-test")]
fn frag_name(buf: &mut [u8; 12], n: u32) -> &[u8] {
    buf[0] = b'/';
    buf[1] = b'f';
    let mut tmp = [0u8; 10];
    let mut i = tmp.len();
    let mut v = n;
    loop {
        i -= 1;
        tmp[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 { break; }
    }
    let digits = &tmp[i..];
    buf[2..2 + digits.len()].copy_from_slice(digits);
    &buf[..2 + digits.len()]
}

/// Data-journaling proof (`data-journal-test` build only). Two-boot, same binary, same disk.
/// Boot 1: create `/jdata.bin` (its metadata commits, but its data blocks are still **zeros** on
/// disk), then do ONE **journaled** `write_at` (`journal = true`) through a transaction armed to
/// halt right after the commit record is durable but before the checkpoint - so the data blocks
/// live in the journal and were NEVER written to their home LBAs. Boot 2: `mount`'s recovery
/// replays the committed transaction, writing the data home; the file reads back exactly. This is
/// airtight: the home blocks were zeros (a zero block fails the data CRC), so a correct read can
/// only mean the journal supplied the data - proving the chunk was crash-atomic, not torn.
#[cfg(feature = "data-journal-test")]
fn data_journal_test(ctx: &Disk, fs: &mut Fs) {
    const F: &[u8] = b"/jdata.bin";
    const N: u64 = 4 * DATA_PAYLOAD as u64; // 4 data blocks - comfortably within the journal
    let pat = |k: u64| -> u8 { (k.wrapping_mul(193).wrapping_add(29) & 0xFF) as u8 };

    // Boot 2: the file exists - its data must have been recovered from the journal.
    if let Ok(Some(_)) = fs.walk(ctx, F) {
        let mut buf = [0u8; MAX_FILE_BYTES];
        match fs.read_at(ctx, F, 0, N as usize, &mut buf).ok().flatten() {
            Some(n) if n == N as usize && (0..n).all(|j| buf[j] == pat(j as u64)) =>
                ctx.log("fs: jdata RECOVERED+VERIFIED across simulated crash"),
            Some(_) => ctx.log("fs: jdata recovered but DATA MISMATCH"),
            None => ctx.log("fs: jdata read FAILED (data not recovered - home blocks still zero)"),
        }
        return;
    }

    // Boot 1: create the file (metadata commits direct; data blocks remain zero on disk), then a
    // journaled write_at that halts post-commit. The data is staged → journal, not yet home.
    ctx.log("fs: jdata boot1 - journaled write_at, will halt after commit record");
    if fs.write_new(ctx, F, N).is_err() { ctx.log("fs: jdata write_new FAILED"); return; }
    let mut chunk = [0u8; N as usize];
    for j in 0..chunk.len() { chunk[j] = pat(j as u64); }
    fs.begin_txn();
    fs.crash_after_commit = true;
    let _ = fs.write_at(ctx, F, 0, &chunk, true); // stages the data blocks in the txn
    let _ = fs.commit_txn(ctx); // halts inside (armed) - control does not return
    ctx.log("fs: jdata boot1 did NOT crash (unexpected)");
}

/// Dispatch one request and reply through the client's `reply` cap.
/// Is this opcode safe to run TWICE? Only a request that changes nothing may be retried after a device
/// I/O error: a retried read returns the same answer, a retried write could apply the same change twice.
/// The failing operation is the one worth rescuing (it is what the operator just typed), but not at the
/// price of guessing about a mutation whose first attempt may have partly landed. A write that fails
/// still reports the failure and the caller decides - which is the honest split (§26.7).
fn op_is_read_only(op: u8) -> bool {
    matches!(op & 0x7F,
        OP_READ_FILE | OP_STAT_FILE | OP_LIST_DIR | OP_READ_AT | OP_DRIVES_INFO | OP_DISK | OP_PARTS | OP_SYSTEM | OP_SCRUB)
}

/// Serve one request, retrying ONCE through a fresh mount if the attempt hit a device I/O error.
///
/// `fs` already re-mounts when it has seen an I/O error - but it did so at the TOP of the serve loop,
/// which means the request that DISCOVERS the error is always the one that fails, and only the next one
/// benefits. That is exactly the "I have to run `dir` twice" the operator hit after replugging the USB
/// stick: the first `dir` finds the stale mount, dies, and repairs it for the second. §26.7 says a
/// recovery that leaves the triggering operation failed is only half a recovery, so the repair now
/// happens INSIDE the request: attempt, and if the device errored and a re-mount succeeds, attempt again
/// before replying. The caller sees one answer, and for a read-only op that answer is the right one.
///
/// The reply is BUFFERED rather than sent from inside, which is what makes a second attempt possible at
/// all - the first attempt's failure reply must not already be on the wire. Every arm of `serve_once`
/// replies exactly once and returns (there are no loops around `send`), so buffering is faithful.
/// `capacity` here is OPERATIONAL ONLY - bounds-checking block numbers, sizing a format. It is the
/// number this service works WITH; it is never the number it ANSWERS with.
///
/// The distinction is the whole of the `drives` bug: this value is learned at mount and cannot notice
/// a device leaving, so reporting it told the user about storage that was no longer there. Any query
/// that ASKS about the device re-derives from `block-driver` (see `OP_DRIVES_INFO`), because the
/// device is the source and this is a derived view (Commandment III - the source wins).
///
/// If a future query wants a size, it re-derives. It does not read this.
/// Reply to a caller, NON-BLOCKING, and report a reply that could not be delivered.
///
/// **`try_send`, never `send` - §8.9, and it is a deadlock rather than a style preference.** This
/// service sends a request to `block-driver` and then waits for the answer ON ITS OWN ENDPOINT, while
/// that same endpoint keeps receiving client requests. Sixteen of those arrive - a busy shell, or chaos
/// flood-storming a service several thousand times a run - and the queue is full. A reply can then
/// never be enqueued, and with a BLOCKING send neither side can break it: the replier waits for room,
/// this service waits for the reply, and the shell waits behind this service.
///
/// Dropping the reply is recoverable instead: the caller's deadline fires and it retries. That is why
/// every other service in the tree already replies with `try_send`; `fs` and `block-driver` were the
/// two exceptions, and they are the persistence path.
///
/// The drop is REPORTED, not swallowed (§26.7): without this a caller timing out looks like a slow disk
/// rather than an answer its queue had no room for. Rate-limited on the first and every 64th, because a
/// full queue is a burst - a dead caller would otherwise log once per request.
/// Carnage §3.5: swallow the reply to the first destructive op, once.
///
/// **THIS PROVES A GAP THE CARNAGE DOC ALREADY NAMES, RATHER THAN HUNTING FOR ONE.** §3.5 records
/// that "a duplicate request can repeat a destructive operation, and nothing stops it today", and
/// the shell makes it live rather than theoretical: on a timeout it reacquires `fs` and RE-SENDS.
///
/// The protocol cannot deduplicate. The correlation tag matches a reply to a request - the shell
/// deliberately draws a FRESH one for the retry (`next_fs_tag`) so the late original can be told
/// apart - so a retry is indistinguishable from a new request by design, not by oversight.
///
/// The harm needs no second client. A `move` that SUCCEEDS and loses its reply is retried; the
/// second attempt finds nothing at the source and fails, so the user is told an operation failed
/// that actually worked. A wrong outcome reported confidently is exactly what §26.7 forbids.
///
/// State is owned by `service_main` and threaded, like `reply_fails` beside it - Commandment VI
/// refuses a static, and it was right to (`fs-blockchaos` learned that the hard way).
#[cfg(feature = "lose-reply-test")]
pub struct LoseReply { armed: bool }
#[cfg(not(feature = "lose-reply-test"))]
pub struct LoseReply;

impl LoseReply {
    #[cfg(feature = "lose-reply-test")]
    pub fn new() -> Self { LoseReply { armed: true } }
    #[cfg(not(feature = "lose-reply-test"))]
    pub fn new() -> Self { LoseReply }

    /// True if this reply should be swallowed. Fires once, for one op, and never on a shipping build.
    #[cfg(feature = "lose-reply-test")]
    pub fn swallow(&mut self, ctx: &Disk, op: u8) -> bool {
        if !self.armed || op != OP_MOVE { return false; }
        self.armed = false;
        ctx.log("fs: [lose-reply-test] the MOVE completed - dropping its reply so the client retries");
        true
    }
    #[cfg(not(feature = "lose-reply-test"))]
    #[inline(always)]
    pub fn swallow(&mut self, _ctx: &Disk, _op: u8) -> bool { false }
}

/// The OTHER side of a lost reply, and the one `lose-reply-test` cannot reach.
///
/// `LoseReply` drops a reply AFTER the operation committed: the move happened, the client never
/// heard, and re-sending would repeat a destructive op. This drops the REQUEST BEFORE it is served:
/// the move never happened at all, and re-sending would be free.
///
/// **The client cannot tell these apart, and that is the finding rather than a gap.** Both look
/// identical from the caller - a request sent, no reply, a deadline passed. So the shell refuses to
/// retry a mutating op in BOTH cases and says `OUTCOME UNKNOWN`, which is conservative in this one
/// (nothing happened) and correct in the other (something did). What this injector tests is that
/// the conservative answer is still HONEST: the filesystem is consistent, the operator is not told
/// something false, and `dir` settles it.
///
/// Carnage 3.5, second bullet: "client timeouts injected immediately before and after a commit,
/// then retried, with the outcome inspected."
#[cfg(feature = "drop-request-test")]
pub struct DropRequest { armed: bool }
#[cfg(not(feature = "drop-request-test"))]
pub struct DropRequest;

impl DropRequest {
    #[cfg(feature = "drop-request-test")]
    pub fn new() -> Self { DropRequest { armed: true } }
    #[cfg(not(feature = "drop-request-test"))]
    pub fn new() -> Self { DropRequest }

    /// True if this REQUEST should be discarded unserved. Fires once, for one op, and never on a
    /// shipping build - the same shape and the same guarantee as `LoseReply::swallow`.
    #[cfg(feature = "drop-request-test")]
    pub fn discard(&mut self, ctx: &Disk, op: u8) -> bool {
        if !self.armed || op != OP_MOVE { return false; }
        self.armed = false;
        ctx.log("fs: [drop-request-test] discarding a MOVE BEFORE it runs - the client will time out \
                 on an operation that never happened");
        true
    }
    #[cfg(not(feature = "drop-request-test"))]
    #[inline(always)]
    pub fn discard(&mut self, _ctx: &Disk, _op: u8) -> bool { false }
}

/// Counter ticks in `ms` milliseconds, never zero: the unit the cycle accounting below is kept in, and
/// the divisor that turns it back into time. One tick when the counter is uncalibrated.
fn ticks_in_ms(ctx: &Disk, ms: u64) -> u64 {
    match gs::driver::wait::ticks_per_10ms(ctx) {
        0 => 1,
        per_10ms => (per_10ms.saturating_mul(ms) / 10).max(1),
    }
}

fn reply_nonblocking<E>(r: Result<(), E>, ctx: &Disk, fails: &mut u32) {
    if r.is_err() {
        *fails = fails.saturating_add(1);
        if *fails == 1 || *fails % 64 == 0 {
            ctx.log_fmt(format_args!(
                "fs: reply send FAILED x{} (caller is gone, or its queue is full - it will time out)", fails));
        }
    }
}

/// The drive a request names, and the request without that: one in `OP_ON`, and one that erases, which has its drive in itself.
fn elsewhere(p: &[u8]) -> Option<(u8, &[u8])> {
    match (p.get(1)? & 0x7F, p.get(2)) {
        (OP_ON, Some(&n)) => Some((n, p.get(3..)?)),
        (OP_FLASH, Some(&ll)) => Some((*p.get(3 + (ll as usize).min(LABEL_MAX))?, p)),
        (OP_RESET, Some(&n)) => Some((n, p)),
        _ => None,
    }
}

/// Serve a request for drive `n`, which is not the one in use.
#[inline(never)]
fn serve_elsewhere(ctx: &Disk, visit: &mut Visit, home: Option<&Fs>, n: u8, p: &[u8], reply: gs::cap::Cap, reply_fails: &mut u32, lose: &mut LoseReply) {
    let op = p.get(1).map_or(0, |o| o & 0x7F);
    let erase = matches!(op, OP_FLASH | OP_RESET);
    // While the machine is going down nothing is opened that could be written to.
    let opened = if home.is_some_and(|f| f.quiesced_until > gs::task::epoch_secs_monotonic(ctx)) { Err("the machine is shutting down or rebooting") }
        // These are about the machine's drives, not about one.
        else if matches!(op, OP_ON | OP_USE | OP_QUIESCE | OP_DISK | OP_PARTS | OP_SYSTEM | OP_UPGRADE | OP_CHOOSE | OP_DISC | OP_DISC_READ) { Err("not a request for a drive") }
        else { visit.open(ctx, n, erase, home) };
    let was = match opened {
        Ok(was) => was,
        Err(e) => {
            ctx.log_fmt(format_args!("fs: drive {} cannot be opened: {}", n, e));
            let mut out = [0u8; 2 + FS_ERR_REASON_MAX];
            (out[0], out[1]) = (p.first().copied().unwrap_or(0), FS_ERR);
            let k = e.len().min(FS_ERR_REASON_MAX);
            out[2..2 + k].copy_from_slice(&e.as_bytes()[..k]);
            reply_nonblocking(gs::ipc::try_send_to(ctx, reply, &Message::from_bytes(&out[..2 + k])), ctx, reply_fails);
            return;
        }
    };
    let capacity = drive_blocks(ctx).unwrap_or(0);
    serve(ctx, &mut visit.vol, capacity, false, p, reply, reply_fails, lose);
    visit.at = ctx.place();
    ctx.go(was, false);
}

fn serve(ctx: &Disk, vol: &mut Option<Fs>, capacity: u64, unreadable: bool, p: &[u8], reply: gs::cap::Cap,
         reply_fails: &mut u32, lose: &mut LoseReply) {
    // Split the CORRELATION TAG off the front. A name-addressed request carries one byte the client
    // chose, and its reply carries the same byte back, so the client can tell an answer to ITS question
    // from an answer to an earlier one. Everything after it is the request exactly as every opcode arm
    // already expects - the tag is handled here and nowhere else, which is why adding it did not touch a
    // single arm. (Badged file-cap invocations take the other path and are untagged; they are their own
    // request/reply cycle.)
    let (tag, p) = match p.split_first() { Some((t, b)) => (*t, b), None => (0u8, &[][..]) };
    let mut out = [0u8; SERVE_REPLY_MAX];
    out[0] = tag;
    let mut len = 0usize;
    if let Some(f) = vol.as_ref() {
        f.io_error_seen.set(false);
        f.transport_fail_seen.set(false);
        f.blk_ops.set(0);
        f.blk_cycles.set(0);
    }
    let c_start = gs::driver::wait::ticks(ctx);
    serve_once(ctx, vol, capacity, unreadable, p, tag, reply, &mut out[1..], &mut len, Caller::Client);
    #[cfg(feature = "slow-replies")]
    slow_reply(ctx, p.first().copied().unwrap_or(0));

    let errored = vol.as_ref().map_or(false, |f| f.io_error_seen.get());
    // A DESYNC IS NOT A DYING DISK, and must not reach the re-mount path below.
    //
    // The device said nothing - the reply was mis-correlated, truncated or never came. Re-mounting on
    // that acts on a report the hardware never made, and the re-mount's own reads desync the same way,
    // so it fails too and the volume is DEGRADED. That is how a stick formatted this morning ended the
    // session with a CRC-bad block and `drives check` failing on healthy storage.
    //
    // Reported, never swallowed (§26.7) - it is a real failure and the request still fails. What it
    // does not do is convict the disk of it. The caller retries; the next request usually succeeds,
    // which is precisely why the second run of everything always looked fine.
    let desynced = vol.as_ref().map_or(false, |f| f.transport_fail_seen.get());
    if desynced && !errored {
        ctx.log("fs: the block protocol lost step - the DEVICE reported nothing, so the volume is                  left mounted and this request fails; the caller retries");
    }
    if errored && len != REPLY_SENT_DIRECTLY && p.first().map_or(false, |&op| op_is_read_only(op)) {
        ctx.log("fs: device I/O error while serving - re-mounting and retrying this request once");
        // The re-mount builds a fresh state with an empty open-file table, so the caps the old one
        // handed out are revoked first, as at the top of the serve loop (A9-3): otherwise each such
        // event left up to 64 band slots live, and a holder's next use answered "no such file" for a
        // file that exists (backlog/90 D26).
        if let Some(old) = vol.as_mut() { old.revoke_all_open(ctx); }
        let again = if ctx.visiting.get() { ctx.turn_beside(ctx.drive.get()).and_then(|()| Fs::mount_this(ctx, vol)) } else { Fs::mount_into(ctx, vol) };
        match again {
            Ok(()) => {
                len = 0;
                serve_once(ctx, vol, capacity, unreadable, p, tag, reply, &mut out[1..], &mut len, Caller::Client);
            }
            // The retry is best-effort: a re-mount that fails leaves the FIRST attempt's reply in the
            // buffer, so the caller still gets the honest error rather than silence. Said out loud,
            // because a failed recovery is itself a failure and must not look like a plain miss.
            Err(e) => ctx.log_fmt(format_args!("fs: re-mount for retry FAILED ({}) - replying with the original error", e)),
        }
    }
    if len != REPLY_SENT_DIRECTLY {
        // A FAILING reply must be able to say why. `dir` came back as "storage error" after a stick
        // replug with nothing anywhere explaining it - no block-read failure, no re-mount, no I/O error
        // at all - which left the operator (and me) guessing from the outside for several rounds. That is
        // precisely the unexplained failure §26.7 exists to prevent, and the fix is not another sweep of
        // instrumentation: it is that the layer which PRODUCED the answer states what it produced.
        //
        // Only on failure, so a healthy request stays silent.
        if len == 0 || out[1] == FS_ERR {
            ctx.log_fmt(format_args!(
                "fs: request op {} answered {} ({} byte reply){}",
                p.first().copied().unwrap_or(0) & 0x7F,
                if len == 0 { "NOTHING" } else { "FS_ERR" },
                len,
                if errored { " - after a device I/O error" } else { " - no device I/O error was seen" }));
        }
        // An empty reply is not a valid answer in this protocol: the caller reads a short reply as a
        // malformed one and reports something misleading. Never send one - say ERR properly.
        if len == 0 { out[1] = FS_ERR; len = 1; }
        // +1 for the tag at out[0]
        if lose.swallow(ctx, p.first().copied().unwrap_or(0) & 0x7F) { return; }
        reply_nonblocking(gs::ipc::try_send_to(ctx, reply, &Message::from_bytes(&out[..1 + len])), ctx, reply_fails);
    }

    // WHERE THE TIME WENT, for the requests that actually cost something.
    //
    // Reported only when a request took a second or more, so an idle prompt logs nothing and a slow
    // one names itself. The op and the block-op count together answer the question that matters: a
    // request that spent 7 seconds doing FOUR block operations has a slow device or a slow transport,
    // and one that spent 7 seconds doing four THOUSAND has an algorithm walking the disk. Those need
    // opposite fixes, and guessing between them has already cost this cycle several wrong turns.
    //
    // MEASURED IN CYCLES, NOT SECONDS - the seconds version of this line was lying. It compared
    // `epoch_secs_monotonic` at each end, which has one-second resolution, so ANY request that
    // happened to straddle a second boundary reported "took 1s" even if it took a microsecond. That
    // made a fast request indistinguishable from a slow one at exactly the point the difference
    // mattered: after a fix, when the question is whether the remaining "1s" lines are real. The
    // multi-second readings were always sound (you cannot cross seventeen boundaries by accident) -
    // it is the 1s ones that carried no information, and I read meaning into them anyway.
    let all_c = gs::driver::wait::ticks(ctx).saturating_sub(c_start).max(1);
    let per_sec = ticks_in_ms(ctx, 1_000);
    let call_us = all_c.saturating_mul(1_000_000) / per_sec;
    if call_us >= 200_000 {
        let ops = vol.as_ref().map_or(0, |f| f.blk_ops.get());
        let blk_c = vol.as_ref().map_or(0, |f| f.blk_cycles.get());
        ctx.log_fmt(format_args!(
            "fs: op {} took {} us, {} block ops, {}% of it inside them",
            p.first().copied().unwrap_or(0), call_us, ops,
            blk_c.saturating_mul(100) / all_c));
    }
}

/// `slow-replies` (TEST BUILDS ONLY): hold the reply, so `osdev test quit` sees a slow disk in QEMU.
#[cfg(feature = "slow-replies")]
fn slow_reply(ctx: &Disk, op: u8) {
    let long = matches!(op & 0x7F, OP_DELETE_TREE | OP_CHECK | OP_SCRUB | OP_FLASH);
    gs::task::sleep_ms(ctx, if long { 4000 } else { 700 });
}

/// One attempt at a request. Writes its reply into `out`/`out_len` instead of sending it - see `serve`.
///
/// `reply` is still passed through for the ONE arm that cannot be buffered: `OP_OPEN` embeds a freshly
/// minted file capability in its reply, and a capability transfer is not bytes - it moves authority
/// through the kernel (§8.5). That arm sends for itself and sets `out_len` to [`REPLY_SENT_DIRECTLY`]
/// so the caller does not then send a second, empty reply on top of it.
/// `capacity` IS AN INJECTION POINT, NOT JUST A NUMBER - do not re-derive it inside an arm.
///
/// `protocol_selftest` drives this function with every opcode from 0 to 255, and three of those are
/// destructive: 21 `OP_FLASH`, 149 `OP_FLASH | 0x80` (forced) and 23 `OP_RESET`. Two guards keep that
/// walk off the disk. The structural one: a `Caller::Probe` call never reaches those arms (it is
/// refused just below, `backlog/34`). The older one: the `capacity = 0` the selftest passes, which every
/// destructive arm refuses on. An arm that asks `block_capacity()` for itself ignores that zero, and
/// on 2026-09-20 that alone made the selftest format the machine's real disk during boot, taking
/// `fs-all` from 25 of 25 to 2 of 25 with no suite typing `flash`. If an arm needs a fresher capacity,
/// refresh it at the CALLER (see the serve loop), where the selftest is not involved.
fn serve_once(ctx: &Disk, vol: &mut Option<Fs>, capacity: u64, unreadable: bool, p: &[u8],
              tag: u8, reply: gs::cap::Cap, out: &mut [u8], out_len: &mut usize, caller: Caller) {
    // The probe's requests are not an operator's: say nothing per request.
    let quiet = caller == Caller::Probe;
    let mut send = |bytes: &[u8]| {
        let n = bytes.len().min(out.len());
        // TRUNCATION MUST NOT BE SILENT. The clamp is a bounds guard, not a policy: every reply this
        // service builds fits (the largest is a streaming read, 5 + MAX_FILE_BYTES = 3561, against 4095
        // available after the tag), so cutting one short means an arm grew past the buffer and the caller
        // is about to parse a header describing bytes that are not there. Answering a wrong length as if
        // it were right is the silent corruption §26.7 forbids - say it, and still send what we have so
        // the caller is not left hanging as well as wrong.
        if n < bytes.len() {
            ctx.log_fmt(format_args!(
                "fs: REPLY TRUNCATED - {} bytes of {} (buffer is {}); the caller will parse a short reply",
                n, bytes.len(), out.len()));
        }
        out[..n].copy_from_slice(&bytes[..n]);
        *out_len = n;
    };
    // When degraded (no mounted volume), which "no filesystem" code to return: FS_UNAVAIL if the disk
    // is present but unreadable (do NOT flash - data may be intact), else FS_NOFS (blank - flash to format).
    let nofs: u8 = if unreadable { FS_UNAVAIL } else { FS_NOFS };
    if p.is_empty() {
        send(&[FS_ERR]);
        return;
    }

    // Bit 7 of the op byte is the destructive-override flag (`force`), not part of the opcode - so
    // dispatch on the opcode with it masked off. Matching the RAW byte meant a forced flash (op | 0x80)
    // matched no arm at all and fell through to a generic error, so the format never ran and the shell
    // reported "flash FAILED (no disk, or disk too small)" on a perfectly good 15 GB disk. Every opcode
    // is <= 32, so bit 7 is free for this.
    let forced = p[0] & 0x80 != 0;
    // THE PROBE NEVER REACHES A DESTRUCTIVE ARM. Both refuse on the zero capacity the probe passes before
    // they parse anything, so refusing them here loses none of the walk's coverage, and it means no
    // future edit to an arm (a capacity re-derived inside it, as on 2026-09-20) can make the boot-time
    // selftest format or erase the disk. `protocol_selftest` counts these refusals and says so once.
    if caller == Caller::Probe && writes_a_drive(p[0] & 0x7F) {
        send(&[FS_ERR]);
        return;
    }
    // QUIESCED FOR A SHUTDOWN: every write is refused, loudly and with the reason, until the deadline. The
    // flash, label, reset and check arms below write the volume too, so they are refused with the file ops.
    if let Some(f) = vol.as_ref() {
        let op = p[0] & 0x7F;
        let writes = op_is_mutating(op) || writes_a_drive(op) || matches!(op, OP_LABEL | OP_CHECK);
        if writes && f.quiesced_until > gs::task::epoch_secs_monotonic(ctx) {
            ctx.log("fs: write refused - the machine is shutting down or rebooting");
            send_res!(send, Err::<(), &str>("the machine is shutting down or rebooting"));
            return;
        }
    }
    // drives API - INFO/FLASH work on a raw disk; LABEL/RESET as below.
    match p[0] & 0x7F {
        OP_QUIESCE => {
            match vol {
                // Resume: the shutdown this quiesce was for was cancelled, so writes are taken again now rather
                // than refused for the rest of the ten seconds.
                Some(f) if p.get(2) == Some(&1) => {
                    let was = f.quiesced_until > gs::task::epoch_secs_monotonic(ctx);
                    f.quiesced_until = 0;
                    if was { ctx.log("fs: quiesce ended - the shutdown or reboot was cancelled; writes are taken again"); }
                    send(&[FS_OK]);
                }
                Some(f) => {
                    let durable = matches!(f.flush(ctx), FlushOutcome::Durable);
                    f.quiesced_until = gs::task::epoch_secs_monotonic(ctx) + QUIESCE_SECS;
                    ctx.log_fmt(format_args!(
                        "fs: quiesced for a shutdown or reboot - the device {}; writes refused for {} s",
                        if durable { "flushed" } else { "did NOT confirm a flush" }, QUIESCE_SECS));
                    send(&[FS_OK, durable as u8]);
                }
                None => send(&[nofs]),
            }
            return;
        }
        OP_DISC | OP_DISC_READ => {
            disc_request(ctx, p, &mut send);
            return;
        }
        OP_DISK => {
            disk_request(ctx, vol, p.get(2).copied().unwrap_or(0), &mut send);
            return;
        }
        OP_PARTS => {
            parts_request(ctx, p.get(2).copied().unwrap_or(u8::MAX), &mut send);
            return;
        }
        OP_SYSTEM => {
            let n = p.get(2).copied().unwrap_or(u8::MAX);
            match if n < DISKS_MAX { install::on(ctx, n) } else { Err(()) } {
                Ok(has) => {
                    let mut out = [FS_OK; 2 + 2 * 32];
                    let mut n = 1;
                    for v in has.iter().flatten() {
                        if n > 1 { out[n] = b'\n'; n += 1; }
                        let v = v.as_str().as_bytes();
                        out[n..n + v.len()].copy_from_slice(v);
                        n += v.len();
                    }
                    send(&out[..n]);
                }
                Err(()) => send(&[FS_UNAVAIL]),
            }
            return;
        }
        OP_UPGRADE | OP_CHOOSE if !ctx.controls.get() => {
            send_res!(send, Err::<(), &str>("only a program that may control services can change what this machine starts"));
            return;
        }
        OP_CHOOSE => {
            send_res!(send, upgrade::choose(ctx, vol, p.get(2..).unwrap_or(&[])));
            return;
        }
        OP_UPGRADE => {
            let did = match p.get(1).and_then(|&n| p.get(2..)?.split_at_checked(n as usize)) {
                Some((path, &[older])) => {
                    match upgrade::look(ctx, vol, older == 1, path) {
                        Ok(v) => {
                            let v = v.as_str().as_bytes();
                            let mut out = [FS_OK; 33];
                            out[1..][..v.len()].copy_from_slice(v);
                            send(&out[..1 + v.len()]);
                        }
                        Err(e) => send_res!(send, Err::<(), &str>(e)),
                    }
                    return;
                }
                Some((path, &[a, b, c, d, older, ref version @ ..])) => upgrade::step(ctx, vol, u32::from_le_bytes([a, b, c, d]), older == 1, path, version),
                _ => Err("the request is not whole"),
            };
            match did {
                Ok(said) => {
                    let mut out = [FS_OK; 13];
                    for (to, n) in out[1..].chunks_exact_mut(4).zip(said) { to.copy_from_slice(&n.to_le_bytes()); }
                    send(&out);
                }
                Err(e) => {
                    ctx.log_fmt(format_args!("fs: the upgrade was not done: {}", e));
                    send_res!(send, Err::<(), &str>(e));
                }
            }
            return;
        }
        OP_INSTALL => {
            let asked = p.get(1).and_then(|&n| p.get(2 + n as usize..)?.split_first_chunk::<4>());
            let did = match asked {
                _ if !ctx.controls.get() => Err("only a program that may control services can change what this machine starts"),
                None => Err("the request is not whole"),
                Some((at, version)) => install::step(ctx, vol, u32::from_le_bytes(*at), version),
            };
            match did {
                Ok(said) => {
                    let mut out = [FS_OK; 13];
                    for (to, n) in out[1..].chunks_exact_mut(4).zip(said) { to.copy_from_slice(&n.to_le_bytes()); }
                    send(&out);
                }
                Err(e) => {
                    ctx.log_fmt(format_args!("fs: the system was not put on drive {}: {}", ctx.drive.get(), e));
                    send_res!(send, Err::<(), &str>(e));
                }
            }
            return;
        }
        OP_USE => {
            send_res!(send, use_drive(ctx, vol, p.get(2).copied().unwrap_or(u8::MAX)));
            return;
        }
        OP_DRIVES_INFO => {
            // RE-DERIVE the capacity before answering, and drop the mount if the device has gone.
            //
            // `capacity` is what block-driver reported at MOUNT time, and it was served unchanged
            // forever - so `drives` cheerfully reported 15267 MiB for a stick that had been unplugged
            // minutes earlier. The number was true when it was learned and had not been true since.
            //
            // §14.3 is explicit that reacquiring an endpoint is necessary but NOT sufficient: every
            // derived thing must be re-established, and §26.4 adds that a cached view is legitimate
            // only while it reconciles with its source. A mounted volume is derived from a device
            // that is now absent, so it is not a view that needs refreshing - it is a claim that has
            // become false.
            //
            // Asked here rather than continuously: `drives` is the question "what storage is there",
            // so it is the right moment to find out rather than to recite.
            // `Some(0)` and `None` are NOT the same fact, and only one of them justifies unmounting.
            //
            // `Some(0)` is block-driver ANSWERING that there is no medium - authoritative, act on it.
            // `None` is no answer at all: block-driver restarting, an IPC that did not land, a cap
            // gone stale. Treating that as "no disk" would unmount a healthy filesystem over a
            // transient, which is the same single-noisy-read mistake that made the disk flap 72 times
            // earlier today. On no answer we keep what we had and report it unchanged.
            let capacity = match drive_blocks(ctx) {
                Some(0) => {
                    drop_mount(ctx, vol);
                    0
                }
                Some(n) => n,
                None => capacity, // unknown - say what we last knew rather than invent an absence
            };
            // [FS_OK, mounted, capacity:u64, total:u64, used:u64, flags:u8, label_len:u8, label…]
            // Report what this answer is made of. `drives` reporting "no disk" while the boot log shows a
            // mounted 15 GB volume is a contradiction between two of our own statements, and neither side
            // said enough to tell which was wrong. This is the producing side (§26.4 - where the answer
            // came from must be answerable).
            if !quiet {
                ctx.log_fmt(format_args!("fs: drives-info - capacity {} sectors, mounted {}",
                                         capacity, vol.is_some()));
            }
            let mut out = [0u8; 28 + LABEL_MAX];
            out[0] = FS_OK;
            out[2..10].copy_from_slice(&capacity.to_le_bytes());
            if let Some(f) = vol {
                out[1] = 1;
                let used = f.total_blocks.saturating_sub(f.free_blocks);
                out[10..18].copy_from_slice(&f.total_blocks.to_le_bytes());
                out[18..26].copy_from_slice(&used.to_le_bytes());
                out[26] = f.flags as u8;
                let ll = (f.label_len as usize).min(LABEL_MAX);
                out[27] = ll as u8;
                out[28..28 + ll].copy_from_slice(&f.label[..ll]);
                send(&out[..28 + ll]);
            } else {
                let mut name = None;
                out[26] = match if capacity == 0 { Holds::Nothing } else { ctx.holds() } {
                    Holds::Nothing => DISK_BLANK,
                    Holds::Theirs(n) => { name = Some(n); DISK_THEIRS }
                    Holds::Unknown => DISK_UNKNOWN,
                    Holds::Ours => DISK_OURS,
                    Holds::Unread => DISK_UNREAD,
                };
                let name = name.as_ref().map_or("", |n| n.as_str()).as_bytes();
                out[27] = name.len() as u8;
                out[28..28 + name.len()].copy_from_slice(name);
                send(&out[..28 + name.len()]);
            }
            return;
        }
        OP_FLASH => {
            if !quiet {
                ctx.log_fmt(format_args!("fs: flash requested (capacity {} sectors, forced {})", capacity, forced));
            }
            let ll = if p.len() >= 2 { (p[1] as usize).min(LABEL_MAX) } else { 0 };
            if !aim(ctx, p.get(2 + ll)) { send(&[FS_ERR]); return; }
            if capacity == 0 {
                // Named, not silent: this was one of two OP_FLASH paths that replied FS_ERR without a
                // word, so "drives: flash FAILED (no disk, or disk too small)" was the only thing an
                // operator saw - on hardware that was actively misleading (§26.7).
                if !quiet {
                    ctx.log("fs: flash REFUSED - block-driver reports 0 capacity (no disk, or the driver is mid-revival). Retry once storage settles.");
                }
                send(&[FS_ERR]);
                return;
            }
            // Refuse to overwrite someone else's disk unless the caller explicitly forced it. On a
            // single-storage board (the Pi) this disk is also the boot medium - see `theirs`.
            // The force flag rides in the op byte's high bit so the wire format is unchanged.
            if !forced {
                if let Some(status) = theirs(ctx, "format") {
                    send(&[status]);
                    return;
                }
            }
            let label = &p[2..2 + ll];
            // Formatting replaces the volume, so what the old one handed out goes first (A10-5's
            // OP_FLASH site, which the revokes at the other three missed; backlog/90 D26).
            if let Some(old) = vol.as_mut() { old.revoke_all_open(ctx); }
            // The drive in use stays so, and any other is only formatted: `drives use` is what chooses.
            let flags = vol.as_ref().map_or(0, |f| f.flags & FLAG_IN_USE);
            match Fs::format_into(ctx, label, flags, vol) {
                Ok(()) => {
                    // A fresh disk carries the standard tree (`docs/filesystem-layout.md`, L1): the
                    // only folder names `fs` knows. A disk that formatted but could not take the
                    // tree is reported as a failed flash, never as an ordinary empty one (26.7).
                    let laid = match vol.as_mut() {
                        Some(fs) => fs.make_layout(ctx),
                        None => Err("formatted volume missing"),
                    };
                    if flags == 0 { *vol = None; }
                    match laid {
                        Ok(()) => send(&[FS_OK]),
                        Err(why) => {
                            ctx.log_fmt(format_args!("fs: format FAILED - the standard folders: {}", why));
                            send(&[FS_ERR]);
                        }
                    }
                }
                Err(why) => {
                    // `format` names the exact step that failed ("backup superblock write failed",
                    // "bitmap init failed", ...). Discarding it left the operator with the shell's
                    // generic "flash FAILED (no disk, or disk too small)" - which on a 15 GB disk is
                    // actively misleading. Report the reason (§26.7: a failure is never swallowed).
                    ctx.log_fmt(format_args!("fs: format FAILED - {} (capacity {} sectors)", why, capacity));
                    send(&[FS_ERR]);
                }
            }
            return;
        }
        OP_LABEL => {
            let ll = if p.len() >= 2 { (p[1] as usize).min(LABEL_MAX) } else { 0 };
            let label = if p.len() >= 2 + ll { &p[2..2 + ll] } else { &[][..] };
            match vol {
                Some(f) if f.read_only => {
                    ctx.log("fs: label refused - filesystem mounted READ-ONLY (unsupported ro_compat feature)");
                    send(&[FS_ERR]);
                }
                Some(f) => {
                    f.begin_txn();
                    let r = f.relabel(ctx, label);
                    send_res!(send, f.end_txn(ctx, r));
                }
                None => send(&[nofs]),
            }
            return;
        }
        OP_RESET => {
            // Wipe BOTH superblock copies (primary @0 and backup @capacity-1), else mount would
            // "recover" the just-reset filesystem from the surviving backup.
            if !aim(ctx, p.get(1)) || capacity == 0 { send(&[FS_ERR]); }
            else {
                // Same protection as OP_FLASH: reset zeroes block 0, which on a foreign disk is the
                // partition table / boot sector. Refuse unless explicitly forced.
                if let Some(status) = if forced { None } else { theirs(ctx, "reset") } {
                    send(&[status]);
                    return;
                }
                if ctx.wipe() {
                    // A10-5: the strongest case of the three - the disk has just been ERASED, so every
                    // outstanding file cap names something that no longer exists anywhere.
                    if let Some(f) = vol.as_mut() { f.revoke_all_open(ctx); }
                    *vol = None;
                    send(&[FS_OK]);
                } else { send(&[FS_ERR]); }
            }
            return;
        }
        OP_CHECK => {
            // fsck: self-managed (not one transaction - rewrites the whole bitmap; idempotent).
            match vol {
                Some(f) if f.read_only => {
                    ctx.log("fs: check refused - filesystem mounted READ-ONLY (fsck writes the bitmap)");
                    send(&[FS_ERR]);
                }
                Some(f) => match f.check(ctx) {
                    Ok((w, stored_before)) => {
                        // The u64 at 29 is what the SUPERBLOCK said before the rebuild, so a client can report
                        // that a repair was needed rather than only its result. After it: how many entries share
                        // a name already used in their folder, and the path of the first of them.
                        let CheckWalk { files, dirs, bad, used, same_name, .. } = w;
                        let first = w.first_path();
                        let mut out = [0u8; 42 + PATH_MAX];
                        out[0] = FS_OK;
                        out[1..5].copy_from_slice(&files.to_le_bytes());
                        out[5..9].copy_from_slice(&dirs.to_le_bytes());
                        out[9..13].copy_from_slice(&bad.to_le_bytes());
                        out[13..21].copy_from_slice(&used.to_le_bytes());
                        out[21..29].copy_from_slice(&f.free_blocks.to_le_bytes());
                        out[29..37].copy_from_slice(&stored_before.to_le_bytes());
                        out[37..41].copy_from_slice(&same_name.to_le_bytes());
                        out[41] = first.len() as u8;
                        out[42..42 + first.len()].copy_from_slice(first);
                        send(&out[..42 + first.len()]);
                    }
                    Err(_) => send(&[FS_ERR]),
                },
                None => send(&[nofs]),
            }
            return;
        }
        OP_SCRUB => {
            // scrub: READ-ONLY integrity sweep - verify every referenced block's CRC, report,
            // change nothing on disk (distinct from `check`, which repairs the bitmap). Op-driven
            // (the operator/policy sets the cadence; no hidden background task, §26.4).
            match vol {
                Some(f) => match f.scrub(ctx) {
                    Ok((files, dirs, bad, scanned)) => {
                        let mut out = [0u8; 21];
                        out[0] = FS_OK;
                        out[1..5].copy_from_slice(&files.to_le_bytes());
                        out[5..9].copy_from_slice(&dirs.to_le_bytes());
                        out[9..13].copy_from_slice(&bad.to_le_bytes());
                        out[13..21].copy_from_slice(&scanned.to_le_bytes());
                        send(&out);
                    }
                    Err(_) => send(&[FS_ERR]),
                },
                None => send(&[nofs]),
            }
            return;
        }
        _ => {}
    }

    // File ops require a mounted filesystem.
    if p.len() < 2 { send(&[FS_ERR]); return; }
    let fs = match vol {
        Some(f) => f,
        None => { send(&[nofs]); return; }
    };
    let op = p[0];
    // Read-only mount (unknown ro_compat feature, §6.15): refuse every mutating op LOUDLY rather
    // than silently dropping the write. Reads (STAT/READ/READ_AT/LIST) pass through.
    if fs.read_only && op_is_mutating(op) {
        ctx.log("fs: write refused - filesystem mounted READ-ONLY (unsupported ro_compat feature)");
        send_res!(send, Err::<(), &str>("filesystem is mounted READ-ONLY (unsupported feature)"));
        return;
    }
    let plen = p[1] as usize;
    if p.len() < 2 + plen { send(&[FS_ERR]); return; }
    let path = &p[2..2 + plen];
    let tail = &p[2 + plen..]; // WriteFile data, or Rename newname, or Move dst-path
    // Run a metadata-mutating op as ONE atomic transaction: stage its structural writes, then
    // commit them through the journal (`end_txn`). A crash before the commit record leaves the
    // fs unchanged; after it, the op is replayed on the next mount. (delete_tree manages its
    // own transactions; write_at writes only data, so neither is wrapped here.)
    // ARM THE CRASH WINDOW when the path says so (`crash-window` build only; compiled out
    // otherwise). `/cutme...` is the operator saying "hold the journal open on this one" without a
    // protocol op or a shell verb existing to say it.
    #[cfg(feature = "crash-window")]
    { fs.crash_window_armed = path.starts_with(b"/cutme"); }
    #[cfg(feature = "lost-lookup-test")]
    { fs.lose_checkpoint = path.starts_with(b"/torn"); }

    macro_rules! txn {
        ($e:expr) => {{
            fs.begin_txn();
            let r = $e;
            send_res!(send, fs.end_txn(ctx, r));
        }};
    }
    match op {
        OP_WRITE_FILE => txn!(fs.write_path(ctx, path, tail)),
        OP_READ_FILE => {
            let mut buf = [0u8; MAX_FILE_BYTES];
            match fs.read_path(ctx, path, &mut buf) {
                Err(e) => send_res!(send, Err::<(), &str>(e)),
                Ok(Some(n)) => {
                    let mut out = [0u8; 5 + MAX_FILE_BYTES];
                    out[0] = FS_OK;
                    out[1..5].copy_from_slice(&(n as u32).to_le_bytes());
                    out[5..5 + n].copy_from_slice(&buf[..n]);
                    send(&out[..5 + n]);
                }
                Ok(None) => send(&[if fs.read_damaged.get() { FS_DAMAGED } else { FS_NOTFOUND }]),
            }
        }
        OP_WRITE_NEW => {
            if tail.len() < 8 { send(&[FS_ERR]); return; }
            let total = u64_at(tail, 0);
            txn!(fs.write_new(ctx, path, total));
        }
        OP_WRITE_AT => {
            if tail.len() < 8 { send(&[FS_ERR]); return; }
            let offset = u64_at(tail, 0);
            let chunk = &tail[8..];
            // Direct (not journaled): no transaction - the fast streaming path (§6.8 data model).
            let r = fs.write_at(ctx, path, offset, chunk, false);
            if r.is_ok() { fs.chunks_owed.set(true); }
            send_res!(send, r);
        }
        OP_SETTLE => {
            // A flush the drive refuses is said once per mount by `durable_or_warn`; the writes were sent either way.
            if tail.first() == Some(&1) { let _ = fs.durable_or_warn(ctx); }
            let mut out = [FS_OK; 9];
            out[1..].copy_from_slice(&fs.epoch.get().to_le_bytes());
            send(&out);
        }
        OP_WRITE_AT_J => {
            if tail.len() < 8 { send(&[FS_ERR]); return; }
            let offset = u64_at(tail, 0);
            let chunk = &tail[8..];
            // Journaled (Phase J): stage the chunk's data blocks in a transaction so it commits
            // atomically (crash → replayed or discarded, never torn). Bounded to one chunk.
            fs.begin_txn();
            let r = fs.write_at(ctx, path, offset, chunk, true);
            send_res!(send, fs.end_txn(ctx, r));
        }
        OP_READ_AT => {
            if tail.len() < 12 { send(&[FS_ERR]); return; }
            let offset = u64_at(tail, 0);
            if let Some(len) = beside(ctx, reply, u32_at(tail, 8)) {
                let r = fs.read_beside(ctx, path, offset, len, reply);
                match r {
                    Err(e) => send_res!(send, Err::<(), &str>(e)),
                    Ok(Some(n)) => { let n = (n as u32).to_le_bytes(); send(&[FS_OK, n[0], n[1], n[2], n[3]]); }
                    Ok(None) => send(&[if fs.read_damaged.get() { FS_DAMAGED } else { FS_NOTFOUND }]),
                }
                return;
            }
            let len = (u32_at(tail, 8) as usize).min(MAX_FILE_BYTES);
            let mut buf = [0u8; MAX_FILE_BYTES];
            match fs.read_at(ctx, path, offset, len, &mut buf) {
                Err(e) => send_res!(send, Err::<(), &str>(e)),
                Ok(Some(n)) => {
                    let mut out = [0u8; 5 + MAX_FILE_BYTES];
                    out[0] = FS_OK;
                    out[1..5].copy_from_slice(&(n as u32).to_le_bytes());
                    out[5..5 + n].copy_from_slice(&buf[..n]);
                    send(&out[..5 + n]);
                }
                Ok(None) => send(&[if fs.read_damaged.get() { FS_DAMAGED } else { FS_NOTFOUND }]),
            }
        }
        OP_STAT_FILE => {
            let mut out = [0u8; 11];
            out[0] = FS_OK;
            match fs.walk(ctx, path) {
                Err(e) => { send_res!(send, Err::<(), &str>(e)); return; }
                Ok(Some(e)) => {
                    out[1] = 1;
                    out[2..10].copy_from_slice(&e.size.to_le_bytes());
                    out[10] = (e.itype == ITYPE_DIR) as u8;
                }
                Ok(None) => out[1] = 0,
            }
            send(&out);
        }
        OP_SEAL => txn!(fs.seal(ctx, path)),
        OP_MKDIR => txn!(fs.mkdir(ctx, path)),
        OP_MKDIR_P => txn!(fs.mkdir_parents(ctx, path)),
        // [op, plen, path, from:u32 LE] - an absent or short tail means "start at the beginning",
        // so a caller that does not page is unchanged and needs to know nothing about the cursor.
        OP_LIST_DIR => {
            let from = if tail.len() >= 4 {
                u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]])
            } else { 0 };
            match fs.list_dir(ctx, path, from) {
                Ok(Some(out)) => send(&out),
                Ok(None) => send(&[FS_NOTFOUND]),
                Err(e) => send_res!(send, Err::<(), &str>(e)),
            }
        }
        OP_RENAME => txn!(fs.rename(ctx, path, tail)),
        OP_DELETE => txn!(fs.delete(ctx, path)),
        // delete_tree manages its own transactions (unlink + batched frees) - not wrapped.
        OP_DELETE_TREE => send_res!(send, fs.delete_tree(ctx, path)),
        OP_MOVE => txn!(fs.move_path(ctx, path, tail)),
        OP_OPEN => {
            // [op, plen, path, rights:u8, note] → mint a delegated resource for the file and reply
            // [FS_OK, note] with the FILE CAP embedded; the client then operates the file by invoking
            // that cap (§7.10). `open_file` sends its own reply (it must embed the cap), so we
            // only send FS_ERR if it failed before replying.
            let mut want = if tail.is_empty() { 0 } else { tail[0] & (RIGHT_READ | RIGHT_WRITE | OPEN_APPEND_ONLY) };
            // A SEALED file yields no writable capability. Refused HERE rather than at each write,
            // because handing out a cap that looks writable and fails on use is a worse answer than
            // refusing plainly - and because §7.3 says rights narrow, so a capability that cannot be
            // honoured should never be minted in the first place.
            let sealed = match fs.walk(ctx, path) {
                Ok(e) => e.is_some_and(|e| e.sealed),
                // Whether it is sealed is not known, so no capability is made that might write it.
                Err(e) => { send_res!(send, Err::<(), &str>(e)); return; }
            };
            if want & (RIGHT_WRITE | OPEN_APPEND_ONLY) != 0 && sealed {
                ctx.log("fs: refusing a writable capability to a SEALED file (read-only is available)");
                want &= RIGHT_READ;
                if want == 0 { send(&[FS_DENIED]); return; }
            }
            // A failed open says WHY, as every other refusal does - it answered a bare FS_ERR, so
            // `gs::fs::Fs::reason` was empty and the cause was in this log only (`backlog/fixed/80` V2).
            match fs.open_file(ctx, path, want, tag, tail.get(1..).unwrap_or(&[]), reply) {
                Ok(()) => *out_len = REPLY_SENT_DIRECTLY,   // the cap went with it; do not reply twice
                Err(e) => send_res!(send, Err::<(), &str>(e)),
            }
        }
        _ => send(&[FS_ERR]),
    }
}

/// Serve a **file-cap invocation** (§7.10) - a message the kernel badged with the delegated
/// `resource_id` + the `right` it validated. The badge is unforgeable (set only by the kernel
/// after the cap check), so reaching here means the caller holds a real, live cap. We resolve the
/// resource id → the open file's path, enforce that the operation needs **≤ the validated right**
/// (the load-bearing non-escalation check, §7.3 - a READ cap can never write), and act.
fn serve_filecap(ctx: &Disk, vol: &mut Option<Fs>, rid: u64, right: u8, unreadable: bool, p: &[u8], reply: gs::cap::Cap,
                 reply_fails: &mut u32) {
    // THE CORRELATION TAG, which this protocol lacked while the NAMED one in this same file has
    // always had it. Byte 0 of the request, echoed at byte 0 of every reply.
    //
    // Without it a holder cannot tell our reply from any other message on its endpoint, so it must
    // either block on a bare `recv` and read whatever arrives as the answer, or drain its queue and
    // destroy whatever else was in it. The shell does the latter and gets away with it because it
    // serves nobody; a service that serves clients cannot. With a tag, a caller that receives
    // something else can HOLD it and hand it back instead of losing it - which is what makes safe
    // general resource invocation a protocol property rather than a missing kernel primitive.
    let tag = p.first().copied().unwrap_or(0);
    // Shadowed past the tag so every offset below is unchanged - this is a framing change, not a
    // re-cut of the operations.
    let p = if p.len() > 1 { &p[1..] } else { &[][..] };
    let mut send = |bytes: &[u8]| {
        // One buffer, sized for the largest reply (FOP_READ's [FS_OK, n:u32, bytes]) plus the tag,
        // so no call site below has to know the tag exists.
        let mut out = [0u8; 6 + MAX_FILE_BYTES];
        out[0] = tag;
        let n = bytes.len().min(out.len() - 1);
        out[1..1 + n].copy_from_slice(&bytes[..n]);
        let r = gs::ipc::try_send_to(ctx, reply, &Message::from_bytes(&out[..1 + n]));
        reply_nonblocking(r, ctx, reply_fails);
    };
    let nofs: u8 = if unreadable { FS_UNAVAIL } else { FS_NOFS };
    let fs = match vol { Some(f) => f, None => { send(&[nofs]); return; } };
    if p.is_empty() { send(&[FS_ERR]); return; }
    let fop = p[0];

    // FOP_CLOSE needs no path (the holder retires its own handle).
    if fop == FOP_CLOSE {
        let _ = gs::resource::revoke(ctx, rid); // gen bump → this cap (and any copies) go stale
        fs.open_free(rid);
        send(&[FS_OK]);
        return;
    }

    // Resolve the resource id → path (copied out, so `fs` can be borrowed mutably below).
    let (path_buf, plen) = match fs.open_path(rid) {
        Some(x) => x,
        None    => { send(&[FS_NOTFOUND]); return; } // unknown/closed resource
    };
    let path = &path_buf[..plen];

    match fop {
        FOP_READ => {
            if right & RIGHT_READ == 0 { send(&[FS_DENIED]); return; } // op needs READ
            if p.len() < 13 { send(&[FS_ERR]); return; }
            let offset = u64_at(p, 1);
            if let Some(len) = beside(ctx, reply, u32_at(p, 9)) {
                match fs.read_beside(ctx, path, offset, len, reply) {
                    Err(e) => send_res!(send, Err::<(), &str>(e)),
                    Ok(Some(n)) => { let n = (n as u32).to_le_bytes(); send(&[FS_OK, n[0], n[1], n[2], n[3]]); }
                    Ok(None) => send(&[if fs.read_damaged.get() { FS_DAMAGED } else { FS_NOTFOUND }]),
                }
                return;
            }
            let len = (u32_at(p, 9) as usize).min(MAX_FILE_BYTES);
            let mut buf = [0u8; MAX_FILE_BYTES];
            match fs.read_at(ctx, path, offset, len, &mut buf) {
                Err(e) => send_res!(send, Err::<(), &str>(e)),
                Ok(Some(n)) => {
                    let mut out = [0u8; 5 + MAX_FILE_BYTES];
                    out[0] = FS_OK;
                    out[1..5].copy_from_slice(&(n as u32).to_le_bytes());
                    out[5..5 + n].copy_from_slice(&buf[..n]);
                    send(&out[..5 + n]);
                }
                Ok(None) => send(&[if fs.read_damaged.get() { FS_DAMAGED } else { FS_NOTFOUND }]),
            }
        }
        FOP_WRITE => {
            // WRITE may put bytes anywhere. APPEND may only ADD them.
            //
            // Checked against the file's CURRENT size at the moment of the write, which is what makes
            // it an enforcement rather than an honour system: a holder cannot read the size, decide
            // to overwrite, and send the old offset, because the offset is compared here and now.
            // A short write elsewhere in the file is refused identically to a write by a READ-only
            // cap - `FS_DENIED`, the same non-escalation answer (§7.3).
            if right & RIGHT_WRITE == 0 { send(&[FS_DENIED]); return; } // non-escalation: a READ cap can't write
            if fs.read_only { send(&[FS_ERR]); return; }
            if p.len() < 9 { send(&[FS_ERR]); return; }
            let offset = u64_at(p, 1);
            if fs.open_is_append_only(rid) {
                // FORWARD ONLY. The rule is against this resource's own HIGH-WATER MARK, not against
                // the file's size, and that is what makes it fit how a log is actually written:
                // `write_new` allocates the whole extent up front, so `size` is the FINAL size from
                // the first moment and an end-of-file test would refuse every write. `write_at` also
                // demands block-aligned offsets, so "exactly at the end" is not expressible anyway.
                //
                // What this guarantees, stated exactly: **within the life of this capability, a
                // holder can never write below anything it has already written.** A log cannot be
                // gone back over and edited, which is the property `recorder` needs.
                //
                // What it does NOT guarantee, recorded so it is not over-read: the first write may
                // land anywhere, so this does not protect content that existed BEFORE the capability
                // was minted, and closing and re-opening starts a fresh mark. Both are bounded by who
                // can call OPEN at all, which is a separate authority.
                let hwm = fs.open_hwm(rid);
                if offset < hwm {
                    ctx.log_fmt(format_args!(
                        "fs: APPEND-only capability refused a write at offset {} - it has already written up to {}, and may not go back over it", offset, hwm));
                    send(&[FS_DENIED]);
                    return;
                }
            }
            let chunk = &p[9..];
            let r = fs.write_at(ctx, path, offset, chunk, false);
            // Advance the mark only on a write that actually landed, so a refused or failed write
            // cannot move it and lock the holder out of ground it never covered.
            if r.is_ok() { fs.open_bump_hwm(rid, offset + chunk.len() as u64); }
            send_res!(send, r);
        }
        FOP_STAT => {
            if right & RIGHT_READ == 0 { send(&[FS_DENIED]); return; }
            match fs.walk(ctx, path) {
                Err(e) => send_res!(send, Err::<(), &str>(e)),
                Ok(Some(e)) => {
                    let mut out = [0u8; 9];
                    out[0] = FS_OK;
                    out[1..9].copy_from_slice(&e.size.to_le_bytes());
                    send(&out);
                }
                Ok(None) => send(&[FS_NOTFOUND]),
            }
        }
        _ => send(&[FS_ERR]),
    }
}

impl Fs {
    // ── mount / format / drive metadata ──────────────────────────────────────
    /// Validate a superblock copy: correct (frozen) magic AND CRC32 over the first `SB_CRC_OFF`
    /// bytes - which now includes the GSFS0008 feature masks (§3.12, §6.15).
    fn sb_valid(b: &[u8; BLOCK]) -> bool {
        &b[0..8] == SB_MAGIC && u32_at(b, SB_CRC_OFF) == crc32(&b[..SB_CRC_OFF])
    }

    /// Read the superblock, falling back to the **backup copy at the last LBA** if the primary
    /// (LBA 0) is unreadable or fails its CRC (GSFS0008). The backup is located via the device
    /// capacity, so it works even when the primary is unreadable (no chicken-and-egg). On a
    /// successful fallback the primary is healed (rewritten from the backup).
    fn read_superblock(ctx: &Disk) -> Result<[u8; BLOCK], &'static str> {
        let primary = block_read(ctx, 0);
        if let Some(ref b) = primary {
            if Self::sb_valid(b) { return Ok(*b); }
            // A FOREIGN disk - a partition table or FAT boot record at block 0 - is NOT a corrupt GSFS
            // primary, and must NOT trigger the backup fallback. The disk was deliberately partitioned
            // by another OS (e.g. `diskpart`), and any GSFS backup still sitting at the last block is a
            // STALE remnant of a former format that a partition-level format does not reach. Recovering
            // from it resurrects a dead filesystem - and then "heals" the primary by writing that stale
            // superblock OVER the user's partition table, silently un-formatting the disk they just
            // formatted (observed: a freshly diskpart'd stick kept coming back as the old GSFS with an
            // unreadable root). Block 0 is the truth about what the disk currently IS; honour it.
            if let Some(what) = holds::by_first_block(b) {
                ctx.log_fmt(format_args!(
                    "fs: block 0 holds {} - a foreign disk, not GodspeedOS; NOT recovering from any stale backup (`drives flash <drive> force` formats it)", what));
                return Err("disk holds a foreign partition table, not a GodspeedOS filesystem");
            }
        }
        // Primary missing/corrupt - try the backup at capacity-1. `block_capacity` already rejects a
        // mis-read/absurd value (returns None -> 0 here), so `cap` is a sane sector count or 0; the
        // `2..=MAX_SANE_SECTORS` guard is belt-and-suspenders - a bad capacity must never compute a
        // garbage backup LBA that wedges the controller (Bug 2).
        let cap = block_capacity(ctx).unwrap_or(0);
        if cap >= 2 && cap <= MAX_SANE_SECTORS {
            if let Some(bk) = block_read(ctx, cap - 1) {
                if Self::sb_valid(&bk) {
                    ctx.log("fs: primary superblock bad - recovered from backup superblock");
                    let _ = block_write(ctx, 0, &bk); // heal the primary copy
                    return Ok(bk);
                }
            }
        }
        match primary {
            // Read OK, GSFS magic present, but the CRC failed on BOTH copies: a genuinely corrupt
            // superblock. The read succeeded, so this is not an I/O error - non-retryable, refuse
            // loudly (never an auto-reformat, §3.12).
            Some(ref b) if &b[0..8] == SB_MAGIC =>
                Err("superblock checksum mismatch (both copies) - refusing to mount corrupt filesystem"),
            // Read OK, wrong magic: a never-formatted / blank disk. Legitimately raw - tell the
            // user to flash it. (A blank disk reads back as zeros: Some(_), not None.)
            Some(_) => Err("bad superblock magic - disk not formatted (`drives flash <drive>` formats it)"),
            // Read FAILED (block_read -> None): the device itself is unreadable (e.g. a controller
            // left wedged BSY by a chaos soak - the block-driver COMRESET clears it). RETRYABLE,
            // and NEVER invite a reformat (the data is intact, run-time recovery not data loss).
            None => Err(E_IO),
        }
    }

    /// Mount, CONSTRUCTING THE `Fs` DIRECTLY INTO `out` rather than returning it.
    ///
    /// `Fs` is 36,424 bytes, and it used to be returned by value: the caller received it in a stack
    /// temporary, wrapped it in `Some(..)`, and moved that into its destination. Each hop is a 36 KiB
    /// memcpy that the optimiser did not elide, and `service_main`'s frame held FOUR of them - 145 KiB
    /// of a 256 KiB user stack spent on copies of one structure.
    ///
    /// That is what made the deepest call reach 89% of the stack under chaos, with 28 KiB spare. It is
    /// also why the request path had no room for anything new: the correlation tags took five attempts
    /// to fit and only fit by being shaved, when the space they needed was being spent here.
    ///
    /// Writing through `&mut` gives the struct literal one destination and one existence. Nothing about
    /// the filesystem changed - this is CLAUDE.md 26.6.1's rule applied to a working set that was small
    /// all along and merely duplicated.
    fn mount_into(ctx: &Disk, out: &mut Option<Fs>) -> Result<(), &'static str> {
        // Exactly one that is marked, or none is in use: no other is taken for it.
        let mut marks = ctx.marks();
        let chosen = marks.chosen().filter(|_| !ctx.begun.get());
        if !ctx.begun.get() && marks.next & !chosen.map_or(0, |n| 1 << n) != 0 {
            ctx.log("fs: a drive says that it is to be in use from this start, and the one that is in use does not name it - left as it is");
        }
        if let Some(n) = chosen {
            let done = settle(ctx, out, n, marks);
            match done {
                Ok(()) => { ctx.begun.set(true); return Ok(()); }
                Err(e) => ctx.log_fmt(format_args!("fs: drive {} was to be in use from this start, and is not: {}", n, e)),
            }
            *out = None;
            // Unless it got as far as changing another, the one before it is still marked.
            if done == Err(E_IO) { ctx.turn_away(); return done; }
            marks = ctx.marks();
        }
        let drive = match marks.now.count_ones() {
            1 => marks.now.trailing_zeros() as u8,
            some => {
                ctx.turn_away();
                if some == 0 && marks.unread & 1 != 0 { return Err(E_IO); }
                ctx.begun.set(true);
                return Err(if some == 0 { E_NONE } else { E_SEVERAL });
            }
        };
        ctx.turn_to(drive)?;
        Self::mount_this(ctx, out)?;
        if let Some(f) = out.as_mut().filter(|f| f.id == 0 && !f.read_only && !f.replay_owed.get()) {
            f.id = new_id(ctx);
            f.begin_txn();
            let r = f.persist_super(ctx);
            // Without one it is used as before, and cannot be known again after a restart of `block-driver`.
            if f.end_txn(ctx, r).is_err() { f.id = 0; ctx.log("fs: the drive in use could not be given a number to know it by"); }
            ctx.id.set(f.id);
        }
        ctx.begun.set(true);
        Ok(())
    }

    /// Mount the drive that `ctx` is turned to, whatever its mark.
    fn mount_this(ctx: &Disk, out: &mut Option<Fs>) -> Result<(), &'static str> {
        ctx.look().map_err(|()| E_IO)?;
        let sb = Self::read_superblock(ctx)?;
        // Feature policy (GSFS0008, §6.15). The masks are valid because `sb_valid` (above) covers
        // them under the superblock CRC. An `incompat` bit this build doesn't know means the
        // on-disk structure is fundamentally different - REFUSE loudly (never a risky misread). An
        // unknown `ro_compat` bit means we can read but not safely write - mount READ-ONLY. Unknown
        // `compat` bits are safe to ignore. This is what lets the format evolve without a reformat.
        let feat_compat = u32_at(&sb, FEAT_COMPAT_OFF);
        let feat_ro_compat = u32_at(&sb, FEAT_RO_COMPAT_OFF);
        let feat_incompat = u32_at(&sb, FEAT_INCOMPAT_OFF);
        let unknown_incompat = feat_incompat & !KNOWN_INCOMPAT;
        if unknown_incompat != 0 {
            ctx.log_fmt(format_args!(
                "fs: refusing to mount - disk uses incompatible features (incompat mask {:#010x}, unknown {:#010x})",
                feat_incompat, unknown_incompat));
            return Err("disk uses incompatible features this build does not understand");
        }
        let read_only = (feat_ro_compat & !KNOWN_RO_COMPAT) != 0;
        if read_only {
            ctx.log_fmt(format_args!(
                "fs: mounting READ-ONLY - disk uses ro_compat features this build doesn't support (ro_compat mask {:#010x})",
                feat_ro_compat));
        }
        // Crash recovery: replay a committed-but-unfinished transaction before serving (§9).
        // Idempotent - a clean shutdown leaves no commit record, so this is a no-op then. (A
        // read-only mount still recovers: replaying an already-committed write is not a new write,
        // and leaving the fs torn would be worse - see §6.15.)
        let recovered = Fs::recover(ctx, u64_at(&sb, 108));
        // The replay may have rewritten the superblock - see the note above this function. Read it
        // again, and fall back to the pre-replay copy if that read fails, because a mount that got
        // this far on the first read must not be lost to a transient failure on the second. The older copy
        // may be out of date, so that mount is good for reading only until the next one (`replay_owed`).
        let (sb, replay_owed) = match Self::read_superblock(ctx) {
            Ok(again) => (again, !recovered),
            Err(_) => (sb, true),
        };
        if !ctx.visiting.get() { ctx.id.set(ids_of(&sb).0); }
        let mut label = [0u8; LABEL_MAX];
        let ll = (sb[76] as usize).min(LABEL_MAX);
        label[..ll].copy_from_slice(&sb[77..77 + ll]);
        *out = Some(Fs {
            total_blocks: u64_at(&sb, 16),
            bitmap_start: u64_at(&sb, 24),
            data_start: u64_at(&sb, 40),
            journal_start: u64_at(&sb, 108),
            journal_blocks: u64_at(&sb, 116),
            root_first_block: u64_at(&sb, 48),
            root_block_count: u64_at(&sb, 56),
            free_blocks: u64_at(&sb, 64),
            flags: u32_at(&sb, 72),
            id: ids_of(&sb).0,
            then: ids_of(&sb).1,
            label,
            label_len: ll as u8,
            feat_compat,
            feat_ro_compat,
            feat_incompat,
            read_only,
            quiesced_until: 0,
            last_bad_dir_lba: core::cell::Cell::new(u64::MAX),
            flush_warned: core::cell::Cell::new(false),
            epoch: core::cell::Cell::new(gs::driver::wait::ticks(ctx)), chunks_owed: core::cell::Cell::new(false),
            io_error_seen: core::cell::Cell::new(false), read_damaged: core::cell::Cell::new(false),
            io_fail_streak: core::cell::Cell::new(0),
            runs_refused: core::cell::Cell::new(0),
            blk_ops: core::cell::Cell::new(0),
            blk_cycles: core::cell::Cell::new(0),
            clock: core::cell::Cell::new((0, 0)),
            walk_cache: core::cell::Cell::new(WalkCache::EMPTY),
            transport_fail_seen: core::cell::Cell::new(false),
            replay_owed: core::cell::Cell::new(replay_owed),
            #[cfg(feature = "lost-lookup-test")]
            lose_checkpoint: false,
            // `None` = unknown, so the first persist of this mount always writes. One write per
            // mount is the price of never assuming what is on a disk we have not written to yet.
            sb_persisted: None,
            txn_active: false,
            txn_n: 0,
            txn_overflow: false,
            txn_lba: [0; TXN_CAP],
            txn_blk: [[0u8; BLOCK]; TXN_CAP],
            crash_after_commit: false,
            crash_window_armed: false,
            open_files: [OpenFile { rid: 0, plen: 0, append_only: false, write_hwm: 0, path: [0u8; OPEN_PATH_MAX] }; MAX_OPEN],
        });
        Ok(())
    }

    // ── crash-consistency journal (Phase C) ──────────────────────────────────
    // Every metadata mutation runs as one atomic transaction: structural writes are staged
    // (`tb_write`/`td_write`) instead of going to disk, then `commit_txn` writes them to the
    // journal with a checksummed commit record (the atomic point), checkpoints them home, and
    // invalidates the journal. A crash before the commit record lands leaves home untouched
    // (discarded); a crash after it is replayed idempotently on the next mount (`recover`).
    // Reads honor staged writes (read-your-writes) so an op sees its own changes.

    /// Read a block, returning the staged version if this transaction has written `lba`.
    fn tb_read(&self, ctx: &Disk, lba: u64) -> Option<[u8; BLOCK]> {
        if self.txn_active {
            let mut i = self.txn_n;
            while i > 0 {
                i -= 1;
                if self.txn_lba[i] == lba { return Some(self.txn_blk[i]); }
            }
        }
        let t_blk = self.blk_begin(ctx);
        let mut why = None;
        let read_out = block_read_kind(ctx, lba, &mut why);
        self.blk_end(ctx, t_blk);
        match read_out {
            Some(b) => Some(b),
            None => {
                match why {
                    Some(BlockFail::Transport) => self.transport_fail_seen.set(true),
                    _ => self.io_error_seen.set(true),
                }
                None
            }
        }
    }

    /// Write a block: stage it in the active transaction (de-duplicating by `lba`), else write
    /// through to disk. Staging overflow is recorded and surfaces as a loud commit failure.
    fn tb_write(&mut self, ctx: &Disk, lba: u64, data: &[u8; BLOCK]) -> bool {
        // Any metadata block changing ends the lookup `walk` kept (`WalkCache`).
        self.walk_cache.set(WalkCache::EMPTY);
        if self.txn_active {
            for i in 0..self.txn_n {
                if self.txn_lba[i] == lba { self.txn_blk[i] = *data; return true; }
            }
            if self.txn_n >= TXN_CAP { self.txn_overflow = true; return false; }
            self.txn_lba[self.txn_n] = lba;
            self.txn_blk[self.txn_n] = *data;
            self.txn_n += 1;
            true
        } else {
            let t_blk = self.blk_begin(ctx);
            let mut why = None;
            let ok = block_write_kind(ctx, lba, data, &mut why);
            self.blk_end(ctx, t_blk);
            if !ok {
                match why {
                    Some(BlockFail::Transport) => self.transport_fail_seen.set(true),
                    _ => self.io_error_seen.set(true),
                }
            }
            ok
        }
    }

    /// Directory-block read with CRC verify, honoring staged writes.
    ///
    /// **A CRC mismatch is re-read ONCE before it is believed.** On the Pi's USB backend the first
    /// tree read after a device revival was observed returning garbage that the transport accepted as
    /// a complete transfer - the root block "failed its CRC", the operator was told the tree was
    /// unreadable and to reformat, and the very next read of the same block was clean (an `dir` through
    /// the root PASSED seconds later). The medium was fine; the READ lied once. Declaring permanent
    /// corruption - whose stated remedy is `drives flash`, i.e. destroying the tree - on a single
    /// read's evidence turns a transient into data loss by prescription. One bounded re-read separates
    /// the two: a transient heals (loudly, so every occurrence stays countable evidence of the
    /// underlying read-path bug); real bit-rot fails twice and is reported exactly as before. The
    /// staged-write path is exempt (memory, not a device read).
    fn td_read(&self, ctx: &Disk, lba: u64) -> Option<[u8; BLOCK]> {
        let mut blk = self.tb_read(ctx, lba)?;
        if u32_at(&blk, DIR_CRC_OFF) != crc32(&blk[..DIR_REC_REGION]) {
            // Three re-reads with a breather between, because one immediate re-read was defeated on
            // hardware: `drives scrub` verified the whole tree (0 bad), and seconds later - right
            // after a device revival's first write - the root read failed its CRC TWICE back-to-back,
            // then read clean for the rest of the run. The glitch is a WINDOW (a stick serving stale
            // data while it settles after a revival), not a single bad transfer, so an instant
            // re-read lands inside the same window. Yielding between attempts lets the device finish
            // what it is doing; three attempts is bounded (§26.6) and each heal is logged with its
            // attempt number so the window's width stays measurable. Genuine bit-rot fails all four
            // reads and is reported exactly as before.
            // Name WHAT the garbage is, once, before retrying - the diagnosis hangs on it. The bad
            // reads always follow the first write after a device revival, and the three candidate
            // mechanisms leave different fingerprints in the returned block: the just-written
            // journal/staged block means OUR shared DMA buffer was served back unrefreshed; all-zeros
            // means the data stage moved nothing and the buffer was cleared; some OTHER block's valid
            // content means the DEVICE itself is serving stale data while it settles.
            ctx.log_fmt(format_args!(
                "fs: CRC mismatch on directory block lba {} - first bytes {:02x}{:02x}{:02x}{:02x} {:02x}{:02x}{:02x}{:02x}, stored crc {:08x}, computed {:08x}",
                lba, blk[0], blk[1], blk[2], blk[3], blk[4], blk[5], blk[6], blk[7],
                u32_at(&blk, DIR_CRC_OFF), crc32(&blk[..DIR_REC_REGION])));
            for attempt in 1..=3u32 {
                // Wait REAL time between attempts, because yield-counted waits were three orders of
                // magnitude too short. Every hardware log agrees on the window's scale: the stale
                // answers persist across back-to-back retries (32 yields ~ a millisecond - defeated)
                // and across an interposed read of a different block (defeated too - the firmware's
                // stale window is not a one-entry cache), yet reads issued SECONDS later are clean.
                // So each attempt waits for the monotonic clock to ADVANCE (~1 s), double-bounded by
                // a yield cap so a dead clock cannot spin this loop forever (§26.6, Commandment VIII:
                // wait on the truth - time actually passing - not on a loop count that only measures
                // scheduler load). Worst case ~3 s, spent only on this failure path, against the
                // alternative of declaring a healthy tree dead and prescribing a reformat.
                let t0 = gs::task::epoch_secs_monotonic(ctx);
                let mut spins = 0u32;
                while gs::task::epoch_secs_monotonic(ctx) <= t0 && spins < 200_000 { gs::task::yield_now(ctx); spins += 1; }
                // Still displace the firmware's cached answer before re-asking (result discarded).
                if lba != 0 { let _ = block_read(ctx, 0); }
                let Some(again) = self.tb_read(ctx, lba) else { break };
                if u32_at(&again, DIR_CRC_OFF) == crc32(&again[..DIR_REC_REGION]) {
                    ctx.log_fmt(format_args!(
                        "fs: CRC mismatch on directory block lba {} healed on re-read {} - a transient bad READ, not bit-rot (the transport served garbage as a complete transfer)", lba, attempt));
                    return Some(again);
                }
                blk = again;
            }
        }
        if u32_at(&blk, DIR_CRC_OFF) != crc32(&blk[..DIR_REC_REGION]) {
            // Report a given bad block once per mount, and say what it COSTS and what to do. Without
            // redundancy a directory block cannot be repaired (fs/README.md, Phase K): scrub detects
            // bit-rot, it cannot undo it. The root block is the worst case - every path resolves
            // through it, so losing it takes the whole tree with it and the only remedy is a reformat.
            if self.last_bad_dir_lba.get() != lba {
                self.last_bad_dir_lba.set(lba);
                if lba == self.root_first_block {
                    ctx.log_fmt(format_args!(
                        "fs: ROOT directory block (lba {}) failed its CRC - the file tree is unreadable. \
                         No redundancy exists for it, so this is not repairable: reformat with \
                         `drives flash <drive> force`, and let the format finish before resetting.", lba));
                } else {
                    ctx.log_fmt(format_args!(
                        "fs: directory block CRC mismatch at lba {} - refusing (that directory's entries \
                         are lost; `drives check` reports the extent, reformat clears it)", lba));
                }
            }
            return None;
        }
        Some(blk)
    }

    /// Directory-block write: stamp both CRC trailers, then stage/through via `tb_write`.
    fn td_write(&mut self, ctx: &Disk, lba: u64, blk: &mut [u8; BLOCK]) -> bool {
        let c = crc32(&blk[..DIR_REC_REGION]);
        blk[DIR_CRC_OFF..DIR_CRC_OFF + 4].copy_from_slice(&c.to_le_bytes());
        dir_times_stamp(blk);
        self.tb_write(ctx, lba, blk)
    }

    /// Request durability, and report ONCE per mount if the backend cannot provide it.
    ///
    /// Deliberately not fatal. A drive that does not implement SYNCHRONIZE CACHE cannot be made to
    /// honour a barrier, and refusing to commit would brick the filesystem on that hardware for a
    /// guarantee it was never going to give. Before this existed there was no flush at all, so
    /// continuing is exactly the old behaviour - the difference is that it is now VISIBLE. What is
    /// not acceptable is the third option: proceeding while implying the ordering held (§26.7).
    /// Open/close a metered disk trip. Every path that reaches `block_rpc` from this volume brackets
    /// itself with these, so the count is of ALL trips rather than the metadata ones I happened to
    /// instrument first - that partial count is what made a 19-second request look like 14 seconds of
    /// `fs` compute, when the journal writes it does not see are the obvious other candidate.
    fn blk_begin(&self, ctx: &Disk) -> u64 {
        self.blk_ops.set(self.blk_ops.get().saturating_add(1));
        gs::driver::wait::ticks(ctx)
    }
    fn blk_end(&self, ctx: &Disk, t0: u64) {
        self.blk_cycles.set(self.blk_cycles.get()
            .saturating_add(gs::driver::wait::ticks(ctx).saturating_sub(t0)));
    }

    /// `data_read` / `block_read`, METERED. Those two are free functions, so the volume's walks (`check`,
    /// `scrub`) called them outside `blk_begin`/`blk_end`: every data block they verified went uncounted,
    /// and the Pi 2's `drives check` reported "176 block ops, 0% of it inside them" for a 76 s walk whose
    /// 176 were only the bitmap and directory blocks (2026-10-27). That reads as 76 s of `fs` compute,
    /// which it is not. The walks read through these now, so the line counts what they actually do.
    fn data_read_m(&self, ctx: &Disk, lba: u64) -> Option<[u8; BLOCK]> {
        let t = self.blk_begin(ctx);
        let got = data_read(ctx, lba);
        self.blk_end(ctx, t);
        got
    }
    fn block_read_m(&self, ctx: &Disk, lba: u64) -> Option<[u8; BLOCK]> {
        let t = self.blk_begin(ctx);
        let got = block_read(ctx, lba);
        self.blk_end(ctx, t);
        got
    }
    /// Zero one run of bitmap blocks for `check` (`(first, len)` relative to `bitmap_start`), metered.
    /// `None` is nothing to do. A refused write fails the check, as the whole-bitmap zero did.
    fn zero_bitmap_run(&self, ctx: &Disk, run: Option<(u64, u64)>) -> Result<(), &'static str> {
        let Some((first, len)) = run else { return Ok(()) };
        let t = self.blk_begin(ctx);
        let ok = block_write_zeros(ctx, self.bitmap_start + first, len);
        self.blk_end(ctx, t);
        if ok { Ok(()) } else { Err("bitmap zero failed") }
    }

    /// Flush the device, and move `epoch` on when anything accepted before may be lost. A device that answers
    /// "refused" has every write it was sent, so that alone moves nothing.
    fn flush(&self, ctx: &Disk) -> FlushOutcome {
        let (outcome, lost) = block_flush_outcome(ctx);
        if lost || matches!(outcome, FlushOutcome::NoAnswer | FlushOutcome::Unreachable) {
            self.epoch.set(self.epoch.get().wrapping_add(1));
            if self.chunks_owed.replace(false) {
                ctx.log("fs: file data accepted since the last flush may not be on the disk - a program still writing its file is told to write it again");
            }
        }
        if matches!(outcome, FlushOutcome::Durable) { self.chunks_owed.set(false); }
        outcome
    }

    fn durable_or_warn(&self, ctx: &Disk) -> bool {
        let t_blk = self.blk_begin(ctx);
        let outcome = self.flush(ctx);
        self.blk_end(ctx, t_blk);
        if matches!(outcome, FlushOutcome::Durable) { return true; }
        if !self.flush_warned.get() {
            self.flush_warned.set(true);
            match outcome {
                // THE DEVICE ANSWERED AND SAID NO. This is the case CLAUDE.md 6.1 describes, and the
                // only one that is evidence about the drive.
                FlushOutcome::Refused => ctx.log("fs: durability NOT attested - this drive ANSWERED and refused the cache flush, so journal write ordering is unenforced and a power loss may leave metadata torn. Metadata stays CRC-checked, so damage is detected on read; what is missing is automatic repair. See CLAUDE.md 6.1 (2026-07-25)."),
                // THE DRIVER ANSWERED AND REACHED NO DEVICE. Six chaos sightings of the line above were
                // this, every one with an unreachable `xhci` just before it (`backlog/fixed/57`).
                FlushOutcome::Unreachable => ctx.log("fs: durability NOT attested - the block driver could not reach the drive (its USB host was restarting, or had no disk bound). The barrier did not happen for this transaction; this says NOTHING about whether the drive supports a cache flush."),
                // NOBODY ANSWERED. The barrier did not happen, so the same risk applies to THIS
                // transaction - but it says nothing about the device, and must not be read as though
                // it did. `build/pi2a.log` is what happens otherwise: this fired twice during a chaos
                // run, right after `block-driver died, restarting`, reading as a verdict on the stick.
                _ => ctx.log("fs: durability NOT attested - the block driver did not answer the flush (dead, restarting, or slow). The barrier did not happen for this transaction; this says NOTHING about whether the drive supports a cache flush."),
            }
        }
        false
    }

    fn begin_txn(&mut self) {
        self.walk_cache.set(WalkCache::EMPTY);
        self.txn_active = true;
        self.txn_n = 0;
        self.txn_overflow = false;
    }

    fn abort_txn(&mut self) {
        self.walk_cache.set(WalkCache::EMPTY);
        self.txn_active = false;
        self.txn_n = 0;
        self.txn_overflow = false;
    }

    /// Commit the staged transaction atomically: write the staged blocks into the journal, then
    /// a checksummed commit record (the atomic point), then checkpoint them to their home LBAs,
    /// then invalidate the journal. On overflow or any failure the transaction is dropped; if it
    /// failed before the commit record landed, home is untouched (the fs is unchanged).
    /// The journal path's classified marker. It used to call `note_io_error` for EVERY failure, so a
    /// protocol desync during a commit convicted the disk and triggered a re-mount - on the one path
    /// where that is most consequential, because a re-mount mid-checkpoint is what re-reads a
    /// half-applied transaction. A real device failure here still degrades, exactly as before.
    fn note_block_fail(&self, why: Option<BlockFail>) {
        match why {
            Some(BlockFail::Transport) => self.transport_fail_seen.set(true),
            _ => self.io_error_seen.set(true),
        }
    }

    /// Hold the commit-to-checkpoint window open for `CRASH_WINDOW_SECS` (test builds only).
    ///
    /// Compiled to nothing without the feature, and even then it does nothing unless this
    /// transaction was armed by a `/cutme…` path. Announced loudly and counted down, because a
    /// window nobody can see is no more aimable than one that lasts a microsecond.
    #[cfg(feature = "crash-window")]
    fn crash_window(&mut self, ctx: &Disk) {
        if !self.crash_window_armed { return; }
        self.crash_window_armed = false;
        ctx.log_fmt(format_args!(
            "fs: [crash-window] THE JOURNAL IS COMMITTED AND UNAPPLIED - CUT THE POWER NOW ({}s)",
            CRASH_WINDOW_SECS));
        for left in (1..=CRASH_WINDOW_SECS).rev() {
            ctx.log_fmt(format_args!("fs: [crash-window] {}...", left));
            gs::task::sleep_ms(ctx, 1000);
        }
        ctx.log("fs: [crash-window] window closed - applying the checkpoint normally. \
                 A boot after a cut inside it must say `journal recovered`.");
    }
    #[cfg(not(feature = "crash-window"))]
    fn crash_window(&mut self, _ctx: &Disk) {}

    fn commit_txn(&mut self, ctx: &Disk) -> Result<(), &'static str> {
        if self.replay_owed.get() {
            self.abort_txn();
            return Err("an earlier write must be finished from the journal first; nothing was changed");
        }
        if self.txn_overflow { self.abort_txn(); return Err("transaction too large to commit atomically"); }
        let n = self.txn_n;
        if n == 0 { self.txn_active = false; return Ok(()); }
        // Snapshot so we can write through `block_write` while `txn_active` is cleared.
        self.txn_active = false;
        // 1. Stage the data blocks in the journal (journal_start+1 ..).
        for i in 0..n {
            let mut why = None;
            let t_blk = self.blk_begin(ctx);
            let staged = block_write_kind(ctx, self.journal_start + 1 + i as u64, &self.txn_blk[i], &mut why);
            self.blk_end(ctx, t_blk);
            if !staged {
                self.note_block_fail(why);
                return Err("journal data write failed");
            }
        }
        // 2. Write the commit record - the atomic point. magic + n + home LBAs + payload CRC + CRC32.
        let mut commit = [0u8; BLOCK];
        commit[0..4].copy_from_slice(&JOURNAL_MAGIC.to_le_bytes());
        commit[4..8].copy_from_slice(&(n as u32).to_le_bytes());
        for i in 0..n {
            commit[8 + i * 8..16 + i * 8].copy_from_slice(&self.txn_lba[i].to_le_bytes());
        }
        // BARRIER 1: the staged blocks must be on the medium before the record that authorises
        // replaying them.
        let _ = self.durable_or_warn(ctx); // advisory: the one-shot warning IS the report (see BARRIER 3)
        // ...and a CHECKSUM OF THE PAYLOAD, so replay can tell whether they actually got there.
        //
        // The barrier alone was never enough, and this filesystem has been destroyed repeatedly to
        // prove it. On a medium that will not honour a flush, the ordering the barrier asks for cannot
        // be enforced - so a commit record can survive while the staged blocks it authorises do not.
        // The record described WHICH blocks to copy and WHERE, and nothing at all about what they
        // should contain, so `recover` copied whatever those journal slots happened to hold over live
        // metadata. That is how a root directory ends up failing its CRC after a clean-looking mount:
        // not bit-rot, not a bad write - the journal faithfully applying garbage it could not check.
        //
        // A redo record that cannot verify its own payload is not a redo record. `data_crc` is a CRC
        // over the per-block CRCs of everything staged; it sits immediately after the LBA table and is
        // covered by the header CRC, so the two cannot disagree. Recovery recomputes it from the
        // journal and refuses to apply a transaction that does not match (see `recover`).
        let mut per = [0u8; TXN_CAP * 4];
        for i in 0..n { per[i * 4..i * 4 + 4].copy_from_slice(&crc32(&self.txn_blk[i]).to_le_bytes()); }
        let data_crc = crc32(&per[..n * 4]);
        commit[8 + n * 8..12 + n * 8].copy_from_slice(&data_crc.to_le_bytes());
        let crc = crc32(&commit[..12 + n * 8]);
        commit[COMMIT_CRC_OFF..COMMIT_CRC_OFF + 4].copy_from_slice(&crc.to_le_bytes());
        let mut why = None;
        let t_blk = self.blk_begin(ctx);
        let committed = block_write_kind(ctx, self.journal_start, &commit, &mut why);
        self.blk_end(ctx, t_blk);
        if !committed {
            self.note_block_fail(why);
            return Err("journal commit write failed");
        }
        // BARRIER 2: and the commit record must be on the medium before any home block is
        // overwritten - that ordering IS the atomicity. A device free to reorder these two can land
        // a half-finished checkpoint with no commit record to replay it from.
        let _ = self.durable_or_warn(ctx); // advisory: see BARRIER 3
        // Test-only: simulate a power loss right here - commit record durable, home not yet
        // updated. The next mount must replay this transaction. (Never set in production.)
        // HOLD THE WINDOW OPEN so a human can aim at it (`crash-window` build only).
        //
        // The commit record is durable and NO home block has moved yet. That is precisely the state
        // the journal exists to recover from, and it normally lasts under a millisecond - which is
        // why three real power cuts on a Dell Wyse produced three clean mounts and not one
        // `journal recovered` line. The recovery path is exercised 35 times in every QEMU tear
        // sweep and has never once run on silicon.
        //
        // Armed by the PATH rather than by a command: any write whose path begins `/cutme` opens the
        // window. That keeps the whole feature out of the protocol and out of the shell's
        // vocabulary - the trigger is data, not surface - and makes it obvious at the prompt what
        // is about to happen.
        self.crash_window(ctx);
        if self.crash_after_commit {
            ctx.log("fs: [journal-crash-test] commit record durable - halting before checkpoint (simulated crash)");
            loop { gs::task::yield_now(ctx); }
        }
        // 3. Checkpoint: write each staged block to its home LBA.
        for i in 0..n {
            let mut why = None;
            let t_blk = self.blk_begin(ctx);
            #[cfg(feature = "lost-lookup-test")]
            let lost = i == 1 && core::mem::take(&mut self.lose_checkpoint);
            #[cfg(not(feature = "lost-lookup-test"))]
            let lost = false;
            if lost { ctx.log("fs: [lost-lookup-test] the driver is gone after one block of the checkpoint"); }
            let homed = !lost && block_write_kind(ctx, self.txn_lba[i], &self.txn_blk[i], &mut why);
            self.blk_end(ctx, t_blk);
            if !homed {
                // Commit is durable: the next mount will replay this transaction. Report, but
                // the data is safe - no corruption, only a deferred checkpoint.
                self.replay_owed.set(true);
                self.note_block_fail(if lost { Some(BlockFail::Transport) } else { why });
                return Err("checkpoint write failed (will replay on next mount)");
            }
        }
        // BARRIER 3: the home blocks must be durable before the journal is invalidated, or a crash
        // could drop both the checkpoint AND the record needed to redo it. Failing here is safe so
        // long as we actually keep the journal: it still holds the committed transaction and the next
        // mount replays it. So this returns without invalidating.
        //
        // It previously said exactly that and did NOT do it - the early return was lost when this
        // switched to `durable_or_warn`, so the commit record was erased even when the home writes
        // were unconfirmed. On a drive that refuses flushes that loses the whole transaction with no
        // redo record: precisely the corruption this barrier exists to prevent, performed by the
        // barrier itself.
        if !self.durable_or_warn(ctx) {
            // Silent BY DESIGN. Mount has already stated, once, that this medium attests no
            // durability; repeating it per transaction added no fact, only volume - and on a drive
            // that never flushes it fired on every commit (50 lines in one run). Keeping the journal
            // is the right BEHAVIOUR here and it still happens; it just no longer narrates itself.
            return Ok(());
        }
        // 4. Invalidate the journal. The checkpoint above already landed every block home, so a
        // failure here is safe (the next mount re-replays this committed transaction idempotently) -
        // but log it loudly rather than silently re-replaying on every future mount (§26.7).
        if !block_write(ctx, self.journal_start, &[0u8; BLOCK]) {
            ctx.log("fs: journal invalidation failed post-commit (txn re-replays next mount; data safe)");
        }
        Ok(())
    }

    /// Commit on `Ok`, drop on `Err`. The single wrapper around a transactional operation.
    fn end_txn(&mut self, ctx: &Disk, res: Result<(), &'static str>) -> Result<(), &'static str> {
        let r = match res {
            Ok(()) => self.commit_txn(ctx),
            Err(e) => { self.abort_txn(); Err(e) }
        };
        // The superblock that was staged did not get there, so the next one is written whether or not it looks the same.
        if r.is_err() { self.sb_persisted = None; }
        r
    }

    /// Free an extent as its own small transaction (used by recursive delete, where the subtree
    /// is already unlinked so each batch is independently consistent).
    fn free_run_txn(&mut self, ctx: &Disk, first: u64, count: u64) -> Result<(), &'static str> {
        self.begin_txn();
        let r = if Self::is_large(&[(first, count)]) {
            self.mark_direct(ctx, first, count, false).and_then(|()| { self.free_blocks += count; self.persist_super(ctx) })
        } else {
            self.free_run(ctx, first, count)
        };
        self.end_txn(ctx, r)
    }

    /// Replay a committed-but-unfinished transaction at mount (idempotent). Called with the
    /// journal geometry from the just-validated superblock, before serving any request.
    /// `false` when a record may still be owed: the journal could not be read, or a block did not get home. Every
    /// other ending is a decision about the record that a second look would not change.
    fn recover(ctx: &Disk, journal_start: u64) -> bool {
        let commit = match block_read(ctx, journal_start) {
            Some(b) => b,
            None => {
                ctx.log("fs: could not READ the journal block at mount - recovery did not run. This says nothing about whether a journal is there; the tree is not known consistent, so run `drives check`.");
                return false;
            }
        };
        // NO MAGIC = NO JOURNAL. The one genuinely uneventful case, and the only silent one: this is
        // what an ordinary clean shutdown leaves behind.
        if u32_at(&commit, 0) != JOURNAL_MAGIC { return true; }
        // PAST HERE A RECORD EXISTS. Every remaining bail is a decision about a real journal and says
        // so, because "nothing was printed" must mean ONE thing, not two.
        let n = u32_at(&commit, 4) as usize;
        if n == 0 || n > TXN_CAP || 12 + n * 8 > COMMIT_CRC_OFF {
            ctx.log_fmt(format_args!("fs: the journal record is present but its BLOCK COUNT is impossible ({} of at most {}) - it was torn mid-write or is not a record at all. Applying NOTHING, which is correct: a count this size was never durably written, so the transaction was never committed and home is untouched.", n, TXN_CAP));
            return true;
        }
        if crc32(&commit[..12 + n * 8]) != u32_at(&commit, COMMIT_CRC_OFF) {
            // THE CUT LANDED INSIDE THE COMMIT WINDOW AND THE RECORD DID NOT SURVIVE IT.
            //
            // Correct outcome, and worth being precise about: `commit_txn` writes this record only
            // after every staged block is durable, and no home block moves until it is durable in
            // turn. A record whose own CRC fails therefore never authorised anything - the
            // transaction was not committed, home is untouched, and the filesystem is consistent.
            // Discarding is the design, not a fallback.
            //
            // It is reported because it is EVIDENCE. A clean mount with no message means the cut
            // missed the window; this message means it hit the window and the device did not finish
            // the record. Those are different facts about the hardware, and 6.1's backend-conditional
            // guarantee turns on exactly which one a given board produces.
            ctx.log_fmt(format_args!("fs: the journal record is present but TORN - its own CRC does not match ({} block(s) claimed). Applying NOTHING, which is correct: the record was never durably written, so the transaction was never committed and HOME IS UNTOUCHED. What this tells you is that the power was lost INSIDE the commit window rather than outside it.", n));
            return true;
        }
        // VERIFY THE PAYLOAD BEFORE APPLYING ANY OF IT. Read every staged block first and check it
        // against the checksum the commit recorded. A transaction whose blocks do not match is one the
        // device never durably wrote - replaying it would copy garbage over live metadata, which is
        // strictly worse than not replaying at all. Discard it whole: that is the documented "crash
        // before the commit landed" outcome, home untouched, and it is a state the filesystem is
        // designed to be in. Loudly, never silently (invariant 12).
        // TWO PASSES, not one buffered pass. Holding all TXN_CAP staged blocks to verify-then-write
        // would put 28 KiB on the stack, on top of the 28 KiB the `Fs` staging array already occupies -
        // the heap reflex in stack form (§26.6.1). Reading each block twice costs a bounded number of
        // extra reads, once per mount, and keeps the frame to a 224-byte checksum table.
        let mut per = [0u8; TXN_CAP * 4];
        for i in 0..n {
            match block_read(ctx, journal_start + 1 + i as u64) {
                Some(blk) => per[i * 4..i * 4 + 4].copy_from_slice(&crc32(&blk).to_le_bytes()),
                None => {
                    ctx.log("fs: journal replay could not READ its own staged blocks - left intact, retries next mount");
                    return false;
                }
            }
        }
        if crc32(&per[..n * 4]) != u32_at(&commit, 8 + n * 8) {
            // Do NOT destroy the record on a single mismatch, and do NOT claim home is untouched.
            //
            // Two things were wrong here. First the asymmetry: a REPORTED read failure left the journal
            // intact to retry next mount, while a SILENT bad read - the less trustworthy signal, and the
            // likelier one on a just-revived device - zeroed the record immediately and discarded a
            // committed transaction for good. One transient sector was enough. Second the claim: the
            // message asserted "home is untouched, this is the crash-before-commit outcome", which the
            // code cannot know. `commit_txn` writes the commit record BEFORE the checkpoint loop, so a
            // failure part-way through the checkpoint leaves the record durable and home PARTIALLY
            // applied. Discarding there converts a repairable torn state into a permanent one - while
            // announcing that it was safe. §26.7: a recovery that fails must stay as visible as the
            // fault, not narrate a success it did not achieve.
            //
            // So: leave the journal alone, say what is actually known, and degrade. `drives check`
            // rebuilds the bitmap from the tree and is the tool for exactly this.
            ctx.log("fs: journal payload does NOT match its commit record - the device did not durably write what the record authorises. Leaving the journal INTACT and applying NOTHING. Home blocks may be PARTIALLY applied (the commit record is written before the checkpoint), so the tree is not known consistent: run `drives check`. This will be re-verified on the next mount.");
            return true;
        }
        // Pass 2: apply - re-verifying EACH block against the checksum pass 1 computed for it.
        //
        // Without this the payload check covers bytes that are then thrown away: pass 1 verifies one
        // read, pass 2 writes home a DIFFERENT read of the same LBA. A device that returns a stale or
        // partial sector without reporting an error - precisely what a just-revived USB device does -
        // slips past the check for the one block that gets written over live metadata. The guarantee
        // has to cover the bytes actually applied, not a previous sight of them.
        let mut replayed_ok = true;
        for i in 0..n {
            let lba = u64_at(&commit, 8 + i * 8);
            match block_read(ctx, journal_start + 1 + i as u64) {
                Some(blk) => {
                    if crc32(&blk).to_le_bytes() != per[i * 4..i * 4 + 4] {
                        ctx.log("fs: journal block changed between verify and apply - aborting the replay with the journal INTACT (it will be re-verified next mount); home is not written from unchecked bytes");
                        return false;
                    }
                    if !block_write(ctx, lba, &blk) { replayed_ok = false; }
                    // PAUSE PART-WAY THROUGH THE REPLAY (`crash-window-replay` build only).
                    //
                    // After the FIRST home block has landed and before the rest have: the journal is
                    // still intact (it is invalidated only once every block is home), so a machine
                    // killed here must recover again on the next boot and finish the job. That is the
                    // "recovery is restartable" claim, and until this existed it was a comment.
                    //
                    // Deliberately after the first write rather than before any: pausing before the
                    // loop does anything is just the `crash-window` case again, and would prove the
                    // same thing twice.
                    if i == 0 { Self::replay_window(ctx); }
                }
                None => replayed_ok = false,
            }
        }
        if replayed_ok {
            // Invalidate ONLY once every block landed home. On a replay I/O failure, leave the journal
            // intact so the next mount re-replays (idempotent) - never clear a half-applied commit
            // (§26.7: a silent clear here would lose a committed transaction).
            if !block_write(ctx, journal_start, &[0u8; BLOCK]) {
                ctx.log("fs: journal invalidation failed after recovery (re-replays next mount)");
            }
            ctx.log_fmt(format_args!("fs: journal recovered {} block(s) from an interrupted write", n));
        } else {
            ctx.log("fs: journal replay hit a block I/O error - left intact, re-replays on next mount");
        }
        replayed_ok
    }

    /// Hold a journal REPLAY open part-way through (`crash-window-replay` build only).
///
/// Unconditional in that build, because `recover` runs before a mount exists and so has no per-request
/// state to arm from. That is acceptable for a test build and would not be for any other.
#[cfg(feature = "crash-window-replay")]
fn replay_window(ctx: &Disk) {
    ctx.log("fs: [replay-window] A REPLAY IS HALF APPLIED - CUT THE POWER NOW (8s). The journal is still intact, so the next boot must finish it.");
    for left in (1..=8u64).rev() {
        ctx.log_fmt(format_args!("fs: [replay-window] {}...", left));
        gs::task::sleep_ms(ctx, 1000);
    }
    ctx.log("fs: [replay-window] window closed - finishing the replay normally.");
}
#[cfg(not(feature = "crash-window-replay"))]
fn replay_window(_ctx: &Disk) {}

/// Format the disk as an empty GSFS0008 sized to `capacity`, then mount. Same layout
    /// `osdev format_superblock` writes. `drives flash`; only ever user-initiated (§3.12).
    /// Format, constructing into `out` for the reason `mount_into` documents: `Fs` is 36 KiB and a
    /// by-value return costs a copy of it in every caller that stores the result.
    fn format_into(ctx: &Disk, label: &[u8], flags: u32, out: &mut Option<Fs>)
        -> Result<(), &'static str> {
        let total_blocks = ctx.divide()?;
        let bitmap_start: u64 = 1;
        let bitmap_blocks = (total_blocks + BITS_PER_BMBLOCK - 1) / BITS_PER_BMBLOCK;
        // Reserve the journal region between the bitmap and the data region (GSFS0008).
        let journal_start = bitmap_start + bitmap_blocks;
        let journal_blocks = JOURNAL_BLOCKS;
        let data_start = journal_start + journal_blocks;
        let root_first_block = data_start;
        let root_block_count: u64 = 1;
        let used_through = data_start + root_block_count;
        // The backup superblock occupies the last block (`total_blocks-1`); it is reserved out
        // of the data region, so the disk must be big enough for the system blocks + a backup.
        if total_blocks < used_through + 2 {
            return Err("disk too small for a filesystem");
        }
        let backup_lba = total_blocks - 1;
        let free_blocks = total_blocks - used_through - 1; // -1 for the reserved backup block

        let mut sb = [0u8; BLOCK];
        sb[0..8].copy_from_slice(SB_MAGIC);
        sb[8..12].copy_from_slice(&SB_VERSION.to_le_bytes());
        sb[12..16].copy_from_slice(&(BLOCK as u32).to_le_bytes());
        sb[16..24].copy_from_slice(&total_blocks.to_le_bytes());
        sb[24..32].copy_from_slice(&bitmap_start.to_le_bytes());
        sb[32..40].copy_from_slice(&bitmap_blocks.to_le_bytes());
        sb[40..48].copy_from_slice(&data_start.to_le_bytes());
        sb[48..56].copy_from_slice(&root_first_block.to_le_bytes());
        sb[56..64].copy_from_slice(&root_block_count.to_le_bytes());
        sb[64..72].copy_from_slice(&free_blocks.to_le_bytes());
        sb[72..76].copy_from_slice(&flags.to_le_bytes());
        let ll = label.len().min(LABEL_MAX);
        sb[76] = ll as u8;
        sb[77..77 + ll].copy_from_slice(&label[..ll]);
        sb[108..116].copy_from_slice(&journal_start.to_le_bytes());
        sb[116..124].copy_from_slice(&journal_blocks.to_le_bytes());
        // Feature masks (GSFS0008): a fresh disk always has the backup superblock (compat), no
        // ro_compat feature, and no fragmented file yet (incompat gains EXTENTS lazily, on first
        // fragmentation - see `alloc_file`).
        sb[FEAT_COMPAT_OFF..FEAT_COMPAT_OFF + 4].copy_from_slice(&FEAT_COMPAT_BACKUP_SB.to_le_bytes());
        sb[FEAT_RO_COMPAT_OFF..FEAT_RO_COMPAT_OFF + 4].copy_from_slice(&0u32.to_le_bytes());
        sb[FEAT_INCOMPAT_OFF..FEAT_INCOMPAT_OFF + 4].copy_from_slice(&0u32.to_le_bytes());
        let sb_crc = crc32(&sb[..SB_CRC_OFF]);
        sb[SB_CRC_OFF..SB_CRC_OFF + 4].copy_from_slice(&sb_crc.to_le_bytes());
        let id = new_id(ctx);
        put_ids(&mut sb, id, 0);
        if !ctx.visiting.get() { ctx.id.set(id); }
        // Write the superblock to BOTH the primary (LBA 0) and the backup (last LBA) copies.
        if !block_write(ctx, 0, &sb) { return Err("superblock write failed"); }
        if !block_write(ctx, backup_lba, &sb) { return Err("backup superblock write failed"); }

        // Zero the bitmap region in one batched op (driver writes multi-sector zero runs -
        // keeps `drives flash` fast even on a 122 GB disk), then mark [0..used_through) used.
        if !block_write_zeros(ctx, bitmap_start, bitmap_blocks) { return Err("bitmap init failed"); }
        let mut b = 0u64;
        while b < used_through {
            let bm_blk = bitmap_start + b / BITS_PER_BMBLOCK;
            let mut blk = block_read(ctx, bm_blk).ok_or("bitmap read failed")?;
            let base = (b / BITS_PER_BMBLOCK) * BITS_PER_BMBLOCK;
            let stop = used_through.min(base + BITS_PER_BMBLOCK);
            while b < stop {
                let w = (b - base) as usize;
                blk[w / 8] |= 1 << (w % 8);
                b += 1;
            }
            if !block_write(ctx, bm_blk, &blk) { return Err("bitmap write failed"); }
        }
        // Reserve the backup superblock's block (`backup_lba`) so the allocator never hands it
        // out for file data and overwrites the backup.
        {
            let bm_blk = bitmap_start + backup_lba / BITS_PER_BMBLOCK;
            let mut blk = block_read(ctx, bm_blk).ok_or("bitmap read failed")?;
            let w = (backup_lba % BITS_PER_BMBLOCK) as usize;
            blk[w / 8] |= 1 << (w % 8);
            if !block_write(ctx, bm_blk, &blk) { return Err("bitmap write failed"); }
        }
        // Empty root directory block (stamped with its CRC trailer via dir_write).
        let mut root = [0u8; BLOCK];
        if !dir_write(ctx, root_first_block, &mut root) { return Err("root dir init failed"); }
        // Clear the journal commit block so a re-flash of a previously-used disk can't replay a
        // stale transaction (a fresh host image is already zeroed here).
        if !block_write(ctx, journal_start, &[0u8; BLOCK]) { return Err("journal init failed"); }
        // Everything above is only ACKNOWLEDGED until the medium confirms it. Without this the root
        // directory - written last, and so still in the device's buffer - was lost to a power-cycle
        // moments later, leaving a disk whose superblock said "formatted" and whose file tree was
        // unreadable. A drive that cannot flush cannot be made to, so this warns and completes
        // rather than failing the format - refusing would brick such a drive for a guarantee it was
        // never going to give. (An earlier comment here read "a format that cannot be made durable
        // is a failed format, and says so"; that described a version of the code that no longer
        // exists, and a comment asserting a behaviour the code does not have is worse than none.)
        if !block_flush(ctx) {
            ctx.log("fs: WARNING - the drive refused a cache flush; this format is written but NOT confirmed on the medium. If power is cut before the drive settles, it may come back unreadable.");
        }

        // Return the filesystem BUILT FROM WHAT WE JUST WROTE, never by reading it back. `format` used
        // to end with `Fs::mount(ctx)`, which re-reads the superblock and root - and on the ARM USB
        // stick that readback lands in the post-write stale-read window this driver is fighting: the
        // device serves the OLD block content for seconds after a write. So a format whose every write
        // SUCCEEDED was condemned by a flaky READ, and `drives flash force` failed on a disk it had just
        // correctly formatted - with no diagnosis, because the failure was a mount error swallowed into
        // a generic reply. There is nothing to re-read: every field here is a value we computed and
        // wrote microseconds ago, so constructing the Fs directly is both correct and immune to the
        // read glitch. (Same principle as td_read's re-read: a completed write must not be judged by a
        // single flaky read of the medium.)
        let mut lbl = [0u8; LABEL_MAX];
        lbl[..ll].copy_from_slice(&label[..ll]);
        *out = Some(Fs {
            total_blocks,
            bitmap_start,
            data_start,
            journal_start,
            journal_blocks,
            root_first_block,
            root_block_count,
            free_blocks,
            flags,
            id,
            then: 0,
            label: lbl,
            label_len: ll as u8,
            feat_compat: FEAT_COMPAT_BACKUP_SB,
            feat_ro_compat: 0,
            feat_incompat: 0,
            read_only: false,
            quiesced_until: 0,
            last_bad_dir_lba: core::cell::Cell::new(u64::MAX),
            flush_warned: core::cell::Cell::new(false),
            epoch: core::cell::Cell::new(gs::driver::wait::ticks(ctx)), chunks_owed: core::cell::Cell::new(false),
            io_error_seen: core::cell::Cell::new(false), read_damaged: core::cell::Cell::new(false),
            io_fail_streak: core::cell::Cell::new(0),
            runs_refused: core::cell::Cell::new(0),
            blk_ops: core::cell::Cell::new(0),
            blk_cycles: core::cell::Cell::new(0),
            clock: core::cell::Cell::new((0, 0)),
            walk_cache: core::cell::Cell::new(WalkCache::EMPTY),
            transport_fail_seen: core::cell::Cell::new(false),
            replay_owed: core::cell::Cell::new(false),
            #[cfg(feature = "lost-lookup-test")]
            lose_checkpoint: false,
            // `None` = unknown, so the first persist of this mount always writes. One write per
            // mount is the price of never assuming what is on a disk we have not written to yet.
            sb_persisted: None,
            txn_active: false,
            txn_n: 0,
            txn_overflow: false,
            txn_lba: [0; TXN_CAP],
            txn_blk: [[0u8; BLOCK]; TXN_CAP],
            crash_after_commit: false,
            crash_window_armed: false,
            open_files: [OpenFile { rid: 0, plen: 0, append_only: false, write_hwm: 0, path: [0u8; OPEN_PATH_MAX] }; MAX_OPEN],
        });
        Ok(())
    }

    fn relabel(&mut self, ctx: &Disk, label: &[u8]) -> Result<(), &'static str> {
        let ll = label.len().min(LABEL_MAX);
        self.label = [0u8; LABEL_MAX];
        self.label[..ll].copy_from_slice(&label[..ll]);
        self.label_len = ll as u8;
        self.persist_super(ctx)
    }

    /// Re-write the mutable superblock fields (free count, root extent, flags, label) from
    /// current in-memory state. Of the geometry only the size ever changes, and that once (`make_room`).
    fn persist_super(&mut self, ctx: &Disk) -> Result<(), &'static str> {
        // SKIP THE WRITE WHEN NOTHING IT WRITES HAS CHANGED.
        //
        // This runs after every mutation, and it is not free: a superblock read, a CRC, and TWO
        // staged block writes (primary + backup) inside the transaction. An overwrite that reuses a
        // file's existing blocks changes no field below - not the free count, not the root extent,
        // not the label - so all of that was pure cost.
        //
        // It is paid on the hot path of the whole system, because the shell write-throughs
        // `/users/default/history` after EVERY command: type `date` and the superblock is read, rewritten and
        // journalled twice before the clock is consulted. That is what the "stack used at the deepest
        // block call" line - documented as firing "once per mount" - was really reporting when it
        // appeared before every prompt.
        //
        // The comparison is against what was last SUCCESSFULLY persisted, so a failed write leaves
        // the record unset and the next attempt writes again. And it is a write-avoidance record
        // only: the in-memory fields stay the single source of truth (§26.4) - this never answers a
        // question, it only declines to repeat an answer.
        let want = SbFields {
            root_first_block: self.root_first_block,
            root_block_count: self.root_block_count,
            free_blocks: self.free_blocks,
            flags: self.flags,
            label_len: self.label_len,
            label: self.label,
            ids: (self.id, self.then),
            feat_compat: self.feat_compat,
            feat_ro_compat: self.feat_ro_compat,
            feat_incompat: self.feat_incompat,
        };
        if self.sb_persisted == Some(want) {
            return Ok(());
        }
        let mut sb = self.tb_read(ctx, 0).ok_or("superblock read failed")?;
        sb[16..24].copy_from_slice(&self.total_blocks.to_le_bytes());
        sb[48..56].copy_from_slice(&self.root_first_block.to_le_bytes());
        sb[56..64].copy_from_slice(&self.root_block_count.to_le_bytes());
        sb[64..72].copy_from_slice(&self.free_blocks.to_le_bytes());
        sb[72..76].copy_from_slice(&self.flags.to_le_bytes());
        let ll = (self.label_len as usize).min(LABEL_MAX);
        sb[76] = ll as u8;
        for b in &mut sb[77..77 + LABEL_MAX] { *b = 0; }
        sb[77..77 + ll].copy_from_slice(&self.label[..ll]);
        // Journal geometry (@108..124) is fixed at format and rides through untouched.
        // Feature masks (GSFS0008): preserved across writes; `feat_incompat` may have gained
        // FEAT_INCOMPAT_EXTENTS since mount (first fragmentation), so write the live values.
        sb[FEAT_COMPAT_OFF..FEAT_COMPAT_OFF + 4].copy_from_slice(&self.feat_compat.to_le_bytes());
        sb[FEAT_RO_COMPAT_OFF..FEAT_RO_COMPAT_OFF + 4].copy_from_slice(&self.feat_ro_compat.to_le_bytes());
        sb[FEAT_INCOMPAT_OFF..FEAT_INCOMPAT_OFF + 4].copy_from_slice(&self.feat_incompat.to_le_bytes());
        // Re-stamp the integrity CRC over the updated superblock - now covering the masks (§3.12).
        let sb_crc = crc32(&sb[..SB_CRC_OFF]);
        sb[SB_CRC_OFF..SB_CRC_OFF + 4].copy_from_slice(&sb_crc.to_le_bytes());
        put_ids(&mut sb, self.id, self.then);
        // Write BOTH copies - primary (LBA 0) and backup (last LBA) - staged in the same
        // transaction, so they commit atomically and the backup never lags the primary.
        if !self.tb_write(ctx, 0, &sb) { return Err("superblock write failed"); }
        if !self.tb_write(ctx, self.total_blocks - 1, &sb) { return Err("backup superblock write failed"); }
        // Only now, after BOTH copies are staged successfully.
        self.sb_persisted = Some(want);
        Ok(())
    }

    // ── free bitmap (read on demand; the only global structure) ───────────────
    /// Allocate a contiguous run of `n` free blocks; mark them used; update the free count.
    fn alloc_run(&mut self, ctx: &Disk, n: u64) -> Result<u64, &'static str> {
        let start = self.find_run(ctx, n)?.ok_or("no space")?;
        self.bm_set_range(ctx, start, n, true)?;
        self.free_blocks = self.free_blocks.saturating_sub(n);
        self.persist_super(ctx)?;
        Ok(start)
    }

    /// Where `n` free blocks in a row begin, the first such place, or `None`. Marks nothing.
    fn find_run(&self, ctx: &Disk, n: u64) -> Result<Option<u64>, &'static str> {
        if n == 0 { return Err("zero alloc"); }
        let mut run_start: Option<u64> = None;
        let mut run_len: u64 = 0;
        let mut b = self.data_start;
        while b < self.total_blocks {
            let bm_blk = self.bitmap_start + b / BITS_PER_BMBLOCK;
            let blk = self.tb_read(ctx, bm_blk).ok_or("bitmap read failed")?;
            let base = (b / BITS_PER_BMBLOCK) * BITS_PER_BMBLOCK;
            let mut within = b - base;
            while within < BITS_PER_BMBLOCK {
                let idx = base + within;
                if idx >= self.total_blocks { break; }
                // The ROOT's own blocks are NEVER allocatable, whatever the bitmap says. The bitmap is a
                // derived view (Check rebuilds it from the tree); the root is the tree's anchor, and
                // losing it takes everything with it - the one corruption whose only remedy is a
                // reformat. Observed on hardware: a power cut mid-fsck left the bitmap inconsistent, the
                // next write was handed LBA 7699 (the root) and clobbered it with its own data, so every
                // directory read then failed its CRC. This keeps a corrupt bitmap costing some data
                // blocks instead of the whole filesystem (§26.7 - a recoverable fault must not escalate).
                let is_root = idx >= self.root_first_block
                    && idx < self.root_first_block.saturating_add(self.root_block_count);
                let used = is_root || (blk[(within / 8) as usize] >> (within % 8)) & 1 != 0;
                if used {
                    run_start = None;
                    run_len = 0;
                } else {
                    if run_start.is_none() { run_start = Some(idx); run_len = 0; }
                    run_len += 1;
                    if run_len == n {
                        return Ok(run_start);
                    }
                }
                within += 1;
            }
            b = base + BITS_PER_BMBLOCK;
        }
        Ok(None)
    }

    /// Give the end of the files' part to the system (`backlog/150`), and say where that is. Not one file is moved: with anything there it is refused and
    /// nothing is changed. A drive that has the system's part already is left as it is.
    ///
    /// The filesystem is made smaller first, as one transaction, and the table says so after that is on the drive. A stop between the two leaves a
    /// filesystem smaller than its part, which is sound, and asking again goes on from there.
    fn make_room(&mut self, ctx: &Disk) -> Result<parts::Part, &'static str> {
        const E_SMALL: &str = "it is too small, or has no partition table until it is flashed";
        if self.read_only || self.replay_owed.get() { return Err("it can only be read here"); }
        let blocks = drive_blocks(ctx).filter(|&n| n > 0).ok_or(E_IO)?;
        let (part, whole) = (ctx.part.get(), parts::layout(blocks).ok_or(E_SMALL)?);
        let (left, room) = parts::with_system(blocks, whole).ok_or(E_SMALL)?;
        if part == left { return Ok(room); }
        if part != whole { return Err(E_SMALL); }
        if self.total_blocks != left.blocks {
            if self.total_blocks != whole.blocks { return Err("its filesystem is not the size of its part"); }
            // All but the last, which is the second superblock.
            if self.any_used(ctx, left.blocks - 1, whole.blocks - 1)? { return Err("there are files at its end, where the system goes"); }
            let was = (self.total_blocks, self.free_blocks);
            self.begin_txn();
            self.sb_persisted = None;
            // The second superblock has a new place, and the old one is no longer a block of it.
            let made = self.bm_set_range(ctx, left.blocks - 1, 1, true).and_then(|()| self.bm_set_range(ctx, whole.blocks - 1, 1, false)).and_then(|()| {
                self.total_blocks = left.blocks;
                self.free_blocks = self.free_blocks.checked_sub(whole.blocks - left.blocks).ok_or("its count of free blocks is wrong: `drives check` mends it")?;
                self.persist_super(ctx)
            });
            if let Err(e) = self.end_txn(ctx, made) {
                (self.total_blocks, self.free_blocks) = was;
                self.sb_persisted = None;
                return Err(e);
            }
            ctx.log_fmt(format_args!("fs: the files have {} blocks fewer, for the system", whole.blocks - left.blocks));
        }
        // The table must not say less than the filesystem does.
        if !block_flush(ctx) { return Err("the drive does not say that it has written the files' new size"); }
        install::clear(ctx, room)?;
        if !ctx.table(blocks, true) { return Err("the partition table could not be written"); }
        ctx.part.set(left);
        if !block_flush(ctx) { return Err("the drive does not say that it has written the partition table"); }
        Ok(room)
    }

    /// Whether any block from `first` to before `end` is in use.
    fn any_used(&self, ctx: &Disk, first: u64, end: u64) -> Result<bool, &'static str> {
        let mut b = first;
        while b < end {
            let blk = self.tb_read(ctx, self.bitmap_start + b / BITS_PER_BMBLOCK).ok_or("bitmap read failed")?;
            let base = b / BITS_PER_BMBLOCK * BITS_PER_BMBLOCK;
            let stop = end.min(base + BITS_PER_BMBLOCK);
            if (b - base..stop - base).any(|w| blk[(w / 8) as usize] >> (w % 8) & 1 != 0) { return Ok(true); }
            b = stop;
        }
        Ok(false)
    }

    fn free_run(&mut self, ctx: &Disk, first: u64, count: u64) -> Result<(), &'static str> {
        if count == 0 { return Ok(()); }
        self.bm_set_range(ctx, first, count, false)?;
        self.free_blocks += count;
        self.persist_super(ctx)
    }

    /// Set/clear the bits for blocks `[first, first+count)`, one bitmap block at a time.
    fn bm_set_range(&mut self, ctx: &Disk, first: u64, count: u64, used: bool) -> Result<(), &'static str> {
        let end = first + count;
        let mut b = first;
        while b < end {
            let bm_blk = self.bitmap_start + b / BITS_PER_BMBLOCK;
            let mut blk = self.tb_read(ctx, bm_blk).ok_or("bitmap read failed")?;
            let base = (b / BITS_PER_BMBLOCK) * BITS_PER_BMBLOCK;
            let stop = end.min(base + BITS_PER_BMBLOCK);
            while b < stop {
                let w = (b - base) as usize;
                if used { blk[w / 8] |= 1 << (w % 8); } else { blk[w / 8] &= !(1 << (w % 8)); }
                b += 1;
            }
            if !self.tb_write(ctx, bm_blk, &blk) { return Err("bitmap write failed"); }
        }
        Ok(())
    }

    // ── extent lists (GSFS0008) ───────────────────────────────────────────────
    // A file is normally one contiguous extent (`ITYPE_FILE`, the fast path: data is
    // `first_block..first_block+block_count`). When no contiguous run is free, the file is
    // stored FRAGMENTED (`ITYPE_FILE_FRAG`): `first_block` → a single CRC'd **extent block**
    // (`block_count` = 1) that lists the scattered data runs. Bounded (§26.6): one extent
    // block ⇒ ≤ EXT_MAX runs; a file that would need more is refused loudly.

    /// Read and decode a fragmented file's extent block (CRC-verified). Returns the runs
    /// `(start, len)` and their count. A CRC failure is a loud refusal (§3.12), never garbage.
    fn ext_of(&self, ctx: &Disk, e: &Entry) -> Option<([(u64, u64); EXT_MAX], usize)> {
        let blk = self.tb_read(ctx, e.first_block)?;
        if u32_at(&blk, EXT_CRC_OFF) != crc32(&blk[..EXT_CRC_OFF]) {
            ctx.log_fmt(format_args!("fs: extent block CRC mismatch at lba {} - refusing", e.first_block));
            return None;
        }
        let n = (u32_at(&blk, EXT_N_OFF) as usize).min(EXT_MAX);
        let mut out = [(0u64, 0u64); EXT_MAX];
        for i in 0..n {
            let o = EXT_ENTRIES_OFF + i * EXT_ENTRY_SIZE;
            out[i] = (u64_at(&blk, o), u64_at(&blk, o + 8));
        }
        Some((out, n))
    }

    /// Build a fragmented file's extent block (`n` runs), stamp its CRC, and stage the write.
    fn ext_write(&mut self, ctx: &Disk, lba: u64, exts: &[(u64, u64); EXT_MAX], n: usize) -> bool {
        let mut blk = [0u8; BLOCK];
        blk[EXT_N_OFF..EXT_N_OFF + 4].copy_from_slice(&(n as u32).to_le_bytes());
        for i in 0..n {
            let o = EXT_ENTRIES_OFF + i * EXT_ENTRY_SIZE;
            blk[o..o + 8].copy_from_slice(&exts[i].0.to_le_bytes());
            blk[o + 8..o + 16].copy_from_slice(&exts[i].1.to_le_bytes());
        }
        let c = crc32(&blk[..EXT_CRC_OFF]);
        blk[EXT_CRC_OFF..EXT_CRC_OFF + 4].copy_from_slice(&c.to_le_bytes());
        self.tb_write(ctx, lba, &blk)
    }

    /// Find the first free run of blocks at or after `from`: returns `(start, len)` of the next
    /// maximal contiguous free span, or `None` if the disk has no free block left. Scans the
    /// bitmap one block at a time (each read honors staged writes).
    fn find_free_run(&self, ctx: &Disk, from: u64) -> Option<(u64, u64)> {
        let mut b = from.max(self.data_start);
        let mut start: Option<u64> = None;
        let mut len = 0u64;
        while b < self.total_blocks {
            let bm_blk = self.bitmap_start + b / BITS_PER_BMBLOCK;
            let blk = self.tb_read(ctx, bm_blk)?;
            let base = (b / BITS_PER_BMBLOCK) * BITS_PER_BMBLOCK;
            let mut within = b - base;
            while within < BITS_PER_BMBLOCK {
                let idx = base + within;
                if idx >= self.total_blocks { break; }
                // The ROOT's own blocks are NEVER allocatable, whatever the bitmap says. The bitmap is a
                // derived view (Check rebuilds it from the tree); the root is the tree's anchor, and
                // losing it takes everything with it - the one corruption whose only remedy is a
                // reformat. Observed on hardware: a power cut mid-fsck left the bitmap inconsistent, the
                // next write was handed LBA 7699 (the root) and clobbered it with its own data, so every
                // directory read then failed its CRC. This keeps a corrupt bitmap costing some data
                // blocks instead of the whole filesystem (§26.7 - a recoverable fault must not escalate).
                let is_root = idx >= self.root_first_block
                    && idx < self.root_first_block.saturating_add(self.root_block_count);
                let used = is_root || (blk[(within / 8) as usize] >> (within % 8)) & 1 != 0;
                if used {
                    if let Some(s) = start { return Some((s, len)); }
                } else {
                    if start.is_none() { start = Some(idx); len = 0; }
                    len += 1;
                }
                within += 1;
            }
            b = base + BITS_PER_BMBLOCK;
        }
        start.map(|s| (s, len))
    }

    /// Where a file of `blocks` data blocks would go: one run where there is one, or else up to `EXT_MAX` scattered runs and
    /// a block for the list of them. Marks nothing, so "no space" is known before anything has changed.
    fn plan_file(&self, ctx: &Disk, blocks: u64, out: &mut [(u64, u64); EXT_MAX])
        -> Result<(usize, Option<u64>), &'static str> {
        // More than the whole volume needs no look at the map, which on a large disk takes many seconds.
        if blocks > self.total_blocks { return Err("no space"); }
        if let Some(start) = self.find_run(ctx, blocks)? {
            out[0] = (start, blocks);
            return Ok((1, None));
        }
        let (mut need, mut n, mut from) = (blocks, 0usize, self.data_start);
        loop {
            let (start, len) = self.find_free_run(ctx, from).ok_or("no space")?;
            if need == 0 { return Ok((n, Some(start))); }
            if n == EXT_MAX { return Err("file too fragmented"); }
            let take = len.min(need);
            out[n] = (start, take);
            n += 1;
            need -= take;
            from = start + take;
        }
    }

    /// Is this space marked outside the transaction (`MAP_STAGED_MAX`)?
    fn is_large(runs: &[(u64, u64)]) -> bool {
        runs.iter().map(|&(s, l)| if l == 0 { 0 } else { (s + l - 1) / BITS_PER_BMBLOCK - s / BITS_PER_BMBLOCK + 1 }).sum::<u64>() > MAP_STAGED_MAX
    }

    /// Mark a run of blocks used or free straight on the disk, not through the journal. A transaction holds `TXN_CAP` blocks,
    /// which is the map of about 116 MB, so a file could not be larger than that (backlog/226).
    ///
    /// **When it is right:** only for space that no file names. Marked used BEFORE the transaction that names it commits:
    /// `commit_txn` has the disk make everything before its record durable first, so a file is never named while its space can
    /// still read as free. Marked free AFTER the transaction that took the name away. A cut in between leaves blocks that
    /// are marked used and belong to nothing, which `drives check` gives back.
    fn mark_direct(&self, ctx: &Disk, first: u64, count: u64, used: bool) -> Result<(), &'static str> {
        // A staged map block would be written over this one at the commit.
        if self.txn_active && self.txn_n != 0 { return Err("the space map is already part of this change"); }
        let end = first + count;
        let mut b = first;
        while b < end {
            let at = b / BITS_PER_BMBLOCK;
            let mut run = [[if used { 0xFF } else { 0 }; BLOCK]; WRITE_RUN_MAX];
            let mut n = 0usize;
            while n < WRITE_RUN_MAX && b < end {
                let base = (at + n as u64) * BITS_PER_BMBLOCK;
                let stop = end.min(base + BITS_PER_BMBLOCK);
                // Other files have bits in the first and the last one. Those between are this file's whole.
                if b != base || stop != base + BITS_PER_BMBLOCK {
                    run[n] = self.tb_read(ctx, self.bitmap_start + at + n as u64).ok_or("bitmap read failed")?;
                    for w in (b - base) as usize..(stop - base) as usize {
                        if used { run[n][w / 8] |= 1 << (w % 8); } else { run[n][w / 8] &= !(1 << (w % 8)); }
                    }
                }
                b = stop;
                n += 1;
            }
            let t = self.blk_begin(ctx);
            let ok = block_write_run(ctx, self.bitmap_start + at, &run[..n]);
            self.blk_end(ctx, t);
            if !ok { return Err("bitmap write failed"); }
        }
        Ok(())
    }

    /// Take the space for a file of `blocks` data blocks: one run (`ITYPE_FILE`, the fast path), or scattered runs and a
    /// CRC'd block listing them (`ITYPE_FILE_FRAG`). Returns the record's fields `(itype, first_block, block_count)`.
    ///
    /// It must be the first thing its transaction changes. If the entry cannot be made afterwards, `undo_alloc` gives it back.
    fn alloc_file(&mut self, ctx: &Disk, blocks: u64) -> Result<(u8, u64, u64), &'static str> {
        let mut runs = [(0u64, 0u64); EXT_MAX];
        let (n, list) = self.plan_file(ctx, blocks, &mut runs)?;
        let large = Self::is_large(&runs[..n]);
        for i in 0..n {
            let (s, l) = runs[i];
            let r = if large { self.mark_direct(ctx, s, l, true) } else { self.bm_set_range(ctx, s, l, true) };
            if let Err(why) = r {
                if large {
                    // Free again, this one too: it may be marked in part. What cannot be freed is said.
                    for &(s, l) in &runs[..=i] { let r = self.mark_direct(ctx, s, l, false); self.say_leaked(ctx, r); }
                }
                return Err(why);
            }
        }
        self.free_blocks = self.free_blocks.saturating_sub(blocks);
        let Some(list) = list else {
            self.persist_super(ctx)?;
            return Ok((ITYPE_FILE, runs[0].0, blocks));
        };
        self.bm_set_range(ctx, list, 1, true)?;
        self.free_blocks = self.free_blocks.saturating_sub(1);
        if !self.ext_write(ctx, list, &runs, n) { return Err("extent block write failed"); }
        // First fragmentation on this disk: record the EXTENTS incompat feature so a build that doesn't understand extent
        // lists refuses rather than misreads (§6.15). Staged with the rest of the write; a no-op once set.
        self.feat_incompat |= FEAT_INCOMPAT_EXTENTS;
        self.persist_super(ctx)?;
        Ok((ITYPE_FILE_FRAG, list, 1))
    }

    /// The runs of a file's data.
    fn runs_of(&self, ctx: &Disk, e: &Entry) -> Result<([(u64, u64); EXT_MAX], usize), &'static str> {
        if e.itype == ITYPE_FILE_FRAG { return self.ext_of(ctx, e).ok_or("extent block read failed"); }
        let mut runs = [(0u64, 0u64); EXT_MAX];
        runs[0] = (e.first_block, e.block_count);
        Ok((runs, 1))
    }

    /// Give a file's space back within this transaction: its runs, and the block that lists them if they are scattered.
    fn free_file(&mut self, ctx: &Disk, e: &Entry) -> Result<(), &'static str> {
        let (runs, n) = self.runs_of(ctx, e)?;
        for &(s, l) in &runs[..n] { self.free_run(ctx, s, l)?; }
        if e.itype == ITYPE_FILE_FRAG { self.free_run(ctx, e.first_block, e.block_count)?; }
        Ok(())
    }

    /// The space of a file whose entry could not be made, back again. The change ends in a refusal whatever this does.
    fn undo_alloc(&mut self, ctx: &Disk, e: &Entry) {
        let Ok((runs, n)) = self.runs_of(ctx, e) else { return };
        if !Self::is_large(&runs[..n]) { let _ = self.free_file(ctx, e); return; }
        // What was staged goes with the transaction. What was marked directly has to be marked back.
        self.begin_txn();
        self.sb_persisted = None;
        for &(s, l) in &runs[..n] {
            let r = self.mark_direct(ctx, s, l, false);
            self.say_leaked(ctx, r);
            self.free_blocks += l;
        }
        if e.itype == ITYPE_FILE_FRAG { self.free_blocks += 1; }
    }

    /// Give back the space of a file that this transaction takes the name of away, deleted or replaced. A large one is
    /// freed after that has committed: its space must not be free while a file still names it.
    fn retire_file(&mut self, ctx: &Disk, e: &Entry) -> Result<(), &'static str> {
        let (runs, n) = self.runs_of(ctx, e)?;
        if !Self::is_large(&runs[..n]) { return self.free_file(ctx, e); }
        self.commit_txn(ctx)?;
        // The name is gone, so nothing after this is the change failing (backlog/fixed/80 V4).
        for &(s, l) in &runs[..n] { let r = self.free_run_txn(ctx, s, l); self.say_leaked(ctx, r); }
        if e.itype == ITYPE_FILE_FRAG { let r = self.free_run_txn(ctx, e.first_block, e.block_count); self.say_leaked(ctx, r); }
        self.begin_txn();
        Ok(())
    }

    fn say_leaked(&self, ctx: &Disk, r: Result<(), &'static str>) {
        if let Err(why) = r {
            ctx.log_fmt(format_args!("fs: space that belongs to no file could not be freed ({}) - it stays counted as used until `drives check` gives it back", why));
        }
    }

    // ── directory tree (self-describing entries) ──────────────────────────────
    fn root_entry(&self) -> Entry {
        Entry { itype: ITYPE_DIR, sealed: false, size: 0, first_block: self.root_first_block, block_count: self.root_block_count, loc: None }
    }

    /// Find `name` among a directory's entries; returns the child (with its on-disk loc), `Ok(None)` when every
    /// block was read and none holds it.
    ///
    /// **A block that could not be read is an `Err`, never `Ok(None)`.** Everything that makes an entry asks here
    /// whether the name is taken, and "could not look" read as "it is free" put a second entry of the same name
    /// beside the first when the next read worked, as a USB stick's does (backlog/fixed/75, `osdev test fs-lostlookup`).
    fn dir_find(&self, ctx: &Disk, dir: &Entry, name: &[u8]) -> Result<Option<Entry>, &'static str> {
        for bi in 0..dir.block_count {
            let block = dir.first_block + bi;
            let blk = self.td_read(ctx, block).ok_or(DIR_UNREAD)?;
            for slot in 0..RECS_PER_BLOCK {
                let o = slot * REC_SIZE;
                if blk[o] == ITYPE_FREE { continue; }
                let nl = blk[o + 1] as usize;
                if nl == 0 || nl > NAME_MAX { continue; }
                if &blk[o + 2..o + 2 + nl] == name {
                    #[cfg(feature = "lost-lookup-test")]
                    if (self.txn_active && name.starts_with(b"flaky")) || (!self.txn_active && name.starts_with(b"shaky")) {
                        ctx.log("fs: [lost-lookup-test] the directory block holding this name could not be read, once");
                        return Err(DIR_UNREAD);
                    }
                    return Ok(Some(Entry {
                        itype: blk[o],
                        size: rec_size(&blk, o),
                        sealed: rec_is_sealed(&blk, o),
                        first_block: u64_at(&blk, o + 48),
                        block_count: u64_at(&blk, o + 56),
                        loc: Some(Loc { block, slot }),
                    }));
                }
            }
        }
        Ok(None)
    }

    /// The entry at `path`. `Ok(None)` when it is not there, and an `Err` when a directory on the way could not be
    /// read, for the same reason as `dir_find`: a client told "no such file" of a file that is there may act on it.
    /// Found by `chaos ... verify`, with `block-driver` killed between two requests (backlog/155).
    fn walk(&self, ctx: &Disk, path: &[u8]) -> Result<Option<Entry>, &'static str> {
        let cacheable = !self.txn_active && path.len() <= WALK_CACHE_PATH;
        if cacheable {
            let c = self.walk_cache.get();
            if let Some(e) = c.entry {
                if c.len == path.len() && &c.path[..c.len] == path { return Ok(Some(e)); }
            }
        }
        let mut cur = self.root_entry();
        for comp in components(path) {
            if cur.itype != ITYPE_DIR { return Ok(None); }
            let Some(next) = self.dir_find(ctx, &cur, comp)? else { return Ok(None) };
            cur = next;
        }
        if cacheable {
            let mut c = WalkCache { len: path.len(), path: [0; WALK_CACHE_PATH], entry: Some(cur) };
            c.path[..path.len()].copy_from_slice(path);
            self.walk_cache.set(c);
        }
        Ok(Some(cur))
    }

    /// (parent dir entry, last component). Walks all but the last component, and answers as `walk` does.
    fn walk_parent<'a>(&self, ctx: &Disk, path: &'a [u8]) -> Result<Option<(Entry, &'a [u8])>, &'static str> {
        let mut cur = self.root_entry();
        let mut last: Option<&[u8]> = None;
        for comp in components(path) {
            if let Some(name) = last {
                if cur.itype != ITYPE_DIR { return Ok(None); }
                let Some(next) = self.dir_find(ctx, &cur, name)? else { return Ok(None) };
                cur = next;
            }
            last = Some(comp);
        }
        Ok(last.map(|name| (cur, name)))
    }

    /// Add a record to `dir`, growing the directory if it has no free slot.
    fn dir_add(&mut self, ctx: &Disk, dir: &mut Entry, name: &[u8],
               itype: u8, size: u64, first: u64, count: u64) -> Result<(), &'static str> {
        for bi in 0..dir.block_count {
            let block = dir.first_block + bi;
            let mut blk = self.td_read(ctx, block).ok_or("dir read failed")?;
            for slot in 0..RECS_PER_BLOCK {
                if blk[slot * REC_SIZE] == ITYPE_FREE {
                    encode_rec(&mut blk, slot, itype, name, size, first, count);
                    // A new entry is modified and created at the same instant, so both times are
                    // the same now. A clock that cannot be reached yields TIME_UNKNOWN and the
                    // entry simply carries no date - never an invented one.
                    let now = self.now_epoch(ctx);
                    dir_times_set(&mut blk, slot, now, now);
                    if !self.td_write(ctx, block, &mut blk) { return Err("dir write failed"); }
                    return Ok(());
                }
            }
        }
        // No free slot - grow, then place in the fresh block.
        self.grow_dir(ctx, dir)?;
        let block = dir.first_block + dir.block_count - 1;
        let mut blk = self.td_read(ctx, block).ok_or("dir read failed")?;
        encode_rec(&mut blk, 0, itype, name, size, first, count);
        let now = self.now_epoch(ctx);
        dir_times_set(&mut blk, 0, now, now);
        if !self.td_write(ctx, block, &mut blk) { return Err("dir write failed"); }
        Ok(())
    }

    /// Grow a directory by one block: reallocate a bigger contiguous extent, copy, free the
    /// old, and persist the directory's own record (extent changed).
    fn grow_dir(&mut self, ctx: &Disk, dir: &mut Entry) -> Result<(), &'static str> {
        let new_count = dir.block_count + 1;
        let new_first = self.alloc_run(ctx, new_count)?;
        for bi in 0..dir.block_count {
            let mut blk = self.td_read(ctx, dir.first_block + bi).ok_or("dir read failed")?;
            if !self.td_write(ctx, new_first + bi, &mut blk) { return Err("dir copy failed"); }
        }
        let mut fresh = [0u8; BLOCK];
        if !self.td_write(ctx, new_first + dir.block_count, &mut fresh) { return Err("dir grow init failed"); }
        let (old_first, old_count) = (dir.first_block, dir.block_count);
        dir.first_block = new_first;
        dir.block_count = new_count;
        self.persist_entry(ctx, dir)?;
        self.free_run(ctx, old_first, old_count)
    }

    /// Write back an entry's mutable fields (size/first_block/block_count) at its loc;
    /// for the root, update the superblock instead.
    fn persist_entry(&mut self, ctx: &Disk, e: &Entry) -> Result<(), &'static str> {
        match e.loc {
            None => {
                self.root_first_block = e.first_block;
                self.root_block_count = e.block_count;
                self.persist_super(ctx)
            }
            Some(loc) => {
                let mut blk = self.td_read(ctx, loc.block).ok_or("record read failed")?;
                let o = loc.slot * REC_SIZE;
                // THE OLD SIZE IS ALREADY IN HAND, so the two times can be told apart precisely
                // rather than coarsely. A changed size is a change to the CONTENT (mtime and ctime);
                // a changed extent alone - a directory growing, a file relocating - is a change to
                // the RECORD (ctime only). That distinction is the whole reason `ctime` is recorded
                // separately: it answers "was this file edited, or just moved about?", which a backup
                // and `drives check` both care about and a single timestamp cannot express.
                let old_size = rec_size(&blk, o);
                let (old_m, _) = dir_times_get(&blk, loc.slot);
                let now = self.now_epoch(ctx);
                let mtime = if e.size != old_size { now } else { old_m };
                dir_times_set(&mut blk, loc.slot, mtime, now);
                rec_set_size(&mut blk, o, e.size);   // preserves the seal
                blk[o + 48..o + 56].copy_from_slice(&e.first_block.to_le_bytes());
                blk[o + 56..o + 64].copy_from_slice(&e.block_count.to_le_bytes());
                if !self.td_write(ctx, loc.block, &mut blk) { return Err("record write failed"); }
                Ok(())
            }
        }
    }

    fn dir_remove(&mut self, ctx: &Disk, dir: &Entry, name: &[u8]) -> Result<(), &'static str> {
        for bi in 0..dir.block_count {
            let block = dir.first_block + bi;
            let mut blk = self.td_read(ctx, block).ok_or("dir read failed")?;
            for slot in 0..RECS_PER_BLOCK {
                let o = slot * REC_SIZE;
                if blk[o] == ITYPE_FREE { continue; }
                let nl = blk[o + 1] as usize;
                if nl == 0 || nl > NAME_MAX { continue; }
                if &blk[o + 2..o + 2 + nl] == name {
                    blk[o] = ITYPE_FREE;
                    if !self.td_write(ctx, block, &mut blk) { return Err("dir write failed"); }
                    return Ok(());
                }
            }
        }
        Err("entry not found")
    }

    fn dir_is_empty(&self, ctx: &Disk, dir: &Entry) -> Option<bool> {
        for bi in 0..dir.block_count {
            let blk = self.td_read(ctx, dir.first_block + bi)?;
            for slot in 0..RECS_PER_BLOCK {
                if blk[slot * REC_SIZE] != ITYPE_FREE { return Some(false); }
            }
        }
        Some(true)
    }

    // ── operations ────────────────────────────────────────────────────────────
    fn mkdir(&mut self, ctx: &Disk, path: &[u8]) -> Result<(), &'static str> {
        let (mut parent, name) = self.walk_parent(ctx, path)?.ok_or("path not found")?;
        if parent.itype != ITYPE_DIR { return Err("parent is not a directory"); }
        if !valid_name(name) { return Err(NOT_A_NAME); }
        if self.dir_find(ctx, &parent, name)?.is_some() { return Err("already exists"); }
        let first = self.alloc_run(ctx, 1)?;
        let mut blk = [0u8; BLOCK];
        if !self.td_write(ctx, first, &mut blk) { return Err("dir block init failed"); }
        self.dir_add(ctx, &mut parent, name, ITYPE_DIR, 0, first, 1)
    }

    /// Create the standard tree on a freshly formatted disk, in one transaction, so a power cut
    /// leaves either all of it or none of it. Everything below these folders is created by its
    /// owner at first use (`docs/filesystem-layout.md`).
    fn make_layout(&mut self, ctx: &Disk) -> Result<(), &'static str> {
        self.begin_txn();
        let mut r = Ok(());
        for dir in LAYOUT {
            r = self.mkdir_parents(ctx, dir);
            if r.is_err() { break; }
        }
        self.end_txn(ctx, r)
    }

    /// `mkdir … parents`: create every missing directory along `path`. Walks component by
    /// component from root; descends into existing dirs, creates missing ones. Idempotent
    /// (a fully-existing path is OK); errors only if a component is in the way as a file.
    fn mkdir_parents(&mut self, ctx: &Disk, path: &[u8]) -> Result<(), &'static str> {
        let mut cur = self.root_entry();
        for comp in components(path) {
            if cur.itype != ITYPE_DIR { return Err("a path component is not a directory"); }
            match self.dir_find(ctx, &cur, comp)? {
                Some(child) => cur = child,
                None => {
                    if !valid_name(comp) { return Err(NOT_A_NAME); }
                    let first = self.alloc_run(ctx, 1)?;
                    let mut blk = [0u8; BLOCK];
                    if !self.td_write(ctx, first, &mut blk) { return Err("dir block init failed"); }
                    self.dir_add(ctx, &mut cur, comp, ITYPE_DIR, 0, first, 1)?;
                    cur = self.dir_find(ctx, &cur, comp)?.ok_or("created dir not found")?;
                }
            }
        }
        Ok(())
    }

    fn write_path(&mut self, ctx: &Disk, path: &[u8], data: &[u8]) -> Result<(), &'static str> {
        if data.len() > MAX_FILE_BYTES { return Err("file too large"); }
        let (mut parent, name) = self.walk_parent(ctx, path)?.ok_or("path not found")?;
        if parent.itype != ITYPE_DIR { return Err("parent is not a directory"); }
        if !valid_name(name) { return Err(NOT_A_NAME); }
        let existing = self.dir_find(ctx, &parent, name)?;
        // A sealed file is frozen: overwriting it here would be a new extent under the same name,
        // which is exactly the rewrite the seal exists to refuse.
        if existing.as_ref().map_or(false, |e| e.sealed) { return Err("file is sealed - its content cannot be changed"); }
        if let Some(ref e) = existing {
            if !is_file(e.itype) { return Err("path is a directory"); }
        }
        let blocks = ((data.len() + DATA_PAYLOAD - 1) / DATA_PAYLOAD).max(1) as u64;
        // Alloc the new file first (old still allocated), so a failure leaves the file intact;
        // free the old extent only after the record points at the new one. `alloc_file` returns
        // a contiguous extent (fast path) or a fragmented file when no contiguous run is free.
        let (itype, first, count) = self.alloc_file(ctx, blocks)?;
        // Write the data to its allocated blocks: contiguous → arithmetic; fragmented → walk the
        // extent runs the extent block just recorded (read-your-writes via the staged txn).
        if itype == ITYPE_FILE {
            for i in 0..blocks as usize {
                let s = i * DATA_PAYLOAD;
                let e = (s + DATA_PAYLOAD).min(data.len());
                let payload = if s < data.len() { &data[s..e] } else { &[][..] };
                if !data_write(ctx, first + i as u64, payload) { return Err("block write failed"); }
            }
        } else {
            let frag_e = Entry { itype, sealed: false, size: 0, first_block: first, block_count: count, loc: None };
            let (exts, ne) = self.ext_of(ctx, &frag_e).ok_or("extent block read failed")?;
            let mut produced = 0usize;
            'fill: for ei in 0..ne {
                let (s, l) = exts[ei];
                for j in 0..l {
                    let so = produced * DATA_PAYLOAD;
                    if so >= data.len() && produced > 0 { break 'fill; }
                    let eo = (so + DATA_PAYLOAD).min(data.len());
                    let payload = if so < data.len() { &data[so..eo] } else { &[][..] };
                    if !data_write(ctx, s + j, payload) { return Err("block write failed"); }
                    produced += 1;
                }
            }
        }
        match existing {
            Some(e) => {
                let ne = Entry { itype, sealed: false, size: data.len() as u64, first_block: first, block_count: count, loc: e.loc };
                self.persist_entry(ctx, &ne)?;
                self.retire_file(ctx, &e)?;
            }
            // HAND THE EXTENT BACK IF THE ENTRY CANNOT BE MADE. `alloc_file` above has already
            // taken the blocks; if `dir_add` then fails - and on a full volume it fails inside
            // `grow_dir` -> `alloc_run`, finding no room for one more directory block - the error
            // used to propagate with those blocks still reserved. Nothing referenced them
            // afterwards: not the directory, not a listing, not a walk. Only the free accounting
            // knew, and it had one block fewer to give out for the life of the volume.
            //
            // Measured by `fs-metafull`, filling a directory until a create is refused:
            //
            //     check: REPAIRED the FREE COUNT - the superblock claimed 12 free, the tree says 13
            //            (counted too little free space, off by 1)
            //
            // with a control stopping short of exhaustion reporting `ok` and nothing repaired, so
            // the strand belongs to the REFUSAL rather than to the writing.
            //
            // The `Some(e)` branch above already reasons about this ordering - "alloc the new file
            // first, free the old extent only after the record points at the new one" - and this
            // branch had no rollback at all. A failed rollback must not mask the failure that
            // caused it, so the ORIGINAL error is what the caller gets either way (26.7).
            None => match self.dir_add(ctx, &mut parent, name, itype, data.len() as u64, first, count) {
                Ok(()) => {}
                Err(why) => {
                    let orphan = Entry { itype, sealed: false, size: data.len() as u64,
                                         first_block: first, block_count: count, loc: None };
                    self.undo_alloc(ctx, &orphan);
                    return Err(why);
                }
            },
        }
        Ok(())
    }

    /// `Ok(None)` when it is not a file that is there, or is damaged (`read_damaged` says which); an `Err` when
    /// whether it is there could not be read.
    fn read_path(&self, ctx: &Disk, path: &[u8], out: &mut [u8]) -> Result<Option<usize>, &'static str> {
        self.read_damaged.set(false);
        let Some(e) = self.walk(ctx, path)? else { return Ok(None) };
        Ok(self.read_entry(ctx, e, out))
    }

    fn read_entry(&self, ctx: &Disk, e: Entry, out: &mut [u8]) -> Option<usize> {
        if !is_file(e.itype) { return None; }
        let size = e.size as usize;
        if size > out.len() { return None; }
        // From here the file exists: a block that cannot be read is DAMAGE, not absence.
        self.read_damaged.set(true);
        // Resolve the extent list once if fragmented; a contiguous file maps by arithmetic.
        let frag = if e.itype == ITYPE_FILE_FRAG { Some(self.ext_of(ctx, &e)?) } else { None };
        let nblocks = (size + DATA_PAYLOAD - 1) / DATA_PAYLOAD;
        for b in 0..nblocks {
            let start = b * DATA_PAYLOAD;
            let lba = match &frag {
                None => e.first_block + b as u64,
                Some((exts, ne)) => nth_data_block(exts, *ne, b as u64)?,
            };
            let blk = data_read(ctx, lba)?;
            let end = (start + DATA_PAYLOAD).min(size);
            out[start..end].copy_from_slice(&blk[..end - start]);
        }
        self.read_damaged.set(false);
        Some(size)
    }

    // ── large-file streaming (offset-addressed; the data path that lifts the one-message
    //    file-size cap). A big file is created once with `write_new` (which allocates the
    //    whole extent up front), filled by sequential `write_at` chunks, and read back with
    //    `read_at` chunks. No open-file/session state - each call is self-contained (§8).

    /// Create or truncate `path` to a file sized for `total` bytes: allocate a contiguous
    /// extent big enough, record it (size = `total`), and leave the data for `write_at` to
    /// fill. Like `write_path`, the new extent is allocated before the old is freed, so a
    /// failure leaves the previous file intact.
    fn write_new(&mut self, ctx: &Disk, path: &[u8], total: u64) -> Result<(), &'static str> {
        let (mut parent, name) = self.walk_parent(ctx, path)?.ok_or("path not found")?;
        if parent.itype != ITYPE_DIR { return Err("parent is not a directory"); }
        if !valid_name(name) { return Err(NOT_A_NAME); }
        let existing = self.dir_find(ctx, &parent, name)?;
        if let Some(ref e) = existing {
            if !is_file(e.itype) { return Err("path is a directory"); }
            // A SEALED FILE IS FROZEN HERE TOO, and this check was missing.
            //
            // `write_path` and `write_at` both refuse a sealed entry; this route did not, and it is
            // the one that does the most damage: it truncates the file, allocates a fresh extent and
            // writes a REPLACEMENT entry - which was constructed with `sealed: false`. So
            // `copy <anything> <sealed file>` silently UNSEALED it. The headline guarantee of the
            // whole feature is that there is no unseal, and there was one.
            //
            // The reasoning that missed it is worth recording because it sounded sufficient: the
            // seal is carried on the `Entry` that each write route walks to, so a new route "cannot
            // forget to ask". But this route does not READ the entry it replaces - it overwrites it -
            // so there was nothing to forget. Carrying a flag on a record only protects the paths
            // that consult that record.
            if e.sealed { return Err("file is sealed - its content cannot be changed"); }
        }
        // Not `(total + 507) / 508`: near 2^64 that wraps to one block, for a file that says it is enormous.
        let blocks = total.div_ceil(DATA_PAYLOAD as u64).max(1);
        let (itype, first, count) = self.alloc_file(ctx, blocks)?;
        // An empty file has a block too, and nobody will write it: without this `drives check` reads whatever was there
        // before and calls the file damaged.
        if total == 0 && !data_write(ctx, first, &[]) { return Err("block write failed"); }
        match existing {
            Some(e) => {
                // `sealed: false` is correct ONLY because the guard above proved it was not sealed.
                let ne = Entry { itype, sealed: false, size: total, first_block: first, block_count: count, loc: e.loc };
                if let Err(why) = self.persist_entry(ctx, &ne) { self.undo_alloc(ctx, &ne); return Err(why); }
                self.retire_file(ctx, &e)
            }
            None => {
                // HAND THE EXTENT BACK IF THE ENTRY CANNOT BE MADE.
                //
                // `alloc_file` above has already taken the blocks. If `dir_add` then fails - and the
                // way it fails on a full volume is `grow_dir` -> `alloc_run` finding no space for one
                // more directory block - the error propagated with those blocks still reserved.
                // Nothing referenced them afterwards: not the directory, not any listing, not a walk.
                // Only the free accounting knew, and it simply had one block fewer to give out, for
                // the life of the volume.
                //
                // Measured by `fs-metafull`, which fills a directory until a create is refused:
                //
                //     check: REPAIRED the FREE COUNT - the superblock claimed 12 free, the tree says
                //            13 (counted too little free space, off by 1)
                //
                // and its control, stopping 29 creates short of exhaustion, reports `ok` with nothing
                // repaired. So the strand is the REFUSAL, not the writing. One block per refused
                // create is the shape 3.4 of the carnage document warns about: "an allocator that
                // strands a few blocks on every refusal turns a full disk into a shrinking one, and
                // nothing in a listing would ever show it".
                //
                // The overwrite branch above already reasons about exactly this ordering ("alloc the
                // new file first ... free the old extent only after the record points at the new
                // one"); this branch had no rollback at all.
                match self.dir_add(ctx, &mut parent, name, itype, total, first, count) {
                    Ok(()) => Ok(()),
                    Err(why) => {
                        // Best effort, and the ORIGINAL error is what the caller gets either way: a
                        // failed rollback must not mask the failure that caused it (26.7).
                        let orphan = Entry { itype, sealed: false, size: total,
                                             first_block: first, block_count: count, loc: None };
                        self.undo_alloc(ctx, &orphan);
                        Err(why)
                    }
                }
            }
        }
    }

    /// Write `chunk` into an existing file at byte `offset`. The offset must be **payload-block
    /// aligned** (a multiple of DATA_PAYLOAD - clients stream in such chunks), so whole data
    /// blocks are written with no read-modify-write; the final block of a partial chunk is
    /// zero-padded. Bounded to the file's allocated extent - a write past it is a loud error.
    ///
    /// `journal` selects the durability contract (Phase J, §6.13): `false` writes the data
    /// blocks **direct** (the fast streaming path - a torn chunk is caught by the data CRC on
    /// read but not recovered); `true` **stages** them in the active transaction (`data_stage`)
    /// so the whole chunk commits atomically - a crash replays or discards it, never tears it.
    /// The journaled caller (`OP_WRITE_AT_J`) wraps this in `begin_txn`/`end_txn`.
    fn write_at(&mut self, ctx: &Disk, path: &[u8], offset: u64, chunk: &[u8], journal: bool) -> Result<(), &'static str> {
        let e = self.walk(ctx, path)?.ok_or("not found")?;
        if !is_file(e.itype) { return Err("not a file"); }
        if e.sealed { return Err("file is sealed - its content cannot be changed"); }
        if offset % DATA_PAYLOAD as u64 != 0 { return Err("unaligned offset"); }
        // The file's data-block count: a contiguous file's `block_count`, else the extents'
        // total (a fragmented file's `block_count` counts only the extent block).
        let total_blocks = match e.itype {
            ITYPE_FILE => e.block_count,
            _ => (e.size + DATA_PAYLOAD as u64 - 1) / DATA_PAYLOAD as u64,
        };
        if offset + chunk.len() as u64 > total_blocks * DATA_PAYLOAD as u64 { return Err("write past extent"); }
        let frag = if e.itype == ITYPE_FILE_FRAG { Some(self.ext_of(ctx, &e).ok_or("extent block read failed")?) } else { None };
        let base_idx = offset / DATA_PAYLOAD as u64;
        let nblk = (chunk.len() + DATA_PAYLOAD - 1) / DATA_PAYLOAD;
        // A direct write sends consecutive blocks as ONE request (`block_write_run`): a chunk of a
        // contiguous file is seven blocks in a row, which were seven round trips to `block-driver`
        // (`backlog/93` item 12). A fragmented file's run breaks where its extent does.
        let mut run = [[0u8; BLOCK]; WRITE_RUN_MAX];
        let (mut run_lba, mut run_n) = (0u64, 0usize);
        for i in 0..nblk {
            let s = i * DATA_PAYLOAD;
            let end = (s + DATA_PAYLOAD).min(chunk.len());
            let idx = base_idx + i as u64;
            let lba = match &frag {
                None => e.first_block + idx,
                Some((exts, ne)) => nth_data_block(exts, *ne, idx).ok_or("extent out of range")?,
            };
            if journal {
                if !self.data_stage(ctx, lba, &chunk[s..end]) { return Err("block write failed"); }
                continue;
            }
            if run_n > 0 && (lba != run_lba + run_n as u64 || run_n == WRITE_RUN_MAX) {
                if !block_write_run(ctx, run_lba, &run[..run_n]) { return Err("block write failed"); }
                run_n = 0;
            }
            if run_n == 0 { run_lba = lba; }
            data_block(&mut run[run_n], &chunk[s..end]);
            run_n += 1;
        }
        if run_n > 0 && !block_write_run(ctx, run_lba, &run[..run_n]) { return Err("block write failed"); }
        Ok(())
    }

    /// Stamp a file-data block's CRC32 and **stage** it in the active transaction (Phase J).
    /// The data thus rides the journal with the metadata and is checkpointed atomically; mirror
    /// of `data_write` but transaction-aware (read-your-writes via `tb_write`).
    fn data_stage(&mut self, ctx: &Disk, lba: u64, payload: &[u8]) -> bool {
        let mut blk = [0u8; BLOCK];
        let n = payload.len().min(DATA_PAYLOAD);
        blk[..n].copy_from_slice(&payload[..n]);
        let c = crc32(&blk[..DATA_PAYLOAD]);
        blk[DATA_CRC_OFF..DATA_CRC_OFF + 4].copy_from_slice(&c.to_le_bytes());
        self.tb_write(ctx, lba, &blk)
    }

    /// Read up to `len` bytes from `path` starting at byte `offset` into `out` (clamped to the
    /// file's size and `out.len()`). Returns the number of bytes read (0 at/after EOF). The
    /// offset need not be block-aligned - it reads across block boundaries as needed.
    /// Answers as `read_path` does.
    fn read_at(&self, ctx: &Disk, path: &[u8], offset: u64, len: usize, out: &mut [u8])
        -> Result<Option<usize>, &'static str> {
        self.read_damaged.set(false);
        let Some(e) = self.walk(ctx, path)? else { return Ok(None) };
        Ok(self.read_entry_at(ctx, e, offset, len, out))
    }

    /// `read_at` for more than a message holds: the bytes go beside `reply`, up to the room its caller has. Answers as `read_at` does.
    ///
    /// Each piece is read from the disk in one request, every block's CRC checked, its 508 bytes moved together in place, and handed on. What cannot be read that
    /// way (no place free, a file in short pieces, a block that does not answer) is read as a short read is, so a bad block is still found, and refused, as itself.
    #[inline(never)]
    fn read_beside(&self, ctx: &Disk, path: &[u8], offset: u64, len: usize, reply: gs::cap::Cap) -> Result<Option<usize>, &'static str> {
        self.read_damaged.set(false);
        let Some(e) = self.walk(ctx, path)? else { return Ok(None) };
        if !is_file(e.itype) { return Ok(None); }
        if offset >= e.size { return Ok(Some(0)); }
        let n = (len as u64).min(e.size - offset) as usize;
        self.read_damaged.set(true);
        let frag = if e.itype == ITYPE_FILE_FRAG {
            match self.ext_of(ctx, &e) { Some(x) => Some(x), None => return Ok(None) }
        } else { None };
        let lba_of = |idx: u64| match &frag {
            None => Some(e.first_block + idx),
            Some((exts, ne)) => nth_data_block(exts, *ne, idx),
        };
        let mut buf = [0u8; READ_BESIDE * BLOCK];
        let mut done = 0;
        while done < n {
            let pos = offset + done as u64;
            let (first_idx, within) = (pos / DATA_PAYLOAD as u64, (pos % DATA_PAYLOAD as u64) as usize);
            let blocks = (within + n - done).div_ceil(DATA_PAYLOAD).min(READ_BESIDE);
            let Some(first) = lba_of(first_idx) else { return Ok(None) };
            let mut count = 1;
            while count < blocks && lba_of(first_idx + count as u64) == Some(first + count as u64) { count += 1; }
            let got = if count > READ_RUN_MAX && block_read_beside(ctx, first, &mut buf[..count * BLOCK]) {
                let mut at = 0;
                for i in 0..count {
                    let blk = &buf[i * BLOCK..(i + 1) * BLOCK];
                    let Ok(blk) = <&[u8; BLOCK]>::try_from(blk) else { return Ok(None) };
                    if !data_crc_ok(ctx, first + i as u64, blk) { return Ok(None); }
                    let from = if i == 0 { within } else { 0 };
                    let take = (DATA_PAYLOAD - from).min(n - done - at);
                    // Never ahead of where it reads: 508 bytes are kept of each 512.
                    buf.copy_within(i * BLOCK + from..i * BLOCK + from + take, at);
                    at += take;
                }
                at
            } else {
                match self.read_entry_at(ctx, e, pos, (n - done).min(MAX_FILE_BYTES), &mut buf[..MAX_FILE_BYTES]) {
                    Some(got) if got > 0 => { self.read_damaged.set(true); got }
                    _ => return Ok(None),
                }
            };
            if gs::attach::write(ctx, reply, done, &buf[..got]).is_err() { return Err("the reader is gone"); }
            done += got;
        }
        self.read_damaged.set(false);
        Ok(Some(n))
    }

    fn read_entry_at(&self, ctx: &Disk, e: Entry, offset: u64, len: usize, out: &mut [u8]) -> Option<usize> {
        if !is_file(e.itype) { return None; }
        let size = e.size;
        if offset >= size { return Some(0); }
        let n = len.min((size - offset) as usize).min(out.len());
        // From here the file exists: a block that cannot be read is DAMAGE, not absence.
        self.read_damaged.set(true);
        let frag = if e.itype == ITYPE_FILE_FRAG { Some(self.ext_of(ctx, &e)?) } else { None };
        let lba_of = |idx: u64| -> Option<u64> {
            match &frag {
                None => Some(e.first_block + idx),
                Some((exts, ne)) => nth_data_block(exts, *ne, idx),
            }
        };
        // IN RUNS of up to `READ_RUN_MAX` consecutive data blocks, ONE block-driver request each (backlog/fixed/140):
        // read block by block, a 3556-byte `IO_CHUNK` took 7 requests, and a 9.5 MiB upload on the Pi 4 spent 15.3
        // of its 20.8 s here (2813 reads at 5.5 ms, each block a USB mass-storage command). A run that does not
        // arrive whole is read block by block, so a bad block is still found, and refused, as itself.
        let mut done = 0;
        while done < n {
            let pos = offset as usize + done;
            let first_idx = (pos / DATA_PAYLOAD) as u64;
            let last_idx = ((pos + (n - done) - 1) / DATA_PAYLOAD) as u64;
            let first_lba = lba_of(first_idx)?;
            // How many of the blocks this read still needs follow `first_lba` on the disk, up to a run.
            let mut count = 1usize;
            while count < READ_RUN_MAX && first_idx + (count as u64) <= last_idx
                && lba_of(first_idx + count as u64)? == first_lba + count as u64 {
                count += 1;
            }
            let run = if count > 1 { block_read_run(ctx, first_lba, count) } else { None };
            for i in 0..count {
                let pos = offset as usize + done;
                let lba = first_lba + i as u64;
                let blk = match &run {
                    Some(blks) if data_crc_ok(ctx, lba, &blks[i]) => blks[i],
                    Some(_) => return None,
                    None => data_read(ctx, lba)?,
                };
                let within = pos % DATA_PAYLOAD;
                let take = (DATA_PAYLOAD - within).min(n - done);
                out[done..done + take].copy_from_slice(&blk[within..within + take]);
                done += take;
            }
        }
        self.read_damaged.set(false);
        Some(n)
    }

    /// Reply: `[FS_OK, count:u8, more:u8, {name_len:u8, name, is_dir:u8, size:u64, mtime:u32, flags:u8}…]`.
    ///
    /// **`more` is 1 when entries did not fit, and it exists because this used to LIE.** The reply is
    /// one 512-byte block, so roughly 20 entries fit; a directory with more than that was listed
    /// incompletely and `count` reported only what fit. `dir` on a directory of thirty files printed
    /// twenty and said `(20 entries)` as though that were the whole truth, with nothing in the reply
    /// a client could have used to tell the difference. That is not a ceiling, it is a WRONG ANSWER,
    /// and it reached `find`, `tree`, `delete recursive` and tab completion alike (`backlog/fixed/33`).
    ///
    /// The flag does not remove the ceiling - a continuation cursor is what does that, and it is
    /// recorded rather than done. It converts a silent wrong answer into a loud partial one, which
    /// is the difference between a limitation and a defect (invariant 12, §26.7).
    ///
    /// `flags` bit 0 is SEALED. A SEPARATE byte rather than a spare bit of `is_dir`, deliberately: a
    /// consumer that missed the change would then read a sealed FILE as a DIRECTORY, which is a
    /// silent wrong answer. Getting the stride wrong instead produces visible garbage, and a loud
    /// failure is the one to choose when a mistake is possible (§26.7).
    ///
    /// The `mtime` is Phase O's, and `TIME_UNKNOWN` (0) on a volume that does not record one - a
    /// client renders that as "unknown" rather than as a date. Four bytes per entry is the cost, out
    /// of a one-block reply: a listing that used to fit ~30 entries fits ~26, and a directory with
    /// more than that was already being truncated by this bound. `backlog/fixed/33` records that ceiling,
    /// which predates this change and is not made materially worse by it.
    /// List a directory, RESUMABLY. One reply block carries roughly twenty entries; `from` says
    /// which entry to start at, and the reply says where to ask next.
    ///
    /// **This used to stop at one block and set a `more` flag, which made a long directory a
    /// question nobody could finish asking** (`backlog/fixed/33`). The flag turned a silent wrong answer
    /// into a loud partial one; it did not make the listing obtainable. It is obtainable now: a
    /// caller loops until `more` is 0.
    ///
    /// THE CURSOR IS A POSITION, NOT A HANDLE. It is an ordinal into the directory's record slots -
    /// `block_index * RECS_PER_BLOCK + slot` - encoded in the request and returned in the reply.
    /// `fs` therefore keeps NO per-client iteration state: nothing to allocate, nothing to evict,
    /// nothing to invalidate when a client dies mid-walk, and no way for one client's cursor to be
    /// disturbed by another's (§26.6 - a bound you can read off the source). A server-side iterator
    /// handle would have needed all four, and `fs` is single-threaded, so a handle would also have
    /// had to survive an arbitrary gap between pages.
    ///
    /// WHAT A MULTI-PAGE WALK ACTUALLY GUARANTEES, stated because a caller will otherwise assume
    /// the stronger thing (§26.4 - what guarantees exist must be answerable):
    ///
    ///   - An entry present and unmoved for the whole walk is returned EXACTLY ONCE.
    ///   - A record never moves between slots once written - `delete` marks its slot `ITYPE_FREE`
    ///     in place and does not compact - so a cursor cannot skip an untouched entry, which is
    ///     what makes the guarantee above hold at all.
    ///   - An entry DELETED mid-walk appears if its slot was already passed, and not otherwise.
    ///   - An entry CREATED mid-walk appears only if it lands at or after the cursor. `mkdir` and
    ///     `write` fill the first free slot, which may be a hole BEHIND the cursor, so a file
    ///     created during a walk can be missed entirely.
    ///
    /// That is the same guarantee POSIX `readdir` gives across a directory being modified, and it
    /// is the honest one: a snapshot would need either a lock held across client round trips (which
    /// would let a dead client wedge the filesystem) or a copy of the directory (unbounded).
    fn list_dir(&self, ctx: &Disk, path: &[u8], from: u32) -> Result<Option<[u8; BLOCK]>, &'static str> {
        let Some(d) = self.walk(ctx, path)? else { return Ok(None) };
        if d.itype != ITYPE_DIR { return Ok(None); }
        let mut out = [0u8; BLOCK];
        out[0] = FS_OK;
        let mut count = 0u8;
        let mut more = false;
        let mut next = 0u32;
        let mut w = DIR_HDR;   // [FS_OK, count, more, next:u32] - entries start at DIR_HDR
        let rpb = RECS_PER_BLOCK as u64;
        let start_bi = from as u64 / rpb;
        let start_slot = (from as u64 % rpb) as usize;
        'blocks: for bi in start_bi..d.block_count {
            let blk = self.td_read(ctx, d.first_block + bi).ok_or(DIR_UNREAD)?;
            let first = if bi == start_bi { start_slot } else { 0 };
            for slot in first..RECS_PER_BLOCK {
                let o = slot * REC_SIZE;
                let t = blk[o];
                if t == ITYPE_FREE { continue; }
                let nl = blk[o + 1] as usize;
                if nl == 0 || nl > NAME_MAX { continue; }
                // Out of room. Record WHERE WE STOPPED and stop - labelled, because the old `break`
                // left only the slot loop and the walk carried on reading every remaining directory
                // block to re-discover it had no room, once per entry.
                //
                // `next` names the entry that did NOT fit, so the following page starts exactly
                // here. Off by one in either direction is a duplicated or a dropped entry, and a
                // dropped one is the bug this whole change exists to remove.
                if w + 1 + nl + 1 + 8 + 4 + 1 > BLOCK || count == u8::MAX {
                    more = true;
                    next = (bi * rpb + slot as u64) as u32;
                    break 'blocks;
                }
                out[w] = nl as u8;
                out[w + 1..w + 1 + nl].copy_from_slice(&blk[o + 2..o + 2 + nl]);
                out[w + 1 + nl] = (t == ITYPE_DIR) as u8;
                out[w + 2 + nl..w + 2 + nl + 8].copy_from_slice(&rec_size(&blk, o).to_le_bytes()); // size:u64
                let (mtime, _) = dir_times_get(&blk, slot);
                out[w + 10 + nl..w + 14 + nl].copy_from_slice(&mtime.to_le_bytes());
                out[w + 14 + nl] = u8::from(rec_is_sealed(&blk, o));   // flags bit 0 = SEALED
                w += 1 + nl + 1 + 8 + 4 + 1;
                count += 1;
            }
        }
        out[1] = count;
        out[2] = u8::from(more);
        out[3..7].copy_from_slice(&next.to_le_bytes());
        Ok(Some(out))
    }

    fn rename(&mut self, ctx: &Disk, path: &[u8], newname: &[u8]) -> Result<(), &'static str> {
        if !valid_name(newname) { return Err(NOT_A_NAME); }
        let (parent, oldname) = self.walk_parent(ctx, path)?.ok_or("path not found")?;
        if parent.itype != ITYPE_DIR { return Err("parent not a directory"); }
        if self.dir_find(ctx, &parent, newname)?.is_some() { return Err("name already exists"); }
        for bi in 0..parent.block_count {
            let block = parent.first_block + bi;
            let mut blk = self.td_read(ctx, block).ok_or("dir read failed")?;
            for slot in 0..RECS_PER_BLOCK {
                let o = slot * REC_SIZE;
                if blk[o] == ITYPE_FREE { continue; }
                let nl = blk[o + 1] as usize;
                if nl == 0 || nl > NAME_MAX { continue; }
                if &blk[o + 2..o + 2 + nl] == oldname {
                    blk[o + 1] = newname.len() as u8;
                    for b in &mut blk[o + 2..o + 2 + NAME_MAX] { *b = 0; }
                    blk[o + 2..o + 2 + newname.len()].copy_from_slice(newname);
                    if !self.td_write(ctx, block, &mut blk) { return Err("dir write failed"); }
                    // The old path no longer names this file - revoke any open caps to it, so a
                    // held cap can never silently rebind to a different file later created at the
                    // old path (confused-deputy avoidance; §7.10). Same discipline as delete.
                    // Subtree revoke: if `path` is a directory, its descendants' paths change too (SEC-5).
                    self.revoke_open_subtree(ctx, path);
                    return Ok(());
                }
            }
        }
        Err("entry not found")
    }

    // ── file-as-capability: open-file table (§7.10) ───────────────────────────
    /// Open an existing file `path`: mint a delegated resource owned by fs, record
    /// `resource_id → path`, and reply `[FS_OK]` with the **file cap embedded** for the client.
    /// The client operates the file by invoking that cap (the kernel badges the request with the
    /// resource id + right; `serve_filecap` resolves it back here). Minted with `GRANT` so fs can
    /// transfer a copy; fs drops its own copy afterward (it serves via the badge, not the cap).
    fn open_file(&mut self, ctx: &Disk, path: &[u8], want: u8, tag: u8, note: &[u8], reply: gs::cap::Cap)
        -> Result<(), &'static str> {
        let e = self.walk(ctx, path)?.ok_or("not found")?;
        if !is_file(e.itype) { return Err("not a file"); }
        if path.len() > OPEN_PATH_MAX { return Err("path too long"); }
        let free = |f: &Self| f.open_files.iter().position(|o| o.rid == 0);
        let slot = match free(self) {
            Some(s) => s,
            // Full: the ones nobody holds any more go first, and only a table of files in use is refused.
            None => { self.release_unheld(ctx); free(self).ok_or("too many open files")? }
        };
        // APPEND-ONLY is a property of the RESOURCE, recorded here, and the bit never reaches the
        // kernel - see `OPEN_APPEND_ONLY`. The minted capability carries ordinary WRITE so the
        // kernel validates a write invoke exactly as it does any other; what narrows it is this
        // service, which is the only thing that can act on the resource at all (§7.10).
        let append_only = want & OPEN_APPEND_ONLY != 0;
        let kernel_rights = (want & (RIGHT_READ | RIGHT_WRITE))
            | if append_only { RIGHT_WRITE } else { 0 };
        let (rid, cap) = gs::resource::mint(ctx, kernel_rights | RIGHT_GRANT).map_err(|_| "mint failed")?;
        let mut of = OpenFile { rid, plen: path.len() as u8, append_only, write_hwm: 0, path: [0u8; OPEN_PATH_MAX] };
        of.path[..path.len()].copy_from_slice(path);
        self.open_files[slot] = of;
        // Hand a derived copy to the client; drop fs's original either way.
        let granted = match gs::cap::duplicate(ctx, cap) {
            // Carries the correlation tag like every other reply - this one is built here rather than
            // in `serve`'s buffer because it must embed the file CAPABILITY, and authority does not fit
            // in a byte buffer. Same wire shape, different construction site.
            Ok(c) => {
                // A9-7: reclaim the DERIVED cap when the send fails.
                //
                // The kernel removes an embedded cap only on a CONFIRMED transfer (§8.5), so a failed
                // send leaves `c` in our table. It was never removed on that path, so every failed
                // grant leaked a slot until the table filled and `fs` could hand out no more files.
                // Note the mirror hazard, which is why this removes ONLY on failure: on success the
                // cap is already gone, and removing it again is the stale-index bug that deleted a
                // file cap out of a reused slot (1ecfd98e).
                // The note is repeated, for a file opened on behalf of another program (`gs::settings::give`), which knows by it
                // that this is its own. Never waiting: that program need not be receiving, and must not hold `fs`.
                let mut said = [0u8; 2 + 16];
                (said[0], said[1]) = (tag, FS_OK);
                let n = note.len().min(16);
                said[2..2 + n].copy_from_slice(&note[..n]);
                match gs::ipc::try_send_granting(ctx, reply, c, &Message::from_bytes(&said[..2 + n])) {
                    Ok(()) => true,
                    Err(e) => {
                        gs::cap::remove(ctx, c);
                        ctx.log_fmt(format_args!("fs: file-cap grant send failed ({:?}) - slot reclaimed", e));
                        false
                    }
                }
            }
            Err(_)  => false,
        };
        gs::cap::remove(ctx, cap);
        if !granted {
            self.open_files[slot].rid = 0;
            let _ = gs::resource::revoke(ctx, rid); // nothing was handed out - undo the mint
            return Err("grant failed");
        }
        Ok(())
    }

    /// Resolve a delegated resource id → its file path (copied out so `self` can be reborrowed).
    /// The wall clock NOW, as epoch seconds, for stamping a record. See `CLOCK_MAX_AGE_S`.
    ///
    /// Never blocks and never fails: a clock that cannot be reached yields `TIME_UNKNOWN`, and a
    /// record stamped with it reads back as "unknown" rather than as 1970.
    fn now_epoch(&self, ctx: &Disk) -> u32 {
        let (epoch, at) = self.clock.get();
        if epoch == 0 { return TIME_UNKNOWN; }          // nobody has told us the time yet
        let age = gs::task::epoch_secs_monotonic(ctx).saturating_sub(at);
        if age < 0 || age > CLOCK_MAX_AGE_S { return TIME_UNKNOWN; }
        epoch.saturating_add(age as u32)
    }

    /// Accept a clock reading pushed by `time`. See `FS_CLOCK_PUSH`.
    fn clock_push(&self, ctx: &Disk, epoch: i64) {
        // Refuse a value that cannot be a date. A clock this service cannot believe leaves the cache
        // alone, so files keep reading "unknown" rather than acquiring a nonsense stamp.
        if epoch <= 0 || epoch >= u32::MAX as i64 { return; }
        self.clock.set((epoch as u32, gs::task::epoch_secs_monotonic(ctx)));
    }

    /// Seal a file: its content can never change again.
    ///
    /// **There is no unseal, and that is the feature.** A seal a holder can lift is a request; the
    /// value here is that nothing short of deleting the file undoes it.
    ///
    /// **What it does NOT claim.** The file can still be renamed, moved and DELETED - a seal freezes
    /// CONTENT, not existence, and deleting needs authority over the parent directory rather than
    /// over the file. Refusing deletion would make a sealed file unremovable, so a filesystem could
    /// be filled with rubbish nobody is permitted to clear: a denial of service bought with a
    /// guarantee nobody asked for. Overclaiming here would be worse than the narrower promise.
    fn seal(&mut self, ctx: &Disk, path: &[u8]) -> Result<(), &'static str> {
        let e = self.walk(ctx, path)?.ok_or("not found")?;
        if !is_file(e.itype) { return Err("only a file can be sealed"); }
        let loc = e.loc.ok_or("cannot seal the root")?;
        if e.sealed { return Ok(()); }                       // idempotent: already frozen
        // Record the FEATURE before the seal. A volume carrying a sealed file must announce it, so a
        // build that does not know the bit mounts read-only (§6.15) instead of writing through a
        // flag it cannot see. Doing it in this order means a crash between the two leaves a volume
        // that is merely cautious, never one with an invisible seal.
        if self.feat_ro_compat & FEAT_RO_COMPAT_SEALED == 0 {
            self.feat_ro_compat |= FEAT_RO_COMPAT_SEALED;
            self.persist_super(ctx)?;
        }
        let mut blk = self.td_read(ctx, loc.block).ok_or("record read failed")?;
        rec_seal(&mut blk, loc.slot * REC_SIZE);
        if !self.td_write(ctx, loc.block, &mut blk) { return Err("record write failed"); }
        ctx.log_fmt(format_args!("fs: sealed a file ({} bytes) - its content can no longer change", e.size));
        Ok(())
    }

    /// Was this resource opened APPEND-ONLY? See `OPEN_APPEND_ONLY`.
    fn open_is_append_only(&self, rid: u64) -> bool {
        self.open_files.iter().any(|o| o.rid != 0 && o.rid == rid && o.append_only)
    }

    /// How far this resource has already written. See `OpenFile::write_hwm`.
    fn open_hwm(&self, rid: u64) -> u64 {
        self.open_files.iter().find(|o| o.rid != 0 && o.rid == rid).map_or(0, |o| o.write_hwm)
    }

    /// Move the high-water mark forward. Never backward: `max`, not assignment, so an out-of-order
    /// write by a holder that is ALLOWED to seek cannot rewind the mark for one that is not.
    fn open_bump_hwm(&mut self, rid: u64, to: u64) {
        if let Some(o) = self.open_files.iter_mut().find(|o| o.rid != 0 && o.rid == rid) {
            if to > o.write_hwm { o.write_hwm = to; }
        }
    }

    fn open_path(&self, rid: u64) -> Option<([u8; OPEN_PATH_MAX], usize)> {
        self.open_files.iter()
            .find(|o| o.rid != 0 && o.rid == rid)
            .map(|o| (o.path, o.plen as usize))
    }

    /// Let go of every open file nobody holds a capability to any more. A client that is killed closes nothing, and
    /// its slot was taken until `fs` restarted; the kernel knows its capability went with it (`gs::resource::held`,
    /// CLAUDE.md 7.10; backlog/fixed/142). Asked only when the table is full, so an `fs` with room asks nothing.
    fn release_unheld(&mut self, ctx: &Disk) {
        let mut n = 0;
        for o in self.open_files.iter_mut().filter(|o| o.rid != 0) {
            // An id `fs` does not own any more (`Err`) is one nobody can use either.
            if gs::resource::held(ctx, o.rid) == Ok(true) { continue; }
            let _ = gs::resource::revoke(ctx, o.rid);
            o.rid = 0;
            n += 1;
        }
        ctx.log_fmt(format_args!(
            "fs: all {} open files were taken - released {} nobody holds any more (a program ended without closing them)",
            MAX_OPEN, n));
    }

    /// A9-3: revoke EVERY outstanding file cap this instance minted, before its state is replaced.
    ///
    /// A remount builds a fresh `Fs`, and the new one has an empty `open_files` table. Without this,
    /// caps handed out by the previous state stayed VALID at the kernel - the resource was never
    /// revoked - so a holder's next use resolved to nothing and got `FS_NOTFOUND` instead of the
    /// truthful `CapRevoked`, while the kernel-side resource leaked forever.
    ///
    /// §14.3 states the obligation this discharges: everything derived from the previous incarnation
    /// must be re-established, not silently abandoned. Revoking is how the holder LEARNS (§7.5) -
    /// a stale cap that fails loudly is recoverable, one that fails as "no such file" is a lie.
    fn revoke_all_open(&mut self, ctx: &Disk) {
        for i in 0..self.open_files.len() {
            let rid = self.open_files[i].rid;
            if rid != 0 {
                let _ = gs::resource::revoke(ctx, rid);
                self.open_files[i].rid = 0;
            }
        }
    }

    /// Free the open-file slot for `rid` (after a close/revoke). Idempotent.
    fn open_free(&mut self, rid: u64) {
        if rid == 0 { return; }
        for o in self.open_files.iter_mut() {
            if o.rid == rid { o.rid = 0; }
        }
    }

    /// Revoke every open file cap naming `path` - called on delete, so deleting a file a client
    /// holds open makes its cap fail with `CapRevoked` on next use (the revocable property, §7.5).
    fn revoke_open_by_path(&mut self, ctx: &Disk, path: &[u8]) {
        for i in 0..MAX_OPEN {
            let o = self.open_files[i];
            if o.rid != 0 && &o.path[..o.plen as usize] == path {
                let _ = gs::resource::revoke(ctx, o.rid);
                self.open_files[i].rid = 0;
            }
        }
    }

    /// True if `candidate` is `dir` itself, or a path strictly beneath the directory `dir` (i.e.
    /// `dir` followed by a `/`). The `/` guard stops `/dir` from matching a sibling like `/directory`
    /// on a raw byte prefix.
    fn path_in_subtree(candidate: &[u8], dir: &[u8]) -> bool {
        candidate == dir
            || (candidate.len() > dir.len()
                && candidate.starts_with(dir)
                && candidate[dir.len()] == b'/')
    }

    /// Revoke every open file cap for `path` OR any file beneath the directory `path` - called on
    /// `delete_tree` and directory rename/move (SEC-5). `revoke_open_by_path` matches only the exact
    /// path, so removing a directory left caps to its DESCENDANTS valid: the open-file slot leaked
    /// (eventually exhausting the table -> Open DoS), and a stale descendant cap could re-resolve to a
    /// DIFFERENT file later created at the same path (authority beyond grant). Revoking the whole
    /// subtree closes both, so the revocable property (§7.5 / §22 Test 14) holds for a subtree, not
    /// just a single file.
    fn revoke_open_subtree(&mut self, ctx: &Disk, path: &[u8]) {
        for i in 0..MAX_OPEN {
            let o = self.open_files[i];
            if o.rid != 0 && Self::path_in_subtree(&o.path[..o.plen as usize], path) {
                let _ = gs::resource::revoke(ctx, o.rid);
                self.open_files[i].rid = 0;
            }
        }
    }

    fn delete(&mut self, ctx: &Disk, path: &[u8]) -> Result<(), &'static str> {
        let e = self.walk(ctx, path)?.ok_or("not found")?;
        if e.loc.is_none() { return Err("cannot delete root"); }
        if e.itype == ITYPE_DIR && !self.dir_is_empty(ctx, &e).ok_or("dir read failed")? {
            return Err("directory not empty");
        }
        let (parent, name) = self.walk_parent(ctx, path)?.ok_or("not found")?;
        self.dir_remove(ctx, &parent, name)?;
        self.revoke_open_by_path(ctx, path); // invalidate any open file caps to the deleted file
        self.retire_file(ctx, &e)
    }

    /// `delete … recursive`: remove a file or a WHOLE subtree. Unlinks the entry from its
    /// parent, then frees the entry and every descendant via `free_subtree`. A file is just
    /// the depth-0 case (no children), so this is a strict superset of `delete`.
    /// Manages its own transactions (so it is NOT wrapped by the serve-level transaction):
    /// the unlink is one atomic transaction, then the now-unreachable subtree is reclaimed in
    /// bounded per-extent transactions - too many blocks to stage as a single atomic set.
    fn delete_tree(&mut self, ctx: &Disk, path: &[u8]) -> Result<(), &'static str> {
        let e = self.walk(ctx, path)?.ok_or("not found")?;
        if e.loc.is_none() { return Err("cannot delete root"); }
        let (parent, name) = self.walk_parent(ctx, path)?.ok_or("not found")?;
        // Atomic unlink: once this transaction commits, the subtree is unreachable. A crash
        // before it leaves the tree untouched; after it, the entry is gone.
        self.begin_txn();
        let r = self.dir_remove(ctx, &parent, name);
        self.end_txn(ctx, r)?;
        self.revoke_open_subtree(ctx, path); // revoke caps to the deleted entry AND its descendants (SEC-5)
        // Reclaim the unreachable subtree in bounded transactions. A crash here only leaks
        // blocks (nothing references them) - never corruption.
        //
        // The DELETE has happened once the unlink commits, so a failure here is not the delete
        // failing and is not reported as one: the caller was told "failed" for a tree that was gone,
        // and a retry then failed again with "not found" (`backlog/fixed/80` V4). What failed is the
        // reclaim, which leaves blocks counted as used that nothing references - said loudly, with
        // the repair (`drives check` rebuilds the bitmap from the tree).
        if let Err(why) = self.free_subtree(ctx, e.itype, e.first_block, e.block_count, 0) {
            ctx.log_fmt(format_args!(
                "fs: deleted, but reclaiming its blocks failed ({}) - they stay counted as used until `drives check` rebuilds the bitmap",
                why));
        }
        Ok(())
    }

    /// Free an entry's blocks and, if it is a directory, all of its descendants first
    /// (post-order). Bounded two ways (§26.6): a hard **depth** cap, and small stack frames -
    /// each level extracts its block's child extents into fixed locals (≤8 per block) and
    /// drops the 512-byte block buffer *before* recursing, so a frame never carries it down.
    fn free_subtree(&mut self, ctx: &Disk, itype: u8, first: u64, count: u64, depth: u32)
        -> Result<(), &'static str> {
        if depth > MAX_TREE_DEPTH { return Err("tree too deep"); }
        if itype == ITYPE_DIR {
            for bi in 0..count {
                // Scope the block read so `blk` is gone before we recurse into the children.
                let (kids, nk) = {
                    let blk = self.td_read(ctx, first + bi).ok_or("dir read failed")?;
                    let mut kids = [(0u8, 0u64, 0u64); RECS_PER_BLOCK];
                    let mut nk = 0usize;
                    for slot in 0..RECS_PER_BLOCK {
                        let o = slot * REC_SIZE;
                        if blk[o] == ITYPE_FREE { continue; }
                        kids[nk] = (blk[o], u64_at(&blk, o + 48), u64_at(&blk, o + 56));
                        nk += 1;
                    }
                    (kids, nk)
                };
                for k in 0..nk {
                    let (kt, kf, kc) = kids[k];
                    self.free_subtree(ctx, kt, kf, kc, depth + 1)?;
                }
            }
        } else if itype == ITYPE_FILE_FRAG {
            // Free the scattered data runs (each its own bounded txn) before the extent block.
            let frag_e = Entry { itype, sealed: false, size: 0, first_block: first, block_count: count, loc: None };
            if let Some((exts, ne)) = self.ext_of(ctx, &frag_e) {
                for i in 0..ne { let (s, l) = exts[i]; self.free_run_txn(ctx, s, l)?; }
            }
        }
        // Each extent freed in its own bounded transaction (the subtree is already unlinked).
        self.free_run_txn(ctx, first, count)
    }

    // ── fsck / `drives check` (Phase G) ───────────────────────────────────────
    // Recover after detection. The directory tree is the source of truth: rebuild the free
    // bitmap and free count from it (fixing any drift), and verify every block's CRC, reporting
    // (not deleting) files/dirs that fail. Writes are DIRECT (not journaled) - the operation is
    // far larger than one transaction and is idempotent (re-running converges), so a crash
    // mid-check is harmless: the tree is still truth and a re-run finishes the job.

    /// Walk the filesystem from root, rebuild the bitmap + free count, verify CRCs. Returns
    /// a [`CheckWalk`].
    /// fsck: rebuild the free bitmap and the free count from the tree, which is the truth (26.4).
    ///
    /// Returns the walk and the free count that was stored before it. **That last one is the point, and it
    /// used to be thrown away.** This overwrote `self.free_blocks` with the recomputed value and
    /// persisted it, so a volume whose stored free count had DRIFTED was silently corrected and
    /// nobody ever learned it had been wrong. A repair that reports nothing is the same shape as a
    /// silent fallback: the operator cannot tell a healthy disk from one that just had an
    /// inconsistency repaired underneath them, and an inconsistency is evidence about something else
    /// (an interrupted write, a leaked extent) that is then lost (26.7).
    ///
    /// The repair itself is unchanged and still happens. What is added is that the disagreement is
    /// REPORTED, loudly in the log and back to the caller.
    fn check(&mut self, ctx: &Disk) -> Result<(CheckWalk, u64), &'static str> {
        // COUNT THE OLD BITMAP'S SET BITS BEFORE DESTROYING IT.
        //
        // Until this existed, the one filesystem fault that actually destroys data had NO DETECTOR.
        // `check` zeroes the bitmap and rebuilds it from the tree, so a bit that was CLEAR for a
        // block a live file uses - which is what makes the allocator hand that block out and a write
        // overwrite the file - was gone before anything could notice it. The free-count comparison
        // below cannot see it either: that compares two scalars, and `alloc_run` never reads the
        // count. Proven by measuring an image offline after a journal replay: the count was off by
        // one and the bitmap was bit-for-bit correct, which is a completely different severity from
        // what the old message implied.
        //
        // One extra read pass over the bitmap region, once per `drives check`. On a 16 MiB volume
        // that is 9 blocks; on a 30 GB disk it is 15,332, which roughly doubles the walk. That is a
        // real cost, paid by an occasional operator-invoked command, to detect the failure whose
        // signature is otherwise a file quietly becoming someone else's data.
        //
        // ZERO ONLY WHAT IS NOT ALREADY ZERO, in the same pass (2026-10-27). This used to read the whole
        // bitmap and then zero the whole bitmap - on the Pi 2's 16 GB stick that is 7,634 blocks each way,
        // and on a mostly empty disk nearly every one of them is already zero, so most of a 72 s `drives
        // check` was writing zeros over zeros (`fs: op 27 took 71674332 us, 8380 block ops` against
        // `scrub`'s 602 blocks of the same tree in 2.9 s). The read pass already sees each block, so a
        // block that had a bit set - or that could not be read, whose contents are unknown - is zeroed,
        // in runs of consecutive such blocks, and the rest are left. The postcondition is unchanged: every
        // bitmap block is zero before the rebuild below.
        let bitmap_blocks = self.journal_start - self.bitmap_start;
        let mut old_set: u64 = 0;
        let mut run: Option<(u64, u64)> = None;   // (first, len) of the dirty blocks not yet zeroed
        // READ IN RUNS of up to `READ_RUN_MAX`, one request each (2026-10-27): the 7,634 single-block round
        // trips were most of what was left of a Pi 2 check once the zeroing went. A run that does not arrive
        // whole is read block by block, so an unreadable block is still found, and zeroed, as itself.
        let mut b = 0u64;
        self.runs_refused.set(0);
        while b < bitmap_blocks {
            let n = ((bitmap_blocks - b) as usize).min(READ_RUN_MAX);
            let t = self.blk_begin(ctx);
            let got = block_read_run(ctx, self.bitmap_start + b, n);
            self.blk_end(ctx, t);
            if got.is_none() { self.runs_refused.set(self.runs_refused.get() + 1); }
            for i in 0..n {
                let at = b + i as u64;
                let blk = match &got {
                    Some(blks) => Some(blks[i]),
                    None => self.block_read_m(ctx, self.bitmap_start + at),
                };
                let dirty = match blk {
                    Some(blk) => {
                        let set: u64 = blk.iter().map(|byte| byte.count_ones() as u64).sum();
                        old_set += set;
                        set != 0
                    }
                    None => true,
                };
                run = match (run, dirty) {
                    (Some((s, l)), true) if s + l == at => Some((s, l + 1)),
                    (prev, true) => { self.zero_bitmap_run(ctx, prev)?; Some((at, 1)) }
                    (prev, false) => { self.zero_bitmap_run(ctx, prev)?; None }
                };
            }
            b += n as u64;
        }
        self.zero_bitmap_run(ctx, run)?;
        // System blocks [0, data_start): superblock + bitmap + journal. Plus the backup block.
        self.bm_set_range(ctx, 0, self.data_start, true)?;
        self.bm_set_range(ctx, self.total_blocks - 1, 1, true)?;
        let mut st = CheckWalk::new(self.data_start + 1);
        let root = self.root_entry();
        let walked = self.check_subtree(ctx, root.itype, root.first_block, root.block_count, 0, &mut st);
        self.say_refused_runs(ctx, "check");
        walked?;
        // Recompute the free count from what the tree actually uses, and persist BOTH superblock
        // copies (heals a drifted free count + refreshes the backup).
        // What the rebuilt bitmap says, so the two can be compared. `st.used` is the block count the
        // tree walk marked used, which is exactly the number of bits now set.
        let new_set = st.used;
        if old_set != new_set {
            if old_set < new_set {
                // THE ONE THAT DESTROYS DATA. Bits were clear for blocks the tree uses, so
                // `alloc_run` - which chooses by scanning these bits - would have handed one out and
                // the next write would have overwritten a live file.
                ctx.log_fmt(format_args!(
                    "fs: check - THE BITMAP WAS WRONG IN THE DANGEROUS DIRECTION: {} block(s) that the tree USES had their bit CLEAR, so the allocator could have handed them out and a write would have destroyed live data. Rebuilt from the tree. Anything written since the bitmap drifted should be verified.",
                    new_set - old_set));
            } else {
                // Bits set for blocks nothing references: wasted space, reclaimed by this rebuild.
                ctx.log_fmt(format_args!(
                    "fs: check - the bitmap held {} block(s) as used that nothing references (a leak). Rebuilt from the tree; the space is back.",
                    old_set - new_set));
            }
        }
        let stored_before = self.free_blocks;
        self.free_blocks = self.total_blocks - st.used;
        if stored_before != self.free_blocks {
            // SAY IT. The numbers disagreeing means the superblock's accounting did not match the
            // tree, and the tree is the truth - so the repair is right, and the fact that a repair
            // was NEEDED is a finding about this volume that the operator must not have to infer.
            // SAY WHAT WAS MEASURED, WHICH IS THE COUNT - NOT THE BITMAP.
            //
            // This used to read "N block(s) were marked free but are in use", which describes a
            // BITMAP fault: a live file's block available for reallocation, the one failure that
            // destroys data. This check cannot see that. It compares two SCALARS - the count the
            // superblock stored against the count the tree walk just produced - and the bitmap is
            // zeroed and rebuilt before anything could compare its bits.
            //
            // The distinction is not pedantic: `alloc_run` chooses blocks by scanning the BITMAP and
            // never reads this count, so a count that is too high costs accurate reporting and
            // nothing else, while a stale bitmap bit costs a file. Measured offline on an image left
            // by a journal replay: count drifted by one, bitmap bit-for-bit correct.
            //
            // A message that names the worse fault when it measured the milder one sends its reader
            // to the wrong place, and cost exactly that here - a test assertion inherited the wording
            // and reported a data-loss risk that the evidence did not support.
            ctx.log_fmt(format_args!(
                "fs: check - the FREE COUNT disagreed with the tree: superblock said {} free, the tree says {} (off by {}, {}). The bitmap is rebuilt from the tree either way; this line is about the count only. Repaired.",
                stored_before, self.free_blocks,
                stored_before.abs_diff(self.free_blocks),
                if stored_before > self.free_blocks { "counted too much free space" }
                else { "counted too little" }));
        }
        self.persist_super(ctx)?;
        Ok((st, stored_before))
    }

    /// Mark a node's extent used, recurse into directories, verify file/dir CRCs, and count the entries that
    /// share a name. Bounded like `free_subtree` (depth cap + small frames).
    fn check_subtree(&mut self, ctx: &Disk, itype: u8, first: u64, count: u64,
                     depth: u32, st: &mut CheckWalk) -> Result<(), &'static str> {
        if depth > MAX_TREE_DEPTH { return Err("tree too deep"); }
        self.bm_set_range(ctx, first, count, true)?; // the extent is referenced → mark it used
        st.used += count;
        if itype == ITYPE_DIR {
            st.dirs += 1;
            let mut unread = false;
            for bi in 0..count {
                let (kids, nk) = {
                    match self.td_read(ctx, first + bi) {
                        Some(blk) => {
                            let mut kids = [(0u8, 0u64, 0u64, 0usize); RECS_PER_BLOCK];
                            let mut nk = 0usize;
                            for slot in 0..RECS_PER_BLOCK {
                                let o = slot * REC_SIZE;
                                if blk[o] == ITYPE_FREE { continue; }
                                kids[nk] = (blk[o], u64_at(&blk, o + 48), u64_at(&blk, o + 56), slot);
                                nk += 1;
                            }
                            (kids, nk)
                        }
                        None => { st.bad += 1; unread = true; continue; } // corrupt dir block - already logged loudly
                    }
                };
                for k in 0..nk {
                    let (kt, kf, kc, slot) = kids[k];
                    st.trail[depth as usize] = Loc { block: first + bi, slot };
                    self.check_subtree(ctx, kt, kf, kc, depth + 1, st)?;
                }
            }
            // A directory with a block nobody can read is counted bad above, and its names cannot be compared.
            if !unread {
                let dir = Entry { itype, sealed: false, size: 0, first_block: first, block_count: count, loc: None };
                if !self.check_names(ctx, &dir, depth, st) {
                    ctx.log_fmt(format_args!(
                        "fs: check - the directory at lba {} could not be read again, so its names were not all compared", first));
                    st.bad += 1;
                }
            }
        } else {
            st.files += 1;
            // Verify each data block's CRC (data_read logs a mismatch loudly). Blocks stay
            // marked used regardless - the entry references them; freeing would risk reuse.
            if itype == ITYPE_FILE_FRAG {
                // `first` (already marked above) is the extent block; its runs hold the data.
                let frag_e = Entry { itype, sealed: false, size: 0, first_block: first, block_count: count, loc: None };
                match self.ext_of(ctx, &frag_e) {
                    Some((exts, ne)) => {
                        let mut ok = true;
                        for i in 0..ne {
                            let (s, l) = exts[i];
                            self.bm_set_range(ctx, s, l, true)?; // data runs are referenced → used
                            st.used += l;
                            ok &= self.verify_run(ctx, s, l, &|j| {
                                ctx.log_fmt(format_args!(
                                    "fs: check - block {} of run {} (lba {}, len {}) failed verification{}",
                                    j + 1, i + 1, s, l,
                                    if j + 1 == l { " (LAST block of this run)" } else { "" }
                                ));
                            })?;
                        }
                        if !ok { st.bad += 1; }
                    }
                    None => { st.bad += 1; } // corrupt extent block - logged loudly
                }
            } else {
                let ok = self.verify_run(ctx, first, count, &|bi| {
                    // WHICH block of the extent, not just which LBA. `data_read` already names the
                    // lba and the two CRCs; what it cannot know is whether this is the middle of a
                    // file or its LAST block - and that distinction decides what the report MEANS.
                    // A tail block is allocated when the extent is sized and only written when data
                    // reaches it, so an unwritten tail carries no CRC stamp and reads as
                    // `stored 0x00000000` on a filesystem that is perfectly healthy. Everything
                    // else here is real damage. Reporting "1 bad" without saying which case it was
                    // is what makes `drives check` fail with no way to tell a bug from bit-rot.
                    ctx.log_fmt(format_args!(
                        "fs: check - block {} of {} in the extent at lba {} failed verification{}",
                        bi + 1, count, first,
                        if bi + 1 == count { " (this is the LAST block of the extent)" } else { "" }
                    ));
                })?;
                if !ok { st.bad += 1; }
            }
        }
        Ok(())
    }

    /// Count the entries of `dir` that share a name with an earlier one, which nothing should make and which a
    /// path can never reach (backlog/fixed/75). Reports and repairs nothing: which of them to keep is not a question
    /// the tree can answer. Returns false when a block could not be read, so not every name was compared.
    ///
    /// One pass over the directory. `seen` remembers two bits per name, so a name whose two bits are both set
    /// MAY have been met before, and only those are looked up; the lookup, which finds the first entry of a
    /// name, decides. A leaf call, so its 8 KiB is on the stack once and not once per level of the tree.
    fn check_names(&self, ctx: &Disk, dir: &Entry, depth: u32, st: &mut CheckWalk) -> bool {
        const LOGGED_MAX: u32 = 16;
        let mut seen = [0u64; 1024]; // 65,536 bits
        for bi in 0..dir.block_count {
            let block = dir.first_block + bi;
            let Some(blk) = self.td_read(ctx, block) else { return false };
            for slot in 0..RECS_PER_BLOCK {
                let o = slot * REC_SIZE;
                if blk[o] == ITYPE_FREE { continue; }
                let nl = blk[o + 1] as usize;
                if nl == 0 || nl > NAME_MAX { continue; }
                let name = &blk[o + 2..o + 2 + nl];
                let h = crc32(name);
                let mut met = true;
                for bit in [(h & 0xFFFF) as usize, (h >> 16) as usize] {
                    met &= seen[bit / 64] >> (bit % 64) & 1 != 0;
                    seen[bit / 64] |= 1 << (bit % 64);
                }
                if !met { continue; }
                match self.dir_find(ctx, dir, name) {
                    Ok(Some(e)) if e.loc.is_some_and(|l| l.block == block && l.slot == slot) => {} // the first one
                    Ok(Some(_)) => {
                        st.same_name += 1;
                        if st.same_name <= LOGGED_MAX {
                            let (path, len) = self.trail_path(ctx, &st.trail[..depth as usize], name);
                            ctx.log_fmt(format_args!(
                                "fs: check - {} is there more than once: the entry in slot {} of lba {} shares its name with an earlier one, which is the only one a path reaches{}",
                                core::str::from_utf8(&path[..len]).unwrap_or("?"), slot, block,
                                if st.same_name == LOGGED_MAX { " (no more are named here)" } else { "" }));
                            if st.same_name == 1 { (st.first, st.first_len) = (path, len); }
                        }
                    }
                    _ => return false,
                }
            }
        }
        true
    }

    /// The path of `name` in the directory `trail` leads to, read back from the records on the way. Cut, and
    /// ending in `...`, when it is longer than a path may be; a record that cannot be read is a `?`.
    ///
    /// **To be SHOWN, so it is made safe here**, once for the log and for every client that prints the reply:
    /// a disk prepared elsewhere can hold a name with an escape sequence or a `/` in it, and each byte that is
    /// not a plain printable one becomes a `.`, as `dir` shows it.
    fn trail_path(&self, ctx: &Disk, trail: &[Loc], name: &[u8]) -> ([u8; PATH_MAX], usize) {
        let mut out = [0u8; PATH_MAX];
        let mut len = 0usize;
        let mut push = |part: &[u8]| {
            let shown = part.iter().map(|&b| if (0x20..0x7f).contains(&b) && b != b'/' { b } else { b'.' });
            for b in core::iter::once(b'/').chain(shown) {
                if len == PATH_MAX { out[PATH_MAX - 3..].copy_from_slice(b"..."); return; }
                out[len] = b;
                len += 1;
            }
        };
        for l in trail {
            match self.td_read(ctx, l.block) {
                Some(blk) => {
                    let o = l.slot * REC_SIZE;
                    push(&blk[o + 2..o + 2 + (blk[o + 1] as usize).min(NAME_MAX)]);
                }
                None => push(b"?"),
            }
        }
        push(name);
        (out, len)
    }

    // ── scrub / `drives scrub` (Phase K) ──────────────────────────────────────
    // READ-ONLY integrity sweep: walk the tree and verify every referenced block's CRC,
    // reporting (files, dirs, bad, scanned). Writes NOTHING (unlike `check`, which repairs the
    // bitmap) - so it is safe to run on a healthy filesystem at whatever cadence the operator
    // sets. Without redundancy (no RAID, by design), scrub DETECTS latent bit-rot but cannot
    // repair it: a bad block is reported (and any read of it stays a loud refusal, §3.12), the
    // data is already lost. The cadence is operator-driven - GodspeedOS has no background-task
    // primitive, so "periodic" is policy (run `drives scrub` on a schedule), not a hidden timer
    // (§26.4: no silent complexity). Read-only ⇒ `&self`, no transaction.

    /// Walk the filesystem from root verifying every block's CRC; change nothing. Returns
    /// `(files, dirs, bad, scanned)`.
    /// Record the outcome of one walk read. `Err` once the device has failed `WALK_FAIL_MAX` reads in
    /// a row - not because that many bad blocks is impossible, but because a bad BLOCK fails its CRC
    /// instantly while a device that has stopped answering costs 30 s every time it is asked. The two
    /// are indistinguishable from here; the streak is what tells them apart.
    fn note_walk_read(&self, ok: bool) -> Result<(), &'static str> {
        const WALK_FAIL_MAX: u32 = 4;
        if ok {
            self.io_fail_streak.set(0);
            return Ok(());
        }
        let n = self.io_fail_streak.get() + 1;
        self.io_fail_streak.set(n);
        if n >= WALK_FAIL_MAX {
            return Err("storage stopped answering - walk abandoned");
        }
        Ok(())
    }

    /// Read `count` data blocks from `first` and verify each one's CRC, naming to `bad` the position of each that
    /// fails. `Ok(true)` is every one good; `Err` is a device that has stopped answering (`note_walk_read`).
    ///
    /// IN RUNS of up to `READ_RUN_MAX`, one request each: read singly, one 9.5 MiB file was 19,686 of the 21,505
    /// requests of a 172 s `drives check` on the Pi 2's stick. A run that does not arrive whole is read block by
    /// block, so an unreadable block is still found as itself, and `say_refused_runs` says that it happened.
    /// Never inlined: a run's buffers would otherwise be in every level of the walk's recursion (26.6.1).
    #[inline(never)]
    fn verify_run(&self, ctx: &Disk, first: u64, count: u64, bad: &dyn Fn(u64)) -> Result<bool, &'static str> {
        let mut ok = true;
        let mut at = 0u64;
        while at < count {
            let n = (count - at).min(READ_RUN_MAX as u64) as usize;
            let run = if n > 1 {
                let t = self.blk_begin(ctx);
                let got = block_read_run(ctx, first + at, n);
                self.blk_end(ctx, t);
                if got.is_none() { self.runs_refused.set(self.runs_refused.get() + 1); }
                got
            } else { None };
            for i in 0..n {
                let pos = at + i as u64;
                let good = match &run {
                    Some(blks) => data_crc_ok(ctx, first + pos, &blks[i]),
                    None => self.data_read_m(ctx, first + pos).is_some(),
                };
                self.note_walk_read(good)?;
                if !good { bad(pos); ok = false; }
            }
            at += n as u64;
        }
        Ok(ok)
    }

    /// SAID, once per walk: the fall back to single reads is correct and slow, and while it was silent it hid two
    /// bugs in the block path, each found only by counting block ops.
    fn say_refused_runs(&self, ctx: &Disk, walk: &str) {
        let n = self.runs_refused.take();
        if n > 0 {
            ctx.log_fmt(format_args!(
                "fs: {} - {} read run(s) did not arrive whole and were read block by block (correct, slower; the block path is refusing OP_READ_BLOCKS)",
                walk, n));
        }
    }

    fn scrub(&self, ctx: &Disk) -> Result<(u32, u32, u32, u64), &'static str> {
        self.runs_refused.set(0);
        let mut st = (0u32, 0u32, 0u32, 0u64); // (files, dirs, bad, scanned)
        let root = self.root_entry();
        let walked = self.scrub_subtree(ctx, root.itype, root.first_block, root.block_count, 0, &mut st);
        self.say_refused_runs(ctx, "scrub");
        walked?;
        Ok((st.0, st.1, st.2, st.3))
    }

    /// Verify a node's blocks read-only, recurse into directories. `st` is `(files, dirs, bad,
    /// scanned)`. Mirrors `check_subtree` minus every write. Bounded (depth cap + small frames).
    fn scrub_subtree(&self, ctx: &Disk, itype: u8, first: u64, count: u64,
                     depth: u32, st: &mut (u32, u32, u32, u64)) -> Result<(), &'static str> {
        if depth > MAX_TREE_DEPTH { return Err("tree too deep"); }
        if itype == ITYPE_DIR {
            st.1 += 1;
            for bi in 0..count {
                st.3 += 1; // the directory block itself (read + CRC-verified by td_read)
                let (kids, nk) = {
                    match self.td_read(ctx, first + bi) {
                        Some(blk) => {
                            let mut kids = [(0u8, 0u64, 0u64); RECS_PER_BLOCK];
                            let mut nk = 0usize;
                            for slot in 0..RECS_PER_BLOCK {
                                let o = slot * REC_SIZE;
                                if blk[o] == ITYPE_FREE { continue; }
                                kids[nk] = (blk[o], u64_at(&blk, o + 48), u64_at(&blk, o + 56));
                                nk += 1;
                            }
                            (kids, nk)
                        }
                        None => { st.2 += 1; continue; } // corrupt dir block (CRC mismatch, logged loud)
                    }
                };
                for k in 0..nk {
                    let (kt, kf, kc) = kids[k];
                    self.scrub_subtree(ctx, kt, kf, kc, depth + 1, st)?;
                }
            }
        } else {
            st.0 += 1;
            if itype == ITYPE_FILE_FRAG {
                st.3 += count; // the extent block (count == 1), read + CRC-verified by ext_of
                let frag_e = Entry { itype, sealed: false, size: 0, first_block: first, block_count: count, loc: None };
                match self.ext_of(ctx, &frag_e) {
                    Some((exts, ne)) => {
                        let mut ok = true;
                        for i in 0..ne {
                            let (s, l) = exts[i];
                            st.3 += l;
                            ok &= self.verify_run(ctx, s, l, &|_| {})?;
                        }
                        if !ok { st.2 += 1; }
                    }
                    None => { st.2 += 1; } // corrupt extent block - logged loudly
                }
            } else {
                st.3 += count;
                if !self.verify_run(ctx, first, count, &|_| {})? { st.2 += 1; }
            }
        }
        Ok(())
    }

    /// Move (relink) an entry: same data, new directory/name. Same-directory move is a
    /// rename. No data copied - only the directory entries change.
    fn move_path(&mut self, ctx: &Disk, src: &[u8], dst: &[u8]) -> Result<(), &'static str> {
        let e = self.walk(ctx, src)?.ok_or("source not found")?;
        if e.loc.is_none() { return Err("cannot move root"); }
        // ---- THE TREE MUST STAY A TREE, AND THIS SERVICE IS WHAT ENFORCES THAT ----
        //
        // Moving a directory INTO ITSELF or into its own descendant would write an entry inside the
        // subtree pointing at the subtree, then unlink the subtree from its parent: a cycle, no
        // longer reachable from the root.
        //
        // The damage that does is not a tidy error. `drives check` rebuilds the free bitmap BY
        // WALKING THE TREE (docs/persistence.md 6.11, Phase G), so blocks that are still occupied
        // but no longer reachable are marked FREE and handed to the next allocation, which
        // overwrites live data. `MAX_TREE_DEPTH` keeps a walk from hanging on such a cycle, so it
        // would present as a leak that becomes corruption rather than as a wedge.
        //
        // **The shell already refuses this, and that is not a substitute.** `cmd_move` guards both
        // cases before it ever sends the request, and it stays - catching it at the prompt gives a
        // better message than a service error. But a check in the CALLER is a convention and a check
        // in the OWNER is an enforcement: this service owns the tree, and owns the bitmap rebuild
        // that depends on the tree being acyclic. Leaving the invariant to a client means the next
        // client - a script, another service, a refactor of this one - inherits an obligation it was
        // never told about, which is authority and enforcement in different places (invariant 1).
        if path_is_ancestor(src, dst) {
            return Err("cannot move a directory into itself or its own subtree");
        }
        let (mut dparent, dname) = self.walk_parent(ctx, dst)?.ok_or("dest path not found")?;
        if dparent.itype != ITYPE_DIR { return Err("dest not a directory"); }
        if !valid_name(dname) { return Err(NOT_A_NAME); }
        if self.dir_find(ctx, &dparent, dname)?.is_some() { return Err("dest exists"); }
        let (sparent, sname) = self.walk_parent(ctx, src)?.ok_or("source not found")?;
        // Same directory → it's a rename (avoids the grow-stale-parent hazard).
        if sparent.first_block == dparent.first_block {
            return self.rename(ctx, src, dname);
        }
        self.dir_add(ctx, &mut dparent, dname, e.itype, e.size, e.first_block, e.block_count)?;
        self.dir_remove(ctx, &sparent, sname)?;
        // `src` no longer names this file - revoke any open caps to it (confused-deputy
        // avoidance, §7.10). The same-directory case above goes through `rename`, which does this.
        // Subtree revoke: if `src` is a directory, its descendants moved too (SEC-5).
        self.revoke_open_subtree(ctx, src);
        Ok(())
    }
}

// ── helpers ──────────────────────────────────────────────────────────────────
fn components(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.split(|&b| b == b'/').filter(|c| !c.is_empty())
}

/// Phase M §1c - run MALFORMED REQUESTS through the real request parser, on every boot.
///
/// The shell cannot send these. It builds well-formed requests by construction, and where it can
/// express something dangerous it refuses first - `move /a /a/b` never leaves it. So the hostile
/// shapes that a non-shell client could send had no coverage at all.
///
/// This needs no second client and no new authority, because **`serve_once` writes its reply into a
/// BUFFER rather than sending it**. The crafted payload goes through the same dispatch, the same tag
/// strip and the same length arithmetic a real request does, and the answer is inspected in memory.
/// No IPC, no test-only command in a shipping shell, no way for this to become a back door.
///
/// It runs BEFORE the volume is mounted, deliberately. With no filesystem every path-addressed op
/// short-circuits to a one-byte "no filesystem", so a thousand crafted requests cannot touch a disk -
/// and what is being tested here is the PARSER, not the operations. The operations are covered by
/// `fs-fuzz` and `fs-hostile`, against real disks.
///
/// **The assertion is that every request produces a non-empty answer.** Not the right answer - a
/// malformed request has no right answer - but SOME answer. A zero-length reply is not an answer in
/// this protocol (a caller reads a short reply as malformed), and until `e3fcf7ed` it was not even
/// delivered on three ports, so a request that produced one left its caller waiting out a deadline.
/// This project has shipped that bug before, on a different service, and it cost a day.
///
/// `#[inline(never)]`: the buffers below are a frame this service does not otherwise carry.
#[inline(never)]
fn protocol_selftest(ctx: &Disk) {
    let mut vol: Option<Fs> = None;
    let mut out = [0u8; 4096];
    let mut checked = 0u32;
    let mut empty = 0u32;
    let mut worst = 0u8;
    // The destructive requests among the probes (21 flash, 149 forced flash, 23 reset). `serve_once`
    // refuses each before its arm because `Caller::Probe` sent it, so no disk is touched whatever the
    // arms do - counted and said ONCE below, not logged per probe (`backlog/fixed/56`).
    let flashes = core::cell::Cell::new(0u32);

    let mut run = |vol: &mut Option<Fs>, p: &[u8], out: &mut [u8; 4096], checked: &mut u32,
                   empty: &mut u32, worst: &mut u8| {
        let mut len = 0usize;
        if matches!(p.first(), Some(&o) if matches!(o & 0x7F, OP_FLASH | OP_RESET)) {
            flashes.set(flashes.get() + 1);
        }
        // A capability that names nothing (`Cap::NONE`: no table has that slot, so any use is refused).
        // No arm should reach a mint or a send without a mounted volume - every one of those is behind
        // the `None => no filesystem` guard this runs under - and if one ever did, it is refused rather
        // than sent through whatever sits in slot 0, which is what `CapHandle(0)` here used to risk.
        serve_once(ctx, vol, 0, false, p, 0, gs::cap::Cap::NONE, &mut out[..], &mut len, Caller::Probe);
        *checked += 1;
        if len == 0 {
            *empty += 1;
            *worst = p.first().copied().unwrap_or(0);
        }
    };

    // 1. Nothing at all, and a lone opcode - the shapes with no arguments where one is expected.
    run(&mut vol, &[], &mut out, &mut checked, &mut empty, &mut worst);
    for op in 0u8..=255 {
        run(&mut vol, &[op], &mut out, &mut checked, &mut empty, &mut worst);
    }

    // 2. A `plen` that overruns the message. Every path-addressed op reads `[op, plen, path…]`, so a
    //    length byte claiming far more than arrived is the classic way to walk off the end of a
    //    buffer - and the classic way a service is made to read somebody else's memory.
    for op in 0u8..=40 {
        run(&mut vol, &[op, 255], &mut out, &mut checked, &mut empty, &mut worst);
        run(&mut vol, &[op, 255, b'x'], &mut out, &mut checked, &mut empty, &mut worst);
        run(&mut vol, &[op, 0], &mut out, &mut checked, &mut empty, &mut worst);
        run(&mut vol, &[op, 1], &mut out, &mut checked, &mut empty, &mut worst);
    }

    // 3. A plausible path followed by a TRUNCATED argument: the ops that read a u64 or u32 after the
    //    path (`read_at`, `write_at`, `write_new`) must not read past what arrived.
    let mut buf = [0u8; 64];
    for op in 0u8..=40 {
        for extra in [0usize, 1, 3, 7] {
            buf[0] = op;
            buf[1] = 4;
            buf[2..6].copy_from_slice(b"/abc");
            let n = 6 + extra;
            run(&mut vol, &buf[..n], &mut out, &mut checked, &mut empty, &mut worst);
        }
    }

    // 4. A path length that is exactly the whole message, and one byte beyond it - the off-by-one
    //    either side of the boundary, which is where a bounds check is right or wrong.
    for plen in [0u8, 1, 2, 3, 250, 254, 255] {
        buf[0] = OP_READ_FILE;
        buf[1] = plen;
        run(&mut vol, &buf[..2], &mut out, &mut checked, &mut empty, &mut worst);
        run(&mut vol, &buf[..3], &mut out, &mut checked, &mut empty, &mut worst);
    }

    if empty == 0 {
        ctx.log_fmt(format_args!(
            "fs: protocol selftest PASS - {} malformed requests, every one answered ({} of them flash or \
             reset requests, each refused before its arm because the probe sent it - no disk was touched)",
            checked, flashes.get()));
    } else {
        // LOUD, because the failure is invisible from the other end: the caller does not see a bad
        // reply it can name, it sees an empty one it cannot read.
        ctx.log_fmt(format_args!(
            "fs: protocol selftest FAILED - {} of {} malformed requests produced a ZERO-LENGTH reply \
             (not an answer in this protocol). Last opcode: {}",
            empty, checked, worst));
    }
}

/// Prove the path guards on EVERY boot, on every board, before a disk is touched.
///
/// Both functions are pure and the whole suite is a few dozen byte comparisons, so this costs
/// nothing and runs unconditionally rather than behind `--features selftest`. That is the point:
/// `path_is_ancestor` is what keeps the directory tree a TREE, and a guard nobody has watched run
/// is not evidence that it works. The same argument `tcp::selftest` is built on.
///
/// `#[inline(never)]`: its arrays are a frame this service does not otherwise carry.
#[inline(never)]
fn guard_selftest(ctx: &Disk) {
    let mut pass = 0u32;
    let mut fail = 0u32;
    let mut check = |ok: bool, what: &str, p: &mut u32, f: &mut u32| {
        if ok { *p += 1; } else { *f += 1; ctx.log_fmt(format_args!("fs selftest: FAIL - {}", what)); }
    };

    // ---- path_is_ancestor: the cases that must be REFUSED ----
    check(path_is_ancestor(b"/a", b"/a"), "a path is its own ancestor (move onto itself)", &mut pass, &mut fail);
    check(path_is_ancestor(b"/a", b"/a/b"), "a child is beneath its parent", &mut pass, &mut fail);
    check(path_is_ancestor(b"/a", b"/a/b/c/d"), "a deep descendant is still beneath it", &mut pass, &mut fail);
    check(path_is_ancestor(b"/", b"/anything"), "everything is beneath the root", &mut pass, &mut fail);
    check(path_is_ancestor(b"/", b"/"), "the root is its own ancestor", &mut pass, &mut fail);

    // ---- and the cases that must be ALLOWED, which is where a sloppy prefix test fails ----
    check(!path_is_ancestor(b"/a", b"/ab"), "a SIBLING sharing a prefix is not a descendant (/ab under /a)",
          &mut pass, &mut fail);
    check(!path_is_ancestor(b"/a", b"/abc/d"), "nor is a deeper path under that sibling", &mut pass, &mut fail);
    check(!path_is_ancestor(b"/a/b", b"/a"), "a parent is not beneath its own child", &mut pass, &mut fail);
    check(!path_is_ancestor(b"/a/b", b"/a/c"), "two siblings are unrelated", &mut pass, &mut fail);
    check(!path_is_ancestor(b"/abc", b"/ab"), "a shorter path is never beneath a longer one", &mut pass, &mut fail);
    check(!path_is_ancestor(b"/x", b"/y/x"), "sharing a LAST component is not being beneath it", &mut pass, &mut fail);

    // ---- valid_name: the limits, at both edges ----
    check(valid_name(b"a"), "a one-character name is valid", &mut pass, &mut fail);
    check(!valid_name(b""), "an empty name is refused", &mut pass, &mut fail);
    check(!valid_name(b"a/b"), "a name containing a separator is refused", &mut pass, &mut fail);
    check(!valid_name(b"a:b"), "a name containing a colon is refused", &mut pass, &mut fail);
    check(!valid_name(&[b'a', 0x1b, b'b']),
          "a name containing ESC is refused (it would drive the terminal)", &mut pass, &mut fail);
    check(!valid_name(&[b'a', 0x00, b'b']), "a name containing NUL is refused", &mut pass, &mut fail);
    check(!valid_name(&[b'a', 0x0a, b'b']), "a name containing a newline is refused", &mut pass, &mut fail);
    check(!valid_name(&[b'a', 0x7f, b'b']), "a name containing DEL is refused", &mut pass, &mut fail);
    check(valid_name(&[b'c', b'a', b'f', 0xc3, 0xa9]),
          "a UTF-8 name is still valid (only C0 and DEL are barred)", &mut pass, &mut fail);
    let at_max = [b'n'; NAME_MAX];
    let over_max = [b'n'; NAME_MAX + 1];
    check(valid_name(&at_max), "a name of exactly NAME_MAX is valid", &mut pass, &mut fail);
    check(!valid_name(&over_max), "a name one byte over NAME_MAX is refused", &mut pass, &mut fail);

    if fail == 0 {
        ctx.log_fmt(format_args!("fs: path guard selftest PASS - {} checks", pass));
    } else {
        ctx.log_fmt(format_args!("fs: path guard selftest FAILED - {} of {} checks", fail, pass + fail));
    }
}

/// A record's true size, with the SEALED flag masked off.
///
/// Every size read goes through here. An unmasked read would be a file eight exabytes long, and the
/// damage is not cosmetic: `write_at` bounds a fragmented file's extent by `size`, so the flag
/// leaking into that arithmetic would let a write run past the file's blocks.
fn rec_size(blk: &[u8; BLOCK], o: usize) -> u64 {
    u64_at(blk, o + 40) & !REC_SEALED_BIT
}

/// Is this record sealed - content frozen, permanently?
fn rec_is_sealed(blk: &[u8; BLOCK], o: usize) -> bool {
    u64_at(blk, o + 40) & REC_SEALED_BIT != 0
}

/// Write a size back, preserving the seal.
fn rec_set_size(blk: &mut [u8; BLOCK], o: usize, size: u64) {
    let sealed = u64_at(blk, o + 40) & REC_SEALED_BIT;
    blk[o + 40..o + 48].copy_from_slice(&((size & !REC_SEALED_BIT) | sealed).to_le_bytes());
}

/// Seal a record. There is deliberately no unseal: a seal a holder can lift is a request, not a
/// guarantee, and the whole value of this flag is that nothing short of deleting the file undoes it.
fn rec_seal(blk: &mut [u8; BLOCK], o: usize) {
    let v = u64_at(blk, o + 40) | REC_SEALED_BIT;
    blk[o + 40..o + 48].copy_from_slice(&v.to_le_bytes());
}

/// Stamp the times region's own CRC. Called by every directory-block write.
///
/// **A GSFS0008 volume is upgraded in place by this, and harmlessly.** Its times region is all
/// zeros, so the first write stamps a valid CRC over zeros - and zero IS `TIME_UNKNOWN`, so every
/// pre-existing entry keeps reading back as "unknown" while entries written from now on carry real
/// times. No migration pass, no reformat, and no date invented for a file whose date nobody knows.
fn dir_times_stamp(blk: &mut [u8; BLOCK]) {
    let c = crc32(&blk[DIR_TIMES_OFF..DIR_TIMES_CRC_OFF]);
    blk[DIR_TIMES_CRC_OFF..DIR_TIMES_CRC_OFF + 4].copy_from_slice(&c.to_le_bytes());
}

/// A slot's `(mtime, ctime)`, or `TIME_UNKNOWN` for a volume that does not record them.
///
/// The times carry their own CRC precisely so this question has an honest answer: a region that
/// fails it is not believed, and "unknown" is reported instead of a date read out of noise.
fn dir_times_get(blk: &[u8; BLOCK], slot: usize) -> (u32, u32) {
    if slot >= RECS_PER_BLOCK { return (TIME_UNKNOWN, TIME_UNKNOWN); }
    if u32_at(blk, DIR_TIMES_CRC_OFF) != crc32(&blk[DIR_TIMES_OFF..DIR_TIMES_CRC_OFF]) {
        return (TIME_UNKNOWN, TIME_UNKNOWN);
    }
    let o = DIR_TIMES_OFF + slot * DIR_TIME_PAIR;
    (u32_at(blk, o), u32_at(blk, o + 4))
}

/// Set a slot's times. The CRC is stamped by the write path, not here, so a caller cannot forget it.
fn dir_times_set(blk: &mut [u8; BLOCK], slot: usize, mtime: u32, ctime: u32) {
    if slot >= RECS_PER_BLOCK { return; }
    let o = DIR_TIMES_OFF + slot * DIR_TIME_PAIR;
    blk[o..o + 4].copy_from_slice(&mtime.to_le_bytes());
    blk[o + 4..o + 8].copy_from_slice(&ctime.to_le_bytes());
}

/// Does `dst` name `src` itself, or something beneath it?
///
/// Pure, so it is exhaustively testable without a disk - which is why the guard is expressed this
/// way rather than as a walk up the tree. Both paths arrive already absolute and normalised by the
/// caller; this compares them as byte strings.
///
/// The `/` test is what stops `/ab` reading as a child of `/a`: a descendant's path is the
/// ancestor's path followed by a SEPARATOR, never by more name.
fn path_is_ancestor(src: &[u8], dst: &[u8]) -> bool {
    if dst.len() < src.len() { return false; }
    if dst[..src.len()] != *src { return false; }
    // Same path: moving a thing onto itself.
    if dst.len() == src.len() { return true; }
    // `src` is the root ("/"), so everything is beneath it and the separator is already counted.
    if src == b"/" { return true; }
    dst[src.len()] == b'/'
}

/// May a new entry be called this?
///
/// **Control bytes are refused, and that is a security rule rather than a tidiness one.** A name is
/// DISPLAYED - by `dir`, by `tree`, by `find` - and a terminal acts on the bytes it is handed. A name
/// carrying `ESC [ 2J` clears the screen when it is listed, so a file can scroll itself, and
/// everything after it, out of the very listing meant to reveal it. Found by `osdev test fs-fuzz`
/// against a disk baked with exactly that name (`docs/gsfs-next.md` §1a).
///
/// This is only half the fix and is the half that stops it SPREADING. A disk prepared elsewhere
/// already carries whatever names it likes, and this service must still let you list and delete
/// them - so `valid_name` guards CREATE and RENAME only (`mkdir`, `write_path`, `write_new`,
/// `rename`, and the destination of a move), never lookup. The other half is the shell rendering any
/// name safely whatever it says, because a name that already exists has to be survivable.
///
/// A colon is refused because it ends the name of a drive in a path, `disc:photos` (`docs/drives.md`).
///
/// Bytes at or above 0x80 are allowed: they are UTF-8 continuation bytes, and refusing them would
/// bar every non-ASCII filename to defend against a class of attack that C0 controls already cover.
fn valid_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= NAME_MAX
        && !name.iter().any(|&b| matches!(b, b'/' | b':' | 0..=0x1F | 0x7F))
}

/// What is said of a name that [`valid_name`] refuses.
const NOT_A_NAME: &str = "not a name: it has `/` or `:` in it, or is empty or too long";

/// A regular file, contiguous (`ITYPE_FILE`) or fragmented (`ITYPE_FILE_FRAG`). Both store
/// data; they differ only in how the data blocks are located (extent-list GSFS0008).
fn is_file(itype: u8) -> bool {
    itype == ITYPE_FILE || itype == ITYPE_FILE_FRAG
}

/// Whether a file-API op writes the filesystem - gated on a READ-ONLY mount (§6.15). The
/// early-match ops (LABEL/CHECK mutate; FLASH/RESET reformat-or-wipe and are allowed; INFO/SCRUB
/// read) are guarded inline; this covers the path-addressed ops dispatched below.
/// The reasons a path walk gives when a component is not there. Each is answered FS_NOTFOUND.
fn walk_miss(reason: &str) -> bool {
    matches!(reason, "not found" | "path not found" | "source not found" | "dest path not found" | "entry not found")
}

/// The requests that change a drive as such: format it, erase it, or change what it is used for or what it starts. One list, for the two places that
/// refuse them, so that a new one cannot be in the one and not in the other.
fn writes_a_drive(op: u8) -> bool { matches!(op, OP_FLASH | OP_RESET | OP_USE | OP_INSTALL | OP_UPGRADE | OP_CHOOSE) }

fn op_is_mutating(op: u8) -> bool {
    // OP_SEAL writes too - it flags a file record and so the directory block - and was missing, so a
    // read-only mount sealed files (`backlog/fixed/80` V3).
    matches!(op,
        OP_WRITE_FILE | OP_WRITE_NEW | OP_WRITE_AT | OP_WRITE_AT_J |
        OP_MKDIR | OP_MKDIR_P | OP_RENAME | OP_DELETE | OP_DELETE_TREE | OP_MOVE | OP_SEAL)
}

/// Map the `n`-th data block of a fragmented file to its LBA by walking the extent runs.
/// `exts[..ne]` are `(start, len)` runs in file order; returns `None` past the last block.
fn nth_data_block(exts: &[(u64, u64); EXT_MAX], ne: usize, n: u64) -> Option<u64> {
    let mut acc = 0u64;
    for i in 0..ne {
        let (start, len) = exts[i];
        if n < acc + len { return Some(start + (n - acc)); }
        acc += len;
    }
    None
}

fn encode_rec(blk: &mut [u8], slot: usize, itype: u8, name: &[u8], size: u64, first: u64, count: u64) {
    let o = slot * REC_SIZE;
    for b in &mut blk[o..o + REC_SIZE] { *b = 0; }
    blk[o] = itype;
    let nl = name.len().min(NAME_MAX);
    blk[o + 1] = nl as u8;
    blk[o + 2..o + 2 + nl].copy_from_slice(&name[..nl]);
    blk[o + 40..o + 48].copy_from_slice(&(size & !REC_SEALED_BIT).to_le_bytes());
    blk[o + 48..o + 56].copy_from_slice(&first.to_le_bytes());
    blk[o + 56..o + 64].copy_from_slice(&count.to_le_bytes());
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}
fn u64_at(b: &[u8], off: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[off..off + 8]);
    u64::from_le_bytes(a)
}

/// One single-block transfer: big enough for a one-block write REQUEST (tag + op + lba + block) as well as
/// the largest single-block reply (tag + status + block). A run (`OP_WRITE_BLOCKS` out, `OP_READ_BLOCKS`
/// back) is larger, and the bounded call carries it in `BLK_CALL_MAX`.
///
/// One constant, used by both the buffer and this struct. They were two separate expressions - 514
/// here and 514 at the call site, against a 522-byte write request - and sizing them independently is
/// exactly how a write came to be sent eight bytes short.
pub const BLK_XFER_MAX: usize = 1 + 9 + BLOCK;

// A POWER OF TWO, deliberately, and larger than the transfer it must hold.
//
// `CallDeadline` now tells the kernel how much room this buffer has, so the kernel can refuse a
// reply that would not fit instead of writing past it. That capacity travels as a power-of-two
// CLASS (there is one spare nibble in the syscall's argument, not thirteen bits), rounded DOWN so
// the kernel is never told more room than exists. `BLK_XFER_MAX` is 1 + 9 + 512 = 522, which
// rounds down to 512 - and a 522-byte reply into a "512-byte" buffer would then be refused, which
// is every block read on both ARM ports.
//
// Rounding up in the SDK would be the wrong fix: it would declare room this buffer does not have,
// which is the exact smash the capacity was added to prevent. So the buffer moves to the class
// boundary instead. Costs ~500 bytes of a 256 KiB stack whose deepest measured use is 78 KiB.
const BLK_REPLY_MAX: usize = 1024;
/// The buffer the bounded call carries a REQUEST out in, as well as the reply back: it must hold the largest
/// request, a run of `WRITE_RUN_MAX` blocks (`block_write_run`, 1 + 10 + 7 x 512 = 3,595 bytes), and is a power
/// of two for the reason above, and the largest reply, a read run (`block_read_run`, 2 + 7 x 512 = 3,586 bytes).
/// Lives in the frame of `block_rpc` or `block_read_run`, which hand it to `block_rpc_into`; `block_rpc`
/// copies the reply out into a `BlockReply` of `BLK_REPLY_MAX`, so the larger buffer is not carried back
/// through every caller, and `block_read_run` reads its run from it directly. Without it
/// the SDK refused every run as too large before it left (`MessageTooLarge`), seen first as "NO usable reply".
const BLK_CALL_MAX: usize = 4096;
const _: () = assert!(BLK_CALL_MAX >= 1 + 10 + WRITE_RUN_MAX * BLOCK && BLK_CALL_MAX.is_power_of_two(),
    "the call buffer must hold a run of blocks AND be a power of two");
const _: () = assert!(BLK_REPLY_MAX >= BLK_XFER_MAX && BLK_REPLY_MAX.is_power_of_two(),
    "the block buffer must hold a full transfer AND be a power of two - see the note above");

/// A block reply: the driver's bytes, past the correlation tag, in a buffer sized to the protocol
/// (`BLK_REPLY_MAX`, 1024 bytes - a full transfer rounded up to a power of two, see above) rather than
/// the 4096 a `Message` carries. That difference is the whole reason the tag fits now.
pub struct BlockReply {
    buf: [u8; BLK_REPLY_MAX],
    len: usize,
}

impl BlockReply {
    /// The reply body, past the tag. A borrow - nothing is copied.
    pub fn body(&self) -> &[u8] {
        &self.buf[1..1 + self.len]
    }
}

/// Latch for the one-shot stack-depth report inside `block_rpc`. Owned by this service and touched
/// nowhere else. (This cited xhci's probe-failure latch as its model; `xhci` moved its latches into loop-owned
/// state on 2026-10-10, `backlog/fixed/80` D9. This one, and the peer-outage latches below, still live in
/// statics because `block_rpc` is a free function with a dozen callers.)
static STACK_DEPTH_REPORTED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Is the peer currently unreachable, and how many times has that been true without being said?
///
/// **THE FLOOD THIS PREVENTS DESTROYED A DEBUGGING SESSION.** Every block request that cannot reach
/// `block-driver` used to print a line, and `fs` is asked for blocks continuously - so a peer that
/// stayed unreachable produced one line every ~30 ms, 1135 of them in a single Pi 2 run, until the log
/// ended. On a 115200 serial port that is most of the wire: the lines were SPLICED into every other
/// message, including the fault report naming the service that had just died, which had to be
/// reassembled character by character to be read at all.
///
/// So the instrument destroyed the evidence it existed to provide - the same defect the kernel's own
/// acquire diagnostic had (`fe09e428`), and the same fix. The outage is still LOUD (§26.7), but loud
/// ONCE. What makes that safe rather than a silent fallback is the RE-ARM: the latch clears the moment
/// a reacquire succeeds, and the recovery line carries the suppressed count - so a second, later
/// outage is reported in full, and no occurrence is ever unaccounted for. A latch that never cleared
/// would be hiding failures, which is the thing this project does not do.
static PEER_UNREACHABLE: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
static PEER_UNREACHABLE_SUPPRESSED: core::sync::atomic::AtomicU32 =
    core::sync::atomic::AtomicU32::new(0);
/// How many DISTINCT outages have been entered since this instance started. Monotonic, unlike
/// `PEER_UNREACHABLE_SUPPRESSED`, which is reset at the start of each one so the recovery line can say
/// what it suppressed. Published as a metric: "storage went away and came back N times" is the kind of
/// thing that is obvious in hindsight and invisible while it is happening.
static PEER_OUTAGES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Report that `block-driver` could not be reacquired, saying WHICH failure it was - once per outage.
///
/// The message this replaces named two causes and committed to neither ("either the name is not
/// registered right now, or this service has no free cap slot left"), because the kernel returned a
/// bare `-1` for both. They are opposite failures: an unregistered name is transient and heals on the
/// next attempt, while a full cap table is terminal - this service can never hold another capability
/// and will not recover until it is restarted. Reading the first as the second (or the reverse) sends
/// the reader after the wrong service, and on the Pi 2 it did exactly that.
fn report_peer_unreachable(ctx: &Disk, why: AcquireFailure) {
    use core::sync::atomic::Ordering::Relaxed;
    if PEER_UNREACHABLE.swap(true, Relaxed) {
        // Already reported for this outage. Counted, so the recovery line can account for it.
        PEER_UNREACHABLE_SUPPRESSED.fetch_add(1, Relaxed);
        return;
    }
    PEER_UNREACHABLE_SUPPRESSED.store(0, Relaxed);
    PEER_OUTAGES.fetch_add(1, Relaxed);
    ctx.log_fmt(format_args!(
        "fs: block-driver send failed AND it could not be reacquired - {}. Storage is unavailable until this clears; further attempts are counted, not logged",
        why.reason()));
}

/// Clear the outage latch and say so, with what was suppressed while it was set.
fn report_peer_recovered(ctx: &Disk) {
    use core::sync::atomic::Ordering::Relaxed;
    if !PEER_UNREACHABLE.swap(false, Relaxed) { return; }
    let n = PEER_UNREACHABLE_SUPPRESSED.swap(0, Relaxed);
    ctx.log_fmt(format_args!(
        "fs: block-driver reacquired - storage is back ({} further failure(s) went unlogged during the outage)",
        n));
}

/// One block-driver RPC with restart recovery (Phase D, §14.3). All block I/O goes through here.
///
/// Retried only where the request never left: a failed send (block-driver may have restarted, leaving
/// our cached cap stale) reacquires a fresh cap by name through the kernel directory and sends once
/// more, and a full queue yields and sends once more. A request that was delivered and not answered
/// within `BLOCK_RPC_SECS` is NOT re-sent (see the gate below).
fn block_rpc(ctx: &Disk, req: &[u8]) -> Option<BlockReply> {
    let mut rbuf = [0u8; BLK_CALL_MAX];
    let n = block_rpc_into(ctx, req, &mut rbuf)?;
    if n > BLK_REPLY_MAX { return None; }
    let mut buf = [0u8; BLK_REPLY_MAX];
    buf[..n].copy_from_slice(&rbuf[..n]);
    Some(BlockReply { buf, len: n - 1 })
}

/// Pass a question about the disc to `block-driver` (`OP_DISC`, `OP_DISC_READ`) and its answer back.
#[inline(never)]
fn disc_request(ctx: &Disk, p: &[u8], send: &mut dyn FnMut(&[u8])) {
    let mut ask = [BLK_DISC_READ; 9];
    let ask = match (p[0] & 0x7F, p.get(2..10)) {
        (OP_DISC, _) => { ask[0] = BLK_DISC; &ask[..1] }
        (_, Some(at)) => { ask[1..].copy_from_slice(at); &ask[..] }
        _ => { send(&[FS_ERR]); return; }
    };
    let mut r = [0u8; BLK_CALL_MAX];
    let Some(n) = block_rpc_into(ctx, ask, &mut r) else { send(&[FS_UNAVAIL]); return; };
    match (r[1], ask.len()) {
        // [tag, status, ...] becomes [FS_OK, ...].
        (BLK_OK, 1) if n > 2 => { r[1] = FS_OK; send(&r[1..n]); }
        // A backend with no such drive.
        (_, 1) => send(&[FS_OK, 0]),
        (BLK_OK, _) if n > 2 => { (r[0], r[1]) = (FS_OK, 1); send(&r[..n]); }
        (BLK_BUSY, _) => send(&[FS_OK, 0]),
        _ => send(&[FS_ERR]),
    }
}

/// The drive in use is gone, and with it what was mounted.
fn drop_mount(ctx: &Disk, vol: &mut Option<Fs>) {
    if let Some(f) = vol.as_mut() {
        ctx.log("fs: the device reports no capacity - dropping the mount (disk removed)");
        // A10-5: the caps this mount handed out do not outlive it. Revoking makes a
        // holder's next use fail `CapRevoked` - recoverable and true - instead of
        // `FS_NOTFOUND`, which claims the file does not exist when the DISK is gone.
        f.revoke_all_open(ctx);
    }
    *vol = None;
}

/// A request that erases names its drive, and is only for the one `fs` is turned to, which is the one in use or the one just opened for it. What it was
/// meant for and what would be written to are then the same drive, whatever came or went between the question and the answer.
fn aim(ctx: &Disk, which: Option<&u8>) -> bool {
    let sure = ctx.named.get() && which == Some(&ctx.drive.get());
    if !sure { ctx.log("fs: nothing was erased - the drive that was named is not the one that would be"); }
    sure
}

/// `drives use`. With none in use it is at once. With one in use it is from the next start, since programs have their settings and packages open on that.
#[inline(never)]
fn use_drive(ctx: &Disk, vol: &mut Option<Fs>, n: u8) -> Result<(), &'static str> {
    let sb = ctx.superblock_of(n).map_err(|()| "it could not be read")?.ok_or("only a GSFS drive can be used")?;
    if u32_at(&sb, FEAT_INCOMPAT_OFF) & !KNOWN_INCOMPAT != 0 || u32_at(&sb, FEAT_RO_COMPAT_OFF) & !KNOWN_RO_COMPAT != 0 {
        return Err("a newer GodspeedOS wrote it, and it cannot be written to here");
    }
    let marks = ctx.marks();
    if marks.unread & 1 != 0 { return Err("the drives could not be listed"); }
    if marks.unread != 0 { ctx.log("fs: a drive that could not be read may be marked as in use too; if it is, none will be at the next start"); }
    if vol.is_none() {
        let done = settle(ctx, vol, n, marks);
        if done.is_err() { *vol = None; ctx.turn_away(); }
        return done;
    }
    let here = ctx.drive.get();
    let wanted = if n == here { 0 } else { 1 << n };
    if marks.next == wanted && marks.chosen().map_or(0, |n| 1 << n) == wanted { return Ok(()); }
    // Another drive is written to by mounting it, which finishes what its own journal holds, and there is room for one. What was open on this one is
    // opened again by whoever had it, as after a restart of `fs`.
    if let Some(f) = vol.as_mut() { f.revoke_all_open(ctx); }
    let done = (0..DISKS_MAX).filter(|m| marks.next & !wanted & 1 << m != 0).try_for_each(|m| mark(ctx, vol, m, 0, FLAG_NEXT))
        .and_then(|()| if wanted == 0 { Ok(()) } else { mark(ctx, vol, n, FLAG_NEXT, 0) });
    let then = if wanted == 0 || done.is_err() { 0 } else { vol.as_ref().map_or(0, |f| f.id) };
    *vol = None;
    let back = ctx.turn_to(here).and_then(|()| Fs::mount_this(ctx, vol));
    // The drive in use names it last, and until it does nothing has been chosen.
    let done = done.and_then(|()| back).and_then(|()| {
        let f = vol.as_mut().ok_or("it could not be mounted")?;
        f.then = then;
        f.begin_txn();
        let r = f.persist_super(ctx);
        f.end_txn(ctx, r)?;
        let _ = f.durable_or_warn(ctx);
        Ok(())
    });
    if let Err(e) = back {
        *vol = None;
        ctx.log_fmt(format_args!("fs: the drive in use could not be mounted again ({})", e));
    }
    done.and(back)
}

/// Make drive `n` the one in use, mounted. It is mounted before anything is changed, and the others lose the mark before it gets it, so that a power
/// cut in the middle never leaves two. `FLAG_NEXT` stays on it until then, so a start finishes what the last one began.
fn settle(ctx: &Disk, vol: &mut Option<Fs>, n: u8, marks: Marks) -> Result<(), &'static str> {
    ctx.turn_to(n)?;
    Fs::mount_this(ctx, vol)?;
    if vol.as_ref().is_none_or(|f| f.read_only) { return Err("it cannot be written to"); }
    for m in (0..DISKS_MAX).filter(|&m| m != n && (marks.now | marks.next) & 1 << m != 0) { mark(ctx, vol, m, 0, FLAG_IN_USE | FLAG_NEXT)?; }
    mark(ctx, vol, n, FLAG_IN_USE, FLAG_NEXT)
}

/// Mount drive `n`, and put marks on it or take them away.
fn mark(ctx: &Disk, vol: &mut Option<Fs>, n: u8, put: u32, take: u32) -> Result<(), &'static str> {
    *vol = None;
    ctx.turn_to(n)?;
    Fs::mount_this(ctx, vol)?;
    let f = vol.as_mut().ok_or("it could not be mounted")?;
    if f.read_only || f.replay_owed.get() { return Err("it cannot be written to"); }
    f.flags = f.flags & !take | put;
    if f.id == 0 { f.id = new_id(ctx); ctx.id.set(f.id); }
    f.begin_txn();
    let r = f.persist_super(ctx);
    f.end_txn(ctx, r)?;
    let _ = f.durable_or_warn(ctx);
    ctx.log_fmt(format_args!("fs: drive {} is {}", n, match put { FLAG_IN_USE => "marked as in use", FLAG_NEXT => "marked as in use from the next start", _ => "no longer marked" }));
    Ok(())
}

/// Answer `OP_DISK`.
#[inline(never)]
fn disk_request(ctx: &Disk, vol: &mut Option<Fs>, n: u8, send: &mut dyn FnMut(&[u8])) {
    let mut out = [0u8; 62 + LABEL_MAX];
    out[0] = FS_OK;
    if n >= DISKS_MAX { send(&out[..62]); return; }
    match block_rpc(ctx, &[BLK_DISK, n]) {
        // [BLK_OK, kind, turns, sectors, model] is the same as what goes before what the disk holds.
        Some(r) if r.body().len() == 52 && r.body()[0] == BLK_OK => out[1..52].copy_from_slice(&r.body()[1..]),
        // An error is a driver with no disk at all, or one that could not reach its disk just now: a USB host that is starting again. Only the
        // size tells them apart, and a disk that is mounted is not given up for the second.
        Some(_) => if n == ctx.drive.get() && drive_blocks(ctx) != Some(0) && vol.is_some() { send(&[FS_UNAVAIL]); return; },
        None => { send(&[FS_UNAVAIL]); return; }
    }
    if out[1] == 0 || out[1] & 0x80 != 0 {
        // The driver ANSWERED that the disk is not there, which is not the same as no answer.
        if n == ctx.drive.get() { drop_mount(ctx, vol); }
        send(&out[..62]);
        return;
    }
    let mut free = u64::MAX;
    let mut name = [0u8; LABEL_MAX];
    let mut len = 0;
    let mut named = |b: &[u8]| { len = b.len().min(LABEL_MAX); for (to, c) in name.iter_mut().zip(&b[..len]) { *to = if (0x20..0x7F).contains(c) { *c } else { b'?' }; } };
    out[52] = match vol.as_ref().filter(|_| n == ctx.drive.get()) {
        Some(f) => { named(&f.label[..f.label_len as usize]); free = f.free_blocks; DISK_MOUNTED }
        None => ctx.beside(n, || match ctx.holds() {
            Holds::Nothing => DISK_BLANK,
            Holds::Theirs(what) => { named(what.as_str().as_bytes()); DISK_THEIRS }
            Holds::Unknown => DISK_UNKNOWN,
            Holds::Unread => DISK_UNREAD,
            Holds::Ours => match ctx.superblock_of(n) {
                Ok(Some(sb)) => {
                    named(&sb[77..77 + (sb[76] as usize).min(LABEL_MAX)]);
                    free = u64_at(&sb, 64);
                    match u32_at(&sb, 72) { f if f & FLAG_IN_USE != 0 => DISK_MARKED, f if f & FLAG_NEXT != 0 && vol.as_ref().is_some_and(|v| v.then != 0 && v.then == ids_of(&sb).0) => DISK_NEXT, _ => DISK_OURS }
                }
                _ => DISK_OURS,
            },
        }),
    };
    out[53..61].copy_from_slice(&free.to_le_bytes());
    out[61] = len as u8;
    out[62..62 + len].copy_from_slice(&name[..len]);
    send(&out[..62 + len]);
}

/// Answer `OP_PARTS`.
#[inline(never)]
fn parts_request(ctx: &Disk, n: u8, send: &mut dyn FnMut(&[u8])) {
    const EACH: usize = 10 + LABEL_MAX;
    let mut out = [0u8; 2 + parts::SHOWN * EACH];
    let mut at = 2;
    if n >= DISKS_MAX { send(&[FS_ERR]); return; }
    let read = ctx.beside(n, || {
        let list = drive_blocks(ctx).filter(|&b| b > 0).and_then(|blocks| parts::list(blocks, |b| block_read(ctx, b)))?;
        for p in list.iter().rev().skip_while(|p| p.is_none()).count().checked_sub(1).map_or(&[][..], |last| &list[..=last]) {
            let mut name = [0u8; LABEL_MAX];
            let (mut ours, mut len) = (false, 0);
            if let Some(p) = p {
                let sb = block_read(ctx, p.first).filter(Fs::sb_valid);
                ours = sb.is_some();
                let said = match &sb { Some(sb) => &sb[77..77 + (sb[76] as usize).min(LABEL_MAX)], None if *p == parts::STAGE => b"boot loader",
                    None => holds::of_part(p.first, |b| block_read(ctx, b)).unwrap_or("").as_bytes() };
                len = said.len().min(LABEL_MAX);
                for (to, c) in name.iter_mut().zip(said) { *to = if (0x20..0x7F).contains(c) { *c } else { b'?' }; }
            }
            out[at..at + 8].copy_from_slice(&p.map_or(0, |p| p.blocks).to_le_bytes());
            (out[at + 8], out[at + 9]) = (ours as u8, len as u8);
            out[at + 10..at + 10 + len].copy_from_slice(&name[..len]);
            at += 10 + len;
            out[1] += 1;
        }
        Some(())
    });
    if read.is_none() { send(&[FS_UNAVAIL]); return; }
    out[0] = FS_OK;
    send(&out[..at]);
}

/// `block_exchange`, and once more when the driver had to be told again which drive is in use.
fn block_rpc_into(ctx: &Disk, req: &[u8], rbuf: &mut [u8; BLK_CALL_MAX]) -> Option<usize> {
    let n = block_exchange(ctx, req, rbuf)?;
    if n == 2 && rbuf[1] == BLK_UNNAMED && ctx.named.get() && ctx.name_again() { block_exchange(ctx, req, rbuf) } else { Some(n) }
}

/// `block_rpc`'s exchange, into a buffer the CALLER owns: the reply's length, tag included at `rbuf[0]`,
/// or `None`. `block_rpc` copies into a `BlockReply` of `BLK_REPLY_MAX` so a 4 KiB buffer is not carried
/// back through every caller; a read RUN (`block_read_run`, up to 3,586 bytes) is the one reply larger than
/// that, and reads it from here directly.
fn block_exchange(ctx: &Disk, req: &[u8], rbuf: &mut [u8; BLK_CALL_MAX]) -> Option<usize> {
    // BOUNDED, on the LEAN await. The undeadlined form wakes only on the peer's DEATH, so a
    // block-driver that is alive but silent hung `fs` permanently and every shell command behind it.
    //
    // The first attempt at this bound used `request_with_reply_deadline` while that was a wrapper
    // over `..._outcome`, whose enum CARRIES a `Message` - a second 4 KiB temporary on a service
    // already near its 256 KiB stack. On hardware it was an instant data abort at startup and an
    // 826-deep restart loop: a change meant to prevent a hang produced an unusable machine. The
    // wrapper now writes the wait out itself, so no second `Message` temporary is made; its frame holds the
    // call buffer and the request (`BLK_CALL_MAX`, `block_write_run`), about two messages' worth.
    //
    // 30 s is chosen against the WORK: `block-driver` retries a busy device for up to 30 s per block,
    // so anything shorter abandons a request still being legitimately serviced. A run of seven blocks is one
    // request under the same 30 s, which a slow USB stick can outlast (`backlog/93` item 12, not changed).
    const BLOCK_RPC_SECS: i64 = 30;
    // The reply lands in a buffer THIS function owns, `BLK_CALL_MAX` (the call carries the request out in
    // it and the reply back), and is copied into a `BlockReply` of `BLK_REPLY_MAX` for the caller. No `Message` is returned, forwarded or mutated anywhere on this
    // path - which is what makes room for the correlation tag that would not previously fit.
    // TAG + STATUS + BLOCK. Sized 1 + BLOCK first, which truncated every read by one byte: `fs` then
    // saw a 512-byte body where 513 belongs and rejected it as a desync - "block read at lba 0 got a
    // MALFORMED reply (512 bytes)". The shape check did its job; the buffer was simply a byte short.
    // A reply is at most `BLK_XFER_MAX`; the buffer is larger because it carries a run out too.
    // CORRELATION TAG at byte 0, echoed by `block-driver` and interpreted no further.
    //
    // Without it a reply is matched to a request by ARRIVAL ORDER, and after a chaos storm that order
    // is not reliable: `fs` read LBA 7702 and got a 17-byte reply where a 513-byte block belonged. That
    // one was caught only because the SHAPE was wrong, and two reads of DIFFERENT blocks are both 513
    // bytes - so the next such reply would have been believed, which is silent data corruption.
    //
    // Derived from the request, not counted: a counter needs a home, and the only homes here are
    // threading mutable state through six functions or a `static`, which is the unowned global state
    // Invariant 9 forbids. Requests differing in op or LBA fold differently; two identical requests
    // fold alike and their replies are genuinely interchangeable, so that collision is harmless.
    let tag = {
        let mut t: u8 = 0x5A;
        for (i, b) in req.iter().enumerate() {
            t = t.rotate_left(1) ^ b.wrapping_add(i as u8);
        }
        if t == 0 { 1 } else { t }
    };
    // Sized for the largest request, a run of `WRITE_RUN_MAX` blocks (`block_write_run`).
    let mut treq = [0u8; 1 + 10 + WRITE_RUN_MAX * BLOCK];
    let rn = req.len().min(treq.len() - 1);
    treq[0] = tag;
    treq[1..1 + rn].copy_from_slice(&req[..rn]);
    let treq = &treq[..1 + rn];

    // MEASURED HERE, at the deepest point of the request path, on the superblock read - it is the
    // frame that actually matters, because this is where the stack ran out five times.
    //
    // ONCE PER LIFETIME, and the latch is a correction. This comment used to claim the line fires
    // "once per mount. No state to own, no flood" - and the hardware log showed 175 of them in one
    // boot, because LBA 0 is read far more often than a mount. Each is ~60 bytes on a 115200 serial
    // port, and the keystroke echo does a SYNCHRONOUS polled write to that same port, so the flood
    // was measurably delaying typing (25% of all serial traffic during an interactive window).
    //
    // A claim about frequency is a claim that can be wrong, and this one was. What is wanted is the
    // deepest frame, which one reading gives; repeating it adds nothing and costs the keyboard.
    if !STACK_DEPTH_REPORTED.load(core::sync::atomic::Ordering::Relaxed)
        && req.len() >= 9 && req[0] == OP_READ_BLOCK && req[1..9].iter().all(|b| *b == 0)
    {
        STACK_DEPTH_REPORTED.store(true, core::sync::atomic::Ordering::Relaxed);
        ctx.log_fmt(format_args!(
            "fs: stack used at the deepest block call = {} of {} bytes",
            ctx.stack_used(), 256 * 1024));
    }

    // THE RETRY IS GATED ON WHICH FAILURE HAPPENED, and that gate is the whole fix.
    //
    // This loop used to retry on `None` from the `_into` helper, which collapses four outcomes into
    // one. Two of them want OPPOSITE responses:
    //   SendFailed - the request never left (stale cap after the peer respawned, or an exhausted cap
    //                table here). Nothing is in flight, so reacquire and retry ONCE. This is the only
    //                safe retry, and it is the one that heals a restarted `block-driver`.
    //   Timeout    - the request WAS delivered and no reply came. Re-sending asks for the work twice
    //                and, since only the op tag distinguishes replies, desyncs every later exchange.
    // Collapsed together, a caller must guess wrong in one direction. The old code guessed "retry",
    // which is right for the first and wrong for the second.
    //
    // It also could not say what went wrong, and said something specific anyway: "did not answer
    // within 30 s (and could not be reacquired)" was printed for failures that took MILLISECONDS and
    // never reached a reacquire. On hardware that sent the reader after `block-driver`, which was
    // alive the whole time with an empty queue. A message that names a cause it did not observe is
    // worse than one that admits it does not know.
    // RE-ALIGN BEFORE ASKING. Anything sitting in the reply mailbox is a reply to a request this
    // service already gave up on - it is synchronous, so it has no other call outstanding - and
    // leaving it there is what made a single timeout permanent: the next request receives the stale
    // reply, discards it, fails, and leaves its own reply behind for the request after that. One
    // discard per request, one new orphan per request, alternating forever with the volume mounted
    // and every operation failing (133 times in one storm run).
    //
    // Detection was never the problem - the tag caught every one of them. What was missing was the
    // repair, and the repair is one line: drop the orphans before issuing the next request rather
    // than after receiving the wrong answer to it.
    let stale = ctx.drain_stale_replies();
    if stale > 0 {
        ctx.log_fmt(format_args!(
            "fs: dropped {} orphaned block reply(s) before this request - the protocol was out of step and is now re-aligned",
            stale));
    }

    let mut last = "";
    for attempt in 0..2 {
        if attempt == 1 && last == "send failed" {
            // The DETAIL form, because the two failures want different readings and this is the line
            // an operator acts on. Rate-limited to once per outage (see `PEER_UNREACHABLE`), after a
            // flood of these shredded a hardware log.
            match gs::cap::reacquire_detail(ctx, "block-driver") {
                Err(why) => {
                    report_peer_unreachable(ctx, why);
                    return None;
                }
                Ok(_) => report_peer_recovered(ctx),
            }
        }
        match gs::call::request_once_into(ctx, "block-driver", treq, rbuf, BLOCK_RPC_SECS) {
            Ok(n) => {
                if n == 0 {
                    return None;
                }
                if rbuf[0] != tag {
                    ctx.log_fmt(format_args!(
                        "fs: discarded a block reply for tag {} while awaiting {} - the protocol is out of step",
                        rbuf[0], tag));
                    // Do NOT re-send: the request is already with the driver, and asking twice would
                    // ask for the WORK twice. This request fails and the caller retries at its own
                    // level - which now WORKS, because the drain at the top of this function clears
                    // the orphan first. The old comment claimed "by which point the queue has
                    // drained"; nothing drained it, and that assumption is what made one late reply
                    // permanent.
                    return None;
                }
                // A reply is at most a tag, a status and one block; more is the peer out of step.
                return Some(n);
            }
            // Delivered, unanswered. The peer is alive and holding the request; re-sending would ask
            // for the work twice and desync the tags.
            Err(Error::OutcomeUnknown) => {
                ctx.log_fmt(format_args!(
                    "fs: block-driver received the request but did not reply within {} s - failing (NOT re-sent: a late reply would desync the protocol)",
                    BLOCK_RPC_SECS));
                return None;
            }
            // Alive but backed up. The send NEVER LEFT, so nothing can arrive late and a retry is
            // safe - the same reasoning that makes `SendFailed` retryable. What differs is that the
            // cap is fine and reacquiring would be pointless: the QUEUE is the problem, so yield and
            // ask again.
            //
            // Failing here instead of retrying was a REGRESSION I introduced with this match. The old
            // code retried on every failure, which was wrong for `Timeout` and right for this - and
            // collapsing them lost the right half along with the wrong one. It showed up as `edit`
            // hanging while CREATING a file (a burst of writes fills the driver's queue) while editing
            // an existing one, which writes at the same rate but starts from a warm queue, kept
            // working: 10 passed, 5 failed, and every failure a timeout rather than a wrong answer.
            Err(Error::Busy) => {
                if attempt == 1 {
                    ctx.log("fs: block-driver queue still full after a yield - failing");
                    return None;
                }
                last = "queue full";
                gs::task::yield_now(ctx);   // let the driver drain before asking again
                continue;
            }
            // The one worth retrying.
            Err(Error::Unreachable) => { last = "send failed"; }
            // Delivered, and block-driver died holding it. Its respawn is a fresh instance with no
            // reply to send late, and a block read, or a rewrite of the same sector, is safe to ask
            // for twice - so this is retried exactly as `SendFailed` always retried it.
            Err(Error::PeerDied) => { last = "block-driver died holding the request"; }
            // `request_once_into` answers with the four above and nothing else; anything more is a
            // change to it that this exchange has not been taught, so it fails here, loudly.
            Err(_) => {
                ctx.log("fs: block-driver exchange answered with an error this path does not expect - failing");
                return None;
            }
        }
    }
    ctx.log_fmt(format_args!(
        "fs: block-driver unreachable ({}) even after reacquiring by name - failing", last));
    None
}


/// Largest sector count any real disk can report: the ATA LBA48 ceiling (2^48 sectors, ~128 PiB).
/// A reported capacity above this is not a disk - it is a mis-correlated/garbage reply. The Bug-2
/// wedge read the GSFS magic bytes "GSFS0008" as a ~4-exabyte sector count; bounding it here means a
/// mis-read can never survive to compute a garbage backup-superblock LBA.
const MAX_SANE_SECTORS: u64 = 1 << 48;

/// Ask `block-driver` for the disk's sector count (OP_CAPACITY → [BLK_OK, sectors:u64]).
///
/// VALIDATES the reply, not just its first byte (Bug 2 / Commandment VIII - wait on the RIGHT truth):
/// a capacity reply is EXACTLY `[BLK_OK, sectors:u64]` = 9 bytes. A reply of any other length is a
/// mis-correlation - e.g. a 513-byte OP_READ_BLOCK reply carrying a superblock, whose leading bytes
/// would otherwise be read as a bogus sector count (the Bug-2 false success) - and MUST be rejected
/// (returns None -> the caller retries), never accepted. The value is sanity-bounded for the same
/// reason: an absurd count is a mis-read, not a disk.
fn drive_blocks(ctx: &Disk) -> Option<u64> {
    let reply = block_rpc(ctx, &[OP_CAPACITY, ctx.which()])?;
    let p = reply.body();
    if p.first() != Some(&BLK_OK) || p.len() != 9 { return None; }
    let sectors = u64_at(p, 1);
    if sectors > MAX_SANE_SECTORS { return None; }
    Some(sectors)
}

/// How many blocks the files have: the drive's, or those of its part. 0 is no drive, as `drive_blocks` says it.
fn block_capacity(ctx: &Disk) -> Option<u64> {
    let (drive, part) = (drive_blocks(ctx)?, ctx.part.get());
    Some(if drive == 0 || part == WHOLE { drive } else { part.blocks })
}

/// Read one 512-byte block at `lba` from `block-driver` over IPC (u64 LBA, §6.3).
/// WHY a block operation failed. The two need opposite responses, and flattening them into `None`
/// is what let a protocol desync be treated as a dying disk.
///
/// `block_read` has always KNOWN the difference - its own comment says "a device error is
/// retried/degraded, a protocol desync must be seen and reported as itself" - but it returned
/// `Option`, so the knowledge reached the log and never the control flow. `fs` then called a desync
/// a device I/O error, re-mounted, failed the re-mount for the same reason, and degraded a volume
/// whose disk was fine - which is how a freshly formatted stick acquired a CRC-bad block within a
/// session and `drives check` started failing on healthy storage.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockFail {
    /// The driver answered and said no. The device is real and it refused: retry, degrade, report.
    Media,
    /// No usable answer came back - a mis-correlated, truncated or absent reply. The device has said
    /// NOTHING. Re-mounting on this is acting on a report the hardware never made.
    Transport,
}

fn block_read(ctx: &Disk, lba: u64) -> Option<[u8; BLOCK]> {
    let mut ignored = None;
    block_read_kind(ctx, lba, &mut ignored)
}

/// `block_read`, reporting WHY it failed. Only the callers that decide whether to re-mount need this;
/// the rest keep the plain form so this stays a two-call-site change rather than thirty.
fn block_read_kind(ctx: &Disk, lba: u64, fail: &mut Option<BlockFail>) -> Option<[u8; BLOCK]> {
    let mut req = [0u8; 9];
    req[0] = OP_READ_BLOCK;
    let Some(at) = ctx.on_drive(lba, 1) else { *fail = Some(BlockFail::Media); return None };
    req[1..9].copy_from_slice(&at.to_le_bytes());
    let Some(reply) = block_rpc(ctx, &req) else {
        // No usable reply at all: a desync `block_rpc` already named, a deadline, or a dead peer.
        *fail = Some(BlockFail::Transport);
        return None;
    };
    let p = reply.body();
    if p.first() == Some(&BLK_OK) && p.len() >= 1 + BLOCK {
        let mut out = [0u8; BLOCK];
        out.copy_from_slice(&p[1..1 + BLOCK]);
        Some(out)
    } else if p.first() == Some(&BLK_ERR) && p.len() == 1 {
        // The driver answered and said no: a genuine device-side failure, already named on its side.
        ctx.log_fmt(format_args!("fs: block read failed at lba {} (device I/O error)", lba));
        *fail = Some(BlockFail::Media);
        None
    } else {
        // The reply is not a read reply at all - a mis-correlated or truncated message (the Bug-2
        // class `block_capacity` already validates against). Printing this as "device I/O error"
        // sent a hardware debugging session at the device when the device had said nothing; the two
        // need opposite responses (a device error is retried/degraded, a protocol desync must be
        // seen and reported as itself).
        ctx.log_fmt(format_args!(
            "fs: block read at lba {} got a MALFORMED reply ({} bytes, first {}) - protocol desync, not a device error",
            lba, p.len(), p.first().copied().unwrap_or(0xFF)));
        *fail = Some(BlockFail::Transport);
        None
    }
}

/// Zero a run of `count` blocks from `lba` in one batched op (the driver writes
/// multi-sector zero commands - no per-block IPC). Used to clear the bitmap at format.
fn block_write_zeros(ctx: &Disk, lba: u64, count: u64) -> bool {
    let mut req = [0u8; 17];
    req[0] = OP_WRITE_ZEROS;
    let Some(at) = ctx.on_drive(lba, count) else { return false };
    req[1..9].copy_from_slice(&at.to_le_bytes());
    req[9..17].copy_from_slice(&count.to_le_bytes());
    match block_rpc(ctx, &req) {
        Some(reply) => reply.body().first() == Some(&BLK_OK),
        None => false,
    }
}

/// Ask the block backend to make every previously acknowledged write durable on the medium.
///
/// A completed write is not a durable one. A USB stick acknowledges a WRITE(10) as soon as the bytes
/// are in its own volatile buffer, so a reset before it programs flash loses them - which is exactly
/// how a freshly formatted disk came back with an unreadable root directory: `format` writes the root
/// last, so it was still in the device's buffer when the machine restarted, while the superblock
/// (written first) had long since landed. Losing the tail of a write sequence is also precisely what a
/// redo journal cannot survive, since it rests on the commit record reaching the disk BEFORE the blocks
/// it authorises.
///
/// So durability is requested explicitly, at the points that promise it, and the answer is checked -
/// `false` means the data is NOT known to be on the medium and the caller must say so (§26.5, §26.7).
enum FlushOutcome {
    /// The device made its cache durable.
    Durable,
    /// The device ANSWERED and refused. This - and only this - is evidence about the DEVICE.
    Refused,
    /// Nobody answered: the driver is dead, restarting, or too slow. Says nothing about the drive.
    NoAnswer,
    /// The driver answered, and reached no device: its USB host was silent or had no disk bound. Says
    /// nothing about the drive either - and it is the case that used to arrive as `Refused`.
    Unreachable,
}

/// Ask for a flush: what became of it, and whether the driver said that writes it had answered may be lost
/// (`BLK_LOST`). That answer flushed nothing, so it is asked again, `FLUSH_TRIES` times at most.
fn block_flush_outcome(ctx: &Disk) -> (FlushOutcome, bool) {
    const FLUSH_TRIES: u32 = 3;
    let mut lost = false;
    for _ in 0..FLUSH_TRIES {
        let Some(reply) = block_rpc(ctx, &[OP_FLUSH, ctx.which()]) else { return (FlushOutcome::NoAnswer, lost) };
        match reply.body().first() {
            Some(&BLK_OK) => return (FlushOutcome::Durable, lost),
            Some(&BLK_UNREACHABLE) => return (FlushOutcome::Unreachable, lost),
            Some(&BLK_LOST) => lost = true,
            _ => return (FlushOutcome::Refused, lost),
        }
    }
    // A driver replaced on every try: nothing was flushed, and it says nothing about the drive.
    (FlushOutcome::Unreachable, lost)
}

fn block_flush(ctx: &Disk) -> bool {
    matches!(block_flush_outcome(ctx).0, FlushOutcome::Durable)
}

/// Stamp a **directory block**'s CRC trailer over its record region and write it (raw, no
/// transaction). Used by `format` for the root block; the operational path uses the
/// transaction-aware `Fs::td_write`/`Fs::td_read`.
fn dir_write(ctx: &Disk, lba: u64, blk: &mut [u8; BLOCK]) -> bool {
    let c = crc32(&blk[..DIR_REC_REGION]);
    blk[DIR_CRC_OFF..DIR_CRC_OFF + 4].copy_from_slice(&c.to_le_bytes());
    dir_times_stamp(blk);
    block_write(ctx, lba, blk)
}

/// Write one 512-byte block at `lba` to `block-driver` over IPC (u64 LBA, §6.3).
fn block_write(ctx: &Disk, lba: u64, data: &[u8; BLOCK]) -> bool {
    let mut ignored = None;
    block_write_kind(ctx, lba, data, &mut ignored)
}

/// `block_write`, reporting WHY it failed. It used to call every failure "device I/O error" - a
/// desync, a truncated reply and a genuine refusal alike - which is the same flattening `block_read`
/// at least logged its way around.
fn block_write_kind(
    ctx: &Disk, lba: u64, data: &[u8; BLOCK], fail: &mut Option<BlockFail>,
) -> bool {
    let mut req = [0u8; 9 + BLOCK];
    req[0] = OP_WRITE_BLOCK;
    let Some(at) = ctx.on_drive(lba, 1) else { *fail = Some(BlockFail::Media); return false };
    req[1..9].copy_from_slice(&at.to_le_bytes());
    req[9..].copy_from_slice(data);
    match block_rpc(ctx, &req) {
        Some(reply) if reply.body().first() == Some(&BLK_OK) => true,
        Some(reply) if reply.body().first() == Some(&BLK_ERR) && reply.body().len() == 1 => {
            ctx.log_fmt(format_args!("fs: block write failed at lba {} (device I/O error)", lba));
            *fail = Some(BlockFail::Media);
            false
        }
        Some(reply) => {
            ctx.log_fmt(format_args!(
                "fs: block write at lba {} got a MALFORMED reply ({} bytes, first {}) - protocol                  desync, not a device error",
                lba, reply.body().len(), reply.body().first().copied().unwrap_or(0xFF)));
            *fail = Some(BlockFail::Transport);
            false
        }
        None => {
            ctx.log_fmt(format_args!(
                "fs: block write at lba {} got NO usable reply - protocol desync or the driver is                  gone, not a device error", lba));
            *fail = Some(BlockFail::Transport);
            false
        }
    }
}

/// Write a **file-data block** at `lba`: copy ≤508 payload bytes (zero-padding the rest),
/// stamp the CRC32 of the 508-byte payload at @508, and write the 512-byte block. Direct (not
/// journaled) - data lands in an allocated-but-uncommitted extent, so a pre-commit crash just
/// leaves harmless garbage in free space (Phase C). `payload.len()` must be ≤ DATA_PAYLOAD.
fn data_write(ctx: &Disk, lba: u64, payload: &[u8]) -> bool {
    let mut blk = [0u8; BLOCK];
    data_block(&mut blk, payload);
    block_write(ctx, lba, &blk)
}

/// A file-data block in `blk`: up to 508 payload bytes, zero-padded, its CRC32 at @508.
fn data_block(blk: &mut [u8; BLOCK], payload: &[u8]) {
    *blk = [0u8; BLOCK];
    let n = payload.len().min(DATA_PAYLOAD);
    blk[..n].copy_from_slice(&payload[..n]);
    let c = crc32(&blk[..DATA_PAYLOAD]);
    blk[DATA_CRC_OFF..DATA_CRC_OFF + 4].copy_from_slice(&c.to_le_bytes());
}

/// Write `blocks` to consecutive LBAs from `lba` in ONE request (`OP_WRITE_BLOCKS`), at most
/// `WRITE_RUN_MAX`. Direct, as `data_write` is. The answers are `block_write_kind`'s, said for the run.
/// Read `count` (1 to `READ_RUN_MAX`) consecutive blocks from `lba` in ONE request. `None` unless the run
/// arrived WHOLE - the caller then reads the stretch block by block, so a bad block is still reported as
/// that block and a driver without the op costs one refused request, not a wrong answer.
fn block_read_run(ctx: &Disk, lba: u64, count: usize) -> Option<[[u8; BLOCK]; READ_RUN_MAX]> {
    if count == 0 || count > READ_RUN_MAX { return None; }
    let mut req = [0u8; 10];
    req[0] = OP_READ_BLOCKS;
    let Some(at) = ctx.on_drive(lba, count as u64) else { return None };
    req[1..9].copy_from_slice(&at.to_le_bytes());
    req[9] = count as u8;
    let mut rbuf = [0u8; BLK_CALL_MAX];
    let n = block_rpc_into(ctx, &req, &mut rbuf)?;
    // [tag, status, count x 512]: the length is checked, not trusted, for the reason `block_read` gives.
    // A failure is the CALLER's to say (its walk counts them and says so once, see `check`): this function
    // holds no state of its own, and a latch here would be unowned global state (Commandment VI).
    if n != 2 + count * BLOCK || rbuf[1] != BLK_OK { return None; }
    let mut out = [[0u8; BLOCK]; READ_RUN_MAX];
    for (i, blk) in out.iter_mut().enumerate().take(count) {
        blk.copy_from_slice(&rbuf[2 + i * BLOCK..2 + (i + 1) * BLOCK]);
    }
    Some(out)
}

/// Read consecutive blocks from `lba` to fill `out`, more than a message holds, beside the reply. `false` unless every one arrived, and the caller then reads them by
/// the ways that recover and report. Nothing is asked twice: with no place free nothing was sent, and otherwise this answer is not waited for again.
fn block_read_beside(ctx: &Disk, lba: u64, out: &mut [u8]) -> bool {
    let count = out.len() / BLOCK;
    let mut req = [0u8; 11];
    req[0] = (lba as u8) | 1; // the tag, echoed; the kernel gives this call its own answer, so it separates nothing here
    req[1] = OP_READ_BLOCKS;
    let Some(at) = ctx.on_drive(lba, count as u64) else { return false };
    req[2..10].copy_from_slice(&at.to_le_bytes());
    req[10] = count as u8;
    let mut said = [0u8; 16];
    match gs::attach::request(ctx, "block-driver", &req, &mut said, &[], out, 30) {
        Ok((n, got)) => n == 2 && said[0] == req[0] && said[1] == BLK_OK && got == count * BLOCK,
        Err(_) => false,
    }
}

/// How many bytes to answer beside the reply: `None` when what is asked for fits a message, or the one who asks has no room there.
fn beside(ctx: &Disk, reply: gs::cap::Cap, asked: u32) -> Option<usize> {
    if asked as usize <= MAX_FILE_BYTES { return None; }
    match gs::attach::room(ctx, reply) { Ok(room) if room > 0 => Some(room.min(asked as usize)), _ => None }
}

fn block_write_run(ctx: &Disk, lba: u64, blocks: &[[u8; BLOCK]]) -> bool {
    // A run the protocol cannot carry is refused and said, never shortened: shortened, the blocks past
    // `WRITE_RUN_MAX` would be reported written and never reach the disk (Audit 19). The one caller sends
    // a chunk, which is at most `WRITE_RUN_MAX`.
    if blocks.is_empty() || blocks.len() > WRITE_RUN_MAX {
        ctx.log_fmt(format_args!("fs: a block run of {} at lba {} refused - a run is 1 to {} blocks",
                                 blocks.len(), lba, WRITE_RUN_MAX));
        return false;
    }
    let n = blocks.len();
    let mut req = [0u8; 10 + WRITE_RUN_MAX * BLOCK];
    req[0] = OP_WRITE_BLOCKS;
    let Some(at) = ctx.on_drive(lba, n as u64) else { return false };
    req[1..9].copy_from_slice(&at.to_le_bytes());
    req[9] = n as u8;
    for (i, b) in blocks[..n].iter().enumerate() {
        req[10 + i * BLOCK..10 + (i + 1) * BLOCK].copy_from_slice(b);
    }
    match block_rpc(ctx, &req[..10 + n * BLOCK]) {
        Some(reply) if reply.body().first() == Some(&BLK_OK) => true,
        Some(reply) if reply.body().first() == Some(&BLK_ERR) && reply.body().len() == 1 => {
            ctx.log_fmt(format_args!("fs: block write of {} block(s) failed at lba {} (device I/O error)", n, lba));
            false
        }
        Some(reply) => {
            ctx.log_fmt(format_args!(
                "fs: block write of {} block(s) at lba {} got a MALFORMED reply ({} bytes) - protocol desync, not a device error",
                n, lba, reply.body().len()));
            false
        }
        None => {
            ctx.log_fmt(format_args!(
                "fs: block write of {} block(s) at lba {} got NO usable reply - protocol desync or the driver is gone, not a device error",
                n, lba));
            false
        }
    }
}

/// Whether the file-data block read from `lba` carries the CRC of its payload; a mismatch is said, with the
/// LBA, and is a loud refusal (3.12): `fs` never hands back bytes from a corrupt data block.
fn data_crc_ok(ctx: &Disk, lba: u64, blk: &[u8; BLOCK]) -> bool {
    let stored = u32_at(blk, DATA_CRC_OFF);
    let actual = crc32(&blk[..DATA_PAYLOAD]);
    if stored != actual {
        ctx.log_fmt(format_args!(
            "fs: data block CRC mismatch at lba {} (stored {:#010x}, actual {:#010x}) - refusing",
            lba, stored, actual
        ));
        return false;
    }
    true
}

/// Read a **file-data block** at `lba` and verify its CRC trailer. Returns the full 512-byte
/// block (payload is `[..DATA_PAYLOAD]`) on success; a CRC mismatch is a loud refusal (§3.12) -
/// `fs` never hands back bytes from a corrupt data block.
fn data_read(ctx: &Disk, lba: u64) -> Option<[u8; BLOCK]> {
    let blk = block_read(ctx, lba)?;
    if !data_crc_ok(ctx, lba, &blk) { return None; }
    Some(blk)
}
