// SPDX-License-Identifier: Apache-2.0
//! The USB WiFi dongle, behind `xhci` (U2, `docs/wifi-usb.md` 7 for the design, 25 and 27 for U2a, 28 for
//! U2b, 29 for U2c). This host binds it by VID:PID and serves
//! `godspeed_wifi::usbfn` for it to `wifi-usb` - the protocol `dwc2` serves on the Pi 2, answered the same
//! way for everything the driver depends on; this host adds `OP_INFO`'s optional location part, which
//! `dwc2` does not send.
//!
//! **U2a (2026-10-06): who it is, and its control transfers, both directions.** That is everything
//! `wifi-usb`'s bring-up asks of a host up to and including the firmware, the MAC, baseband and RF tables
//! and the channel (R1 to R3a). **U2b: the bulk IN** that carries received frames - a ring of `RX_SLOTS` kept
//! armed (one, until 2026-12-27), each held when it completes, `NOTE_BULK_IN` told, collected by `OP_BULK_IN`, as `dwc2` does. **U2c:
//! the bulk OUTs** that carry sent frames - `OP_BULK_OUT`, one frame at a time, waited for, as `dwc2`
//! sends them.
//!
//! **Where it lives in the arena.** In the device slice it was enumerated into, kept as a keyboard's is,
//! and a dongle has no interrupt endpoint to use the slice's last two pages for: the EP0 ring is the
//! slice's EP0 page; the report page holds a control transfer's data stage, the bulk OUT rings and the
//! bulk IN ring (`OUT_RINGS_AT`, `IN_RING_AT`); the interrupt-ring page is unused.
//! What it receives lands in a part of its own (`Parts::radio_rx`, `RX_SLOTS` pages). A frame to send is staged in the
//! data buffer (`Parts::data_buf`), which only enumeration otherwise uses.
//!
//! **Matched by slot AND endpoint (U2b).** EP0 and the armed bulk IN share the dongle's slot, so every
//! completion is told apart by the transfer event's endpoint ID, and one filed by another consumer is filed
//! by endpoint too (`EvMail::take_ep0`, `take_radio`).
//!
//! A completion belonging to someone else - a keystroke - is filed in the caller's `EvMail`, as the disk
//! path files it, so the caller re-arms that endpoint.

use godspeed as gs;
use godspeed::driver::{Part, Registers};
use crate::Parts;
use godspeed::{ipc::Message, ServiceContext};
use godspeed_usb::{devlist, usbdev};
use godspeed_wifi::usbfn;
use gs::driver::wait::{self, Budget};

use crate::msc::POLL_GRANULARITY;
use crate::{
    device_ctx_off, ep0_hw_dequeue, ep0_tr_off, EP0_RING_BYTES, next_event_at, report_off, reset_endpoint, EvMail,
    TRB_DATA_STAGE, TRB_LINK, TRB_NORMAL, TRB_SETUP_STAGE, TRB_SIZE, TRB_STATUS_STAGE, TRB_TRANSFER_EVENT,
};

/// The bulk IN ring: the second half of the slice's report page, whose first half holds EP0's data stage
/// (`usbfn::CONTROL_MAX` bytes) and the bulk OUT rings (`OUT_RINGS_AT`).
pub const IN_RING_AT: usize = 0x800;
pub const IN_RING_BYTES: usize = 0x800;

/// The bulk OUT rings (U2c): up to three, in the report page between EP0's data stage and the IN ring,
/// each followed by a 64-byte gap. The VL805 reads the 64 bytes after any TRB it fetches; past a ring's
/// Link that lands in the gap, never in the next ring, so nothing live is ever read ahead and served stale
/// (`XHCI_TRB_OVERFETCH`, section 27 of `docs/wifi-usb.md`).
pub const OUT_RING_BYTES: usize = 0x1C0;
const OUT_STRIDE: usize = OUT_RING_BYTES + 0x40;
const OUT_RINGS_AT: usize = 0x100;
pub const MAX_OUT: usize = 3;
pub fn out_ring_at(i: usize) -> usize {
    OUT_RINGS_AT + i * OUT_STRIDE
}
const _: () = assert!(usbfn::CONTROL_MAX <= OUT_RINGS_AT);
const _: () = assert!(OUT_RINGS_AT + MAX_OUT * OUT_STRIDE <= IN_RING_AT);
/// A frame is staged in the data buffer (`Parts::data_buf`), one page.
const OUT_FRAME_MAX: usize = if usbfn::BULK_OUT_MAX < 0x1000 { usbfn::BULK_OUT_MAX } else { 0x1000 };
/// How long one frame may take to send - `dwc2`'s budget for the same frame (`RADIO_TX_BUDGET_MS`).
const OUT_MS: u64 = 200;

/// The dongle's bulk endpoints, read from its configuration descriptor: the first bulk IN (U2b), and up to
/// `MAX_OUT` bulk OUTs in descriptor order (U2c), with the packet size of the last one read. One figure
/// serves them all at high speed, where USB 2.0 allows a bulk endpoint only 512 (`dwc2`'s `HS_BULK_MPS`).
pub struct Eps {
    pub in_addr: u8,
    pub in_mps: u16,
    pub outs: [u8; 3],
    pub n_out: usize,
    pub out_mps: u16,
}

/// Walk a configuration descriptor at `off` (`len` bytes) for its bulk endpoints. Every length is from
/// the device and distrusted: a zero length ends the walk, and nothing is read past `len`.
pub fn parse_eps(dma: &Part, off: usize, len: usize) -> Eps {
    let mut e = Eps { in_addr: 0, in_mps: 0, outs: [0; 3], n_out: 0, out_mps: 0 };
    let mut i = 0usize;
    while i + 2 <= len {
        let l = dma.read8(off + i) as usize;
        if l < 2 {
            break;
        }
        if dma.read8(off + i + 1) == 5 && l >= 7 && i + 7 <= len {
            let addr = dma.read8(off + i + 2);
            let bulk = dma.read8(off + i + 3) & 0x3 == 2;
            let mps = (dma.read8(off + i + 4) as u16 | (dma.read8(off + i + 5) as u16) << 8) & 0x7FF;
            if bulk && addr & 0x80 != 0 && e.in_addr == 0 {
                e.in_addr = addr;
                e.in_mps = mps;
            } else if bulk && addr & 0x80 == 0 && e.n_out < e.outs.len() {
                e.outs[e.n_out] = addr;
                e.n_out += 1;
                e.out_mps = mps;
            }
        }
        i += l;
    }
    e
}

/// The bulk IN's receive ring: `RX_SLOTS` transfers, each into its own page of `Parts::radio_rx`. Every free slot is
/// armed at once, so the controller goes from one received frame to the next with nobody in between, and a completed
/// one is held, oldest first, until `wifi-usb` collects it (`OP_BULK_IN`), which arms its slot again. It was ONE
/// transfer, armed again only when collected: between the two the dongle had nowhere to put a frame, its own small
/// buffer filled, and what it could not acknowledge the access point sent again, 12% of a download on the VisionFive
/// (2026-12-27). `dwc2` keeps the same eight (`RX_SLOTS` there) for the same reason.
pub const RX_SLOTS: usize = 8;
pub const RX_SLOT: usize = 0x1000;
const _: () = assert!(usbfn::BULK_IN_MAX <= RX_SLOT);
const _: () = assert!((RX_SLOTS + 2) * TRB_SIZE <= IN_RING_BYTES);

struct Rx {
    len: [usize; RX_SLOTS],
    /// The oldest held slot; `held` completed ones from there, then `armed` in flight.
    head: usize,
    held: usize,
    armed: usize,
    /// A transfer failed (its completion code): the endpoint stopped, what was armed behind it will not run, and the
    /// next ask repairs it.
    failed: Option<u32>,
}

