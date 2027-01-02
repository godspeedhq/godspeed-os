// SPDX-License-Identifier: MIT OR Apache-2.0
//! Files, without the byte layout.
//!
//! # What this replaces
//!
//! Reading a file today means knowing the wire protocol. From `services/shell`, abbreviated:
//!
//! ```text
//!   let stat = fs_request_q(ctx, OP_STAT_FILE, path, &[]);   // three outcome arms
//!   let sp = stat.payload_bytes();
//!   let exists = sp.first() == Some(&FS_OK) && sp.len() >= 11 && sp[1] == 1;
//!   let is_dir = exists && sp[10] == 1;
//!   let size = u64::from_le_bytes([sp[2], sp[3], sp[4], sp[5], sp[6], sp[7], sp[8], sp[9]]);
//!   // then loop read_at in IO_CHUNK pieces, checking errors at each step
//! ```
//!
//! Roughly thirty lines, every one an opportunity to index the wrong byte. `FS_OK` was declared
//! independently in four crates, and the shell re-declared 21 of the filesystem's 27 opcodes. A
//! guessed opcode in one of them (`1` where the protocol says `10`) made a command write nothing
//! for twelve seconds and report that it was done.
//!
//! **The layout is owned here, once.** It is a fact `services/fs` defines; every other crate was
//! re-deriving it from a comment.
//!
//! # There is no `read_to_string`
//!
//! GodspeedOS has no heap, deliberately (CLAUDE.md §26.6.1: fixed stack arrays and bounded arenas,
//! so the maximum a subsystem can use is readable from its source). A function returning an
//! allocated `String` cannot exist, and adding an allocator to make this library look like Rust's
//! would be trading the architecture for a familiar shape.
//!
//! So the caller owns the buffer:
//!
//! ```ignore
//! let mut buf = [0u8; 4096];
//! let n = fs::read_into(&fs, "/data/hello.txt", &mut buf)?;
//! io::println(ctx, core::str::from_utf8(&buf[..n]).unwrap_or("<not utf-8>"));
//! ```
//!
//! Six lines against thirty, no byte indices, and the bound is visible in the source.

use godspeed_sdk::ipc::Message;
use godspeed_sdk::service_context::ServiceContext;

use crate::call;
use crate::error::{from_fs_status, Error};

/// How long to wait for a whole-volume sweep ([`Fs::check`] or [`Fs::scrub`]).
///
/// **Far longer than an ordinary call, and that is the point.** These walk every referenced block on
/// the volume; a chunk write and a full scrub are each one request and one reply, and only one of
/// them can be expected back in seconds. A deadline shorter than the operation turns a slow success
/// into [`Error::OutcomeUnknown`], which is worse than waiting because it forbids the retry that
/// would have fixed it.
pub const SWEEP_SECS: i64 = 120;

/// What [`Fs::check`] repaired, and what it found.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Check {
    /// Files reachable from the root.
    pub files: u32,
    /// Directories reachable from the root.
    pub dirs: u32,
    /// Entries whose CRC did not verify. **Not repaired** - reported, so somebody decides.
    pub bad: u32,
    /// Blocks the rebuilt bitmap says are in use.
    pub used: u64,
    /// Blocks now free.
    pub free: u64,
    /// What the superblock claimed was free BEFORE the rebuild. Compare it with `free`: equal means
    /// nothing needed repairing, and different means the count had drifted and now has not.
    pub free_before: u64,
    /// Entries that share a name with an earlier one in their directory. A path reaches only the first
    /// of them. **Not repaired** - which one to keep is somebody's to decide. `fs` logs each.
    pub duplicates: u32,
    duplicate: [u8; PATH_MAX],
    duplicate_len: u8,
}

impl Check {
    /// The path of the first duplicate found, **to show and not to open**: every byte that is not plain
    /// printable text is a `.`, and it is cut to [`PATH_MAX`]. Empty when there is none.
    pub fn duplicate(&self) -> &[u8] {
        &self.duplicate[..self.duplicate_len as usize]
    }
}

/// What [`Fs::scrub`] found. Read-only: it changes nothing on disk.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Scrub {
    /// Files reachable from the root.
    pub files: u32,
    /// Directories reachable from the root.
    pub dirs: u32,
    /// Entries whose CRC did not verify.
    pub bad: u32,
    /// Blocks read and verified.
    pub scanned: u64,
}

/// What [`Fs::drive`] reports about the storage `fs` serves.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Drive {
    /// The device's size in 512-byte sectors, as `fs` re-derives it from the block driver on each ask.
    /// ZERO means there is no storage device at all - not a device of size zero.
    pub capacity_sectors: u64,
    /// Whether a GSFS volume is mounted on it.
    pub mounted: bool,
    /// Blocks in the volume, and blocks in use (zero when nothing is mounted).
    pub total_blocks: u64,
    pub used_blocks: u64,
    label: [u8; 31],
    label_len: u8,
}

/// One disk of the machine, whatever is on it ([`Fs::disk`]).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Disk {
    /// It is plugged in by USB.
    pub usb: bool,
    /// How fast it turns, by its own word (ATA's word 217): 1 is not at all, as an SSD, and 0 that it does not say.
    pub turns: u16,
    /// Its size in 512-byte sectors. Zero when it did not answer.
    pub sectors: u64,
    /// It has been pulled out. It keeps its number, so that the others keep theirs.
    pub gone: bool,
    pub holds: DiskHolds,
    /// Sectors free for files, where that is known.
    pub free_sectors: Option<u64>,
    model: [u8; 40],
    name: [u8; 31],
    name_len: u8,
}

impl Disk {
    /// What it calls itself, which may have its maker in it. Empty when it does not say.
    pub fn model(&self) -> &str {
        core::str::from_utf8(&self.model).unwrap_or("").trim()
    }

    /// The label of a GSFS disk, or what another system's holds: `NTFS`, `FAT32`.
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("")
    }
}

/// One part of a disk ([`Fs::parts`]).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct DiskPart {
    /// Its size in 512-byte sectors. Zero for a place in the table that is not on the disk, which keeps its number.
    pub sectors: u64,
    /// It holds GSFS.
    pub ours: bool,
    name: [u8; 31],
    name_len: u8,
}

impl DiskPart {
    /// The label of a GSFS part, or what another system's holds, as [`Disk::name`]. Empty when that is not known.
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("")
    }
}

/// A version of GodspeedOS: one that a drive has ([`Fs::systems_on`]), or the one in a release file ([`Fs::system_in`]).
#[derive(Copy, Clone)]
pub struct SystemVersion { text: [u8; 32], len: u8 }

impl SystemVersion {
    fn of(b: &[u8]) -> Result<Self, Error> {
        let mut v = SystemVersion { text: [0; 32], len: b.len() as u8 };
        v.text.get_mut(..b.len()).filter(|_| !b.is_empty() && b.iter().all(|c| (0x21..0x7F).contains(c))).ok_or(Error::Malformed)?.copy_from_slice(b);
        Ok(v)
    }

    /// As the drive's own menu says it: the release, and after a `+` the commit it was built from.
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.text[..self.len as usize]).unwrap_or("")
    }
}

/// What a [`Disk`] holds.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum DiskHolds {
    /// GSFS, and it is the one in use: every path from `/` is on it.
    InUse,
    /// GSFS, and it is not in use.
    Ours,
    /// Another system's files or partitions.
    Theirs,
    /// Nothing: it is not formatted.
    Nothing,
    /// Something that is not recognised.
    Unknown,
    /// It could not be read.
    Unread,
    /// Our own filesystem, marked as in use and not in use: another is marked too, or it cannot be mounted.
    Marked,
    /// Our own filesystem, and the one in use from the next start: another is until then.
    Next,
}

/// What a CD or DVD drive says of the disc in it ([`Fs::disc`]).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum DiscState {
    /// This machine has no such drive, or none Godspeed can use.
    NoDrive,
    /// There is no disc in it.
    Empty,
    /// A disc, and its size.
    Ready { blocks: u32, block_size: u32 },
    /// The drive cannot use it, and why in the drive's own codes (MMC's sense key, additional sense code and its qualifier).
    Failed { key: u8, code: u8, qualifier: u8 },
    /// It is getting the disc ready, which can take half a minute: ask again.
    Busy,
}

/// A CD or DVD drive and the disc in it ([`Fs::disc`]).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Disc {
    pub state: DiscState,
    /// Which disc this is, for [`Fs::read_disc`]: another number once it may have been changed.
    pub which: u32,
    drive: [u8; 24],
    kind: u16,
}

impl Disc {
    /// The drive's maker and model, in its own words; spaces when it has not said yet.
    pub fn drive(&self) -> &str {
        core::str::from_utf8(&self.drive).unwrap_or("")
    }

    /// What kind of disc the drive says it is, as it is written on one: `CD-ROM`, `CD-R`, `DVD-RW`. Empty when there is none or the drive does not say.
    pub fn kind(&self) -> &'static str {
        // MMC's profile numbers.
        match self.kind {
            0x08 => "CD-ROM",
            0x09 => "CD-R",
            0x0A => "CD-RW",
            0x10 => "DVD-ROM",
            0x11 | 0x15 | 0x16 => "DVD-R",
            0x12 => "DVD-RAM",
            0x13 | 0x14 | 0x17 => "DVD-RW",
            0x1A | 0x2A => "DVD+RW",
            0x1B | 0x2B => "DVD+R",
            0x40 => "BD-ROM",
            0x41 | 0x42 => "BD-R",
            0x43 => "BD-RE",
            _ => "",
        }
    }
}

/// The size of a block of a data disc, and so what [`Fs::read_disc`] brings.
pub const DISC_BLOCK: usize = 2048;

