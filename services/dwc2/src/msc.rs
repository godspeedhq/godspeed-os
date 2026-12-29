// SPDX-License-Identifier: GPL-2.0-only
//! USB mass storage: find the Bulk-Only interface and its two bulk endpoints.
//!
//! Slice 3, first part (`docs/arm32-usb-userspace.md`). Same shape as the keyboard binding, and for
//! the same reason: the descriptor walk is control transfers, which are proven, and separating "did
//! we find the device" from "can we talk to it" means a failure names itself.
//!
//! The stick on this board is HIGH SPEED and directly attached (port 2, `0781:5567`), so nothing here
//! needs a split. That is worth stating rather than assuming - if a full-speed stick ever appears on
//! a hub port, `bind` takes the split descriptor exactly as `hid::bind` does and the rest follows.

use godspeed as gs;
use godspeed::driver::wait::{self, Budget};
use godspeed::driver::Registers;
use crate::parts::Parts;
use godspeed::ServiceContext;

use crate::chan::{self, Target};

/// Mass Storage class, SCSI transparent command set, Bulk-Only Transport.
const CLASS_MASS_STORAGE: u8 = 0x08;
const PROTOCOL_BULK_ONLY: u8 = 0x50;

/// Descriptor types.
const DESC_CONFIG: u8 = 0x02;
const DESC_INTERFACE: u8 = 0x04;
const DESC_ENDPOINT: u8 = 0x05;

/// Endpoint transfer type: the low two bits of bmAttributes, 2 = bulk.
const EP_TYPE_BULK: u8 = 0x02;

/// A bound Bulk-Only mass-storage device.
pub struct Disk {
    /// Bulk IN endpoint number (direction bit stripped).
    pub ep_in: u8,
    /// Bulk OUT endpoint number.
    pub ep_out: u8,
    /// Bulk max packet size. 512 for a high-speed device.
    pub mps: u16,
    /// EP0's max packet size, kept because a later control transfer to this device - clearing a
    /// stalled endpoint, resetting the interface - must be framed with EP0's size and NOT the bulk
    /// endpoint's. The kernel driver (since deleted) captured this for exactly that reason, before
    /// the bulk size replaced it in its target state.
    pub ep0_mps: u16,
    /// The endpoint data toggles, one per DIRECTION, for the DEVICE'S LIFETIME.
    ///
    /// A toggle belongs to the ENDPOINT, not to a transfer and not to a command. Making it
    /// per-command fixed READ CAPACITY and then broke READ(10): the second command restarted at
    /// DATA0 while the device had already advanced past it, so the data stage was ignored and the
    /// channel never halted. That is the same error as the per-transfer version, one level up, and
    /// this is the level the USB spec actually defines it at.
    ///
    /// Reset only by a clear-halt or a SET_CONFIGURATION, which is why they live with the binding.
    pub pid_in: u32,
    pub pid_out: u32,
    /// The mass-storage INTERFACE number. Needed by the Bulk-Only Mass Storage Reset, whose wIndex is
    /// an interface rather than an endpoint or a device.
    pub iface: u8,
    /// Consecutive REAL failures (not busy hand-backs). Only a command that actually worked clears it.
    pub fail_streak: u32,
    /// Failures in a row in which the stick answered none of its own recovery either, and when the first was
    /// (`Disk::given_up`). A command that works, or a recovery it answers, clears both.
    dead_run: u32,
    dead_since: Option<wait::Since>,
    /// BUSY hand-backs, counted PER STAGE.
    ///
    /// Storage is correct and crawling - 27 block requests in 76 seconds - and the busy path is
    /// deliberately silent, so nothing in the log says WHICH phase is stalling. These are counters
    /// rather than log lines on purpose: logging a busy hand-back is what printed 564 lines in one
    /// selfcheck, and the question here is a RATIO, which a periodic report answers and a flood does
    /// not.
    ///
    /// The three distinguish causes that want different fixes. A retry re-runs the WHOLE command, so
    /// a stall in the CBW or the CSW costs three transfers to redo one - and if the data phase is
    /// the one stalling, the budgets are the problem instead.
    pub busy_cbw: u32,
    pub busy_data: u32,
    pub busy_csw: u32,
    /// Commands that completed, so the counts above can be read as a rate rather than a total.
    pub commands: u32,
    /// What the disk buffer holds of WRITE GATHERING (`GATHER_SECTORS`): `gather_n` sectors from
    /// `gather_lba`, the last appended at `gather_at`. 0 sectors = nothing held.
    pub gather_lba: u32,
    pub gather_n: u32,
    pub gather_at: Option<wait::Since>,
    /// A gathered write failed since the last FLUSH, after its runs were answered as written: the next
    /// FLUSH answers an error, so `fs` learns it at its barrier (6.1).
    pub gather_lost: bool,
    /// No FLUSH has been answered for this disk yet: runs an earlier instance of this driver answered as
    /// written may have died with it, so the first FLUSH answers [`STATUS_LOST`].
    pub unvouched: bool,
    /// WRITE(10)s that completed, and the time in each of their three stages in all, in us: the command,
    /// the data and the status. Where a write's time goes decides what overlapping writes could save - the
    /// status wait can be left in flight, the data cannot.
    pub w_cmds: u32,
    pub w_cbw_us: u64,
    pub w_data_us: u64,
    pub w_csw_us: u64,
}

/// How many failures in a row, over how long at least, before a stick is taken to have stopped answering. Both, since
/// five can pass in a fraction of a second and a disturbance on the bus lasts longer. A stick that is only slow or
/// busy answers "not yet" and is never counted.
const DEAD_RUN: u32 = 5;
const DEAD_MS: u64 = 2_000;

impl Disk {
    /// Has it stopped answering for good? The main loop then switches its socket off, so that it does not hold up the
    /// keyboard and the network, which one thread serves with it.
    pub fn given_up(&self, ctx: &ServiceContext) -> bool {
        self.dead_run >= DEAD_RUN && self.dead_since.is_some_and(|at| at.passed(ctx, Budget::ms(DEAD_MS)))
    }
}