impl Rx {
    fn new() -> Self {
        Rx { len: [0; RX_SLOTS], head: 0, held: 0, armed: 0, failed: None }
    }
    /// Something for the driver to ask about: a transfer held, or a failure to repair.
    fn waiting(&self) -> bool {
        self.held > 0 || self.failed.is_some()
    }
}

/// The dongle this host binds: a Realtek RTL8188CUS, the one `wifi-usb` drives - the same pair `dwc2` binds.
pub const VID: u16 = 0x0bda;
pub const PID: u16 = 0x8176;

/// Whether a device descriptor's ID word (VID in its low half, PID in its high) is the dongle's.
pub fn is_radio(ids: u32) -> bool {
    ids & 0xFFFF == VID as u32 && ids >> 16 == PID as u32
}

/// Whether this host binds the device for a driver of its OWN rather than driving it itself: the dongle, or any
/// device whose first interface is vendor-specific (class 0xFF) - a class this host has no driver for, which an
/// installed driver package may (`hw_usb`, `docs/developer-services-design.md` 13.1). A hub, a keyboard, a mouse
/// and a disk are this host's; a device of a standard class it does not drive (audio, video, Bluetooth, CDC) is
/// left as before, released. One such device per host, as the dongle always was: the first bound keeps the slot.
pub fn binds(ids: u32, first_iclass: Option<u8>) -> bool {
    is_radio(ids) || first_iclass == Some(0xFF)
}

/// What this host's log calls the device it bound: the dongle by the name its lines always had, which documents
/// quote, and any other device by what it is to this host.
pub fn what(ids: u32) -> &'static str {
    if is_radio(ids) { "the WiFi dongle" } else { "the bound USB device" }
}

/// Where the runtime control transfers begin on the dongle's EP0 ring: past the enumeration's own - the
/// device descriptor at 0, the configuration descriptor at 48, Set Configuration at 96, ending at 128.
pub const EP0_RUNTIME_START: usize = 128;

/// The bound dongle: its controller slot, its DMA slice, where it is, and each of its rings' producer
/// state - EP0, the bulk IN and the bulk OUTs - with what it has sent and received, for the log.
pub struct Radio {
    pub slot: u32,
    pub dev_idx: usize,
    /// The root port it is on (or behind), for the log and the binding's identity.
    pub port: u32,
    pub ids: u32,
    /// This bind's number on this host (`usbdev::Report::gen`). Every enumeration pass rebinds the dongle,
    /// so it counts passes that found it; set by the caller once the pass is over.
    pub gen: u32,
    /// The hub it is behind and its port there, or `0, 0` on a root port: where an unplug is read when the
    /// root port stays connected (the Pi 4's VL805 hub).
    pub hub_slot: u32,
    pub hub_port: u32,
    cur: usize,
    pcs: u32,
    /// Endpoint repairs this pass, bounded: the command ring is one page per pass, and a dongle that
    /// keeps failing is re-enumerated rather than repaired forever (26.6).
    repairs: u32,
    /// Whether the controller's EP0 dequeue has been compared with `cur` yet (once per binding).
    checked: bool,
    /// The bulk IN (U2b): its DCI (0 = not configured), packet size, ring cursor and cycle, state, and
    /// whether a `NOTE_BULK_IN` is owed because the driver's queue refused it.
    pub in_dci: u32,
    in_mps: u16,
    in_cur: usize,
    in_pcs: u32,
    rx: Rx,
    note_owed: bool,
    /// `wifi-usb` IS NOT RUNNING, at the last notice that could not be sent: an installed package drives the
    /// device instead (`hw_usb`), or the driver has not started. Until its name resolves again a notice LOOKS
    /// THE NAME UP and sends nothing (`tell_bulk`). It sent before: the owed notice went out on the dead
    /// instance's cap on every pass, refused each time and logged by the kernel - a gen mismatch line every few
    /// milliseconds for as long as a package held the dongle (VisionFive, 2026-10-24), as `nic-driver`'s radio
    /// bridge did before its `gone` (`backlog/fixed/88`).
    driver_gone: bool,
    in_repairs: Repairs,
    /// Transfers received and failed, for the log.
    rx_frames: u32,
    rx_failed: u32,
    /// The bulk OUTs (U2c), in configuration-descriptor order as `wifi-usb` names them: DCI, ring cursor
    /// and cycle each; repairs this pass; frames sent and failed.
    out_dci: [u32; MAX_OUT],
    n_out: usize,
    out_cur: [usize; MAX_OUT],
    out_pcs: [u32; MAX_OUT],
    out_repairs: Repairs,
    tx_frames: u32,
    tx_failed: u32,
    /// Notices the driver took in place of an answer and named in an `OP_SYNC` (`usbfn::OP_SYNC`), sent
    /// again once it has asked nothing for `DRIVER_QUIET_MS` - so they reach its serve loop, not its next
    /// call. As `dwc2` keeps them (`services/dwc2/src/rtl.rs`).
    sync_bulk: bool,
    sync_radio: bool,
    syncs: u32,
    /// When the driver last asked anything, for that quiet.
    last_req: Option<wait::Since>,
}

impl Radio {
    pub fn new(slot: u32, dev_idx: usize, port: u32, ids: u32) -> Self {
        Radio { slot, dev_idx, port, ids, gen: 0, hub_slot: 0, hub_port: 0, cur: EP0_RUNTIME_START, pcs: 1, repairs: 0, checked: false,
                in_dci: 0, in_mps: 0, in_cur: 0, in_pcs: 1, rx: Rx::new(), note_owed: false, driver_gone: false, in_repairs: Repairs::new(),
                rx_frames: 0, rx_failed: 0,
                out_dci: [0; MAX_OUT], n_out: 0, out_cur: [0; MAX_OUT], out_pcs: [1; MAX_OUT], out_repairs: Repairs::new(),
                tx_frames: 0, tx_failed: 0, sync_bulk: false, sync_radio: false, syncs: 0, last_req: None }
    }

    /// The bulk IN configured at bind (U2b), its ring zeroed there.
    pub fn set_bulk_in(&mut self, dci: u32, mps: u16) {
        self.in_dci = dci;
        self.in_mps = mps;
        self.in_cur = 0;
        self.in_pcs = 1;
        self.rx = Rx::new();
    }

    /// The bulk OUTs configured at bind (U2c), in descriptor order, their rings zeroed there.
    pub fn set_bulk_out(&mut self, dci: &[u32]) {
        self.n_out = dci.len().min(MAX_OUT);
        self.out_dci[..self.n_out].copy_from_slice(&dci[..self.n_out]);
        self.out_cur = [0; MAX_OUT];
        self.out_pcs = [1; MAX_OUT];
    }

    /// What the log calls it (`what`).
    pub fn what(&self) -> &'static str {
        what(self.vid() as u32 | (self.pid() as u32) << 16)
    }

    pub fn vid(&self) -> u16 {
        self.ids as u16
    }

    pub fn pid(&self) -> u16 {
        (self.ids >> 16) as u16
    }
}

