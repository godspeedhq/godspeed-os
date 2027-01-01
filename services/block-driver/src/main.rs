// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! `block-driver` - userspace **AHCI (SATA)** disk driver (persistence, v2; §6.3,
//! docs/ahci.md, docs/persistence.md) on x86, and the same block protocol over a USB stick on every
//! USB board (`usbdisk`, through the `dwc2` or `xhci` service - see `backend_run`).
//!
//! An MMIO + DMA driver: the kernel maps the AHCI HBA's ABAR and grants a
//! physically-contiguous DMA arena at spawn (the same path as the USB drivers).
//! It IDENTIFYs the disk, runs a boot self-test, then serves block read/write to
//! `fs` over IPC.
//!
//! (ATA PIO + the `hw_pio` capability were the bring-up backend; retired once AHCI
//! proved out - the T630's SSD is AHCI-only, so AHCI is the production path.)

#![no_std]
#![no_main]

use godspeed as gs;
use godspeed::ServiceContext;

// Backend by board: x86 talks AHCI (SATA, MMIO+DMA); every USB board (Pi 2, Pi 4, VisionFive 2) stores
// on a USB stick (`usbdisk`, which reaches it over IPC through `xhciblk` - the `dwc2` or `xhci`
// SERVICE, never the kernel). Both satisfy the same block-IPC protocol below.
//
// The BCM2835 EMMC / Arasan SDHCI backend (`sdhci.rs`) is DELIBERATELY NOT COMPILED IN. On the Pi 2 the
// EMMC IS the SD card the board boots from - firmware + kernel + FAT boot partition - and using it as
// GSFS storage writes over the boot partition and corrupts the card to RAW (it destroyed two boot
// cards). There is no safe way to use a single-slot Pi's boot card as storage, so the backend is a
// hazard, not a fallback. The file is kept for reference (a future board with a SEPARATE storage medium
// could use it), but it is not a module here so it cannot be reached - see `backend_run`.
/// A reply cap plus the CORRELATION TAG of the request it answers.
///
/// Every reply to `fs` carries the tag of the request that asked for it, so a reply that arrives out
/// of order is DETECTABLE rather than silently believed. Chaos proved the need: after 98 rounds of
/// killing and restarting these services the block protocol came back out of step, `fs` read LBA 7702
/// and got a 17-byte reply where a 513-byte block belonged, and the only reason it noticed was that
/// the SHAPE happened to be wrong. Two reads of different blocks are both 513 bytes and shape cannot
/// separate them at all - one would simply be believed, which is silent data corruption.
///
/// The tag lives in the reply HANDLE rather than being remembered separately, so it cannot be
/// forgotten: there is no way to answer a request without it, and the compiler says so.
#[derive(Clone, Copy)]
pub struct Reply {
    pub cap: gs::cap::Cap,
    pub tag: u8,
    /// What to do to this completion (carnage §3.7). `Fault::None` on every shipping build.
    ///
    /// **Decided at CONSTRUCTION, carried here, applied at send** - and the shape is forced by
    /// ownership. The injector's counters cannot be `static` (Commandment VI, no unowned global
    /// mutable state in services - the build refuses it), so they live in a `Chaos` the main loop
    /// owns. But `send` is called from sixteen places across three files and a reply is BUILT in
    /// four, so threading `&mut Chaos` to the senders means touching all sixteen, including a
    /// closure where it would collide with an existing borrow. Deciding once, at the four
    /// construction sites, costs nothing and reaches every sender for free.
    pub fault: Fault,
}

impl Reply {
    /// A reply that will be answered faithfully - every path except the one injecting faults.
    pub fn plain(cap: gs::cap::Cap, tag: u8) -> Self {
        Reply { cap, tag, fault: Fault::None }
    }
}

/// What to do to one completion, for the `completion-chaos` build (carnage §3.7).
#[derive(Clone, Copy, PartialEq)]
pub enum Fault {
    /// Answer normally.
    None,
    /// Answer TWICE. The second is an orphan the caller never asked for.
    Duplicate,
    /// Do not answer at all. The caller's deadline must fire rather than hanging it.
    Missing,
    /// Answer with somebody else's tag - what an out-of-order or previous-instance completion
    /// looks like from the caller's side, and the one shape a length check cannot catch.
    WrongTag,
}