/// Walk a configuration descriptor for a Bulk-Only mass-storage interface and its endpoints.
///
/// Bounded by the buffer, and a zero-length descriptor ends the walk rather than freezing the cursor
/// - device-supplied lengths drive this loop, so the classic parser hang is one malformed byte away.
fn find_bulk_only(buf: &[u8], total: usize) -> Option<(u8, u8, u16, u8)> {
    let mut i = 0usize;
    let mut in_ms = false;
    let (mut ep_in, mut ep_out, mut mps, mut iface) = (0u8, 0u8, 64u16, 0u8);
    while i + 2 <= total {
        let len = buf[i] as usize;
        let ty = buf[i + 1];
        if len < 2 || i + len > total {
            break;
        }
        if ty == DESC_INTERFACE && len >= 9 {
            // Recomputed per interface, not latched: a composite device's later non-storage
            // interface must not have its endpoints claimed by an earlier match.
            in_ms = buf[i + 5] == CLASS_MASS_STORAGE && buf[i + 7] == PROTOCOL_BULK_ONLY;
            if in_ms {
                iface = buf[i + 2];
            }
        } else if ty == DESC_ENDPOINT && len >= 7 && in_ms && buf[i + 3] & 0x03 == EP_TYPE_BULK {
            let addr = buf[i + 2];
            // wMaxPacketSize: bits [10:0] are the size, [12:11] a high-speed multiplier that does not
            // apply to bulk. Masking matters - taking the raw word would give a nonsense packet size
            // on a device that sets those bits, and a zero size would divide by zero in the packet
            // count, so it falls back to the 64 every device supports.
            let raw = u16::from_le_bytes([buf[i + 4], buf[i + 5]]);
            mps = match raw & 0x07FF {
                0 => 64,
                v => v,
            };
            if addr & 0x80 != 0 {
                ep_in = addr & 0x0F;
            } else {
                ep_out = addr & 0x0F;
            }
        }
        i += len;
    }
    // BOTH endpoints are required. A Bulk-Only device with one of them is not usable, and returning a
    // half-bound disk would fail later at a transfer, far from the cause.
    if ep_in != 0 && ep_out != 0 {
        Some((ep_in, ep_out, mps, iface))
    } else {
        None
    }
}

/// Configure a device and bind it if it is Bulk-Only mass storage.
///
/// Returns `None` for anything else, which is an ordinary outcome and not reported.
pub fn bind(
    ctx: &ServiceContext, mmio: &Registers, dma: &Parts, t: &Target, splt: u32,
) -> Option<Disk> {
    let mut head = [0u8; 9];
    let get9 = [0x80, 0x06, 0, DESC_CONFIG, 0, 0, 9, 0];
    if !chan::control_split(ctx, mmio, dma, t, &get9, &mut head, true, 9, splt) {
        return None;
    }
    let total = u16::from_le_bytes([head[2], head[3]]) as usize;
    let cfg_val = head[5];

    // Clamp the REQUEST, not the copy: the controller DMAs the programmed length, so a device
    // reporting an oversized wTotalLength must not be allowed to write past the scratch buffer.
    let want = total.min(chan::DATA_LEN);
    let mut full = [0u8; chan::DATA_LEN];
    let getall = [
        0x80, 0x06, 0, DESC_CONFIG, 0, 0,
        (want & 0xFF) as u8, ((want >> 8) & 0xFF) as u8,
    ];
    if !chan::control_split(ctx, mmio, dma, t, &getall, &mut full, true, want, splt) {
        return None;
    }

    let (ep_in, ep_out, mps, iface) = find_bulk_only(&full, want)?;

    // SET_CONFIGURATION: the same requirement the hub and the keyboard had. An addressed but
    // unconfigured device has no usable endpoints, and its bulk transfers simply do not work.
    let setcfg = [0x00, 0x09, cfg_val, 0, 0, 0, 0, 0];
    let mut none: [u8; 0] = [];
    if !chan::control_split(ctx, mmio, dma, t, &setcfg, &mut none, false, 0, splt) {
        ctx.log_fmt(format_args!("dwc2-svc: disk SET_CONFIGURATION {} FAILED", cfg_val));
        return None;
    }

    ctx.log_fmt(format_args!(
        "dwc2-svc: MASS STORAGE bound - bulk IN {} OUT {} mps {} (ep0 mps {})",
        ep_in, ep_out, mps, t.mps));
    Some(Disk { ep_in, ep_out, mps, ep0_mps: t.mps, pid_in: chan::PID_DATA0, pid_out: chan::PID_DATA0, iface, fail_streak: 0,
        dead_run: 0, dead_since: None,
        busy_cbw: 0, busy_data: 0, busy_csw: 0, commands: 0,
        gather_lba: 0, gather_n: 0, gather_at: None, gather_lost: false, unvouched: true,
        w_cmds: 0, w_cbw_us: 0, w_data_us: 0, w_csw_us: 0 })
}

/// The most one BOT command moves, the size of its data part of the arena. Its wrappers have parts of
/// their own (`parts.rs`), so none of the three can land on another buffer.
pub const DATA_MAX: usize = GATHER_BYTES;
/// The disk buffer's size, and the most one WRITE(10) gathers: 32 KiB, nine of `fs`'s seven-block runs.
/// 96 KiB was tried (`fa806f3d`) and the stick took the same 10.6 s of a 10 MB download as at 32 (Pi 2,
/// 2026-10-22): its own writing speed is the limit, not a command's turnaround. A longer write also holds
/// the radio's receive aside for longer (it stands aside for every bulk transfer, `chan::program_ping`), so
/// it went back, and the arena's room is the radio's ring.
pub const GATHER_BYTES: usize = 0x8000;
pub const GATHER_SECTORS: u32 = (GATHER_BYTES / 512) as u32;
/// How long a held run waits for the next before it is written.
pub const GATHER_IDLE_MS: u64 = 10;