/// One EP0 ring's bytes - a page, the slice's.
const RING_BYTES: usize = 0x1000;
/// How long one control transfer may take. A register access is a few hundred microseconds; the bound is
/// for a dongle that stopped answering. `CONTROL_TRIES` of these add up to `wifi-usb`'s two-second wait
/// on the host (`HOST_SECS`), so a dongle that never answers can use all of it.
const CONTROL_MS: u64 = 500;
/// Completions for anyone else - other slots, or another endpoint of this one - tolerated while waiting for
/// ours: an event storm must not livelock the wait.
const MAX_UNRELATED: u32 = 4096;
/// Tries for `OP_CONTROL`, as `dwc2`'s `CONTROL_TRIES`: a transient on the bus is retried; `OP_CONTROL_ONCE`
/// gets one, for a transfer that must not reach the device twice (a firmware block).
const CONTROL_TRIES: u32 = 4;
/// Endpoint repairs allowed: for EP0 in one pass, before the dongle is given up on until the next enumeration; for a
/// bulk endpoint in one run of failures ([`Repairs`]).
const MAX_REPAIRS: u32 = 8;
/// How long a bulk endpoint must go without a repair for its count to start again.
const REPAIR_QUIET_MS: u64 = 1000;
/// Commands a pass may have issued before a bulk repair is refused: the command ring is one page a pass and does not
/// wrap (256 TRBs), a repair takes two, and the rest is kept for the walk and for releasing slots.
const REPAIR_CMD_LIMIT: usize = 224;

/// A bulk endpoint's repairs, bounded as a RUN: at most `MAX_REPAIRS` with less than `REPAIR_QUIET_MS` between them.
/// It was a count for the whole binding, and starting the dongle's driver costs at least one repair (the chip's
/// reset fails the transfer the host has armed), so after some eight restarts the radio could no longer receive
/// until it was unplugged, and nothing said so (VisionFive, 2026-12-27).
struct Repairs {
    run: u32,
    last: Option<wait::Since>,
}

impl Repairs {
    fn new() -> Self {
        Repairs { run: 0, last: None }
    }

    /// Whether one more may be done now, counted if so. The first refusal of a run is said.
    fn allow(&mut self, ctx: &ServiceContext, what: &str, cmd_idx: usize) -> bool {
        if self.last.as_ref().map_or(true, |t| t.passed(ctx, Budget::ms(REPAIR_QUIET_MS))) {
            self.run = 0;
        }
        let full = cmd_idx >= REPAIR_CMD_LIMIT;
        if self.run >= MAX_REPAIRS || full {
            if self.run <= MAX_REPAIRS {
                self.run = MAX_REPAIRS + 1;
                ctx.log_fmt(format_args!("xhci: the radio's {} endpoint is not repaired again - {}", what,
                    if full { "this pass has no room for more commands; `restart xhci` starts a new one" }
                    else { "eight repairs in a row did not hold; tried again when it has been quiet for a second" }));
            }
            return false;
        }
        self.run += 1;
        self.last = Some(wait::Since::now(ctx));
        true
    }
}

/// The controller state a radio request needs, gathered so the calls stay readable.
pub struct Hc<'a> {
    pub dma: &'a Parts,
    pub mmio: &'a Registers,
    pub dboff: usize,
    pub ir0: usize,
    pub ctx_size: usize,
}

/// One control transfer on the dongle's EP0 (Setup, an optional data stage either way, Status), at the
/// ring's cursor. `data` is the OUT payload or, for an IN, where the answer is copied. The completion code
/// (1 success, 13 short packet), or `None` when none came within `CONTROL_MS`.
#[allow(clippy::too_many_arguments)]
fn control_once(
    ctx: &ServiceContext, hc: &Hc, r: &mut Radio, setup: &[u8; 8], data: &mut [u8], len: usize, data_in: bool,
    ev_idx: &mut usize, ev_cycle: &mut u32, eaten: &mut EvMail,
) -> Option<u32> {
    let buf = report_off(r.dev_idx);
    if !data_in {
        for (i, b) in data[..len].iter().enumerate() {
            hc.dma.slices.write8(buf + i, *b);
        }
    }
    // Three TRBs and the Link that may follow them must fit before the page ends; otherwise the Link goes
    // at the cursor, the controller follows it to the page's start and flips its cycle with ours.
    let ring = ep0_tr_off(r.dev_idx);
    if r.cur + 4 * TRB_SIZE > RING_BYTES {
        let bp = hc.dma.slices.phys_at(ring);
        hc.dma.slices.write32(ring + r.cur, bp as u32);
        hc.dma.slices.write32(ring + r.cur + 4, (bp >> 32) as u32);
        hc.dma.slices.write32(ring + r.cur + 8, 0);
        hc.dma.slices.write32(ring + r.cur + 12, (TRB_LINK << 10) | (1 << 1) | r.pcs);
        r.cur = 0;
        r.pcs ^= 1;
    }
    let t = ring + r.cur;
    // Setup: the 8-byte packet inline (IDT, bit 6), TRT 0 no data, 2 OUT, 3 IN.
    let trt = if len == 0 { 0 } else if data_in { 3 } else { 2 };
    hc.dma.slices.write32(t, u32::from_le_bytes([setup[0], setup[1], setup[2], setup[3]]));
    hc.dma.slices.write32(t + 4, u32::from_le_bytes([setup[4], setup[5], setup[6], setup[7]]));
    hc.dma.slices.write32(t + 8, 8);
    hc.dma.slices.write32(t + 12, r.pcs | (1 << 6) | (TRB_SETUP_STAGE << 10) | (trt << 16));
    let mut off = t + TRB_SIZE;
    if len > 0 {
        let dp = hc.dma.slices.phys_at(buf);
        hc.dma.slices.write32(off, dp as u32);
        hc.dma.slices.write32(off + 4, (dp >> 32) as u32);
        hc.dma.slices.write32(off + 8, len as u32);
        hc.dma.slices.write32(off + 12, r.pcs | (TRB_DATA_STAGE << 10) | ((data_in as u32) << 16));
        off += TRB_SIZE;
    }
    // Status: the direction opposite the data stage, IN when there is none; Interrupt On Completion.
    let status_in = len == 0 || !data_in;
    hc.dma.slices.write32(off, 0);
    hc.dma.slices.write32(off + 4, 0);
    hc.dma.slices.write32(off + 8, 0);
    hc.dma.slices.write32(off + 12, r.pcs | (1 << 5) | (TRB_STATUS_STAGE << 10) | ((status_in as u32) << 16));
    r.cur = off + TRB_SIZE - ring;
    // THE LINK GOES IN NOW, not when the next transfer finds no room: written before the doorbell, the
    // controller follows it while it is busy with this TD and comes to rest at the ring's start, never ON
    // the Link. Written lazily (the check above), the controller idled with its dequeue on the slot the
    // Link later went into, and the Pi 4's VL805 failed every first transfer after the wrap with a TRB
    // Error, its dequeue stopped at that slot (2026-10-06). Linux records that the VL805 "can't cope with
    // the TR Dequeue Pointer for an endpoint being set to a Link TRB" (`XHCI_AVOID_DQ_ON_LINK`); that is
    // about Set TR Dequeue, and this is the same position reached by idling - the reason, not yet the
    // proof. The FIX is confirmed: with the Link written here the bring-up passed the wrap on the Pi 4
    // (`docs/wifi-usb.md` 27). The check above stays for a cursor that starts near the end.
    if r.cur + 4 * TRB_SIZE > RING_BYTES {
        let bp = hc.dma.slices.phys_at(ring);
        hc.dma.slices.write32(ring + r.cur, bp as u32);
        hc.dma.slices.write32(ring + r.cur + 4, (bp >> 32) as u32);
        hc.dma.slices.write32(ring + r.cur + 8, 0);
        hc.dma.slices.write32(ring + r.cur + 12, (TRB_LINK << 10) | (1 << 1) | r.pcs);
        r.cur = 0;
        r.pcs ^= 1;
    }
    hc.mmio.write32(hc.dboff + r.slot as usize * 4, 1);

    let mut deadline = wait::Deadline::start(ctx, Budget::ms(CONTROL_MS));
    let mut unrelated = 0u32;
    filed(ctx, r, eaten);
    if let Some(cc) = eaten.take_ep0(r.slot) {
        return finish(hc, r, data, len, data_in, cc);
    }
    loop {
        match next_event_at(hc.dma, hc.mmio, hc.ir0, ev_idx, ev_cycle, POLL_GRANULARITY) {
            Some((TRB_TRANSFER_EVENT, cc, sid, _, 1, _)) if sid == r.slot => return finish(hc, r, data, len, data_in, cc),
            // The bulk IN completing while a control transfer waits: taken here, it is not this answer.
            Some((TRB_TRANSFER_EVENT, cc, sid, _, ep, res)) if sid == r.slot && ep == r.in_dci && r.in_dci != 0 => {
                bulk_done(ctx, r, cc, res);
            }
            Some((TRB_TRANSFER_EVENT, cc, sid, ptr, ep, res)) => {
                eaten.put(sid, ep, cc, res, ptr);
                unrelated += 1;
                if unrelated >= MAX_UNRELATED {
                    return None;
                }
            }
            Some(_) | None => {}
        }
        if deadline.expired() {
            return None;
        }
    }
}