/// The injector's state, OWNED BY `service_main` - which is the point, not a detail.
///
/// The first version kept two `static` atomics and `commandments.py` refused the build:
/// Commandment VI, no unowned global mutable state in services. It was right, and "it is only a
/// test build" is not an exemption - the rule says an exemption must cite a constitutional
/// amendment that accepts the violation, and none does. There is exactly one call site, so the
/// counters are simply a local the main loop holds and passes down (Invariant 8).
///
/// Zero-sized on a shipping build, so the parameter costs nothing and the faults cannot exist.
#[cfg(feature = "completion-chaos")]
pub struct Chaos { seen: u32, hit: u32 }
#[cfg(not(feature = "completion-chaos"))]
pub struct Chaos;

impl Chaos {
    #[cfg(feature = "completion-chaos")]
    pub fn new() -> Self { Chaos { seen: 0, hit: 0 } }
    #[cfg(not(feature = "completion-chaos"))]
    pub fn new() -> Self { Chaos }

    /// Which fault, if any, this completion should suffer.
    ///
    /// **THIS ATTACKS THE PROTOCOL, NOT THE DEVICE, AND THAT IS THE GAP IT FILLS.** `io-error-test`
    /// makes the disk fail, which `fs` already handles by retrying. Carnage §3.7 asks for the other
    /// half - late, duplicate, missing and out-of-order COMPLETIONS - and names why: `backlog/fixed/31`
    /// recorded exactly that one layer up, a service reading replies that belonged to earlier
    /// requests. The fs/block channel has the same shape, carries the same correlation tag, and
    /// gained a drain-before-request repair that nothing had ever exercised adversarially.
    ///
    /// **The bar is RECOVERY, not detection** - `backlog/fixed/31`'s tag was reverted precisely because
    /// rejecting a stale reply is not the same as surviving one.
    ///
    /// One of each shape and no more: a MISSING completion costs the caller its full 30 s deadline
    /// by design, so more injections buy no proof and starve the verification phase of clock. The
    /// warm-up is MEASURED - a boot consumes ~795 completions - so boot and mount run untouched and
    /// the first fault lands in ordinary filesystem work.
    #[cfg(feature = "completion-chaos")]
    pub fn fault(&mut self, ctx: &godspeed::ServiceContext) -> Fault {
        const WARMUP: u32 = 800;
        const STRIDE: u32 = 8;
        const LIMIT:  u32 = 3;
        let n = self.seen;
        self.seen += 1;
        if n < WARMUP || (n - WARMUP) % STRIDE != 0 { return Fault::None; }
        let k = self.hit;
        if k >= LIMIT { return Fault::None; }
        self.hit += 1;
        let f = match k % 3 {
            0 => Fault::Duplicate,
            1 => Fault::WrongTag,
            _ => Fault::Missing,
        };
        ctx.log_fmt(format_args!(
            "block-driver: [completion-chaos] injecting {} at completion {} (injection {} of {})",
            match f { Fault::Duplicate => "DUPLICATE", Fault::WrongTag => "WRONG-TAG",
                      Fault::Missing => "MISSING", Fault::None => "none" },
            n, k + 1, LIMIT));
        f
    }

    #[cfg(not(feature = "completion-chaos"))]
    #[inline(always)]
    pub fn fault(&mut self, _ctx: &godspeed::ServiceContext) -> Fault { Fault::None }
}