/// Why a bulk transfer did not complete.
///
/// **BUSY and FAILED are different facts and must not be merged.** A device that NAKs is working and
/// occupied; the caller re-asks. A device that STALLs or transaction-errors is wedged; the caller
/// recovers. Treating the first as the second is not a cosmetic error on this board: the kernel
/// driver issued a Mass Storage Reset plus two clear-halts for every busy hand-back and logged 564
/// spurious recoveries in ONE selfcheck, resetting a stick that was never broken.
pub(crate) enum XferErr {
    /// Out of time with no transport error - the device is pacing us.
    Busy,
    /// STALL, repeated transaction errors, or a channel that never halted.
    Failed,
}

/// One bulk transfer. Returns bytes moved, or why it stopped.
///
/// NAK is FLOW CONTROL, not an error - the device saying "busy, ask again" - so it is retried inside
/// the time budget and never counted against the error allowance. That distinction is the whole
/// difference between a driver that survives this board's stick and one that declares it broken: it
/// goes BUSY for tens of seconds under load, and a 45-second stall was observed on this branch.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bulk_xfer(
    ctx: &ServiceContext, mmio: &Registers, t: &Target, mps: u16,
    dir_in: bool, ep: u8, buf_phys: u32, len: u32, budget_ms: u64, pid: &mut u32,
) -> Result<u32, XferErr> {
    let bt = Target { addr: t.addr, mps, low_speed: false };
    // Paced a millisecond apart by `gs::driver::wait`, which sleeps the pace itself (`pause`).
    let mut deadline = wait::Deadline::paced(ctx, Budget::ms(budget_ms), Budget::ms(1));
    let mut xact_errs = 0u32;
    loop {
        chan::program(ctx, mmio, &bt, chan::CH_BULK, dir_in, *pid, len, buf_phys, ep as u32, 2, 0);
        // 100 ms, and 1 ms more for each 256 bytes: a gathered 32 KiB write is waited 228 ms, an estimate
        // of how long a stick may take to take that much, not a measurement of it.
        match chan::wait_halt(ctx, mmio, chan::CH_BULK, 100 + len as u64 / 256) {
            Some(hcint) if hcint & crate::regs::HCINT_XFERCOMPL != 0 => {
                // HCTSIZ counts DOWN the bytes still outstanding, so what moved is the difference.
                // Reading it is what makes a SHORT transfer detectable at all.
                let left = mmio.read32(chan::hctsiz_at(chan::CH_BULK)) & 0x7_FFFF;
                // CARRY THE TOGGLE FORWARD, read back from the hardware.
                //
                // A bulk endpoint's DATA0/DATA1 toggle alternates across transfers, and the device
                // IGNORES a packet with the wrong one. Programming DATA0 every time worked for the
                // CBW and the data stage - both happened to land on DATA0 - and then the CSW was sent
                // with a toggle the device had already consumed, so it never answered and the channel
                // never halted. Exactly the same fault as the keyboard's doubled keystroke, in the
                // other direction: there a stale toggle made the device RETRANSMIT, here it makes the
                // device IGNORE.
                *pid = chan::pid_from_hctsiz(mmio, chan::CH_BULK);
                // AN OUT THAT COMPLETED MOVED ALL OF IT. `HCTSIZ`'s byte count is no measure of an OUT in
                // buffer-DMA mode (the BOT notes below found it reading 0 for transfers that were right),
                // and Linux's `dwc2_get_actual_xfer_length` (`hcd_intr.c`) never reads it for one: a
                // non-split OUT halted with transfer-complete is `chan->xfer_len`, the length asked for.
                // The disk never looked at an OUT's count; the radio's first transmit did, and reported
                // 26 frames "not sent" while an access point answered the probe they carried (R5a).
                return Ok(if dir_in { len.saturating_sub(left) } else { len });
            }
            Some(hcint) if hcint & crate::regs::HCINT_STALL != 0 => {
                ctx.log_fmt(format_args!("dwc2-svc: bulk ep {} STALLed", ep));
                return Err(XferErr::Failed);
            }
            Some(hcint) => {
                // Only a real TRANSACTION error spends the budget. NAK and NYET are the device
                // pacing us and cost nothing, which is why they are not counted here.
                if hcint & crate::regs::HCINT_XACTERR != 0 {
                    xact_errs += 1;
                    if xact_errs >= 3 {
                        return Err(XferErr::Failed);
                    }
                }
            }
            None => {
                ctx.log_fmt(format_args!("dwc2-svc: bulk ep {} channel never halted", ep));
                crate::chan::say_core(ctx, mmio);
                return Err(XferErr::Failed);
            }
        }
        if deadline.expired() {
            // Out of time with NO transport error is the device pacing us, not failing. It is
            // returned as BUSY and deliberately NOT logged: logging it printed 564 lines in one
            // selfcheck for entirely normal flow control, and loud is a budget - spending it on the
            // expected case is how a real line gets ignored.
            return Err(if xact_errs == 0 { XferErr::Busy } else { XferErr::Failed });
        }
        deadline.pause();
    }
}