/// An IN transfer's answer copied out of the data page, and the completion code returned.
fn finish(hc: &Hc, r: &Radio, data: &mut [u8], len: usize, data_in: bool, cc: u32) -> Option<u32> {
    if data_in && (cc == 1 || cc == 13) {
        let buf = report_off(r.dev_idx);
        for (i, b) in data[..len].iter_mut().enumerate() {
            *b = hc.dma.slices.read8(buf + i);
        }
    }
    Some(cc)
}

/// After a failed transfer EP0 may be halted (a STALL, a transaction error): clear the ring so no stale
/// TRB can run, repair the endpoint and point it back at the ring's start, and move the cursor there. As
/// the hub path repairs its own EP0. `false` when the repair failed or the bound is spent - the caller
/// then asks for a re-enumeration.
#[allow(clippy::too_many_arguments)]
fn repair(
    ctx: &ServiceContext, hc: &Hc, r: &mut Radio, ev_idx: &mut usize, ev_cycle: &mut u32, cmd_idx: &mut usize,
) -> bool {
    if r.repairs >= MAX_REPAIRS {
        return false;
    }
    r.repairs += 1;
    let ring = ep0_tr_off(r.dev_idx);
    for off in (0..RING_BYTES).step_by(4) {
        hc.dma.slices.write32(ring + off, 0);
    }
    if !reset_endpoint(
        ctx, hc.dma, hc.mmio, hc.dboff, hc.ir0, r.slot, 1, ring, device_ctx_off(r.dev_idx), hc.ctx_size,
        ev_idx, ev_cycle, cmd_idx,
    ) {
        return false;
    }
    r.cur = 0;
    r.pcs = 1;
    // What the repair left, measured: on the Pi 4 (2026-10-06) every transfer after one timed out with
    // the controller's dequeue still at the ring's start.
    ctx.log_fmt(format_args!(
        "xhci: {}'s EP0 repaired ({} this pass) - endpoint state {}, dequeue {:?}", r.what(),
        r.repairs, ep0_state(hc, r), ep0_hw_dequeue(hc.dma, r.dev_idx, hc.ctx_size, EP0_RING_BYTES)));
    true
}

/// EP0's state field (xHCI 6.2.3): 0 disabled, 1 running, 2 halted, 3 stopped, 4 error.
fn ep0_state(hc: &Hc, r: &Radio) -> u32 {
    hc.dma.slices.read32(device_ctx_off(r.dev_idx) + hc.ctx_size) & 0x7
}

/// `OP_CONTROL` / `OP_CONTROL_ONCE`, as `dwc2` answers them: `p` is `[op, setup(8), data out...]`, the
/// reply `[op, status, data in...]` into `out`. `Err(())` asks the caller to contain the dongle (`contain_radio`): the endpoint
/// could not be repaired.
#[allow(clippy::too_many_arguments)]
fn control(
    ctx: &ServiceContext, hc: &Hc, r: &mut Radio, p: &[u8], tries: u32, out: &mut [u8],
    ev_idx: &mut usize, ev_cycle: &mut u32, cmd_idx: &mut usize, eaten: &mut EvMail,
) -> Result<usize, ()> {
    if p.len() < 9 {
        out[1] = usbfn::ST_BAD_REQUEST;
        return Ok(2);
    }
    let mut setup = [0u8; 8];
    setup.copy_from_slice(&p[1..9]);
    let len = u16::from_le_bytes([setup[6], setup[7]]) as usize;
    let data_in = setup[0] & 0x80 != 0;
    if len > usbfn::CONTROL_MAX || (!data_in && p.len() < 9 + len) {
        out[1] = usbfn::ST_BAD_REQUEST;
        return Ok(2);
    }
    let mut buf = [0u8; usbfn::CONTROL_MAX];
    if !data_in {
        buf[..len].copy_from_slice(&p[9..9 + len]);
    }
    // MEASURED once per binding: where the CONTROLLER has consumed this EP0 ring to, against where this
    // file is about to write (`EP0_RUNTIME_START`, which assumes the enumeration's transfers). The dongle
    // sits behind a hub on the Pi 4 and on a root port on the T630, and the two enumerate differently.
    if !r.checked {
        r.checked = true;
        ctx.log_fmt(format_args!(
            "xhci: {}'s EP0 - the controller's dequeue {:?} (offset, cycle), this host's cursor {:#x} pcs={}", r.what(),
            ep0_hw_dequeue(hc.dma, r.dev_idx, hc.ctx_size, EP0_RING_BYTES), r.cur, r.pcs));
    }
    for _ in 0..tries {
        let at = r.cur;
        let got = control_once(ctx, hc, r, &setup, &mut buf, len, data_in, ev_idx, ev_cycle, eaten);
        // MEASURED, not guessed: on the Pi 4 (2026-10-06) the first transfer after U1's reads left EP0 in
        // the Error state, which the T630 never showed. The completion code, the request and where on the
        // ring its TD sat say whether the controller rejected a TRB or the device refused the request.
        // The first few per pass only (`repairs` is per pass).
        if !matches!(got, Some(1) | Some(13)) && r.repairs < 4 {
            ctx.log_fmt(format_args!(
                "xhci: {}'s control transfer failed - cc={} (0 = no event within {} ms), setup={:02x?}, {} {} byte(s), TD at ring offset {:#x} pcs={}; the controller stopped at {:?} (offset, cycle), endpoint state {} (1 running, 2 halted, 3 stopped, 4 error)", r.what(),
                got.unwrap_or(0), CONTROL_MS, setup, if data_in { "IN" } else { "OUT" }, len, at, r.pcs,
                ep0_hw_dequeue(hc.dma, r.dev_idx, hc.ctx_size, EP0_RING_BYTES), ep0_state(hc, r)));
        }
        match got {
            Some(1) | Some(13) => {
                out[1] = usbfn::ST_OK;
                if data_in {
                    out[2..2 + len].copy_from_slice(&buf[..len]);
                    return Ok(2 + len);
                }
                return Ok(2);
            }
            // Failed or unanswered: EP0 may be halted, and the next transfer would never run.
            _ => {
                if !repair(ctx, hc, r, ev_idx, ev_cycle, cmd_idx) {
                    ctx.log_fmt(format_args!(
                        "xhci: {} on port {} (slot {}) failed a control transfer and its EP0 could not be repaired ({} repairs this pass)", r.what(),
                        r.port, r.slot, r.repairs));
                    out[1] = usbfn::ST_FAILED;
                    return Err(());
                }
            }
        }
    }
    out[1] = usbfn::ST_FAILED;
    Ok(2)
}