impl Reply {
    /// Answer, with the tag in front. `body` is the reply exactly as it was before tagging.
    pub fn send(&self, ctx: &godspeed::ServiceContext, body: &[u8]) {
        // The largest body is a read run (status + `READ_RUN_MAX` blocks), one more for the tag. Fixed, on
        // the stack, no allocation (§26.6.1). It was 514 - status and ONE block - and a run reply was cut
        // to that without a word, so `fs` saw every run short, refused it, and read block by block: correct,
        // and no faster, on every board (2026-10-27, the VisionFive's `drives check` counting 9,394 block
        // ops where runs would be about 1,800). A body that does not fit is now said, never cut silently.
        let mut out = [0u8; 2 + READ_RUN_MAX * 512];
        out[0] = self.tag;
        if body.len() > out.len() - 1 {
            ctx.log_fmt(format_args!(
                "block-driver: a {}-byte reply does not fit the {}-byte reply buffer - CUT SHORT (a bug: the caller will refuse it)",
                body.len(), out.len() - 1));
        }
        let n = body.len().min(out.len() - 1);
        out[1..1 + n].copy_from_slice(&body[..n]);
        // TRY_SEND, NEVER SEND - §8.9, and a deadlock rather than a style preference.
        //
        // A blocking reply can be held forever by a caller whose queue is full, and the chain is real:
        // `fs` sends a request and then waits for the answer ON ITS OWN ENDPOINT, which keeps receiving
        // client requests meanwhile. Sixteen arrive - a busy shell, or chaos flood-storming it - and the
        // queue is full. With a blocking send nothing breaks it: this driver waits for room, `fs` waits
        // for the reply, the shell waits behind `fs`. Dropping it instead is recoverable, because the
        // caller's deadline fires and it retries. Every other service in the tree already does this;
        // `block-driver` and `fs` were the two exceptions, and they are the persistence path.
        //
        // Logged on EVERY failure, deliberately un-rate-limited, and the protocol is why that is
        // bounded: this driver's caller is `fs`, which has at most one request outstanding, so a repeat
        // means its queue is persistently full - abnormal, and worth saying every time. A caller that
        // has DIED yields at most the requests already in flight. Neither can flood (§26.7, §26.6).
        // Measured: 55 in a 1,000-round chaos soak, every one beside a `kill_task` of the caller.
        //
        // The message names BOTH causes because they are different faults and this cannot tell them
        // apart from here. Under chaos it is almost always the caller being killed mid-request
        // (`liveness=Dead` sits beside each one), which is ordinary. A full queue on a LIVE caller is
        // genuine backpressure and is the one worth chasing - so the line must not assert the second
        // when it is seeing the first, which the earlier wording did.
        let fault = self.fault;
        if fault == Fault::Missing { return; }
        if fault == Fault::WrongTag {
            // Not a random byte: a tag the caller could plausibly be awaiting, which is what makes
            // this the case a length check cannot separate. `+1` cannot collide with `self.tag`.
            out[0] = self.tag.wrapping_add(1);
            if out[0] == 0 { out[0] = 1; }
        }
        self.emit(ctx, &out[..1 + n]);
        if fault == Fault::Duplicate { self.emit(ctx, &out[..1 + n]); }
    }

    /// One send, with the undelivered report. Split out so a fault can emit zero, one or two.
    fn emit(&self, ctx: &godspeed::ServiceContext, msg: &[u8]) {
        if gs::ipc::try_send_to(ctx, self.cap, &godspeed::ipc::Message::from_bytes(msg)).is_err() {
            ctx.log("block-driver: reply undelivered (caller is gone, or its queue is full) - it will time out and retry");
        }
    }
}

/// Answer a read run longer than a message holds, its blocks beside the reply. `read` fetches consecutive blocks from an lba into a buffer of their size, at
/// most `most` of them at a time. A failure is the whole run's, as it is for a short one.
#[inline(never)]
fn read_beside(ctx: &ServiceContext, lba: u64, count: usize, most: usize, reply: Reply, mut read: impl FnMut(u64, &mut [u8]) -> bool) {
    let mut ok = count <= READ_BESIDE_MAX && gs::attach::room(ctx, reply.cap).is_ok_and(|r| r >= count * 512);
    let mut buf = [0u8; READ_PIECE * 512];
    let mut done = 0;
    while ok && done < count {
        let n = (count - done).min(READ_PIECE);
        ok = buf[..n * 512].chunks_mut(most * 512).enumerate().all(|(i, part)| read(lba + (done + i * most) as u64, part))
            && gs::attach::write(ctx, reply.cap, done * 512, &buf[..n * 512]).is_ok();
        done += n;
    }
    reply.send(ctx, &[if ok { STATUS_OK } else { STATUS_ERR }]);
}