/// One Bulk-Only Transport command: CBW out, optional data, CSW in.
///
/// Returns the bytes moved by the data stage, or `None`.
pub fn bot(
    ctx: &ServiceContext, mmio: &Registers, dma: &Parts, t: &Target, disk: &mut Disk,
    cdb: &[u8], data_in: bool, dlen: usize,
) -> Option<usize> {
    const TAG: u32 = 0x1234_5678;
    // Read the immutable fields out first: the transfers below borrow the toggles mutably.
    let (ep_in, ep_out, mps) = (disk.ep_in, disk.ep_out, disk.mps);
    // CBW: 31 bytes, "USBC".
    for i in 0..31 {
        dma.cbw.write8(i, 0);
    }
    for (i, b) in 0x4342_5355u32.to_le_bytes().iter().enumerate() {
        dma.cbw.write8(i, *b);
    }
    for (i, b) in TAG.to_le_bytes().iter().enumerate() {
        dma.cbw.write8(4 + i, *b);
    }
    for (i, b) in (dlen as u32).to_le_bytes().iter().enumerate() {
        dma.cbw.write8(8 + i, *b);
    }
    dma.cbw.write8(12, if data_in { 0x80 } else { 0x00 });
    dma.cbw.write8(13, 0); // LUN
    dma.cbw.write8(14, cdb.len().min(16) as u8);
    for (i, b) in cdb.iter().take(16).enumerate() {
        dma.cbw.write8(15 + i, *b);
    }

    // NAME THE STAGE THAT FAILED. `?` here discarded which of the three transfers died, and "READ
    // CAPACITY FAILED" with nothing else is exactly the un-diagnosable failure that has cost this
    // port a boot every time it has appeared. CBW-out failing means the device is not accepting
    // commands at all; a data-stage failure means it accepted the command and would not answer; a
    // CSW failure means it did the work and would not report. Three different faults.
    let t0 = wait::Since::now(ctx);
    if let Err(e) = bulk_xfer(ctx, mmio, t, mps, false, ep_out, dma.cbw.phys() as u32, 31, 2_000, &mut disk.pid_out) {
        return stage_failed(ctx, mmio, dma, t, disk, e, "CBW-out", cdb[0]);
    }
    let t_cbw = t0.elapsed_us(ctx);

    let mut moved = 0usize;
    if dlen > 0 {
        let want = dlen.min(DATA_MAX);
        if data_in {
            for i in 0..want {
                dma.disk.write8(i, 0);
            }
        }
        moved = match bulk_xfer(
            ctx, mmio, t, mps, data_in,
            if data_in { ep_in } else { ep_out },
            dma.disk.phys() as u32, want as u32, 5_000,
            if data_in { &mut disk.pid_in } else { &mut disk.pid_out })
        {
            Ok(n) => n as usize,
            Err(e) => return stage_failed(ctx, mmio, dma, t, disk, e, "data-stage", cdb[0]),
        };
    }

    let t_data = t0.elapsed_us(ctx);
    // CSW: 13 bytes, "USBS".
    for i in 0..13 {
        dma.csw.write8(i, 0);
    }
    if let Err(e) = bulk_xfer(ctx, mmio, t, mps, true, ep_in, dma.csw.phys() as u32, 13, 2_000, &mut disk.pid_in) {
        return stage_failed(ctx, mmio, dma, t, disk, e, "CSW-in", cdb[0]);
    }
    if cdb[0] == 0x2A {
        let t_all = t0.elapsed_us(ctx);
        disk.w_cmds = disk.w_cmds.saturating_add(1);
        disk.w_cbw_us = disk.w_cbw_us.saturating_add(t_cbw);
        disk.w_data_us = disk.w_data_us.saturating_add(t_data.saturating_sub(t_cbw));
        disk.w_csw_us = disk.w_csw_us.saturating_add(t_all.saturating_sub(t_data));
    }

    let mut csw = [0u8; 13];
    for i in 0..13 {
        csw[i] = dma.csw.read8(i);
    }
    let sig = u32::from_le_bytes([csw[0], csw[1], csw[2], csw[3]]);
    let tag = u32::from_le_bytes([csw[4], csw[5], csw[6], csw[7]]);
    let residue = u32::from_le_bytes([csw[8], csw[9], csw[10], csw[11]]);

    // A SHORT DATA PHASE IS A FAILED TRANSFER, even when the device says it passed.
    //
    // This is the invariant the kernel driver was most emphatic about, and it earned that: a device is
    // entitled to return a short data phase with status 0, so 100 bytes of a 512-byte read with
    // residue 412 was accepted as a good block, and `fs` received 412 bytes of stale zeros PRESENTED
    // AS DATA. Silent corruption arriving through the device's verdict rather than through the DMA
    // buffer - the one thing a block driver must never do. So the residue is CHECKED, and what the
    // data stage actually moved is compared against what was asked for.
    // THE DEVICE'S RESIDUE IS THE AUTHORITY ON A SHORT TRANSFER, not a byte count derived from
    // HCTSIZ.
    //
    // `moved` came from `len - (HCTSIZ.XferSize)`, on the assumption that the field counts down as
    // bytes move. In buffer-DMA mode it does not - the controller performs the transfer itself and
    // does not leave that field usable as a byte counter. Hardware was unambiguous: 2165 commands
    // reported
    //
    //     sig=0x53425355 tag=0x12345678 residue=0 status=0 moved=0/512
    //
    // - correct signature, correct tag, ZERO residue, status PASSED - and `moved` alone said nothing
    // had moved, for transfers whose data was demonstrably right (this same path read `47 53 46 53`
    // off sector 0 at boot). An instrument reporting confidently while measuring the wrong thing,
    // which is this port's most expensive recurring mistake, now for the third time.
    //
    // `dCSWDataResidue` is the device stating how many bytes it did NOT deliver. That is the check
    // the short-transfer guard actually needs, and it is the one the kernel driver's comment is
    // emphatic about; the byte count was my addition and it was the wrong half.
    let short = residue != 0;
    // A command that ACTUALLY WORKED is the only thing that clears the streak - it is the only
    // evidence the device is healthy rather than pausing between requests.
    if sig == 0x5342_5355 && tag == TAG && csw[12] == 0 && !short {
        disk.fail_streak = 0;
        disk.dead_run = 0;
        disk.dead_since = None;
        disk.commands = disk.commands.saturating_add(1);
    }
    if sig != 0x5342_5355 || tag != TAG || csw[12] != 0 || short {
        ctx.log_fmt(format_args!(
            "dwc2-svc: BOT failed - sig={:#010x} tag={:#010x} residue={} status={} moved={}/{}",
            sig, tag, residue, csw[12], moved, dlen));
        return None;
    }
    Some(moved)
}