impl Drive {
    /// The volume's label, as bytes; empty when it has none or nothing is mounted.
    pub fn label(&self) -> &[u8] {
        &self.label[..self.label_len as usize]
    }
}

/// The longest path `services/fs` accepts. A longer one is [`Error::InvalidInput`] and is never
/// sent, rather than being silently truncated into a request for a DIFFERENT file.
///
/// # Paths are BYTES
///
/// Every path parameter here takes `impl AsRef<[u8]>`, so a string literal works as it reads -
/// `fs.read_into("/data/message.txt", &mut buf)` - and so does a byte slice a program is holding
/// from somewhere else.
///
/// That is not generality for its own sake. `services/fs` accepts any byte above 0x1f except `/`
/// and 0x7f in a name, so a disk prepared elsewhere holds names that are not UTF-8, and this OS must
/// still be able to list and DELETE them. A `&str`-only API forces such a caller through
/// `from_utf8(..).unwrap_or("")`, which turns an unreadable name into a request for a different
/// file - silently. [`DirEntry::name`] hands back raw bytes for the same reason; these parameters
/// accept them for the other half of the round trip.
pub const PATH_MAX: usize = 120;

/// The most file content one request can carry, as `services/fs` frames it (7 * 508). Reads and
/// writes larger than this are split by [`read_into`](Fs::read_into) and [`write`]; it is public because a caller
/// sizing its own buffer benefits from knowing the natural stride.
pub const IO_CHUNK: usize = 7 * 508;

/// The start of a path on the CD or DVD in the drive: `disc:readme.txt`. Every other path is on this machine's own disk and starts with `/`.
pub const DISC: &str = "disc:";
/// The same for a USB stick that another system formatted: `usb:readme.txt`.
pub const STICK: &str = "usb:";

/// Which service answers for `path`: `fs`, or for a path on a disc ([`DISC`]) or a stick ([`STICK`]) the package that reads it.
///
/// [`Fs`] asks it by itself. A program that may read discs has that package in its contract's `ipc_send`; one that has not gets
/// [`Error::Unreachable`] for such a path. Everything that would change a disc is refused ([`Error::Failed`], with a [`reason`](Fs::reason)).
pub fn served_by(path: &[u8]) -> &'static str {
    if path.starts_with(DISC.as_bytes()) { "godspeed/disc" }
    else if path.starts_with(STICK.as_bytes()) { "godspeed/usb-stick" }
    else { "fs" }
}

/// The most one [`Fs::read_at`] brings, when its buffer has room for it: 126 of the disk's blocks of 508. A program that reads much is several times faster with
/// a buffer of this size than with one of [`IO_CHUNK`], because it asks less often.
pub const READ_MAX: usize = 126 * 508;

// The opcodes, owned here. These are `services/fs`'s numbers and must not be guessed.
const OP_WRITE_FILE: u8 = 10;
pub(crate) const OP_LIST_DIR: u8 = 14;
const OP_MOVE: u8 = 17;
const OP_MKDIR_P: u8 = 18;
const OP_DELETE_TREE: u8 = 19;
const OP_OPEN: u8 = 30;
const OP_CHECK: u8 = 27;
const OP_SEAL: u8 = 31;
const OP_QUIESCE: u8 = 32;
const OP_SETTLE: u8 = 33;
const OP_DISC: u8 = 34;
const OP_DISC_READ: u8 = 35;
const OP_DISK: u8 = 36;
/// How often [`Fs::settle`] asks again, and how often [`Fs::write`] writes a lost file again.
const SETTLE_TRIES: u32 = 3;
const OP_SCRUB: u8 = 29;
pub(crate) const OP_STAT_FILE: u8 = 12;
const OP_MKDIR: u8 = 13;
const OP_DELETE: u8 = 16;
const OP_RENAME: u8 = 15;
const OP_WRITE_NEW: u8 = 24;
const OP_WRITE_AT: u8 = 25;
pub(crate) const OP_READ_AT: u8 = 26;
const OP_DRIVES_INFO: u8 = 20;
const OP_ON: u8 = 38;
const OP_PARTS: u8 = 39;
const OP_INSTALL: u8 = 40;
const OP_SYSTEM: u8 = 41;
const OP_UPGRADE: u8 = 42;
const OP_CHOOSE: u8 = 43;

// The statuses a reply begins with, as `error::from_fs_status` reads them. Of these only `ERR` has words after it.
pub(crate) const OK: u8 = 0;
pub(crate) const ERR: u8 = 1;
pub(crate) const NOT_FOUND: u8 = 2;

/// The drive a path names by its number, and the rest: `1:photos/a.jpg` is `photos/a.jpg` on drive 1. `None` for a path from `/`, which is on the drive
/// in use, and for one on a disc.
///
/// Every path here may begin so. A name or a label (`ssd2:`, `HOLIDAY:`) is what a person types; the shell looks it up and gives a program the number.
pub fn on_drive(path: &[u8]) -> Option<(u8, &[u8])> {
    let colon = path.iter().take(4).position(|c| *c == b':')?;
    Some((core::str::from_utf8(&path[..colon]).ok().filter(|d| d.bytes().all(|c| c.is_ascii_digit()))?.parse().ok()?, &path[colon + 1..]))
}

/// Write a request to `fs` into `out` and say how long it is: for a caller that sends its own, as the shell does. `None` when it does not fit.
pub fn request(tag: u8, op: u8, path: &[u8], tail: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut n = 0;
    let mut put = |b: &[u8]| -> Option<()> { out.get_mut(n..n + b.len())?.copy_from_slice(b); n += b.len(); Some(()) };
    let path = match on_drive(path) {
        None => { put(&[tag, op, u8::try_from(path.len()).ok()?])?; path }
        Some((drive, rest)) => {
            let rest = rest.strip_prefix(b"/").unwrap_or(rest);
            put(&[tag, OP_ON, drive, tag, op, u8::try_from(rest.len() + 1).ok()?, b'/'])?;
            rest
        }
    };
    put(path)?;
    put(tail)?;
    Some(n)
}

/// The tag a fresh handle starts from. Any non-zero value would do; what matters is that
/// consecutive requests on one channel differ.
///
/// The tag is the first byte of every request and of its reply, so a late answer to an EARLIER
/// request is recognised instead of being read as the answer to this one. This is not decoration:
/// without it, running one command twice could leave the filesystem protocol "out of step" - a
/// reply arriving after its deadline matched to the next request, and every exchange after it
/// answering the question before.
///
/// **There is deliberately no separate tag RANGE for this library.** An earlier draft minted tags
/// from a 0xC0..0xFF band, which reads as tidy and is actively harmful: `services/shell` mints
/// from the whole 1..=255 range, so the two overlapped, and a collision does not fail loudly - it
/// lets a stale reply be ACCEPTED as the current request's answer. Two counters on one channel is
/// the bug the tag exists to prevent. Use [`Fs::from_tag`] to share the one counter instead.
const TAG_START: u8 = 1;

/// The most of a service-supplied failure reason [`Fs::reason`] keeps. Bounded on purpose: the
/// handle is a stack value, so its size must be readable from this line (26.6.1).
pub const REASON_MAX: usize = 64;

/// The most pages [`Fs::list_dir`] will request before stopping and saying so.
///
/// The same bound `services/shell` uses. A walk has to terminate on its own rather than on the
/// service being well-behaved (26.6), and 512 pages is far past any directory this filesystem
/// holds while still being a number rather than "however many it takes".
pub const DIR_PAGE_MAX: u16 = 512;

/// What [`Fs::list_dir`] did.
///
/// `visited` cannot be read without seeing `complete`, and that is the whole point of it being a
/// struct: a partial listing that reads as a full one is the failure this type exists to prevent.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Listing {
    /// How many entries the closure was shown.
    pub visited: usize,
    /// `true` if the directory ended. `false` means the walk stopped first - the closure returned
    /// `false`, or [`DIR_PAGE_MAX`] was reached - and there are MORE ENTRIES THAN YOU SAW. Say so
    /// in whatever you report; do not present the count as the size of the directory.
    pub complete: bool,
}

/// One entry from [`Fs::list_dir`].
///
/// `name` is BYTES, not `&str`, and that is not laziness. `services/fs` accepts any byte above
/// 0x1f except `/` and 0x7f in a name, so a name is not guaranteed to be UTF-8 and a type that
/// promised otherwise would be lying about the filesystem it reads. [`DirEntry::name_str`] is the
/// convenience for the ordinary case.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct DirEntry<'n> {
    /// The entry's name within its directory. Never contains a `/`.
    pub name: &'n [u8],
    /// `true` if this entry is itself a directory.
    pub is_dir: bool,
    /// Size in bytes. Zero for a directory.
    pub size: u64,
    /// Last-modified time as `services/fs` records it.
    pub mtime: u32,
    /// `true` if the file is sealed (append-only; writes to it are refused).
    pub sealed: bool,
}

impl<'n> DirEntry<'n> {
    /// The name as text, or `None` if it is not UTF-8.
    ///
    /// The honest call site is `e.name_str().unwrap_or("<not utf-8>")` - print something rather
    /// than skipping a file that really exists.
    pub fn name_str(&self) -> Option<&'n str> {
        core::str::from_utf8(self.name).ok()
    }
}