/// The answer to `OP_DISK`.
fn answer_disk(ctx: &ServiceContext, kind: u8, turns: u16, sectors: u64, model: &[u8], reply: Reply) {
    let mut out = [b' '; 52];
    (out[0], out[1]) = (STATUS_OK, kind);
    out[2..4].copy_from_slice(&turns.to_le_bytes());
    out[4..12].copy_from_slice(&sectors.to_le_bytes());
    let n = model.len().min(40);
    for (to, c) in out[12..12 + n].iter_mut().zip(model) { *to = if (0x20..0x7F).contains(c) { *c } else { b'?' }; }
    reply.send(ctx, &out);
}

/// Counter ticks in `ms` milliseconds, exactly as the SDK's `duration_cycles` computes them: never 0,
/// and 1 on a machine whose counter the kernel could not calibrate. For measurements kept in counter
/// ticks (the slow-op report); a WAIT is written on `gs::driver::wait`, never on this.
pub(crate) fn ms_ticks(ctx: &ServiceContext, ms: u64) -> u64 {
    let per_10ms = gs::driver::wait::ticks_per_10ms(ctx);
    if per_10ms == 0 { return 1; }
    (per_10ms.saturating_mul(ms) / 10).max(1)
}

// WHICH BACKEND, decided at run time by what this service was GRANTED (2026-12-06; `service_main`). Both are
// compiled everywhere: it was a board fact set by `build.rs` from the instruction set, and the
// grant is now the supervisor's, from this service's contract and what the USB hosts report.
mod ahci;
mod optical;
mod usbdisk;
// The client for a USB host's disk - `dwc2` or `xhci`, whichever this service was given. The wire format is
// identical, so only the name differs.
mod xhciblk;