/// What to do when a BOT stage did not complete.
///
/// BUSY hands back quietly - the device is working and occupied, the caller re-asks, and neither the
/// log nor the failure streak is touched. Only a real fault is reported and recovered from. That
/// split is the entire difference between a driver that survives this stick and one that resets it
/// 564 times in a selfcheck.
fn stage_failed(
    ctx: &ServiceContext, mmio: &Registers, dma: &Parts, t: &Target, disk: &mut Disk,
    e: XferErr, what: &str, cdb0: u8,
) -> Option<usize> {
    match e {
        XferErr::Busy => {
            // Counted, not logged. Which stage stalls is the whole question, and a per-stage count
            // answers it in one periodic line instead of thousands.
            match what {
                "CBW-out" => disk.busy_cbw = disk.busy_cbw.saturating_add(1),
                "data-stage" => disk.busy_data = disk.busy_data.saturating_add(1),
                _ => disk.busy_csw = disk.busy_csw.saturating_add(1),
            }
        }
        XferErr::Failed => {
            disk.fail_streak = disk.fail_streak.saturating_add(1);
            ctx.log_fmt(format_args!(
                "dwc2-svc: BOT {} FAILED (cdb {:#04x}, streak {})", what, cdb0, disk.fail_streak));
            recover(ctx, mmio, dma, t, disk);
        }
    }
    None
}

/// Bulk-Only Transport reset recovery: Mass Storage Reset, then clear both halts.
///
/// **Order matters and the first step is the one that is easy to omit.** The class-specific
/// Bulk-Only Mass Storage Reset comes FIRST because it resynchronises the device's own CBW/CSW state
/// machine; clear-halt only unsticks the pipes. Without it a device that lost framing stays lost -
/// both halts clear, it is still waiting for the rest of a transfer we abandoned, and every following
/// command fails.
pub fn recover(ctx: &ServiceContext, mmio: &Registers, dma: &Parts, t: &Target, disk: &mut Disk) {
    // FRAME THESE WITH EP0'S PACKET SIZE, not the bulk endpoint's.
    //
    // A control transfer framed with 512 instead of EP0's 64 is malformed, so the clear-halt fails
    // and disturbs the device further - turning a recovery into a second fault. Measured in the
    // kernel driver: getting this wrong took a selfcheck from 16 failures to 70.
    let ep0 = Target { addr: t.addr, mps: disk.ep0_mps, low_speed: t.low_speed };
    let mut none: [u8; 0] = [];

    // bmRequestType 0x21 = host-to-device, CLASS, INTERFACE. wIndex is the INTERFACE number.
    let msreset = [0x21, 0xFF, 0, 0, disk.iface, 0, 0, 0];
    let reset_ok = chan::control(ctx, mmio, dma, &ep0, &msreset, &mut none, false, 0);
    // CLEAR_FEATURE(ENDPOINT_HALT): bmRequestType 0x02 = host-to-device, STANDARD, ENDPOINT.
    let clr_in = [0x02, 0x01, 0, 0, disk.ep_in | 0x80, 0, 0, 0];
    let in_ok = chan::control(ctx, mmio, dma, &ep0, &clr_in, &mut none, false, 0);
    let clr_out = [0x02, 0x01, 0, 0, disk.ep_out, 0, 0, 0];
    let out_ok = chan::control(ctx, mmio, dma, &ep0, &clr_out, &mut none, false, 0);

    // A clear-halt resets the endpoint's data toggle to DATA0 at BOTH ends, so ours must follow or
    // the very next transfer is out of step - the failure this port has now made three times.
    disk.pid_in = chan::PID_DATA0;
    disk.pid_out = chan::PID_DATA0;

    // Not one of the three answered: that is what `given_up` counts. Any answer says something is still there.
    if reset_ok || in_ok || out_ok {
        disk.dead_run = 0;
        disk.dead_since = None;
    } else {
        disk.dead_run = disk.dead_run.saturating_add(1);
        disk.dead_since.get_or_insert_with(|| wait::Since::now(ctx));
    }

    // A RECOVERY THAT ITSELF FAILED IS STILL A FAILURE (§26.7). Naming which of the three transfers
    // failed matters because they are different faults: the reset not landing means the device is not
    // answering EP0 at all, while a clear-halt failing means it answers but will not unstick a pipe.
    if !(reset_ok && in_ok && out_ok) {
        ctx.log_fmt(format_args!(
            "dwc2-svc: BOT recovery FAILED - MSReset {}, clr-IN {}, clr-OUT {}",
            if reset_ok { "ok" } else { "FAILED" },
            if in_ok { "ok" } else { "FAILED" },
            if out_ok { "ok" } else { "FAILED" }));
    }
}