/// What serving one message came to.
pub enum Served {
    /// Not a radio request; the caller's other servers look at it.
    NotOurs,
    /// Answered (or, for `OP_SYNC`, deliberately not).
    Done,
    /// Answered `ST_FAILED`, and the dongle's EP0 could not be repaired: the caller contains it to its port
    /// (`contain_radio`), leaving every other device as it is. The name is older than that.
    Reenumerate,
}

/// Serve `msg` if it is a radio request (`usbfn::OP_INFO` to `OP_SYNC`), for the bound `radio` or none.
/// `disk_bound` is only for the supervisor's `usbdev::ASK`, answered with both of this host's reports.
#[allow(clippy::too_many_arguments)]
pub fn serve(
    ctx: &ServiceContext, hc: &Hc, radio: Option<&mut Radio>, msg: &Message,
    ev_idx: &mut usize, ev_cycle: &mut u32, cmd_idx: &mut usize, eaten: &mut EvMail, disk_bound: bool,
) -> Served {
    let p = msg.payload_bytes();
    // The supervisor asking for this host's device reports again (`usbdev::ASK`): no reply capability, by
    // design - the answer is the reports themselves.
    if p == [usbdev::ASK] {
        report_device(ctx, radio.as_deref());
        report_storage(ctx, disk_bound);
        return Served::Done;
    }
    let op = p.first().copied().unwrap_or(0);
    if !usbfn::is_request(op) {
        return Served::NotOurs;
    }
    let Some(reply) = gs::ipc::take_sent_cap(ctx) else { return Served::Done };
    let mut radio = radio;
    if let Some(r) = radio.as_deref_mut() {
        filed(ctx, r, eaten);
        r.last_req = Some(wait::Since::now(ctx));
    }
    // `OP_SYNC`: never answered (`usbfn::OP_SYNC`) - the reply capability given back, the named notice
    // owed, and sent again by `service` once the driver is quiet, as `dwc2` does. Both of this host's
    // notices can be taken in place of an answer: `NOTE_RADIO` since U2a, `NOTE_BULK_IN` since U2b. A
    // dropped `NOTE_BULK_IN` would stop receive for good - nothing is armed until the held transfer is
    // collected - and every `wifi-usb` the supervisor starts on demand has no reply mailbox, so this is
    // the path it takes. Told at once, the notice would land in the driver's next call and be taken as an
    // answer again. With no radio bound, a binding notice is told at once: every request is answered
    // `ST_NO_DEVICE` from here, so the driver is not mid-sequence for long.
    if op == usbfn::OP_SYNC {
        gs::cap::remove(ctx, reply);
        let note = p.get(1).copied();
        match (note, radio) {
            (Some(usbfn::NOTE_BULK_IN), Some(r)) => {
                r.sync_bulk = true;
                note_sync(ctx, r, "NOTE_BULK_IN");
            }
            (Some(usbfn::NOTE_RADIO), Some(r)) => {
                r.sync_radio = true;
                note_sync(ctx, r, "NOTE_RADIO");
            }
            (Some(usbfn::NOTE_RADIO), None) => {
                let _ = notify_driver(ctx);
            }
            _ => {}
        }
        return Served::Done;
    }
    if op == usbfn::OP_BULK_IN {
        let mut out = [0u8; 2 + usbfn::BULK_IN_MAX];
        out[0] = op;
        let n = match radio.as_deref_mut() {
            None => {
                out[1] = usbfn::ST_NO_DEVICE;
                2
            }
            Some(r) => bulk_in_request(ctx, hc, r, &mut out, ev_idx, ev_cycle, cmd_idx, eaten),
        };
        let _ = gs::ipc::reply(ctx, reply, &Message::from_bytes(&out[..n]));
        return Served::Done;
    }
    let mut out = [0u8; 2 + usbfn::CONTROL_MAX];
    out[0] = op;
    let mut verdict = Served::Done;
    let n = match (op, radio) {
        (_, None) => {
            out[1] = usbfn::ST_NO_DEVICE;
            2
        }
        (usbfn::OP_INFO, Some(r)) => {
            out[1] = usbfn::ST_OK;
            out[2..4].copy_from_slice(&r.vid().to_le_bytes());
            out[4..6].copy_from_slice(&r.pid().to_le_bytes());
            out[usbfn::INFO_GEN_AT..usbfn::INFO_GEN_AT + 4].copy_from_slice(&r.gen.to_le_bytes());
            // Where the dongle is, for `wifi hardware usb` (`usbfn::OP_INFO`'s optional part). An endpoint's
            // address follows from its DCI: IN is odd, `0x80 | dci / 2`; OUT is even, `dci / 2`.
            let w = usbfn::INFO_WHERE_AT;
            out[w] = r.port as u8;
            out[w + 1] = r.hub_port as u8;
            out[w + 2] = r.slot as u8;
            out[w + 3] = if r.in_dci != 0 { 0x80 | (r.in_dci / 2) as u8 } else { 0 };
            out[w + 4..w + 6].copy_from_slice(&r.in_mps.to_le_bytes());
            out[w + 6] = r.n_out as u8;
            for i in 0..r.n_out {
                out[w + 7 + i] = (r.out_dci[i] / 2) as u8;
            }
            w + 7 + r.n_out
        }
        (usbfn::OP_CONTROL, Some(r)) | (usbfn::OP_CONTROL_ONCE, Some(r)) => {
            let tries = if op == usbfn::OP_CONTROL { CONTROL_TRIES } else { 1 };
            match control(ctx, hc, r, p, tries, &mut out, ev_idx, ev_cycle, cmd_idx, eaten) {
                Ok(n) => n,
                Err(()) => {
                    verdict = Served::Reenumerate;
                    2
                }
            }
        }
        (usbfn::OP_BULK_OUT, Some(r)) => {
            out[1] = bulk_out(ctx, hc, r, p, ev_idx, ev_cycle, cmd_idx, eaten);
            2
        }
        (_, Some(_)) => {
            out[1] = usbfn::ST_FAILED;
            2
        }
    };
    let _ = gs::ipc::reply(ctx, reply, &Message::from_bytes(&out[..n]));
    verdict
}

/// A radio request that arrived where no radio can be bound - the driver's idle paths, with nothing
/// enumerated: answered `ST_NO_DEVICE` rather than dropped, so `wifi-usb` hears "no dongle" at once instead
/// of waiting out its deadline on a host that will never answer. `true` when `msg` was one.
///
/// A BLOCK request there is answered too, `STATUS_NO_DISK`, as `dwc2` answers it with no disk bound. It was
/// dropped with its reply capability never taken, and the kernel queues a received capability until it is: a few
/// dropped requests and the queue was full of dead callers' capabilities, so the next request's was refused, and
/// the one taken for it was an old caller's - its answer went to a `block-driver` that had been restarted, and the
/// live one waited out its deadline (QEMU, a stick unplugged and plugged back, 2026-12-06).
pub fn answer_absent(ctx: &ServiceContext, msg: &Message) -> bool {
    let p = msg.payload_bytes();
    // The drains this serves run only where nothing is bound, so "not attached" is the truth there - for the
    // disk too.
    if p == [usbdev::ASK] {
        report_device(ctx, None);
        report_storage(ctx, false);
        return true;
    }
    let op = p.first().copied().unwrap_or(0);
    if crate::msc::is_block_op(op) {
        if let Some(reply) = gs::ipc::take_sent_cap(ctx) {
            let _ = gs::ipc::reply(ctx, reply, &Message::from_bytes(&[crate::msc::STATUS_NO_DISK]));
        }
        return true;
    }
    if !usbfn::is_request(op) {
        return false;
    }
    if let Some(reply) = gs::ipc::take_sent_cap(ctx) {
        if op == usbfn::OP_SYNC {
            gs::cap::remove(ctx, reply);
        } else {
            let _ = gs::ipc::reply(ctx, reply, &Message::from_bytes(&[op, usbfn::ST_NO_DEVICE]));
        }
    }
    true
}