// Block IPC protocol (fs <-> block-driver). MUST match `services/fs`.
//   Request : [tag:u8, op:u8, lba:u64 LE, (WriteBlock: 512 data bytes; WriteBlocks: count:u8, count x 512)]
//   Reply   : [tag:u8, status:u8, (ReadBlock: 512 data bytes; ReadBlocks: count x 512)]
// `tag` is the caller's correlation byte, echoed unread (`Reply`); the op lines below omit it.
// The LBA is u64 (persistence §6.3): GSFS capacity fields are u64, so the block
// address reaches the device at full width.
const OP_READ_BLOCK: u8 = 1;
const OP_WRITE_BLOCK: u8 = 2;
// Capacity request: [OP_CAPACITY] → reply [STATUS_OK, sectors:u64 LE]. Lets `fs`
// size a freshly-flashed filesystem to the real disk (drives §7, persistence §6.3).
const OP_CAPACITY: u8 = 3;
// Write-zeros: [OP_WRITE_ZEROS, lba:u64, count:u64] → zero `count` blocks from `lba`,
// batched into multi-sector AHCI commands (no per-block IPC, no data carried). `fs` uses
// it to zero the free bitmap at format time so `drives flash` stays fast on a big disk.
const OP_WRITE_ZEROS: u8 = 4;
// Flush: [OP_FLUSH] → make every previously acknowledged write durable on the medium, reply
// [STATUS_OK] or [STATUS_ERR] - or, on the USB backend only, [STATUS_UNREACHABLE] (below). A write completing does NOT mean the bytes reached the disk - a
// USB stick acknowledges into its own volatile buffer - so `fs` asks for durability explicitly at
// the points where it promises it (format, journal commit). Backends that cannot flush say so
// once at startup rather than quietly implying the data is safe (§26.7).
const OP_FLUSH: u8 = 5;
// Write a run: [OP_WRITE_BLOCKS, lba:u64, count:u8, count x 512 data] -> [status]. `count` consecutive
// blocks from `lba`, 1 to `WRITE_RUN_MAX`, in one request: what a file's chunk is (seven blocks), which
// was seven requests (`backlog/93` item 12). AHCI issues it as one multi-sector command; through `dwc2`
// its blocks are written in turn, and through `xhci` it is held and written with the runs that follow it,
// so there a `STATUS_OK` means held and a failed write is reported at the next FLUSH.
const OP_WRITE_BLOCKS: u8 = 6;
/// The most blocks one `OP_WRITE_BLOCKS` carries: 1 (the tag) + 10 + 7 x 512 is 3,595 bytes, inside one
/// 4 KiB message. `fs` sends no more (its own `WRITE_RUN_MAX`).
const WRITE_RUN_MAX: usize = 7;
// Read a run: [OP_READ_BLOCKS, lba:u64, count:u8] -> [status, (OK only: count x 512 data)]. The read twin
// of OP_WRITE_BLOCKS, 1 to `READ_RUN_MAX` consecutive blocks in one request. `fs`'s `drives check` reads
// the whole free bitmap, 7,634 blocks on a 16 GB stick, and at one block per round trip that was most of
// a 35-47 s check on the Pi 2 (2026-10-27). AHCI issues it as one READ DMA EXT; the USB backend forwards
// it to the host service, which issues one READ(10) for it (`xhci`, and `dwc2` as a multi-packet bulk IN). A failure is the whole run's: `fs` then reads
// the run block by block, so one bad sector is still reported as that sector.
const OP_READ_BLOCKS: u8 = 7;
/// The most blocks one `OP_READ_BLOCKS` answers: 1 (the tag) + 1 (status) + 7 x 512 is 3,586 bytes,
/// inside one 4 KiB message - the same seven as a write run.
const READ_RUN_MAX: usize = 7;
/// The most blocks one `OP_READ_BLOCKS` answers when its caller has room for them beside the reply (CLAUDE.md 8.5): 64 KiB. The reply is then the status alone.
const READ_BESIDE_MAX: usize = gs::attach::MAX / 512;
/// The blocks read from the device at a time for that, and so the stack it costs: what one AHCI command moves.
const READ_PIECE: usize = 64;
// The disc in a CD or DVD drive beside the disk (`optical.rs`), which only AHCI can have; the other backends answer `STATUS_ERR`.
// [OP_DISC] -> [STATUS_OK, state:u8 (0 no drive, 1 no disc, 2 ready, 3 failed, 4 ask again), which:u32, blocks:u32, block size:u32, why: 3 x u8, name: 24, kind of disc:u16 (MMC profile)]
// [OP_DISC_READ, which:u32, block:u32] -> [STATUS_OK, 2048 bytes], or [STATUS_BUSY] to ask again.
const OP_DISC: u8 = 8;
const OP_DISC_READ: u8 = 9;
/// [OP_DISK, which:u8] -> [STATUS_OK, kind:u8 (0 none there, 1 SATA, 2 USB), turns:u16 (ATA's word 217: 1 does not turn, 0 does not say), sectors:u64,
/// model: 40, in spaces where it gives none]. Disk 0 is the one the machine's files are on. The others are found when disk 0 is asked about, and each
/// keeps its number while this runs, whatever else comes or goes.
///
/// WHICH DISK A REQUEST IS FOR: the last byte of its block number, or for OP_CAPACITY, OP_FLUSH and the two here a byte after the operation. 0, or no byte, is disk 0.
const OP_DISK: u8 = 10;
/// [OP_USE, which:u8, beside:u8] -> [STATUS_OK]: `fs` has looked at that disk, so it may be written to. With `beside` 1, the ones named before it may be too;
/// with 0, or no byte, no other.
const OP_USE: u8 = 11;
/// Beside the disk's number in a request: it is for one that `fs` has named. Every write has it. A driver that started again has been told of none, and its
/// numbers may be other than the last one's, so it answers `STATUS_UNNAMED` until `fs` has found its own mark again and asked `OP_USE`.
const IN_USE: u8 = 0x80;
/// The most disks there can be.
const DISKS_MAX: usize = 8;
const DISK_SATA: u8 = 1;
const DISK_USB: u8 = 2;
/// Beside the kind: it has been pulled out. It is still counted, so that the names of the others stay as they were.
const DISK_GONE: u8 = 0x80;
const STATUS_OK: u8 = 0;
const STATUS_ERR: u8 = 1;
// A flush that reached NO device: the USB host service did not answer, or had no disk bound. `fs`
// reads `STATUS_ERR` on a flush as the DEVICE refusing the barrier - the evidence CLAUDE.md 6.1 names -
// so a flush that never got that far must not be reported the same way (`backlog/fixed/57`). Only the USB
// backend can be in that position: AHCI and SDHCI drive their device directly.
const STATUS_UNREACHABLE: u8 = 2;
// A flush answered by a USB host that may have lost writes it had said were done (`xhciblk::Flush::Lost`).
const STATUS_LOST: u8 = 3;
/// The disc drive is still at it: ask again (`OP_DISC_READ`).
const STATUS_BUSY: u8 = 4;
/// The request is for the disk in use, and this driver has not been told which that is (`OP_USE`).
const STATUS_UNNAMED: u8 = 5;