/// READ CAPACITY(10): the device's last LBA and block size.
pub fn read_capacity(
    ctx: &ServiceContext, mmio: &Registers, dma: &Parts, t: &Target, disk: &mut Disk,
) -> Option<(u64, u32)> {
    let cdb = [0x25u8, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    bot(ctx, mmio, dma, t, disk, &cdb, true, 8)?;
    let mut b = [0u8; 8];
    for i in 0..8 {
        b[i] = dma.disk.read8(i);
    }
    // Both fields are BIG endian - SCSI, not USB. Reading them little-endian gives a plausible but
    // wildly wrong capacity, which is the sort of error that surfaces as corruption much later.
    let last_lba = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64;
    let block = u32::from_be_bytes([b[4], b[5], b[6], b[7]]);
    Some((last_lba + 1, block))
}

/// READ(10): one block into the arena's data buffer.
pub fn read_block(
    ctx: &ServiceContext, mmio: &Registers, dma: &Parts, t: &Target, disk: &mut Disk, lba: u32, block: u32,
) -> bool {
    let cdb = [
        0x28u8, 0,
        (lba >> 24) as u8, (lba >> 16) as u8, (lba >> 8) as u8, lba as u8,
        0, 0, 1, 0,
    ];
    bot(ctx, mmio, dma, t, disk, &cdb, true, block as usize).is_some()
}

/// READ(10): `count` consecutive blocks into the arena's data buffer, in ONE command - a multi-packet bulk IN
/// (`OP_READ_BLOCKS`, 2026-10-27). The write side's multi-packet bulk OUT stalls the Pi 2's stick
/// (`write_blocks`); this is the IN side, tried on its own and measured on the card. `true` only when the
/// whole run arrived: `bot` refuses a short data stage by the device's RESIDUE, not by `moved`, which this
/// controller's buffer-DMA mode does not keep as a byte count (see `bot`) - comparing `moved` would refuse
/// every good run.
pub fn read_blocks(
    ctx: &ServiceContext, mmio: &Registers, dma: &Parts, t: &Target, disk: &mut Disk, lba: u32, count: u16, block: u32,
) -> bool {
    let cdb = [
        0x28u8, 0,
        (lba >> 24) as u8, (lba >> 16) as u8, (lba >> 8) as u8, lba as u8,
        0, (count >> 8) as u8, count as u8, 0,
    ];
    let want = count as usize * block as usize;
    want <= DATA_MAX && bot(ctx, mmio, dma, t, disk, &cdb, true, want).is_some()
}


// --- The block IPC protocol (what `block-driver` already speaks on the Pi 4) -------------------
//
// Identical wire format, deliberately: `block-driver`'s `xhciblk` client is reused unchanged, so
// this port adds one hop and changes nothing `fs` sees.
pub const OP_READ_BLOCK: u8 = 1;
pub const OP_WRITE_BLOCK: u8 = 2;
pub const OP_CAPACITY: u8 = 3;
pub const OP_WRITE_ZEROS: u8 = 4;
pub const OP_FLUSH: u8 = 5;
/// A run of consecutive blocks, `[op, lba:u64, count:u8, count x 512]` (`block-driver`'s
/// `OP_WRITE_BLOCKS`). GATHERED with the runs it follows on from and written with them (`GATHER_SECTORS`,
/// `write_held`) - as `xhci` does on the Pi 4, except that here each block is its own WRITE(10) (`write_blocks`).
pub const OP_WRITE_BLOCKS: u8 = 6;
/// The most blocks one run carries - `block-driver`'s `WRITE_RUN_MAX`.
pub const WRITE_RUN_MAX: usize = 7;
/// A run of consecutive blocks READ, `[op, lba:u64, count:u8]` -> `[status, count x 512]`
/// (`block-driver`'s `OP_READ_BLOCKS`), as ONE READ(10) - a multi-packet bulk IN (`read_blocks`). It was a
/// READ(10) per block behind the one request until the operator asked for this to be tried (2026-10-27): a
/// multi-block bulk OUT through this core stalls the Pi 2's stick (`write_blocks`), and the IN side had not
/// been tried at all.
pub const OP_READ_BLOCKS: u8 = 7;
/// The most blocks one read run answers - `block-driver`'s `READ_RUN_MAX`.
pub const READ_RUN_MAX: usize = 7;
// A run must fit the gather buffer, with room for the next before it is written.
const _: () = assert!(WRITE_RUN_MAX * 512 <= GATHER_BYTES);
pub const STATUS_OK: u8 = 0;
pub const STATUS_ERR: u8 = 1;
/// No mass-storage device is bound, so the request reached no device - the same value and meaning as
/// `xhci`'s (`backlog/fixed/57`): a refusal by a device and the absence of one are different facts.
pub const STATUS_NO_DISK: u8 = 2;
/// A FLUSH's answer when something answered as written may not be on the stick (xhci's `STATUS_LOST`).
pub const STATUS_LOST: u8 = 3;

/// WRITE(10): `count` consecutive blocks from the start of the arena's data buffer, ONE BLOCK PER COMMAND.
///
/// **One command per block, again (2026-10-24).** From 2026-10-22 a run went as one WRITE(10) of up to the
/// gather's 64 blocks, because a block per command cost the stick a command's whole turnaround each time (a
/// 10 MB download on the Pi 2 spent 43-50 s of its 60-71 s writing; as one command, 28-35 s in all). On the
/// Pi 2 that multi-block write STALLS THE STICK: in `selfcheck`'s package fetch, with the cable or the dongle
/// carrying the download, a WRITE(10) of several blocks has its data stage never halt (`bulk ep 2 channel never
/// halted`), and every transfer after it fails until power is cut - the gathered blocks were already answered
/// as written, so they are lost, and `fs` later refuses the file by its CRC. Seen on four runs, in v0.30.0's
/// image as well as this branch's; one block per command ran four `selfcheck`s with no disk failure at all.
///
/// So the run is written a block at a time: each block is moved to the buffer's start (block 0 is saved and put
/// back, so a retry of this call - `with_busy_retry` - sends the run it was given) and written as its own
/// WRITE(10). The speed of 2026-10-22 is given back. **Still open, recorded rather than guessed:** why a
/// multi-packet bulk OUT through this core never completes. The likeliest place is a long data stage's
/// NAK/PING handling, which this driver programs from its first packet where Linux's `dwc2` resumes from the
/// packet it reached (`docs/wifi-usb.md` 6, R2c) - not measured.
pub fn write_blocks(
    ctx: &ServiceContext, mmio: &Registers, dma: &Parts, t: &Target, disk: &mut Disk, lba: u32, count: u16,
) -> bool {
    let mut first = [0u8; 512];
    dma.disk.read_into(0, &mut first);
    let mut ok = true;
    for i in 0..count as usize {
        if i > 0 {
            let mut block = [0u8; 512];
            dma.disk.read_into(i * 512, &mut block);
            dma.disk.write_from(0, &block);
        }
        let l = lba + i as u32;
        let cdb = [0x2Au8, 0, (l >> 24) as u8, (l >> 16) as u8, (l >> 8) as u8, l as u8, 0, 0, 1, 0];
        if bot(ctx, mmio, dma, t, disk, &cdb, false, 512).is_none() {
            ok = false;
            break;
        }
    }
    dma.disk.write_from(0, &first);
    ok
}

/// WRITE GATHERING. A stick answers each Bulk-Only command after its own turnaround, so a file written a
/// seven-block run at a time paid it per run: on the Pi 2 a 10 MB download spent 16-19 s of its 28-35 s on
/// the stick with each run one command (2026-10-22). Consecutive runs are kept in the disk buffer and
/// written together - one block per command since 2026-10-24 (`write_blocks` says why) - when it is full, when a run that does not follow on arrives, before any other
/// request (a read, a single write, a flush), and after `GATHER_IDLE_MS` with nothing new - the rules
/// xhci's gather keeps on the Pi 4, without its overlap: this driver waits for each transfer.
///
/// **What a run's reply means, said plainly.** "Held, to be written", not "on the stick": the promise a
/// device's own write cache already makes. Only file data comes as runs (`fs`'s direct path); the journal
/// and metadata are single writes and pass straight through, after what is held. A gathered write that
/// fails is said, and the next FLUSH answers [`STATUS_LOST`] (`gather_lost`). What is held when the stick is
/// pulled is lost and said (`note_drop`). What is held when this driver dies is lost with nobody to say it,
/// so the first FLUSH a disk is asked for answers [`STATUS_LOST`] too (`unvouched`).
pub fn write_held(ctx: &ServiceContext, mmio: &Registers, dma: &Parts, t: &Target, disk: &mut Disk) {
    let (lba, n) = (disk.gather_lba, disk.gather_n);
    if n == 0 {
        return;
    }
    disk.gather_n = 0;
    disk.gather_at = None;
    if !with_busy_retry(ctx, 30_000, || (write_blocks(ctx, mmio, dma, t, disk, lba, n as u16), disk.given_up(ctx))) {
        disk.gather_lost = true;
        ctx.log_fmt(format_args!(
            "dwc2-svc: a gathered WRITE(10) of {} sectors at lba {} FAILED - they were answered as written and are not on the stick; the next FLUSH fails",
            n, lba));
    }
}

/// Write what is held if nothing has joined it for `GATHER_IDLE_MS`. The main loop's, each pass.
pub fn write_held_if_idle(ctx: &ServiceContext, mmio: &Registers, dma: &Parts, t: &Target, disk: &mut Disk) {
    if disk.gather_n > 0 && disk.gather_at.map_or(true, |at| at.passed(ctx, Budget::ms(GATHER_IDLE_MS))) {
        write_held(ctx, mmio, dma, t, disk);
    }
}

/// Say what is lost when a disk is dropped holding gathered sectors. For every place that drops one.
pub fn note_drop(ctx: &ServiceContext, disk: &Disk) {
    if disk.gather_n > 0 {
        ctx.log_fmt(format_args!(
            "dwc2-svc: the disk was dropped holding {} gathered sectors at lba {} - they were answered as written and are LOST",
            disk.gather_n, disk.gather_lba));
    }
}

/// Retry a BOT command that handed back BUSY, bounded by the CLOCK.
///
/// **The service must absorb busy, because the protocol has no way to report it.** `block-driver`'s
/// `dev_write` can only answer 0 or -1, so a busy hand-back arrives at `fs` as a hard I/O error and
/// its own `with_busy_retry` never fires - the syscall path could signal busy, the IPC path cannot.
/// Writes are exactly where this stick is slow, which is why all four `selfcheck` failures were
/// writes while every read passed.
///
/// A REAL failure recovers in between (`stage_failed` runs the reset), so retrying costs nothing when
/// the device is genuinely wedged and buys everything when it is merely occupied. Bounded by time
/// rather than attempts, because an attempt count measures loop speed and this board has already
/// taught that lesson seven times.
///
/// `attempt` answers whether it worked, and whether the stick is given up (`Disk::given_up`), which ends the
/// retries at once: nothing is left to wait for.
fn with_busy_retry(
    ctx: &ServiceContext, budget_ms: u64, mut attempt: impl FnMut() -> (bool, bool),
) -> bool {
    // Paced 5 ms apart by `gs::driver::wait`, which owns the sleep and so bounds an uncalibrated clock
    // by the paces that fit the budget.
    let mut deadline = wait::Deadline::paced(ctx, Budget::ms(budget_ms), Budget::ms(5));
    loop {
        let (worked, given_up) = attempt();
        if worked {
            return true;
        }
        if given_up || deadline.expired() {
            return false;
        }
        deadline.pause();
    }
}

/// Serve one block request on `reply`, the cap `dispatch` already took. Returns false only for an
/// empty payload; an unknown op is answered `STATUS_ERR`.
///
/// The reply cap is the ONLY authority to answer (§8.5). A reply that cannot be delivered is said
/// once (`capless_logged` doubles as that latch) rather than dropped silently.
pub fn serve(
    ctx: &ServiceContext, mmio: &Registers, dma: &Parts, t: &Target, disk: &mut Disk,
    msg: &godspeed::ipc::Message, sectors: u64, reply: gs::cap::Cap,
    capless_logged: &mut bool,
) -> bool {
    let p = msg.payload_bytes();
    if p.is_empty() {
        return false;
    }

    let mut out = [0u8; 1 + READ_RUN_MAX * 512];
    // Anything but a run, or a capacity (no I/O), writes what is held first: a read then sees it, and a
    // single write or a flush is ordered after it - `fs`'s barriers order everything before them.
    if p[0] != OP_WRITE_BLOCKS && p[0] != OP_CAPACITY {
        write_held(ctx, mmio, dma, t, disk);
    }
    let n = match p[0] {
        OP_CAPACITY => {
            out[0] = STATUS_OK;
            out[1..9].copy_from_slice(&sectors.to_le_bytes());
            9
        }
        OP_READ_BLOCK if p.len() >= 9 => {
            let lba = u64::from_le_bytes([p[1], p[2], p[3], p[4], p[5], p[6], p[7], p[8]]) as u32;
            // 30 s, matching what `fs` already waits for a block: this stick has been seen BUSY for
            // 45 s under load, and giving up sooner than the client does turns a slow device into a
            // reported I/O error.
            if with_busy_retry(ctx, 30_000, || (read_block(ctx, mmio, dma, t, disk, lba, 512), disk.given_up(ctx))) {
                out[0] = STATUS_OK;
                dma.disk.read_into(0, &mut out[1..513]);
                513
            } else {
                // STATUS_ERR and NOTHING else. A short reply carrying STATUS_OK would have the
                // client copy whatever its message buffer held into a sector `fs` then trusts -
                // which is the corruption the client's own length check exists to catch, and it
                // should never have to.
                out[0] = STATUS_ERR;
                1
            }
        }
        OP_READ_BLOCKS if p.len() >= 10 => {
            let count = p[9] as usize;
            let lba = u64::from_le_bytes([p[1], p[2], p[3], p[4], p[5], p[6], p[7], p[8]]) as u32;
            // Whole or not at all: a block that fails fails the run, and the client reads the run block by
            // block, so the bad one is reported as itself.
            let ok = (1..=READ_RUN_MAX).contains(&count)
                && (lba as u64).saturating_add(count as u64) <= sectors
                && with_busy_retry(ctx, 30_000, || (read_blocks(ctx, mmio, dma, t, disk, lba, count as u16, 512), disk.given_up(ctx)));
            if ok {
                dma.disk.read_into(0, &mut out[1..1 + count * 512]);
            }
            if ok {
                out[0] = STATUS_OK;
                1 + count * 512
            } else {
                out[0] = STATUS_ERR;
                1
            }
        }
        OP_WRITE_BLOCK if p.len() >= 521 => {
            dma.disk.write_from(0, &p[9..521]);
            let lba = u64::from_le_bytes([p[1], p[2], p[3], p[4], p[5], p[6], p[7], p[8]]) as u32;
            out[0] = if with_busy_retry(ctx, 30_000, || (write_blocks(ctx, mmio, dma, t, disk, lba, 1), disk.given_up(ctx))) {
                STATUS_OK
            } else {
                STATUS_ERR
            };
            1
        }
        OP_WRITE_BLOCKS if p.len() >= 10 => {
            let count = p[9] as usize;
            let lba = u64::from_le_bytes([p[1], p[2], p[3], p[4], p[5], p[6], p[7], p[8]]) as u32;
            let ok = (1..=WRITE_RUN_MAX).contains(&count) && p.len() >= 10 + count * 512
                && (lba as u64).saturating_add(count as u64) <= sectors;
            if ok {
                // A run that does not follow on, or does not fit, writes what is held first.
                if disk.gather_n > 0
                    && (lba != disk.gather_lba.wrapping_add(disk.gather_n)
                        || disk.gather_n + count as u32 > GATHER_SECTORS)
                {
                    write_held(ctx, mmio, dma, t, disk);
                }
                if disk.gather_n == 0 {
                    disk.gather_lba = lba;
                }
                let at = disk.gather_n as usize * 512;
                dma.disk.write_from(at, &p[10..10 + count * 512]);
                disk.gather_n += count as u32;
                disk.gather_at = Some(wait::Since::now(ctx));
                // Full enough that the next run would not fit: written now rather than on the next request.
                if disk.gather_n + WRITE_RUN_MAX as u32 > GATHER_SECTORS {
                    write_held(ctx, mmio, dma, t, disk);
                }
            }
            out[0] = if ok { STATUS_OK } else { STATUS_ERR };
            1
        }
        OP_FLUSH => {
            // SYNCHRONIZE CACHE(10). This comment used to say the stick REFUSES it outright and
            // that the constitution's backend-conditional guarantee existed "precisely because of
            // this device". Both were wrong: seven sessions across three USB stacks show the device
            // ACCEPTING the flush, and on 2026-09-23 an unassisted power cut on this board landed in
            // the commit window and the journal replayed (CLAUDE.md §6.1, amendment 2026-09-23).
            //
            // THE CODE NEVER DEPENDED ON THE PREMISE, which is why it was right throughout: it
            // issues the CDB and reports what the device answers. Answering honestly is correct
            // whichever way the device goes - a refusal is a fact about the device rather than an
            // error, and `fs` decides what a refusal means. Nothing here changes; the belief does.
            let cdb = [0x35u8, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            // A held write that failed since the last barrier fails this one: `fs` was told the run was
            // written, and the barrier is where it must learn otherwise (6.1).
            let lost = core::mem::replace(&mut disk.gather_lost, false);
            if lost { ctx.log("dwc2-svc: FLUSH answered `lost` - a gathered write failed since the last one"); }
            out[0] = if core::mem::replace(&mut disk.unvouched, false) || lost {
                STATUS_LOST
            } else if bot(ctx, mmio, dma, t, disk, &cdb, false, 0).is_some() {
                STATUS_OK
            } else {
                STATUS_ERR
            };
            1
        }
        _ => {
            out[0] = STATUS_ERR;
            1
        }
    };

    // The outcome is CHECKED, not discarded. A failed reply means the client waits out its deadline
    // and calls this driver unresponsive while our log shows a clean run (userspace audit A8-3).
    if gs::ipc::reply(ctx, reply, &godspeed::ipc::Message::from_bytes(&out[..n])).is_err()
        && !*capless_logged
    {
        *capless_logged = true;
        ctx.log("dwc2-svc: block reply send FAILED - the requester will time out");
    }
    true
}