/// The radio's driver, the one service this host tells about the radio.
const DRIVER: &str = "wifi-usb";

/// Tell `wifi-usb` the radio's binding changed (`usbfn::NOTE_RADIO`): `try_send`, never blocking on a driver
/// that is behind, reacquired by name once if the cap is stale - either may be spawned or respawned after the other.
/// Quiet when it cannot be delivered: on a board where `wifi-usb` is not built there is nobody to tell, and
/// where it is, its own `OP_INFO` at start covers a notice it missed. `true` when it was delivered.
pub fn notify_driver(ctx: &ServiceContext) -> bool {
    let msg = Message::from_bytes(&[usbfn::NOTE_RADIO]);
    gs::ipc::try_send(ctx, DRIVER, &msg).is_ok()
        || (gs::cap::reacquire(ctx, DRIVER) && gs::ipc::try_send(ctx, DRIVER, &msg).is_ok())
}

/// An `OP_SYNC` counted, and the first few said: the driver took this notice in place of an answer.
fn note_sync(ctx: &ServiceContext, r: &mut Radio, which: &str) {
    r.syncs = r.syncs.wrapping_add(1);
    if r.syncs <= 3 {
        ctx.log_fmt(format_args!(
            "xhci: wifi-usb took {} in place of an answer (OP_SYNC, {} so far) - sent again once it is quiet",
            which, r.syncs));
    }
}

/// How long the driver must have asked nothing before a notice it named in an `OP_SYNC` is sent again -
/// `dwc2`'s figure (`DRIVER_QUIET_MS`): long enough that it is back in its serve loop rather than
/// mid-sequence, short enough that a held receive is not kept waiting.
const DRIVER_QUIET_MS: u64 = 5;

/// The radio's binding changed, or this host's first pass ended: told to the driver (`notify_driver`) and
/// reported to the supervisor (`report_device`), which starts the driver when the dongle is attached and
/// stops it when it is not (`docs/usb-device-drivers.md`) - what `dwc2` does on the Pi 2.
pub fn announce(ctx: &ServiceContext, radio: Option<&Radio>) {
    let _ = notify_driver(ctx);
    report_device(ctx, radio);
}

/// This host's report on the dongle - or the vendor-specific device bound in its place (`binds`) - to the
/// supervisor (`usbdev`): its whole state, not a change, so an
/// `ASK` is answered by sending it again. `try_send`, reacquired by name once - the supervisor is
/// restartable (6.2) - and never waited on (8.9). Loud when a dongle's report cannot be delivered: it then
/// has no driver and nothing else will say so. Quiet when "nothing attached" cannot be: that is every boot
/// on an image that does not embed the dongle's driver, where this host is given no supervisor peer and
/// there is nothing to start (none today: every image with `xhci` embeds `wifi-usb` since section 27 of
/// `docs/wifi-usb.md`).
pub fn report_device(ctx: &ServiceContext, radio: Option<&Radio>) {
    let r = match radio {
        Some(r) => usbdev::Report { present: true, gen: r.gen, vid: r.vid(), pid: r.pid(), host: usbdev::HOST_XHCI },
        None => usbdev::Report { present: false, gen: 0, vid: 0, pid: 0, host: usbdev::HOST_XHCI },
    };
    let msg = Message::from_bytes(&usbdev::encode(&r));
    let sent = gs::ipc::try_send(ctx, SUPERVISOR, &msg).is_ok()
        || (gs::cap::reacquire(ctx, SUPERVISOR) && gs::ipc::try_send(ctx, SUPERVISOR, &msg).is_ok());
    if !sent && r.present {
        ctx.log("xhci: could not report the WiFi dongle to the supervisor - its driver will not be started until the next report");
    }
}

/// This host's report on the USB DISK, to the supervisor (`usbdev::STORAGE`): whether one is bound, its whole state
/// rather than a change. The supervisor grants `block-driver` this host as a peer while it is (`docs/driver-library.md`,
/// "`block-driver`'s USB host from the device report"). Sent at the end of a pass whose disk state differs from the
/// last one said, and again when the supervisor asks. `try_send`, reacquired by name once, never waited on (8.9);
/// loud when a disk's report cannot be delivered, because `block-driver` is then not given it.
pub fn report_storage(ctx: &ServiceContext, present: bool) -> bool {
    let msg = Message::from_bytes(&usbdev::encode_storage(present, usbdev::HOST_XHCI));
    let sent = gs::ipc::try_send(ctx, SUPERVISOR, &msg).is_ok()
        || (gs::cap::reacquire(ctx, SUPERVISOR) && gs::ipc::try_send(ctx, SUPERVISOR, &msg).is_ok());
    if !sent && present {
        ctx.log("xhci: could not report the USB disk to the supervisor - block-driver is not given it until the next report");
    }
    sent
}

/// Every device on this host's sockets, to the supervisor, for `hardware usb` (`devlist`). As the reports above, but
/// what is lost with it is only what the shell shows.
pub fn report_list(ctx: &ServiceContext, list: &devlist::List) {
    let mut b = [0u8; devlist::LEN_MAX];
    let n = list.encode(usbdev::HOST_XHCI, &mut b);
    let msg = Message::from_bytes(&b[..n]);
    let sent = gs::ipc::try_send(ctx, SUPERVISOR, &msg).is_ok()
        || (gs::cap::reacquire(ctx, SUPERVISOR) && gs::ipc::try_send(ctx, SUPERVISOR, &msg).is_ok());
    if !sent {
        ctx.log("xhci: could not send the supervisor the list of USB devices - `hardware usb` shows the last one until the next");
    }
}

/// Where the reports go: the supervisor decides which driver a device gets.
const SUPERVISOR: &str = "supervisor";

/// `OP_BULK_IN`, as `dwc2` answers it: the held transfer if there is one, then the IN armed again; nothing
/// held is `ST_OK` with no data. A transfer that failed is repaired here (Reset Endpoint and Set TR
/// Dequeue to the ring's start, as EP0's repair), bounded per pass. Returns the reply's length.
#[allow(clippy::too_many_arguments)]
fn bulk_in_request(
    ctx: &ServiceContext, hc: &Hc, r: &mut Radio, out: &mut [u8],
    ev_idx: &mut usize, ev_cycle: &mut u32, cmd_idx: &mut usize, eaten: &mut EvMail,
) -> usize {
    if r.in_dci == 0 {
        out[1] = usbfn::ST_FAILED;
        return 2;
    }
    if r.rx.failed.is_some() {
        // What was held before the failure is still good, and goes first when the repair is refused.
        if repair_in(ctx, hc, r, ev_idx, ev_cycle, cmd_idx, eaten) {
            r.rx.failed = None;
        } else if r.rx.held == 0 {
            out[1] = usbfn::ST_FAILED;
            return 2;
        }
    }
    let mut n = 2;
    if r.rx.held > 0 {
        let slot = r.rx.head;
        let len = r.rx.len[slot];
        copy_out(&hc.dma.radio_rx, slot * RX_SLOT, &mut out[2..2 + len]);
        n = 2 + len;
        r.rx.head = (slot + 1) % RX_SLOTS;
        r.rx.held -= 1;
    }
    r.note_owed &= r.rx.waiting();
    if r.rx.failed.is_none() {
        let before = r.rx.armed;
        while r.rx.held + r.rx.armed < RX_SLOTS {
            arm(hc, r);
        }
        if r.rx.armed != before {
            hc.mmio.write32(hc.dboff + r.slot as usize * 4, r.in_dci);
        }
    }
    out[1] = usbfn::ST_OK;
    n
}