/// A handle to the filesystem service.
///
/// # Authority
///
/// Constructed from a `&ServiceContext`, and carries no authority of its own. Holding one does not
/// grant filesystem access: every call goes through the context's existing send capability for
/// `fs`, and a task whose spawn request granted none gets [`Error::Unreachable`], exactly as it
/// would for any other peer it cannot reach. **This handle makes the filesystem convenient to use,
/// never available where it was not granted.**
///
/// # Why it owns a counter
///
/// The request tag has to differ between consecutive requests, and it may not live in a `static`:
/// unowned global mutable state is forbidden (invariant 9), and the shell's own tag counter was
/// moved out of a `static AtomicU8` for exactly that reason (audit finding C6-1). So the counter
/// lives here, owned by the handle, which is also why this type takes `&mut self` on operations
/// that send.
///
/// # A missing path is not always [`Error::NotFound`]
///
/// `services/fs` answers `FS_NOTFOUND` only from its READS - stat, read and list. Every operation
/// that changes something (write, create, delete, rename, move, seal, open) reports an absent path
/// as `FS_ERR` with a reason such as "not found", "path not found" or "source not found", which this
/// library returns as [`Error::Failed`] with that text in [`reason`](Fs::reason) - except
/// [`open`](Fs::open), whose `FS_ERR` carries no reason at all. Ask
/// [`exists`](Fs::exists) first where the difference matters.
pub struct Fs<'a> {
    ctx: &'a ServiceContext,
    tag: u8,
    reason: [u8; REASON_MAX],
    reason_len: u8,
    notice: Option<&'a dyn Fn()>,
    /// Where the keys a noticing wait reads (and does not act on) go - see [`Fs::keeping`].
    keep: Option<&'a dyn Fn(u8)>,
    /// The command's watch (`call::Watch`): when lent and active, every request shows the command's
    /// `[q] quit` and honours it, and the notice and keep above are not used.
    watch: Option<&'a dyn call::Watch>,
    /// How long ORDINARY operations wait. `None` means [`call::DEFAULT_SECS`].
    ///
    /// The operations with a budget of their own - a subtree delete walks a tree, so it carries
    /// `SWEEP_SECS` - keep it. Overriding those would let a caller set a deadline shorter than the
    /// work it is waiting for, which is the bug this whole module keeps finding elsewhere.
    patience: Option<i64>,
}

/// Where the volume stood when a file was begun ([`Fs::mark`]), for [`Fs::settle`] to compare with.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub struct Mark(u64, Option<u8>);

/// What [`stat`](Fs::stat) found.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Stat {
    /// Size in bytes. Zero for a directory.
    pub size: u64,
    /// `true` if this path is a directory rather than a file.
    pub is_dir: bool,
}

impl<'a> Fs<'a> {
    /// Take a filesystem handle from a context.
    ///
    /// Cheap, allocates nothing, and grants nothing. See the type's authority note.
    pub fn new(ctx: &'a ServiceContext) -> Fs<'a> {
        Fs { ctx, tag: TAG_START, reason: [0; REASON_MAX], reason_len: 0, notice: None, keep: None, watch: None, patience: None }
    }

    /// A handle that calls `notice` when a request has been waiting a while.
    ///
    /// The callback takes nothing and returns nothing, and that is the whole of its contract: it
    /// means only **"you have been waiting"**. It cannot cancel, cannot inspect the request, and
    /// the library learns nothing about consoles from it - the shell prints `[q] quit` there, and
    /// something headless prints nothing at all.
    ///
    /// **Use this for anything a person is waiting at.** A filesystem call can block on a device
    /// that is settling after a replug, and a command that goes quiet for twenty seconds with no
    /// way out is one the operator has to reboot out of (`utilities/0_conventions.md` rule 9). A
    /// request the operator then aborts returns [`Error::Cancelled`], which is NOT a fault - report
    /// it as the deliberate act it was.
    pub fn with_notice(ctx: &'a ServiceContext, notice: &'a dyn Fn()) -> Fs<'a> {
        Fs { ctx, tag: TAG_START, reason: [0; REASON_MAX], reason_len: 0, notice: Some(notice), keep: None, watch: None,
             patience: None }
    }