/// Drive the AHCI controller directly, through the BAR the kernel granted this service.
fn backend_run(ctx: &ServiceContext, m: &godspeed::driver::Registers) -> ! { ahci::run(ctx, m) }
/// THE USB DISK, through the host this service was given (`xhciblk::host`).
///
/// On a board whose only card slot is its boot medium, storage is the USB stick and ONLY the USB
/// stick. Never the SD/EMMC card.
///
/// **Every board whose disk is a USB stick, for the same reason.** The Pi 4 has the Pi 2's single-slot topology, and
/// so does the VisionFive 2: one SD card, which is what the machine boots from. The rule below was
/// established on the Pi 2 and applies unchanged to both of the others - the JH7110 has an eMMC
/// controller and an SD slot, and the slot is where U-Boot, the device tree and this kernel live.
///
/// The Pi 2 has one SD slot and boots from it: that card carries the firmware, the kernel image, and a
/// FAT boot partition. It is the boot medium, full stop - there is no safe way to also hand it to GSFS,
/// because GSFS's superblock lives at LBA 0, exactly where the card's partition table is. Reaching the
/// card through the SD/EMMC backend let `fs` write GSFS over the boot partition and **corrupt the card
/// to RAW - observed destroying two boot cards** (`fs`'s guard against another system's disk is not enough: once any
/// GSFS-looking bytes are on the card, or after a single `drives flash ... force` aimed at the wrong
/// disk, `fs` mounts it and writes). So the SD backend is not a fallback; it is a hazard, and it is
/// removed. With no USB stick, there is simply NO storage - exactly what x86 reports with no disk
/// attached - and `fs` comes up storage-unavailable. `usbdisk::run` with a 0 sector count serves that
/// no-disk state (capacity 0, every read/write refused) WITHOUT touching the card.
fn usb_run(ctx: &ServiceContext) -> ! {
    // The sector count comes from the USB host SERVICE by IPC (`xhciblk`). No probe, no fallback.
    // arm32 now asks the `dwc2` SERVICE over IPC, exactly as aarch64 asks `xhci` - the in-kernel
    // stack's `usb_disk_*` syscalls are no longer the path. Same client, same wire format, different
    // service name (`xhciblk::host`), which is why this was never a port.
    // ONE quick question at startup, not a 20 s wait for an answer we no longer use.
    //
    // This called `sectors()`, which blocks up to 20 s for a capacity. That made every boot with no
    // stick in it stall for 20 s before the first `drives` could answer - the reported "substantial
    // delay on startup, subsequent ones are quick".
    //
    // The wait existed to capture a boot-time sector count. Since `serve()` re-derives capacity on
    // every request, that number no longer answers anything: it is used for the startup log line and
    // then shadowed. So the wait buys nothing and costs 20 s on exactly the machine that has the
    // least to wait for.
    //
    // A stick present but still enumerating now reports 0 here and mounts slightly later, on the
    // first request, through the same self-heal that already recovers a stick plugged in after boot -
    // hardware-proven across several plug/unplug cycles. Trading a guaranteed 20 s stall for a
    // recovery path that is exercised constantly is the right way round.
    // THE STARTUP COUNT IS FOR THE LOG LINE ONLY - `serve` re-derives capacity on every request, so
    // this number is shadowed the moment anything asks. What matters is that it does not ANNOUNCE a
    // verdict it has not earned: "no USB storage stick" said on an unanswered query is the sentence
    // that made a restarting `xhci` look like an empty bay in the log, and a reader who trusted it
    // went looking for the stick rather than for the peer.
    let sectors = match xhciblk::sectors_now(&ctx) {
        xhciblk::Capacity::Sectors(n) => {
            if n == 0 {
                ctx.log("block-driver: no USB storage stick - NO disk (the SD card is the boot medium and is never written)");
            }
            n
        }
        xhciblk::Capacity::Unreachable => {
            // "No USABLE capacity" covers both cases this arm carries - a peer that said nothing
            // and one whose reply did not parse - without claiming either. Saying "not answering"
            // for a reply that arrived but was too short is the same species of wrong sentence
            // this whole change is about.
            ctx.log("block-driver: no usable capacity from the USB host service yet (no answer, or an answer that did not parse) - re-derived on the first request");
            0
        }
    };
    usbdisk::run(ctx, sectors)
}

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    // DECLARE THIS SERVICE'S NAME, once. Identity is not ambient - a service cannot ask what it is
    // called - so a traced service says. Without it every event reads `?` in the caller column, and
    // worse, every METRIC published lands under a BLANK owner: the metric key is (owner, name), so
    // ten unnamed services all collide into one row and their counters interleave. Observed as a
    // single `msgs.received 1920` belonging to nobody.
    gs::trace::as_name(&ctx, "block-driver");
    // A USB disk needs NO MMIO: the disk is reached by IPC to the service that owns the
    // host controller (`xhciblk::host`), so this service is granted no window for it. Going
    // through the register gate (`gs::driver::registers`) would refuse a perfectly good USB stick on any board that does not
    // also hand this service a peripheral window it never reads - which is the Pi 4 exactly.
    //
    // (This used to say the USB stack was in the kernel and the disk reached through syscalls. That
    // stopped being true on aarch64 in 2026-08 and on arm32 a week later - both stacks are services
    // now, and `xhciblk.rs` is the client. There is no syscall route left: `usbdisk.rs` reaches the
    // device through `xhciblk` too.)
    //
    // WHICH DISK, BY WHAT THIS SERVICE WAS GIVEN (2026-12-06). Its contract names a SATA controller by PCI class and
    // a USB disk by interface class, and the supervisor grants one: the controller where this machine has one, and
    // otherwise a USB host - only while that host reports a disk bound (`docs/driver-library.md`, "`block-driver`'s
    // USB host from the device report"). So a granted register window is the controller; a host among its peers is
    // the stick; neither is no disk. This was chosen by the instruction set at build time.
    if let Some(m) = godspeed::driver::registers(&ctx) {
        backend_run(&ctx, &m);
    }
    if xhciblk::host(&ctx).is_some() {
        usb_run(&ctx);
    }
    {
        {
            ctx.log("block-driver: no disk - no SATA controller, and no USB host with a disk was given");
            loop {
                while let Some(msg) = gs::ipc::try_recv(&ctx) {
                    let reply = match gs::ipc::take_sent_cap(&ctx) {
                        Some(c) => c,
                        None => continue,   // nothing to answer on; dropping is all that is left
                    };
                    let raw = msg.payload_bytes();
                    let (tag, p) = match raw.split_first() {
                        Some((t, rest)) => (*t, rest),
                        None => (0, &raw[..0]),
                    };
                    let reply = Reply::plain(reply, tag);
                    let mut out = [0u8; 9];
                    let n = if !p.is_empty() && p[0] == OP_CAPACITY {
                        // Capacity is [STATUS_OK, sectors u64 LE]; zero sectors is the truth here and
                        // is exactly what `fs` reads as "genuinely no disk".
                        out[0] = STATUS_OK;
                        9
                    } else {
                        out[0] = STATUS_ERR;
                        1
                    };
                    reply.send(&ctx, &out[..n]);
                    gs::cap::remove(&ctx, reply.cap);
                    // A host given at spawn that was not yet running has no capability installed, so it read as
                    // absent above; `fs` asks for capacity while it has no mount, and that is when to look again.
                    if !p.is_empty() && p[0] == OP_CAPACITY && xhciblk::host(&ctx).is_some() {
                        ctx.log("block-driver: its USB host is reachable now - serving the USB disk");
                        usb_run(&ctx);
                    }
                }
                gs::task::yield_now(&ctx);
            }
        }
    }
}