/// `out.len()` bytes from `at` in `p`, eight at a time: a frame a byte at a time is 1,500 separate reads.
fn copy_out(p: &Part, at: usize, out: &mut [u8]) {
    let mut o = at;
    let mut words = out.chunks_exact_mut(8);
    for w in &mut words {
        w.copy_from_slice(&p.read64(o).to_le_bytes());
        o += 8;
    }
    for (i, b) in words.into_remainder().iter_mut().enumerate() {
        *b = p.read8(o + i);
    }
}

/// `data` to the start of `p`, eight bytes at a time.
fn copy_in(p: &Part, data: &[u8]) {
    let mut o = 0;
    let words = data.chunks_exact(8);
    let rest = words.remainder();
    for w in words {
        p.write64(o, u64::from_le_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]));
        o += 8;
    }
    for (i, &b) in rest.iter().enumerate() {
        p.write8(o + i, b);
    }
}

/// Queue one bulk IN transfer of `usbfn::BULK_IN_MAX` bytes (a multiple of the packet size, so the device
/// never sends more than fits) into the ring's next free slot; the caller rings the doorbell once for all it queued. Interrupt On Completion and On Short
/// Packet, so a transfer shorter than the buffer - every frame - completes at once. The Link is written
/// eagerly, as EP0's is (the VL805, `control_once`).
fn arm(hc: &Hc, r: &mut Radio) {
    let ring = report_off(r.dev_idx) + IN_RING_AT;
    let slot = (r.rx.head + r.rx.held + r.rx.armed) % RX_SLOTS;
    let bp = hc.dma.radio_rx.phys_at(slot * RX_SLOT);
    let t = ring + r.in_cur;
    hc.dma.slices.write32(t, bp as u32);
    hc.dma.slices.write32(t + 4, (bp >> 32) as u32);
    hc.dma.slices.write32(t + 8, usbfn::BULK_IN_MAX as u32);
    hc.dma.slices.write32(t + 12, r.in_pcs | (1 << 2) | (1 << 5) | (TRB_NORMAL << 10));
    r.in_cur += TRB_SIZE;
    if r.in_cur + 2 * TRB_SIZE > IN_RING_BYTES {
        let base = hc.dma.slices.phys_at(ring);
        hc.dma.slices.write32(ring + r.in_cur, base as u32);
        hc.dma.slices.write32(ring + r.in_cur + 4, (base >> 32) as u32);
        hc.dma.slices.write32(ring + r.in_cur + 8, 0);
        hc.dma.slices.write32(ring + r.in_cur + 12, (TRB_LINK << 10) | (1 << 1) | r.in_pcs);
        r.in_cur = 0;
        r.in_pcs ^= 1;
    }
    r.rx.armed += 1;
}

/// The IN completions another consumer of the event ring filed for the dongle, oldest first. Before any newer one is
/// taken straight from the ring: the slots are in completion order.
pub fn filed(ctx: &ServiceContext, r: &mut Radio, eaten: &mut EvMail) {
    while let Some((cc, res)) = eaten.take_radio() {
        bulk_done(ctx, r, cc, res);
    }
}

/// The bulk IN's completion, from whichever consumer dequeued it: a transfer held and `wifi-usb` told,
/// or a failure kept for the next ask to repair. A completion with nothing armed is stray and ignored.
pub fn bulk_done(ctx: &ServiceContext, r: &mut Radio, cc: u32, res: u32) {
    if r.rx.armed == 0 {
        return;
    }
    if cc == 1 || cc == 13 {
        let len = usbfn::BULK_IN_MAX.saturating_sub(res as usize);
        r.rx.len[(r.rx.head + r.rx.held) % RX_SLOTS] = len;
        r.rx.held += 1;
        r.rx.armed -= 1;
        r.rx_frames = r.rx_frames.wrapping_add(1);
        if r.rx_frames == 1 {
            ctx.log_fmt(format_args!("xhci: {}'s first bulk IN transfer - {} bytes (U2b)", r.what(), len));
        }
        r.note_owed = !tell_bulk(ctx, &mut r.driver_gone);
    } else {
        r.rx.failed = Some(cc);
        r.rx.armed = 0;
        r.rx_failed = r.rx_failed.wrapping_add(1);
        if r.rx_failed <= 3 || r.rx_failed.is_power_of_two() {
            ctx.log_fmt(format_args!(
                "xhci: {}'s bulk IN transfer failed - cc={} ({} so far); repaired on the next ask", r.what(),
                cc, r.rx_failed));
        }
        // Told as a held transfer would be, so the driver asks - and the ask is what repairs it.
        r.note_owed = !tell_bulk(ctx, &mut r.driver_gone);
    }
}

/// Once a pass: the notices named in an `OP_SYNC`, again, once the driver is between requests; then a
/// `NOTE_BULK_IN` the driver's queue refused (or that a sync left owed), sent again while a transfer is
/// still held or failed. A full ring arms nothing until a transfer is collected, so a notice lost for good would stop
/// receive for good.
pub fn service(ctx: &ServiceContext, r: &mut Radio) {
    if (r.sync_bulk || r.sync_radio)
        && r.last_req.as_ref().map_or(true, |t| t.passed(ctx, Budget::ms(DRIVER_QUIET_MS)))
    {
        if r.sync_radio {
            r.sync_radio = !notify_driver(ctx);
        }
        if r.sync_bulk {
            r.sync_bulk = false;
            r.note_owed = true;
        }
    }
    if r.note_owed && r.rx.waiting() {
        r.note_owed = !tell_bulk(ctx, &mut r.driver_gone);
    }
}

/// `NOTE_BULK_IN` to the driver: `try_send`, and reacquired by name once if the cap is stale. A name that does not
/// resolve marks the driver gone (`Radio::driver_gone`), and while it is gone the name is looked up and nothing sent.
fn tell_bulk(ctx: &ServiceContext, gone: &mut bool) -> bool {
    let msg = Message::from_bytes(&[usbfn::NOTE_BULK_IN]);
    if *gone {
        if !gs::cap::reacquire(ctx, DRIVER) {
            return false;
        }
        *gone = false;
        return gs::ipc::try_send(ctx, DRIVER, &msg).is_ok();
    }
    if gs::ipc::try_send(ctx, DRIVER, &msg).is_ok() {
        return true;
    }
    if gs::cap::reacquire(ctx, DRIVER) {
        return gs::ipc::try_send(ctx, DRIVER, &msg).is_ok();
    }
    *gone = true;
    false
}

/// The bulk IN after a failed transfer: its ring cleared and the endpoint reset to the ring's start
/// (`reset_endpoint`: Reset Endpoint from Halted, then Set TR Dequeue), bounded ([`Repairs`]).
fn repair_in(
    ctx: &ServiceContext, hc: &Hc, r: &mut Radio, ev_idx: &mut usize, ev_cycle: &mut u32, cmd_idx: &mut usize,
    eaten: &mut EvMail,
) -> bool {
    if !r.in_repairs.allow(ctx, "bulk IN", *cmd_idx) {
        return false;
    }
    let ring = report_off(r.dev_idx) + IN_RING_AT;
    for off in (0..IN_RING_BYTES).step_by(4) {
        hc.dma.slices.write32(ring + off, 0);
    }
    let halted = ep_halted(hc, r, r.in_dci);
    if !reset_endpoint(
        ctx, hc.dma, hc.mmio, hc.dboff, hc.ir0, r.slot, r.in_dci, ring, device_ctx_off(r.dev_idx), hc.ctx_size,
        ev_idx, ev_cycle, cmd_idx,
    ) {
        return false;
    }
    r.in_cur = 0;
    r.in_pcs = 1;
    if halted {
        clear_halt(ctx, hc, r, r.in_dci, ev_idx, ev_cycle, eaten);
    }
    true
}