    /// Wait `secs` for an ordinary operation instead of [`call::DEFAULT_SECS`].
    ///
    /// **This is the CALLER's patience, not a promise about the service.** Use it where waiting the
    /// default would be worse than giving up: a shell loading its history at startup must not sit on
    /// a prompt because `fs` respawned and is still re-mounting, and a background marker write is
    /// not worth a long wait at all.
    ///
    /// **A short deadline does not make a failure smaller.** Giving up on a WRITE leaves
    /// [`Error::OutcomeUnknown`], and shortening the wait makes that outcome MORE likely, not less -
    /// so a caller that sets this must have something sensible to do with "it may have happened".
    /// The right use is a write nobody is waiting on; the wrong one is shortening a write somebody
    /// will act on the result of.
    ///
    /// Operations that carry their own budget because they do more work - [`delete_all`](Fs::delete_all)
    /// walks a subtree - are NOT shortened by this. A caller cannot set a deadline under the work.
    pub fn patience_secs(mut self, secs: i64) -> Fs<'a> {
        self.patience = if secs > 0 { Some(secs) } else { None };
        self
    }

    /// Take a handle that CONTINUES an existing tag sequence for this channel.
    ///
    /// For a caller that still makes some `fs` requests by hand: lend the handle your counter, and
    /// take it back with [`tag`](Fs::tag) when you are done.
    ///
    /// ```ignore
    /// let mut fs = Fs::from_tag(ctx, my_fs_tag.get());
    /// let r = fs.list_dir("/data", |e| { .. })?;
    /// my_fs_tag.set(fs.tag());          // hand-rolled calls resume where the handle left off
    /// ```
    ///
    /// **Use this whenever anything else in the same task also talks to `fs` directly.** Two
    /// counters on one channel can mint the same tag for two in-flight requests, and the result is
    /// not a loud rejection - it is a stale reply silently accepted as the answer to the current
    /// question. See [`TAG_START`](self).
    pub fn from_tag(ctx: &'a ServiceContext, tag: u8) -> Fs<'a> {
        Fs { ctx, tag, reason: [0; REASON_MAX], reason_len: 0, notice: None, keep: None, watch: None, patience: None }
    }

    /// Lend this handle a waiting-notice, as [`with_notice`](Fs::with_notice) describes.
    ///
    /// Separate from [`from_tag`](Fs::from_tag) rather than a fourth constructor taking both,
    /// because a caller that shares a tag counter usually also wants the notice and the
    /// combinations multiply faster than the constructors are worth.
    pub fn noticing(mut self, notice: &'a dyn Fn()) -> Fs<'a> {
        self.notice = Some(notice);
        self
    }

    /// Hand every key a noticing wait reads, other than a quit key, to `keep` - in order - instead of
    /// discarding it. A wait that watches the console for `q` takes what is typed; without this,
    /// typing ahead while a command waits loses those keys (`backlog/fixed/80` H16). Only matters with a
    /// notice, since only a noticing wait reads the console.
    pub fn keeping(mut self, keep: &'a dyn Fn(u8)) -> Fs<'a> {
        self.keep = Some(keep);
        self
    }

    /// Lend this handle the command's watch ([`call::Watch`]): every request then shows the command's
    /// `[q] quit` once the COMMAND has run 2 s, and stops at the next request after a quit. Takes
    /// precedence over a notice; a watch that is not active leaves the handle's own notice, if any, else the
    /// plain wait.
    pub fn watching(mut self, watch: &'a dyn call::Watch) -> Fs<'a> {
        self.watch = Some(watch);
        self
    }

    /// The tag this handle last used, to hand back to whatever owns the channel's counter.
    pub fn tag(&self) -> u8 {
        self.tag
    }

    /// Why the last call failed, IN THE SERVICE'S OWN WORDS, or `""` if it did not fail or said
    /// nothing.
    ///
    /// **This is for reporting, never for control flow.** Branch on the [`Error`]; print this.
    /// It is free-text owned by `services/fs` and may be reworded at any time, so a caller that
    /// matched on its content would break silently the next time somebody improved a message.
    ///
    /// It exists because the service already sends it and this library used to discard it:
    /// `FS_ERR` became [`Error::Failed`] and "name already exists" was lost between the two. An
    /// operator reading `fs: failed` has to go to the service log for a sentence the reply was
    /// already carrying, which makes a loud failure quieter for no reason (26.7).
    pub fn reason(&self) -> &str {
        core::str::from_utf8(&self.reason[..self.reason_len as usize]).unwrap_or("")
    }

    /// The next tag, for the `cap` module - which speaks to the SAME service on the SAME endpoint
    /// and therefore must draw from THIS counter rather than start a second one.
    ///
    /// `pub(crate)` rather than public: sharing the counter is an internal invariant of this
    /// library, not something a caller should be able to interleave with by hand.
    pub(crate) fn next_tag_pub(&mut self) -> u8 {
        self.next_tag()
    }

    /// The deadline an ordinary operation waits: the caller's, or the library's default.
    fn secs(&self) -> i64 {
        self.patience.unwrap_or(call::DEFAULT_SECS)
    }

    /// The next request tag: wrapping +1, never 0.
    ///
    /// Identical to the rule `services/shell` uses, so one counter can be shared across both (see
    /// [`from_tag`](Fs::from_tag)). Zero is skipped because a zero tag can only have come from a
    /// sender that does not tag at all, and that must stay distinguishable.
    fn next_tag(&mut self) -> u8 {
        let t = self.tag.wrapping_add(1);
        self.tag = if t == 0 { 1 } else { t };
        self.tag
    }

    /// Build `[tag, op, path_len, path.., tail..]` and send it.
    ///
    /// Returns the reply body with the tag and status already checked and stripped, so callers work
    /// in terms of the operation's own answer rather than in terms of offsets.
    /// One read of more than a message holds, straight into `buf`. [`Error::Busy`] means nothing was asked.
    fn read_beside(&mut self, path: &[u8], offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        if path.len() > PATH_MAX {
            return Err(Error::InvalidInput);
        }
        let want = buf.len().min(READ_MAX);
        let mut req = [0u8; 7 + PATH_MAX + 12];
        let mut tail = [0u8; 12];
        tail[..8].copy_from_slice(&offset.to_le_bytes());
        tail[8..].copy_from_slice(&(want as u32).to_le_bytes());
        let n = request(self.next_tag(), OP_READ_AT, path, &tail, &mut req).ok_or(Error::InvalidInput)?;
        let mut said = [0u8; 512];
        let (len, got) = match crate::attach::request(self.ctx, "fs", &req[..n], &mut said, &[], &mut buf[..want], self.secs()) {
            // It is gone or being replaced: the ordinary way finds the new one, and says so.
            Err(Error::Unreachable | Error::PeerDied) => return Err(Error::Busy),
            r => r?,
        };
        self.answered(&said[..len], req[0])?;
        match said[2..len] {
            [a, b, c, d] if u32::from_le_bytes([a, b, c, d]) as usize == got => Ok(got),
            _ => Err(Error::Malformed),
        }
    }

    /// Read the tag and the status every reply starts with, keeping what `fs` said of a failure.
    fn answered(&mut self, body: &[u8], tag: u8) -> Result<(), Error> {
        // The tag must match, or this is an answer to a question we already gave up on.
        if body.first() != Some(&tag) {
            return Err(Error::Malformed);
        }
        let status = *body.get(1).ok_or(Error::Malformed)?;
        // Take the service's words BEFORE `from_fs_status` collapses the byte to an `Error`. Only
        // FS_ERR carries a reason; every other status has one meaning and needs no sentence.
        self.reason_len = 0;
        if status == ERR {
            let why = if body.len() > 2 { &body[2..] } else { &[][..] };
            let n = why.len().min(REASON_MAX);
            self.reason[..n].copy_from_slice(&why[..n]);
            self.reason_len = n as u8;
        }
        from_fs_status(status)
    }

    fn call(&mut self, op: u8, path: &[u8], tail: &[u8], secs: i64) -> Result<Reply, Error> {
        if path.len() > PATH_MAX {
            return Err(Error::InvalidInput);
        }
        let mut req = [0u8; 7 + PATH_MAX + 8 + IO_CHUNK];
        let tag = self.next_tag();
        // One that cannot be built was never sent: a failure, not a slow answer.
        let n = request(tag, op, path, tail, &mut req).ok_or(Error::InvalidInput)?;

        let msg = Message::from_bytes(&req[..n]);
        let reply = match self.watch {
            // Only the reply carrying THIS request's tag: a late answer to a request already quit is dropped.
            Some(w) if w.active() => call::request_watched_sifted(self.ctx, served_by(path), &msg, secs, w,
                &mut |m| m.payload_bytes().first() == Some(&tag))?,
            _ => call::request_within_notice(self.ctx, served_by(path), &msg, secs, self.notice, self.keep)?,
        };
        self.answered(reply.payload_bytes(), tag)?;
        Ok(Reply { msg: reply })
    }


    /// Visit every entry of a directory, in the order `services/fs` stores them.
    ///
    /// `f` is called once per entry and returns `true` to continue or `false` to stop early.
    ///
    /// ```ignore
    /// let mut files = 0;
    /// let r = fs.list_dir("/data", |e| { if !e.is_dir { files += 1; } true })?;
    /// if !r.complete { io::println(ctx, "  (listing truncated - there are more)"); }
    /// ```
    ///
    /// # This is where a hand-rolled version goes wrong
    ///
    /// The reply is ONE PAGE: `[count, more, next]` plus the entries that fit in a block. A caller
    /// that reads `count` entries and stops has silently listed a PREFIX of a large directory, and
    /// nothing anywhere reports a problem. This follows `next` until `more` is clear, so the
    /// closure sees the whole directory or the call returns an error - never a quiet partial.
    ///
    /// **Blocks**, once per page. **Authority:** the caller's existing `fs` capability.
    ///
    /// # Errors
    /// - [`Error::NotFound`] - no such path, or it is a file rather than a directory. Returned
    ///   only for the FIRST page: a later page that fails ends the walk with `complete: false`,
    ///   because entries were already delivered and reporting "no such directory" for a read error
    ///   part way through would name the wrong fault.
    /// - [`Error::Malformed`] - the service claimed more entries without advancing. Listing is
    ///   read-only, so every no-answer error here is safe to retry.
    pub fn list_dir<F>(&mut self, path: impl AsRef<[u8]>, mut f: F) -> Result<Listing, Error>
    where
        F: FnMut(DirEntry<'_>) -> bool,
    {
        const HDR: usize = 6; // [count, more, next:u32] - the entries follow
        let mut from = 0u32;
        let mut total = 0usize;
        let mut pages = 0u16;
        loop {
            let r = match self.call(OP_LIST_DIR, path.as_ref(), &from.to_le_bytes(), self.secs()) {
                Ok(r) => r,
                // The FIRST page failing means the path is not a readable directory, and the caller
                // needs that error. A LATER one failing is a read error inside a walk that already
                // produced real entries - so the honest answer is the entries plus "not complete",
                // not an error that describes the directory rather than what happened.
                Err(e) if pages == 0 => return Err(e),
                Err(_) => return Ok(Listing { visited: total, complete: false }),
            };
            pages += 1;
            let b = r.body();
            if b.len() < HDR {
                return Err(Error::Malformed);
            }
            let count = b[0] as usize;
            let more = b[1] == 1;
            let next = u32::from_le_bytes([b[2], b[3], b[4], b[5]]);

            let mut w = HDR;
            for _ in 0..count {
                // Every field is bounds-checked against the REPLY, not against what the header
                // promised. A truncated or malformed page must not be read past its end.
                if w >= b.len() {
                    return Err(Error::Malformed);
                }
                let nl = b[w] as usize;
                if w + 15 + nl > b.len() {
                    return Err(Error::Malformed);
                }
                let name = &b[w + 1..w + 1 + nl];
                let size = u64::from_le_bytes([
                    b[w + 2 + nl], b[w + 3 + nl], b[w + 4 + nl], b[w + 5 + nl],
                    b[w + 6 + nl], b[w + 7 + nl], b[w + 8 + nl], b[w + 9 + nl],
                ]);
                let mtime = u32::from_le_bytes([
                    b[w + 10 + nl], b[w + 11 + nl], b[w + 12 + nl], b[w + 13 + nl],
                ]);
                total += 1;
                let go_on = f(DirEntry {
                    name,
                    is_dir: b[w + 1 + nl] == 1,
                    size,
                    mtime,
                    sealed: b[w + 14 + nl] & 1 != 0,
                });
                if !go_on {
                    // The caller stopped us, so the directory did not end: NOT complete.
                    return Ok(Listing { visited: total, complete: false });
                }
                w += 15 + nl;
            }

            if !more {
                return Ok(Listing { visited: total, complete: true });
            }
            // THE WALK TERMINATES ON ITS OWN. Following `more` for as long as the service offers it
            // is an unbounded loop wearing a condition; the cap is what makes this bounded (26.6),
            // and `complete: false` is what stops the cap from lying about what was read.
            if pages >= DIR_PAGE_MAX {
                return Ok(Listing { visited: total, complete: false });
            }
            // NO PROGRESS IS A LOUD ERROR, NOT A LOOP. `next` names the entry that did not fit, so
            // it must advance past where this page started. A service that answers "more" without
            // moving would otherwise spin here forever, asking the same question (26.6).
            if next <= from {
                return Err(Error::Malformed);
            }
            from = next;
        }
    }

    /// Create a directory and any missing parents, like `mkdir -p`.
    ///
    /// Succeeds if the directory already exists, which is what makes it usable at start-up: a
    /// service that ensures its own data directory should not have to care whether it is the first
    /// to run. Use [`create_dir`](Fs::create_dir) where the path's absence is itself the thing being asserted.
    ///
    /// **Blocks** up to [`call::DEFAULT_SECS`], or this handle's
    /// [`patience_secs`](Fs::patience_secs) if it was given one. **Authority:** the caller's existing `fs` capability.
    ///
    /// # Errors
    /// [`Error::Failed`] with [`reason`](Fs::reason) naming the step that failed (a parent that is
    /// a file, say). **A no-answer error must NOT be blindly retried** - see [`Error::retry_is_safe`];
    /// creating directories is idempotent, but the transaction may have committed unseen, so
    /// re-issuing is only safe once you accept that it is a second attempt rather than the first.
    pub fn create_dir_all(&mut self, path: impl AsRef<[u8]>) -> Result<(), Error> {
        self.call(OP_MKDIR_P, path.as_ref(), &[], self.secs())?;
        Ok(())
    }

    /// Move a file or directory to `dest`, ACROSS directories.
    ///
    /// This is the different operation from [`rename`](Fs::rename), which changes a name within one
    /// parent. `dest` is a full path, and `services/fs` refuses a move that would put a directory
    /// inside itself - the tree stays a tree, and that rule is the service's to enforce, not the
    /// caller's to remember.
    ///
    /// **Blocks** up to [`call::DEFAULT_SECS`], or this handle's
    /// [`patience_secs`](Fs::patience_secs) if it was given one. **Authority:** the caller's existing `fs` capability.
    ///
    /// # Errors
    /// [`Error::Failed`] with [`reason`](Fs::reason) - "source not found" for an absent source
    /// (NOT [`Error::NotFound`]; see the type's note), or the refusal ("name already exists",
    /// "cannot move root", a destination inside the source). A move MUTATES - do not retry on a no-answer error without
    /// first checking what happened.
    pub fn move_to(&mut self, path: impl AsRef<[u8]>, dest: impl AsRef<[u8]>) -> Result<(), Error> {
        let (path, dest) = (path.as_ref(), dest.as_ref());
        if dest.len() > PATH_MAX {
            return Err(Error::InvalidInput);
        }
        let (from, to) = (on_drive(path), on_drive(dest));
        if from.map(|d| d.0) != to.map(|d| d.0) || served_by(path) != served_by(dest) {
            self.reason[..ELSEWHERE.len()].copy_from_slice(ELSEWHERE.as_bytes());
            self.reason_len = ELSEWHERE.len() as u8;
            return Err(Error::Failed);
        }
        self.call(OP_MOVE, path, to.map_or(dest, |d| d.1), self.secs())?;
        Ok(())
    }

    /// Delete a file, or a directory AND EVERYTHING INSIDE IT.
    ///
    /// The recursive one. [`delete`](Fs::delete) removes a single file and refuses a non-empty
    /// directory; this removes the subtree. The names differ deliberately - a caller reaching for
    /// the destructive one should have to type something that says so.
    ///
    /// **Blocks** up to [`SWEEP_SECS`], not the ordinary deadline: removing a subtree walks it, and
    /// a bound shorter than the work turns a slow success into [`Error::OutcomeUnknown`] - which is
    /// worse than waiting, because an unknown outcome forbids the retry that would have fixed it.
    /// (This doc previously said "up to `DEFAULT_SECS`, and longer for a large tree", which cannot
    /// happen: a call does not block past its own deadline, it gives up.)
    ///
    /// **Authority:** the caller's existing `fs` capability.
    ///
    /// # Errors
    /// [`Error::Failed`] with [`reason`](Fs::reason), "not found" included (NOT
    /// [`Error::NotFound`]; see the type's note). **Never retry this on
    /// [`Error::OutcomeUnknown`]**: the service unlinks the subtree in one transaction and then
    /// frees its blocks in many, so a deadline that passes mid-delete may leave the entry already
    /// gone, and a retry then fails with "not found" for work that succeeded. A failure DURING the
    /// freeing is also reported as [`Error::Failed`] although the unlink has committed; the blocks
    /// it did not free are leaked until [`check`](Fs::check) rebuilds the bitmap.
    pub fn delete_all(&mut self, path: impl AsRef<[u8]>) -> Result<(), Error> {
        self.call(OP_DELETE_TREE, path.as_ref(), &[], SWEEP_SECS)?;
        Ok(())
    }

    /// Open a file as a CAPABILITY (CLAUDE.md 7.10), rather than acting on it by path.
    ///
    /// The returned [`File`](crate::file::File) holds an unforgeable, revocable, non-escalating
    /// kernel capability to exactly this file. A read-only one cannot write, and the refusal comes
    /// from the KERNEL before `fs` is reached - which is the difference between a capability and a
    /// handle a service merely agrees to honour.
    ///
    /// `rights` is a mask of [`cap::READ`](crate::cap::READ), [`cap::WRITE`](crate::cap::WRITE) and
    /// [`cap::APPEND`](crate::cap::APPEND). **Check
    /// [`File::rights`](crate::file::File::rights) on the result**: it is what the capability
    /// carries, read from the kernel. `fs` narrows rather than refuses in one case - it will not mint
    /// a writable capability to a SEALED file, and hands back a read-only one instead.
    ///
    /// # Why this borrows the handle
    ///
    /// The `File` and this `Fs` share one correlation-tag counter, because they talk to one service
    /// over one endpoint. The borrow is what makes that structural rather than a rule to remember.
    /// See [`File`](crate::file::File) for how to hold two files at once.
    ///
    /// **Blocks** up to [`call::DEFAULT_SECS`], or this handle's
    /// [`patience_secs`](Fs::patience_secs) if it was given one. **Authority:** the caller's existing `fs` capability
    /// - opening a file grants nothing the contract did not already grant.
    ///
    /// # Errors
    /// - [`Error::PermissionDenied`] - a writable capability was asked for on a sealed file and no
    ///   read-only fallback was available (`rights` did not include [`cap::READ`](crate::cap::READ)).
    /// - [`Error::Failed`] - no such file, a directory, a path longer than `fs`'s 96-byte open
    ///   table allows, too many files open, or `fs` replied without a capability. `fs` sends this
    ///   one WITHOUT a reason, so [`reason`](Fs::reason) is empty and the cause is in `fs`'s log
    ///   only. Retrying an open is safe.
    pub fn open<'f>(&'f mut self, path: impl AsRef<[u8]>, rights: u8) -> Result<crate::file::File<'f, 'a>, Error> {
        let ctx = self.ctx;
        self.call(OP_OPEN, path.as_ref(), &[rights], self.secs())?;
        // The capability rode the reply as an EMBEDDED cap, not as payload bytes; the kernel placed
        // it in our table on receipt and it is ours to claim or leak.
        let cap = ctx.take_pending_cap().ok_or(Error::Failed)?;
        // Record what the capability CARRIES, not what was asked: `fs` narrows a sealed file to
        // read-only, and APPEND is a request flag that never becomes a kernel right. A slot the
        // kernel cannot describe is no capability we can use (`backlog/fixed/80` G2).
        let granted = match ctx.query_cap_rights(cap) {
            Some(r) => (r as u8) & (crate::cap::READ | crate::cap::WRITE),
            None => return Err(Error::Failed),
        };
        Ok(crate::file::File::new(self, ctx, cap, granted))
    }

    /// Open the file at `path` for somebody else: `fs` sends the capability straight to `to`, which is used up, with `note` (at most 16 bytes) after its
    /// status. Refused, nothing was sent and `to` is still the caller's. Nothing waits: whether it arrived is not said.
    pub(crate) fn open_for(&mut self, path: &[u8], rights: u8, to: crate::cap::Cap, note: &[u8]) -> Result<(), Error> {
        let mut req = [0u8; 8 + PATH_MAX + 16];
        if path.len() > PATH_MAX || note.len() > 16 { return Err(Error::InvalidInput); }
        let mut tail = [rights; 17];
        tail[1..1 + note.len()].copy_from_slice(note);
        let n = request(self.next_tag(), OP_OPEN, path, &tail[..1 + note.len()], &mut req).ok_or(Error::InvalidInput)?;
        let fs = crate::cap::acquire(self.ctx, "fs")?;
        let sent = crate::ipc::try_send_granting(self.ctx, fs, to, &Message::from_bytes(&req[..n]));
        crate::cap::remove(self.ctx, fs);
        sent
    }

    /// Rebuild the free-space bitmap from the file tree, and report what was found.
    ///
    /// Two things it reports and leaves alone: blocks that do not verify ([`Check::bad`]) and entries that
    /// share a name ([`Check::duplicates`]). A volume with either is not consistent.
    ///
    /// This is `fsck`. It WRITES - the bitmap is rebuilt from the tree, which is the irreducible
    /// source (26.4: the bitmap and free count are derived views, and this is their repair path).
    /// A read-only mount refuses it.
    ///
    /// **Blocks** up to [`SWEEP_SECS`]. It walks the whole volume.
    ///
    /// # Errors
    /// [`Error::Failed`] on a read-only mount or a failed sweep, with an EMPTY
    /// [`reason`](Fs::reason) (`fs` logs why but sends a bare `FS_ERR`);
    /// [`Error::NoFilesystem`] if nothing is mounted, or [`Error::Unavailable`] if storage is
    /// present but unreadable. Rebuilding is idempotent - it derives the
    /// bitmap from the tree either way - so a repeat is safe, though it costs another full sweep.
    pub fn check(&mut self) -> Result<Check, Error> { self.check_at("") }

    /// [`check`](Fs::check) of the drive that `path` is on, which may be another than the one in use (`1:`).
    pub fn check_at(&mut self, path: impl AsRef<[u8]>) -> Result<Check, Error> {
        let r = self.call(OP_CHECK, path.as_ref(), &[], SWEEP_SECS)?;
        let b = r.body();
        // [files u32, dirs u32, bad u32, used u64, free u64, free_before u64, duplicates u32, path_len, path..]
        if b.len() < 41 || b[40] as usize > PATH_MAX || b.len() < 41 + b[40] as usize {
            return Err(Error::Malformed);
        }
        let mut duplicate = [0u8; PATH_MAX];
        duplicate[..b[40] as usize].copy_from_slice(&b[41..41 + b[40] as usize]);
        Ok(Check {
            files: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            dirs: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            bad: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            used: u64::from_le_bytes([b[12], b[13], b[14], b[15], b[16], b[17], b[18], b[19]]),
            free: u64::from_le_bytes([b[20], b[21], b[22], b[23], b[24], b[25], b[26], b[27]]),
            free_before: u64::from_le_bytes([b[28], b[29], b[30], b[31], b[32], b[33], b[34], b[35]]),
            duplicates: u32::from_le_bytes([b[36], b[37], b[38], b[39]]),
            duplicate,
            duplicate_len: b[40],
        })
    }

    /// What storage `fs` is serving: the device's size, whether a volume is mounted, how full it is
    /// and its label (`OP_DRIVES_INFO`, the request behind the shell's `drives`). **Changes nothing**,
    /// except that `fs` drops a mount whose device has gone - which is it noticing, not this asking.
    ///
    /// # Errors
    /// [`Error::Malformed`] on a reply too short to be one; the no-answer errors of every request.
    pub fn drive(&mut self) -> Result<Drive, Error> {
        let secs = self.secs();
        let r = self.call(OP_DRIVES_INFO, &[], &[], secs)?;
        // [mounted, capacity u64, total u64, used u64, flags, label_len, label..]
        let b = r.body();
        if b.len() < 27 {
            return Err(Error::Malformed);
        }
        let u = |i: usize| u64::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3], b[i + 4], b[i + 5], b[i + 6], b[i + 7]]);
        let mut d = Drive { capacity_sectors: u(1), mounted: b[0] != 0, total_blocks: u(9), used_blocks: u(17),
                            label: [0; 31], label_len: 0 };
        if d.mounted {
            let ll = (b[26] as usize).min(31).min(b.len().saturating_sub(27));
            d.label[..ll].copy_from_slice(&b[27..27 + ll]);
            d.label_len = ll as u8;
        }
        Ok(d)
    }

    /// Disk `which`, counted from 0, and `None` after the last. Disk 0 is the one in use, or that would be. **Changes nothing** on any of them.
    ///
    /// # Errors
    /// [`Error::Malformed`] on a reply too short to be one; the no-answer errors of every request.
    pub fn disk(&mut self, which: u8) -> Result<Option<Disk>, Error> {
        let secs = self.secs();
        let r = self.call(OP_DISK, &[], &[which], secs)?;
        // [kind, turns u16, sectors u64, model: 40, holds, free u64, name_len, name..]
        let b = r.body();
        if b.len() < 61 || b.len() < 61 + b[60] as usize || b[60] > 31 {
            return Err(Error::Malformed);
        }
        if b[0] == 0 {
            return Ok(None);
        }
        let u = |i: usize| u64::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3], b[i + 4], b[i + 5], b[i + 6], b[i + 7]]);
        let mut d = Disk {
            usb: b[0] & 0x7F == 2,
            turns: u16::from_le_bytes([b[1], b[2]]),
            sectors: u(3),
            gone: b[0] & 0x80 != 0,
            holds: match b[51] {
                0 => DiskHolds::Nothing,
                1 => DiskHolds::Theirs,
                3 => DiskHolds::Ours,
                4 => DiskHolds::Unread,
                5 => DiskHolds::InUse,
                6 => DiskHolds::Marked,
                7 => DiskHolds::Next,
                _ => DiskHolds::Unknown,
            },
            free_sectors: Some(u(52)).filter(|&n| n != u64::MAX),
            model: [b' '; 40],
            name: [0; 31],
            name_len: b[60],
        };
        d.model.copy_from_slice(&b[11..51]);
        let n = b[60] as usize;
        d.name[..n].copy_from_slice(&b[61..61 + n]);
        Ok(Some(d))
    }

    /// The parts of disk `which`, in the order of its own table, so that the first is part 1. None at all for a disk with no table, whose files begin at
    /// its first sector. At most 16 are told apart. **Changes nothing** on it.
    ///
    /// # Errors
    /// [`Error::Malformed`] on a reply that is not one; the no-answer errors of every request.
    pub fn parts(&mut self, which: u8) -> Result<[Option<DiskPart>; 16], Error> {
        let secs = self.secs();
        let r = self.call(OP_PARTS, &[], &[which], secs)?;
        let mut out = [None; 16];
        let (&count, mut b) = r.body().split_first().ok_or(Error::Malformed)?;
        if count as usize > out.len() { return Err(Error::Malformed); }
        for to in &mut out[..count as usize] {
            let (head, rest) = b.split_first_chunk::<10>().ok_or(Error::Malformed)?;
            let n = head[9] as usize;
            if n > 31 || rest.len() < n { return Err(Error::Malformed); }
            let mut p = DiskPart { sectors: u64::from_le_bytes([head[0], head[1], head[2], head[3], head[4], head[5], head[6], head[7]]),
                                   ours: head[8] == 1, name: [0; 31], name_len: head[9] };
            p.name[..n].copy_from_slice(&rest[..n]);
            *to = Some(p);
            b = &rest[n..];
        }
        Ok(out)
    }

    /// Which GodspeedOS a PC starts from disk `which`, and the other one that the disk has; none when it starts none. **Changes nothing** on it.
    ///
    /// # Errors
    /// [`Error::Malformed`] on a reply that is not one; the no-answer errors of every request.
    pub fn systems_on(&mut self, which: u8) -> Result<[Option<SystemVersion>; 2], Error> {
        let secs = self.secs();
        let r = self.call(OP_SYSTEM, &[], &[which], secs)?;
        let mut out = [None; 2];
        if r.body().is_empty() { return Ok(out); }
        for (i, b) in r.body().split(|c| *c == b'\n').enumerate() {
            *out.get_mut(i).ok_or(Error::Malformed)? = Some(SystemVersion::of(b)?);
        }
        Ok(out)
    }

    /// Which system is in the release file `path`, when [`upgrade_system`](Self::upgrade_system) would take it. **Changes nothing.** Its signature is checked, and not yet
    /// the bytes of the system.
    ///
    /// # Errors
    /// As [`upgrade_system`](Self::upgrade_system).
    pub fn system_in(&mut self, path: &[u8], older: bool) -> Result<SystemVersion, Error> {
        let secs = self.secs();
        SystemVersion::of(self.call(OP_UPGRADE, path, &[older as u8], secs)?.body())
    }

    /// Put the system `version`, which [`system_in`](Self::system_in) found in the release file `path`, on the drive in use, beside the one it has, and have it start from then on. The running system is never
    /// written over. The file is believed for its signature, and its bytes are checked as they are written. `older` allows an older release than the one
    /// that stays. `told` is as in [`install_system`](Self::install_system); after `false` the drive starts the one that stayed.
    ///
    /// # Errors
    /// [`Error::Failed`] from a program that does not hold `service_control`, for a file that is no release for this machine, and for a drive that has no
    /// system, and [`reason`](Self::reason) says which; the no-answer errors of every request.
    pub fn upgrade_system(&mut self, path: &[u8], version: &SystemVersion, older: bool, told: impl FnMut(u32, u32) -> bool) -> Result<bool, Error> {
        let (mut rest, n) = ([older as u8; 33], version.len as usize);
        rest[1..1 + n].copy_from_slice(&version.text[..n]);
        self.system_steps(OP_UPGRADE, path, &rest[..1 + n], told)
    }

    /// Have the system called `version` start, of the two that the drive in use has.
    ///
    /// # Errors
    /// As [`upgrade_system`](Self::upgrade_system).
    pub fn use_system(&mut self, version: &str) -> Result<(), Error> {
        let secs = self.secs();
        self.call(OP_CHOOSE, &[], version.as_bytes(), secs).map(|_| ())
    }

    /// Put the system this machine is running on `drive` (`1:`, or an empty path for the drive in use), so that a PC starts from it. `version` is what its
    /// menu calls it. `told` hears how much is written and of how much, and stops it with `false`: then the drive has its files still and does not
    /// start, and asking again begins anew. No file is moved or lost.
    ///
    /// # Errors
    /// [`Error::Failed`] from a program that does not hold `service_control`, and for a drive with files where the system goes, and [`reason`](Self::reason)
    /// says which; the no-answer errors of every request.
    pub fn install_system(&mut self, drive: &[u8], version: &str, told: impl FnMut(u32, u32) -> bool) -> Result<bool, Error> {
        self.system_steps(OP_INSTALL, drive, version.as_bytes(), told)
    }

    /// Asks for one piece after another until all are written: where the next begins, and then `rest`.
    fn system_steps(&mut self, op: u8, path: &[u8], rest: &[u8], mut told: impl FnMut(u32, u32) -> bool) -> Result<bool, Error> {
        let mut at = 0u32;
        loop {
            let mut tail = [0u8; 4 + 33];
            tail[..4].copy_from_slice(&at.to_le_bytes());
            tail.get_mut(4..4 + rest.len()).ok_or(Error::InvalidInput)?.copy_from_slice(rest);
            let secs = self.secs();
            let r = self.call(op, path, &tail[..4 + rest.len()], secs)?;
            let b: [u8; 12] = r.body().try_into().map_err(|_| Error::Malformed)?;
            let n = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
            if n(0) == u32::MAX { told(n(8), n(8)); return Ok(true); }
            // It begins at 1, and goes on from there or stays when it was asked twice.
            if n(0) < at.max(1) { return Err(Error::Malformed); }
            at = n(0);
            if !told(n(4), n(8)) { return Ok(false); }
        }
    }

    /// The CD or DVD drive and the disc in it. **Changes nothing**, and is answered at once: [`DiscState::Busy`] means ask again, after a pause.
    /// The first question after a start or a new disc is always answered so.
    ///
    /// # Errors
    /// [`Error::Malformed`] on a reply too short to be one; the no-answer errors of every request.
    pub fn disc(&mut self) -> Result<Disc, Error> {
        let secs = self.secs();
        let r = self.call(OP_DISC, &[], &[], secs)?;
        let b = r.body();
        if b.first() == Some(&0) {
            return Ok(Disc { state: DiscState::NoDrive, which: 0, drive: [b' '; 24], kind: 0 });
        }
        if b.len() < 42 {
            return Err(Error::Malformed);
        }
        let u = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let state = match b[0] {
            1 => DiscState::Empty,
            2 => DiscState::Ready { blocks: u(5), block_size: u(9) },
            3 => DiscState::Failed { key: b[13], code: b[14], qualifier: b[15] },
            _ => DiscState::Busy,
        };
        let mut drive = [b' '; 24];
        drive.copy_from_slice(&b[16..40]);
        Ok(Disc { state, which: u(1), drive, kind: u16::from_le_bytes([b[40], b[41]]) })
    }

    /// Block `block` of the disc [`disc`](Fs::disc) called `which`, into `into`. `Ok(false)` means the drive is still reading it: ask again. How files are laid
    /// out on a disc is the caller's to know; `fs` does not.
    ///
    /// # Errors
    /// [`Error::Failed`] when it cannot be read: the disc is damaged there, was changed, or ends before it.
    pub fn read_disc(&mut self, which: u32, block: u32, into: &mut [u8; DISC_BLOCK]) -> Result<bool, Error> {
        let mut at = [0u8; 8];
        at[..4].copy_from_slice(&which.to_le_bytes());
        at[4..].copy_from_slice(&block.to_le_bytes());
        let secs = self.secs();
        let r = self.call(OP_DISC_READ, &[], &at, secs)?;
        match r.body() {
            [0] => Ok(false),
            [1, data @ ..] if data.len() == DISC_BLOCK => { into.copy_from_slice(data); Ok(true) }
            _ => Err(Error::Malformed),
        }
    }

    /// Verify every referenced block's CRC and report. **Changes nothing.**
    ///
    /// The read-only twin of [`check`](Fs::check): that one repairs the bitmap, this one reads the
    /// data and says what does not verify. Safe on a read-only mount, and safe to run at any time.
    ///
    /// **Blocks** up to [`SWEEP_SECS`]. It reads the whole volume.
    ///
    /// # Errors
    /// [`Error::NoFilesystem`] if nothing is mounted ([`Error::Unavailable`] if storage is present
    /// but unreadable); [`Error::Failed`], with no reason, if the sweep itself failed. A scrub
    /// writes nothing, so every no-answer
    /// error here is safe to retry.
    pub fn scrub(&mut self) -> Result<Scrub, Error> { self.scrub_at("") }

    /// [`scrub`](Fs::scrub) of the drive that `path` is on, which may be another than the one in use (`1:`).
    pub fn scrub_at(&mut self, path: impl AsRef<[u8]>) -> Result<Scrub, Error> {
        let r = self.call(OP_SCRUB, path.as_ref(), &[], SWEEP_SECS)?;
        let b = r.body();
        if b.len() < 20 {
            return Err(Error::Malformed);
        }
        Ok(Scrub {
            files: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            dirs: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            bad: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            scanned: u64::from_le_bytes([b[12], b[13], b[14], b[15], b[16], b[17], b[18], b[19]]),
        })
    }

    /// Freeze a file's content. **Permanently.**
    ///
    /// A sealed file can never be written again - not by you, not by anything holding a capability
    /// to it, not after a restart. `fs` will not even mint a writable capability for one
    /// ([`open`](Fs::open) narrows to read-only rather than handing back a capability it could not
    /// honour).
    ///
    /// **There is no unseal**, by design: a seal a holder can lift is a request rather than a
    /// guarantee. If you are offering this to a person, ask them first - every other destructive
    /// operation here can be undone by doing the opposite, and this one cannot.
    ///
    /// **Blocks** up to [`call::DEFAULT_SECS`], or this handle's
    /// [`patience_secs`](Fs::patience_secs) if it was given one. **Authority:** the caller's existing `fs` capability.
    ///
    /// # Errors
    /// - [`Error::Failed`] - with [`reason`](Fs::reason) saying why: "not found" for an absent path
    ///   (NOT [`Error::NotFound`]; see the type's note), or "only a file can be sealed", because a
    ///   directory cannot be.
    /// - Sealing twice is harmless - the second call finds it already sealed - so a no-answer error
    ///   here may be retried, unlike most mutations.
    pub fn seal(&mut self, path: impl AsRef<[u8]>) -> Result<(), Error> {
        self.call(OP_SEAL, path.as_ref(), &[], self.secs())?;
        Ok(())
    }

    /// Quiesce the filesystem for a shutdown (`docs/shutdown.md` 4.3): `fs` finishes the request in hand,
    /// flushes the device, and then refuses every write for ten seconds - so nothing changes between the
    /// flush and the power going off, and a shutdown that never comes leaves a filesystem that takes
    /// writes again by itself. `Ok(true)` when the device confirmed the flush, `Ok(false)` when it did not.
    ///
    /// **Blocks** up to [`call::DEFAULT_SECS`], or this handle's [`patience_secs`](Fs::patience_secs) - a
    /// shutdown gives it about one. **Authority:** the caller's existing `fs` capability.
    pub fn quiesce(&mut self) -> Result<bool, Error> {
        let r = self.call(OP_QUIESCE, b"", &[], self.secs())?;
        Ok(r.msg.payload_bytes().get(2) == Some(&1))
    }

    /// End a [`quiesce`](Fs::quiesce) early, for a shutdown that was cancelled after its tidy-up: `fs` takes writes
    /// again at once rather than refusing them for the rest of its ten seconds. **Authority:** the caller's `fs`
    /// capability.
    pub fn resume(&mut self) -> Result<(), Error> {
        self.call(OP_QUIESCE, b"", &[1], self.secs())?;
        Ok(())
    }

    /// Ask whether a path exists, and what it is.
    ///
    /// **Blocks** up to [`call::DEFAULT_SECS`], or this handle's
    /// [`patience_secs`](Fs::patience_secs) if it was given one. **Authority:** the caller's existing `fs` capability.
    ///
    /// # Errors
    /// [`Error::NotFound`] if the path is absent. See [`Error`] for the no-answer cases; a `stat` is
    /// read-only, so retrying any of them is safe.
    pub fn stat(&mut self, path: impl AsRef<[u8]>) -> Result<Stat, Error> {
        let r = self.call(OP_STAT_FILE, path.as_ref(), &[], self.secs())?;
        let b = r.body();
        // [status, exists, size:u64, is_dir] after the tag - 11 bytes, 12 with the tag. `body` has
        // stripped the tag and the status, leaving [exists, size, is_dir].
        if b.len() < 10 {
            return Err(Error::Malformed);
        }
        if b[0] != 1 {
            return Err(Error::NotFound);
        }
        let size = u64::from_le_bytes([b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8]]);
        Ok(Stat { size, is_dir: b[9] == 1 })
    }

    /// Read at most `buf.len()` bytes from `offset`, and say how many arrived.
    ///
    /// The positional read. Use it to move a file larger than any buffer, or to resume where a
    /// previous pass stopped; use [`read_into`](Fs::read_into) when the whole file fits and you want
    /// it in one call.
    ///
    /// Returns 0 at end of file. One call moves at most [`READ_MAX`] bytes however large `buf` is, and may move fewer,
    /// so a caller wanting more must loop - and the loop is the caller's, because only the caller
    /// knows whether a short read means "done" or "keep going".
    ///
    /// **Blocks** up to [`call::DEFAULT_SECS`], or this handle's
    /// [`patience_secs`](Fs::patience_secs) if it was given one. **Authority:** the caller's existing `fs` capability.
    ///
    /// # Errors
    /// - [`Error::NotFound`] - no such file, or it is a directory. **Also a data block that failed
    ///   its CRC**: `services/fs` answers every read failure with `FS_NOTFOUND`, so a damaged file
    ///   reads as an absent one. [`stat`](Fs::stat) tells the two apart.
    /// - A read changes nothing, so **every no-answer error here is safe to retry** - which is what
    ///   makes a resumable copy possible at all. See [`Error::retry_is_safe`].
    pub fn read_at(&mut self, path: impl AsRef<[u8]>, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        if buf.len() > IO_CHUNK && served_by(path.as_ref()) == "fs" && !self.watch.is_some_and(|w| w.active()) {
            // Beside the reply. Busy: no place for it just now and nothing was asked, so ask for what a message holds.
            match self.read_beside(path.as_ref(), offset, buf) {
                Err(Error::Busy) => {}
                r => return r,
            }
        }
        let want = buf.len().min(IO_CHUNK);
        if want == 0 {
            return Ok(0);
        }
        let mut tail = [0u8; 12];
        tail[..8].copy_from_slice(&offset.to_le_bytes());
        tail[8..].copy_from_slice(&(want as u32).to_le_bytes());
        let r = self.call(OP_READ_AT, path.as_ref(), &tail, self.secs())?;
        let b = r.body();
        // `[n:u32, bytes..]` after the tag and status the call already checked.
        if b.len() < 4 {
            return Err(Error::Malformed);
        }
        let n = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
        if n > want || b.len() < 4 + n {
            return Err(Error::Malformed);
        }
        buf[..n].copy_from_slice(&b[4..4 + n]);
        Ok(n)
    }

    /// Read a whole file into `buf`, returning how many bytes were written.
    ///
    /// Reads in pieces, so a file far larger than one IPC message reads correctly.
    ///
    /// **Blocks**, once per piece. **Authority:** the caller's existing `fs` capability.
    ///
    /// # Errors
    /// - [`Error::NotFound`] - no such file, or it is a directory, or (as for
    ///   [`read_at`](Fs::read_at)) a data block failed its CRC part way through.
    /// - [`Error::BufferTooSmall`] - the file does not fit. **Nothing is written**; call again with
    ///   room, having learned the size from [`stat`](Fs::stat).
    /// - A read is idempotent, so every no-answer error here may safely be retried.
    pub fn read_into(&mut self, path: impl AsRef<[u8]>, buf: &mut [u8]) -> Result<usize, Error> {
        // Bound once: `impl AsRef<[u8]>` is not `Copy`, and this uses the path twice (a stat, then a
        // chunk loop). A `&[u8]` is `Copy`, so taking the reference first is all it needs.
        let path = path.as_ref();
        let st = self.stat(path)?;
        if st.is_dir {
            return Err(Error::NotFound);
        }
        let size = st.size as usize;
        if size > buf.len() {
            return Err(Error::BufferTooSmall);
        }
        let mut off = 0usize;
        while off < size {
            let n = self.read_at(path, off as u64, &mut buf[off..size])?;
            if n == 0 {
                return Err(Error::Malformed);
            }
            off += n;
        }
        Ok(off)
    }

    /// Create or replace a file with `data`.
    ///
    /// **Blocks**. **Authority:** the caller's existing `fs` capability.
    ///
    /// # This operation CHANGES STATE
    ///
    /// If it returns [`Error::OutcomeUnknown`], the write may have happened. Do not call it again
    /// to "make sure": read the file back, or report the uncertainty. [`Error::retry_is_safe`]
    /// answers this for you, and says `false` for that case on purpose.
    ///
    /// # Larger than one message
    ///
    /// `data` longer than [`IO_CHUNK`] is written as the file at its whole size first
    /// ([`create_sized`](Fs::create_sized)), then filled chunk by chunk from offset 0. A failure
    /// part way leaves a file of the full size whose tail is not yet written, and is reported.
    /// (Until 2026-10-10 the file was created from its first chunk alone, sized for that chunk, so
    /// `services/fs` refused the second as "write past extent" - `backlog/fixed/80` G1.)
    pub fn write(&mut self, path: impl AsRef<[u8]>, data: &[u8]) -> Result<(), Error> {
        if data.len() <= IO_CHUNK {
            self.call(OP_WRITE_FILE, path.as_ref(), data, self.secs())?;
            return Ok(());
        }
        // Larger than one message: size it, then fill it positionally. `OP_WRITE_AT` at a fixed
        // offset is positionally idempotent - the same bytes at the same offset land the same way
        // twice - which is what makes a chunked write safe to resume at all.
        // Chunks the disk lost after accepting them are written again, with the file, here.
        for _ in 0..SETTLE_TRIES {
            let mark = self.mark_at(path.as_ref())?;
            self.create_sized(path.as_ref(), data.len() as u64)?;
            let mut off = 0;
            while off < data.len() {
                let n = (data.len() - off).min(IO_CHUNK);
                self.write_at(path.as_ref(), off as u64, &data[off..off + n])?;
                off += n;
            }
            match self.settle(mark) {
                Err(Error::Lost) => {}
                other => return other,
            }
        }
        Err(Error::Lost)
    }

    /// Note where the volume stands, before writing a file in chunks. Give it to [`settle`](Fs::settle)
    /// after the last chunk.
    ///
    /// **Blocks**. Read-only. **Take it before [`create_sized`](Fs::create_sized)**, so nothing falls
    /// between.
    pub fn mark(&mut self) -> Result<Mark, Error> {
        self.settle_call(None, 0)
    }

    /// [`mark`](Fs::mark) for the drive that `path` is on, which may be another than the one in use (`1:photos/a.jpg`).
    pub fn mark_at(&mut self, path: impl AsRef<[u8]>) -> Result<Mark, Error> {
        self.settle_call(on_drive(path.as_ref()).map(|(n, _)| n), 0)
    }

    /// Is every chunk written since `since` on the disk? Asks the disk to finish them first.
    ///
    /// **Blocks**. Safe to repeat. **Call it after the last [`write_at`](Fs::write_at), and before
    /// anything trusts the file** - before a rename over the old one, above all.
    ///
    /// A USB disk's driver answers a chunk when it HOLDS it and writes it with its neighbours a moment
    /// later, which is most of its speed. A driver that dies in that moment takes the chunk with it, and
    /// what the file then holds there is what the disk held before - an older file's bytes, which pass
    /// their checksum.
    ///
    /// # Errors
    /// - [`Error::Lost`] - some of it may be missing. Begin again: a new mark, `create_sized`, every
    ///   chunk.
    /// - anything else - it is not known. Treat the file as unfinished.
    pub fn settle(&mut self, since: Mark) -> Result<(), Error> {
        let mut last = Error::Unreachable;
        for _ in 0..SETTLE_TRIES {
            match self.settle_call(since.1, 1) {
                Ok(now) if now == since => return Ok(()),
                Ok(_) => return Err(Error::Lost),
                // `fs` died or was slow with the question: the one that answers next has another number if
                // it is another instance, so asking again cannot turn a loss into a yes.
                Err(e @ (Error::PeerDied | Error::OutcomeUnknown | Error::Unreachable | Error::Busy)) => {
                    last = e;
                    let _ = crate::cap::reacquire(self.ctx, "fs");
                    crate::task::sleep_ms(self.ctx, 200);
                }
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }

    fn settle_call(&mut self, drive: Option<u8>, flush: u8) -> Result<Mark, Error> {
        let at = drive.map(|n| [b'0' + n / 100, b'0' + n / 10 % 10, b'0' + n % 10, b':']);
        let r = self.call(OP_SETTLE, at.as_ref().map_or(&[][..], |a| &a[..]), &[flush], self.secs())?;
        let b = r.body();
        let n: [u8; 8] = b.get(..8).and_then(|s| s.try_into().ok()).ok_or(Error::Malformed)?;
        Ok(Mark(u64::from_le_bytes(n), drive))
    }

    /// Create a directory. Fails if the parent does not exist, or if the name already does
    /// ([`Error::Failed`], reason "path not found" or "already exists").
    ///
    /// **Blocks**. Changes state: see the note on [`write`] about [`Error::OutcomeUnknown`].
    pub fn create_dir(&mut self, path: impl AsRef<[u8]>) -> Result<(), Error> {
        self.call(OP_MKDIR, path.as_ref(), &[], self.secs())?;
        Ok(())
    }

    /// Delete one file or one empty directory.
    ///
    /// **Blocks**. **Destructive, and not idempotent in the way that matters**: on
    /// [`Error::OutcomeUnknown`] the file may already be gone, and a second delete would fail
    /// ([`Error::Failed`], reason "not found") for work that succeeded. Report the uncertainty; do
    /// not re-send. A non-empty directory is refused with reason "directory not empty".
    pub fn delete(&mut self, path: impl AsRef<[u8]>) -> Result<(), Error> {
        self.call(OP_DELETE, path.as_ref(), &[], self.secs())?;
        Ok(())
    }

    /// Allocate a file of `capacity` bytes without writing content into it.
    ///
    /// The extent is reserved up front, so later [`write_at`](Fs::write_at) calls land in space that is already
    /// the file's. That is what makes a long append-style writer bounded: it cannot run out of room
    /// halfway and leave a half-file behind.
    ///
    /// **An existing file at `path` is REPLACED**: `services/fs` truncates it to a fresh extent of
    /// this size (a sealed file is refused). A directory there is refused.
    ///
    /// **Blocks. Changes state**: on [`Error::OutcomeUnknown`] the file may exist. Use
    /// [`exists`](Fs::exists) to find out rather than calling this again, which would succeed and
    /// replace the file a second time, discarding anything written into it in between.
    ///
    /// Added because `services/recorder` needed it during migration. It is a real filesystem
    /// operation, so it belongs in the typed surface rather than behind an opcode escape hatch.
    pub fn create_sized(&mut self, path: impl AsRef<[u8]>, capacity: u64) -> Result<(), Error> {
        self.call(OP_WRITE_NEW, path.as_ref(), &capacity.to_le_bytes(), self.secs())?;
        Ok(())
    }

    /// Write `data` at a byte `offset` into an existing file.
    ///
    /// **Blocks. Changes state.** Unusually among the write operations, a positional write at a
    /// FIXED offset into an already-allocated extent is idempotent: repeating it puts the same bytes
    /// in the same place. It is safe to re-send because it is positional, not appending, which is
    /// what makes a chunked write resumable at all.
    ///
    /// **`offset` must be a multiple of 508** (one data block's payload; [`IO_CHUNK`] is seven of
    /// them), and `offset + data.len()` must lie inside the file's existing extent - `fs` does not
    /// grow a file here. Either violation is [`Error::Failed`], reason "unaligned offset" or
    /// "write past extent". Size the file first with [`create_sized`](Fs::create_sized).
    ///
    /// Even so this returns [`Error::OutcomeUnknown`] honestly on a timeout, because the DECISION to
    /// re-send belongs to the caller who knows the offset is fixed - not to a library that would be
    /// guessing.
    ///
    /// **`Ok` means accepted, not on the disk.** Take a [`mark`](Fs::mark) before the file and
    /// [`settle`](Fs::settle) it after the last chunk; [`write`](Fs::write) does both itself.
    pub fn write_at(&mut self, path: impl AsRef<[u8]>, offset: u64, data: &[u8]) -> Result<(), Error> {
        if data.len() > IO_CHUNK {
            return Err(Error::InvalidInput);
        }
        let mut tail = [0u8; 8 + IO_CHUNK];
        tail[..8].copy_from_slice(&offset.to_le_bytes());
        tail[8..8 + data.len()].copy_from_slice(data);
        self.call(OP_WRITE_AT, path.as_ref(), &tail[..8 + data.len()], self.secs())?;
        Ok(())
    }

    /// Rename a file within its directory. `new_name` is a bare name, not a path.
    ///
    /// **Blocks. Changes state, and is NOT idempotent**: a second rename after a successful one
    /// fails with [`Error::Failed`], reason "entry not found", because the source is already gone. On
    /// [`Error::OutcomeUnknown`] check with [`exists`](Fs::exists) rather than re-sending - this is precisely
    /// the case where a retry reports failure for work that succeeded.
    pub fn rename(&mut self, path: impl AsRef<[u8]>, new_name: impl AsRef<[u8]>) -> Result<(), Error> {
        self.call(OP_RENAME, path.as_ref(), new_name.as_ref(), self.secs())?;
        Ok(())
    }

    /// Does this path exist? A convenience over [`stat`](Fs::stat), and read-only.
    pub fn exists(&mut self, path: impl AsRef<[u8]>) -> Result<bool, Error> {
        match self.stat(path) {
            Ok(_) => Ok(true),
            Err(Error::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// Why [`Fs::move_to`] does nothing between two drives.
const ELSEWHERE: &str = "that is another drive - `copy` it, then `delete` it here";
const _: () = assert!(ELSEWHERE.len() <= REASON_MAX);

/// A checked reply: the tag matched and the status said OK.
struct Reply {
    msg: Message,
}

impl Reply {
    /// Everything after the tag and the status byte.
    fn body(&self) -> &[u8] {
        let b = self.msg.payload_bytes();
        if b.len() > 2 { &b[2..] } else { &[] }
    }
}