/// Is the controller's endpoint Halted (xHCI 6.2.3), the one state `reset_endpoint` leaves by Reset Endpoint?
fn ep_halted(hc: &Hc, r: &Radio, dci: u32) -> bool {
    hc.dma.slices.read32(device_ctx_off(r.dev_idx) + dci as usize * hc.ctx_size) & 0x7 == 2
}

/// `CLEAR_FEATURE(ENDPOINT_HALT)` for `dci`, after a Reset Endpoint: that command starts the CONTROLLER's data toggle
/// again at DATA0, and this is what starts the dongle's (USB 2.0 9.4.5). Without it the two could disagree, and on the
/// VisionFive (2026-12-27) they did, after a driver killed while frames were arriving: the next transfer failed, was
/// repaired back into the same disagreement, and so on, with a frame getting through now and then.
fn clear_halt(
    ctx: &ServiceContext, hc: &Hc, r: &mut Radio, dci: u32, ev_idx: &mut usize, ev_cycle: &mut u32, eaten: &mut EvMail,
) {
    let ep = (dci / 2) as u8 | if dci & 1 != 0 { 0x80 } else { 0 };
    let cc = control_once(ctx, hc, r, &[0x02, 0x01, 0, 0, ep, 0, 0, 0], &mut [], 0, false, ev_idx, ev_cycle, eaten);
    if cc != Some(1) {
        ctx.log_fmt(format_args!(
            "xhci: {} did not take the clear of endpoint {:#04x} (cc={}, 0 = no answer) - its next transfer may fail again",
            r.what(), ep, cc.unwrap_or(0)));
    }
}

/// `OP_BULK_OUT`: `p` is `[op, out, transfer...]`, `out` the OUT endpoint's position in the configuration
/// descriptor. The frame is staged in the data buffer (`Parts::data_buf`), one Normal TRB queued on that endpoint's ring (the
/// Link written eagerly), and its completion waited for, up to `OUT_MS` - one frame at a time, as `dwc2`
/// sends. A failed or unanswered transfer leaves the endpoint repaired (its ring cleared, the endpoint
/// reset to the ring's start) before the status goes back, so the next frame starts clean; a TD that never
/// completed must not be left queued ahead of it. A status byte.
#[allow(clippy::too_many_arguments)]
fn bulk_out(
    ctx: &ServiceContext, hc: &Hc, r: &mut Radio, p: &[u8],
    ev_idx: &mut usize, ev_cycle: &mut u32, cmd_idx: &mut usize, eaten: &mut EvMail,
) -> u8 {
    let idx = p.get(1).copied().unwrap_or(u8::MAX) as usize;
    let data = p.get(2..).unwrap_or(&[]);
    if idx >= r.n_out || data.is_empty() || data.len() > OUT_FRAME_MAX {
        return usbfn::ST_BAD_REQUEST;
    }
    copy_in(&hc.dma.data_buf, data);
    let dci = r.out_dci[idx];
    let ring = report_off(r.dev_idx) + out_ring_at(idx);
    let bp = hc.dma.data_buf.phys();
    let t = ring + r.out_cur[idx];
    hc.dma.slices.write32(t, bp as u32);
    hc.dma.slices.write32(t + 4, (bp >> 32) as u32);
    hc.dma.slices.write32(t + 8, data.len() as u32);
    hc.dma.slices.write32(t + 12, r.out_pcs[idx] | (1 << 5) | (TRB_NORMAL << 10));
    r.out_cur[idx] += TRB_SIZE;
    if r.out_cur[idx] + 2 * TRB_SIZE > OUT_RING_BYTES {
        let base = hc.dma.slices.phys_at(ring);
        let l = ring + r.out_cur[idx];
        hc.dma.slices.write32(l, base as u32);
        hc.dma.slices.write32(l + 4, (base >> 32) as u32);
        hc.dma.slices.write32(l + 8, 0);
        hc.dma.slices.write32(l + 12, (TRB_LINK << 10) | (1 << 1) | r.out_pcs[idx]);
        r.out_cur[idx] = 0;
        r.out_pcs[idx] ^= 1;
    }
    hc.mmio.write32(hc.dboff + r.slot as usize * 4, dci);

    let mut deadline = wait::Deadline::start(ctx, Budget::ms(OUT_MS));
    let mut unrelated = 0u32;
    let cc = loop {
        match next_event_at(hc.dma, hc.mmio, hc.ir0, ev_idx, ev_cycle, POLL_GRANULARITY) {
            Some((TRB_TRANSFER_EVENT, cc, sid, _, ep, _)) if sid == r.slot && ep == dci => break Some(cc),
            Some((TRB_TRANSFER_EVENT, cc, sid, _, ep, res)) if sid == r.slot && ep == r.in_dci && r.in_dci != 0 => {
                bulk_done(ctx, r, cc, res);
            }
            Some((TRB_TRANSFER_EVENT, cc, sid, ptr, ep, res)) => {
                eaten.put(sid, ep, cc, res, ptr);
                unrelated += 1;
                if unrelated >= MAX_UNRELATED {
                    break None;
                }
            }
            Some(_) | None => {}
        }
        if deadline.expired() {
            break None;
        }
    };
    if cc == Some(1) {
        r.tx_frames = r.tx_frames.wrapping_add(1);
        if r.tx_frames == 1 {
            ctx.log_fmt(format_args!("xhci: {}'s first bulk OUT transfer - {} bytes (U2c)", r.what(), data.len()));
        }
        return usbfn::ST_OK;
    }
    r.tx_failed = r.tx_failed.wrapping_add(1);
    if r.tx_failed <= 3 || r.tx_failed.is_power_of_two() {
        ctx.log_fmt(format_args!(
            "xhci: {}'s bulk OUT {} failed - cc={} (0 = no completion within {} ms), {} byte(s); endpoint state {} ({} so far)", r.what(),
            idx, cc.unwrap_or(0), OUT_MS, data.len(),
            hc.dma.slices.read32(device_ctx_off(r.dev_idx) + dci as usize * hc.ctx_size) & 0x7, r.tx_failed));
    }
    if !repair_out(ctx, hc, r, idx, ev_idx, ev_cycle, cmd_idx, eaten) && r.tx_failed <= 3 {
        ctx.log_fmt(format_args!("xhci: {}'s bulk OUT could not be repaired - the next frame may not go out", r.what()));
    }
    usbfn::ST_FAILED
}

/// A bulk OUT after a failed or unanswered frame: its ring cleared and the endpoint reset to the ring's
/// start (`reset_endpoint` stops a running endpoint first), bounded ([`Repairs`]).
fn repair_out(
    ctx: &ServiceContext, hc: &Hc, r: &mut Radio, idx: usize, ev_idx: &mut usize, ev_cycle: &mut u32,
    cmd_idx: &mut usize, eaten: &mut EvMail,
) -> bool {
    if !r.out_repairs.allow(ctx, "bulk OUT", *cmd_idx) {
        return false;
    }
    let ring = report_off(r.dev_idx) + out_ring_at(idx);
    for off in (0..OUT_RING_BYTES).step_by(4) {
        hc.dma.slices.write32(ring + off, 0);
    }
    let halted = ep_halted(hc, r, r.out_dci[idx]);
    if !reset_endpoint(
        ctx, hc.dma, hc.mmio, hc.dboff, hc.ir0, r.slot, r.out_dci[idx], ring, device_ctx_off(r.dev_idx),
        hc.ctx_size, ev_idx, ev_cycle, cmd_idx,
    ) {
        return false;
    }
    r.out_cur[idx] = 0;
    r.out_pcs[idx] = 1;
    if halted {
        clear_halt(ctx, hc, r, r.out_dci[idx], ev_idx, ev_cycle, eaten);
    }
    true
}
