// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! `xhci` - USB host-controller driver (§12). Multi-HID: enumerates EVERY
//! connected port and binds up to `MAX_HID` boot-protocol HID devices (a
//! keyboard AND a mouse) on the SAME controller at once, then polls all of them
//! from one loop, demultiplexing transfer events by slot id. All hardware access
//! is through `gs::driver`'s `Registers` and the arena's named parts (`Parts`, §18); no `unsafe` here.

#![no_std]
#![no_main]

use godspeed as gs;
use godspeed::driver::delay;
use godspeed::driver::irq::{Irq, Woke};
use godspeed::driver::wait::{self, Budget};
use godspeed::driver::{Arena, Part, Registers};
use godspeed_usb::sockets;
use gs::ServiceContext;

/// USB mass storage (Bulk-Only Transport + SCSI). Split out because it is a self-contained protocol
/// on top of the bulk endpoints this file configures - and because it is the capability whose absence
/// kept a USB stack in the kernel.
mod msc;
/// The USB WiFi dongle, bound by VID:PID and served to `wifi-usb` (U2, `docs/wifi-usb.md` 7 for the design, 25 for U2a).
mod radio;

/// Shadow topology model - observation only, see docs/xhci-topology.md.
mod topo;

// Capability registers (BAR + 0).
const CAP_CAPLEN_VERSION: usize = 0x00;
const CAP_HCSPARAMS1: usize = 0x04;
const CAP_HCSPARAMS2: usize = 0x08;
const CAP_HCCPARAMS1: usize = 0x10;
const CAP_DBOFF: usize = 0x14;
const CAP_RTSOFF: usize = 0x18;

// Operational registers (BAR + CAPLENGTH).
const OP_USBCMD: usize = 0x00;
const OP_USBSTS: usize = 0x04;
const OP_CRCR: usize = 0x18;
const OP_DCBAAP: usize = 0x30;
const OP_CONFIG: usize = 0x38;
const OP_PORTSC_BASE: usize = 0x400; // PORTSC[n] = base + n*0x10

const CMD_RS: u32 = 1 << 0;
// Interrupter enable (P2, interrupt-driven USB §12). The kernel programmed the controller's
// MSI/MSI-X to deliver to the vector it allocated at spawn (it was a fixed 0x28 once); these turn the
// controller's interrupt generation on.
const CMD_INTE: u32 = 1 << 2; // USBCMD: global interrupter enable
const IMAN_IE: u32 = 1 << 1; // Interrupter 0 Management: Interrupt Enable
const IMAN_IP: u32 = 1 << 0; // Interrupter 0 Management: Interrupt Pending (write 1 to clear)
const CMD_HCRST: u32 = 1 << 1;
const STS_HCH: u32 = 1 << 0; // USBSTS: Host Controller Halted
const STS_HSE: u32 = 1 << 2; // USBSTS: Host System Error (a DMA/system error halted the HC)
const STS_CNR: u32 = 1 << 11;
const STS_HCE: u32 = 1 << 12; // USBSTS: Host Controller Error (internal fatal error)
/// USBSTS bits that mean the controller has stopped executing and only a reset recovers it. A
/// command that leaves any of these set has WEDGED the HC - and a halted HC also stops an
/// already-bound keyboard's transfers, so we must re-init rather than limp on (Item 3, Fix 1).
const STS_WEDGED: u32 = STS_HCH | STS_HSE | STS_HCE;

const PORT_CCS: u32 = 1 << 0;
const PORT_PED: u32 = 1 << 1;
const PORT_PR: u32 = 1 << 4;
const PORT_RW1C: u32 = 0x00FE_0000; // change bits 17..23 (write 0 to preserve)
const PORT_PP: u32 = 1 << 9; // PORTSC: Port Power, writable only where HCCPARAMS1.PPC says the ports switch
const HCC1_PPC: u32 = 1 << 3; // HCCPARAMS1: Port Power Control - this controller can switch its ports' power
const CRCR_CA: u32 = 1 << 2; // CRCR: Command Abort
const CRCR_CRR: u32 = 1 << 3; // CRCR: Command Ring Running

/// The DMA arena, laid out by name through `gs::driver::arena` (`docs/driver-library.md` step 3): the
/// controller's own structures up front, then the device slices, the scratchpad and the disk's region,
/// each a part, at the offsets the constants they replaced gave them (the log line `lay_out` prints).
/// An access past a part ends the driver naming it. `Copy`: views of the same bytes.
#[derive(Clone, Copy)]
pub(crate) struct Parts {
    /// The Device Context Base Address Array: entry 0 the scratchpad array, then one per slot.
    pub(crate) dcbaa: Part,
    pub(crate) cmd_ring: Part,
    pub(crate) event_ring: Part,
    /// The Event Ring Segment Table, one 16-byte entry the controller reads once at init.
    pub(crate) erst: Part,
    /// The hub port-status probe's OWN 4-byte landing area. It used to share the data buffer, "unused
    /// by the poll loop, so safe to reuse here", which stopped being true once a probe's completion
    /// could be collected a pass after it was posted: an in-flight probe's data must survive whatever
    /// else runs in between. It sits at the tail of the ERST's page, which the controller never
    /// touches after reading the one entry.
    pub(crate) probe: Part,
    /// Transient: built per device for Address and Configure (`clear_input_ctx`).
    pub(crate) input_ctx: Part,
    /// Transient: control-transfer data during enumeration - and, inside the poll loop, the WiFi
    /// dongle's outgoing frame for the length of one synchronous send (U2c). Only the enumeration
    /// functions touch it otherwise, and a send never overlaps an enumeration: both run on this one
    /// task, each to completion.
    pub(crate) data_buf: Part,
    /// Transient: a configuration descriptor during enumeration.
    pub(crate) config_buf: Part,
    /// `MAX_SLICES` per-device slices of `DEV_STRIDE` (device context, EP0 ring, interrupt ring,
    /// report page), addressed within this part by `device_ctx_off` and its neighbours - so a keyboard
    /// AND a mouse, and a hub's own slice beside each downstream device's, can run at once.
    pub(crate) slices: Part,
    /// The Scratchpad Buffer Array, and the `MAX_SCRATCHPAD` page-aligned buffers it points at.
    pub(crate) sba: Part,
    pub(crate) scratch: Part,
    /// The WiFi dongle's received transfers, one page a slot (`radio::RX_SLOTS`).
    pub(crate) radio_rx: Part,
    /// The disk's own region (`msc`): its two rings, its command page and its data buffer.
    pub(crate) disk: Part,
}

impl Parts {
    /// Every part, as the whole arena was zeroed before.
    fn zero(&self) {
        for p in [&self.dcbaa, &self.cmd_ring, &self.event_ring, &self.erst, &self.probe, &self.input_ctx,
                  &self.data_buf, &self.config_buf, &self.slices, &self.sba, &self.scratch, &self.disk, &self.radio_rx] {
            p.zero();
        }
    }
}

/// Lay the arena out, said once; `None`, said with the part that did not fit, is no arena.
fn lay_out(ctx: &ServiceContext, a: Arena) -> Option<Parts> {
    const PAGE: usize = 0x1000;
    let mut l = a.layout();
    let laid = (|| Ok::<_, godspeed::driver::arena::NoRoom>(Parts {
        dcbaa: l.take("DCBAA", PAGE, PAGE)?,
        cmd_ring: l.take("command ring", PAGE, PAGE)?,
        event_ring: l.take("event ring", PAGE, PAGE)?,
        erst: l.take("ERST", 0xF00, PAGE)?,
        probe: l.take("hub probe", 4, 0x100)?,
        input_ctx: l.take("input context", PAGE, PAGE)?,
        data_buf: l.take("data buffer", PAGE, PAGE)?,
        config_buf: l.take("config buffer", PAGE, PAGE)?,
        slices: l.take("device slices", MAX_SLICES * DEV_STRIDE, PAGE)?,
        sba: l.take("scratchpad array", PAGE, PAGE)?,
        scratch: l.take("scratchpad", MAX_SCRATCHPAD * PAGE, PAGE)?,
        disk: l.take("disk", msc::DISK_REGION_BYTES, PAGE)?,
        radio_rx: l.take("radio receive", radio::RX_SLOTS * radio::RX_SLOT, PAGE)?,
    }))();
    match laid {
        Ok(p) => {
            ctx.log_fmt(format_args!(
                "xhci: arena laid out - DCBAA {:#x}, command ring {:#x}, event ring {:#x}, ERST {:#x}, probe {:#x}, input context {:#x}, data {:#x}, config {:#x}, slices {:#x}, scratchpad array {:#x}, scratchpad {:#x}, disk {:#x}, radio {:#x} ({} of {} bytes)",
                p.dcbaa.offset(), p.cmd_ring.offset(), p.event_ring.offset(), p.erst.offset(), p.probe.offset(),
                p.input_ctx.offset(), p.data_buf.offset(), p.config_buf.offset(), p.slices.offset(),
                p.sba.offset(), p.scratch.offset(), p.disk.offset(), p.radio_rx.offset(), l.used(), l.len()));
            Some(p)
        }
        Err(e) => {
            ctx.log_fmt(format_args!("xhci: {} - idling", e));
            None
        }
    }
}

/// A completion mailbox, one entry per xHCI slot id.
///
/// The event ring has SEVERAL consumers - the poll loop's drain, `msc::await_on_slot` serving disk
/// requests, and `hub_port_status` probing hub ports - and only one of them is the intended owner of
/// any given completion. Before this, a consumer that dequeued someone else's transfer event
/// recorded only a re-arm BIT and threw the completion away. That silently destroyed hub probe
/// answers (the disk path ate them a pass later), which is why USB hot-plug did nothing: the probes
/// never got answers, and a probe with no answer correctly concludes nothing.
///
/// So a consumer that takes an event it does not own now FILES it here, and every waiter checks its
/// own mailbox before touching the ring. Same fix `fs` needed for the same reason (replies matched by
/// arrival order - "run `ls` twice and it is out of step"); `docs/net-tags-design.md` is the same
/// problem one layer up. Full treatment: `docs/xhci-completion-correlation.md`.
///
/// Bounded and flat (§26.6.1): a fixed 32-entry array, no heap, indexed by slot id.
pub(crate) struct EvMail {
    /// Slots whose in-flight TRB was consumed by someone else. The poll loop re-arms these
    /// endpoints - their TRB is spent. This is the original `eaten` bitmap, semantics unchanged.
    pub have: u32,
    /// The completion code that arrived with it, so the slot's real owner can still collect it
    /// instead of waiting out a deadline for an answer that already came and was discarded.
    cc: [u32; 32],
    /// The same completion filed again by ENDPOINT, for a slot that has more than one in flight: the
    /// WiFi dongle's EP0 and its armed bulk INs share a slot (U2b), and a completion for one must never
    /// be collected as the other's: the bulk IN's are kept apart, in `radio`. `have` keeps its meaning for
    /// every other consumer.
    ep0_have: u32,
    ep0_cc: [u32; 32],
    /// The TRB the filed completion retires (the transfer event's pointer), so a waiter with ONE TD
    /// in flight can tell its own completion from a stale one for the same slot (`take_trb`).
    trb: [u64; 32],
    /// The dongle's bulk IN completions, `(completion, residual)`, oldest first: it has up to `radio::RX_SLOTS` in
    /// flight, and one place would keep only the last of those another consumer dequeued.
    radio: [(u32, u32); radio::RX_SLOTS],
    radio_n: usize,
    /// The slot and endpoint those are for; slot 0, which no device has, for none.
    radio_ep: (u32, u32),
}

impl EvMail {
    pub(crate) fn new() -> Self {
        Self {
            have: 0, cc: [0; 32], ep0_have: 0, ep0_cc: [0; 32],
            trb: [0; 32], radio: [(0, 0); radio::RX_SLOTS], radio_n: 0, radio_ep: (0, 0),
        }
    }

    /// File a completion belonging to a consumer other than the one that dequeued it. `ep` is the
    /// transfer event's endpoint ID (DCI), `res` its residual and `trb` the TRB it retires.
    pub(crate) fn put(&mut self, sid: u32, ep: u32, cc: u32, res: u32, trb: u64) {
        if (sid, ep) == self.radio_ep {
            // Never more than are in flight; a stray past that is dropped, as `radio::bulk_done` drops one.
            if let Some(e) = self.radio.get_mut(self.radio_n) {
                *e = (cc, res);
                self.radio_n += 1;
            }
            return;
        }
        if sid < 32 {
            self.have |= 1 << sid;
            self.cc[sid as usize] = cc;
            self.trb[sid as usize] = trb;
            if ep == 1 {
                self.ep0_have |= 1 << sid;
                self.ep0_cc[sid as usize] = cc;
            }
        }
    }

    /// Forget every filed completion but `keep`'s - the start of a pass, for all but the disk (its gather
    /// write in flight finishes across passes).
    pub(crate) fn keep_only(&mut self, keep: Option<u32>) {
        let mask = match keep { Some(s) if s < 32 => 1u32 << s, _ => 0 };
        self.have &= mask;
        self.ep0_have &= mask;
    }

    /// Collect this slot's EP0 completion, if one was filed - never an endpoint's beside it.
    pub(crate) fn take_ep0(&mut self, sid: u32) -> Option<u32> {
        if sid < 32 && self.ep0_have & (1 << sid) != 0 {
            self.ep0_have &= !(1 << sid);
            self.have &= !(1 << sid);
            return Some(self.ep0_cc[sid as usize]);
        }
        None
    }

    /// Whose bulk IN completions `put` keeps in order for [`Self::take_radio`]: the bound dongle's, or none.
    pub(crate) fn follow_radio(&mut self, ep: Option<(u32, u32)>) {
        let ep = ep.unwrap_or((0, 0));
        if ep != self.radio_ep {
            self.radio_ep = ep;
            self.radio_n = 0;
        }
    }

    /// The dongle's oldest filed bulk IN completion: `(completion, residual)`.
    pub(crate) fn take_radio(&mut self) -> Option<(u32, u32)> {
        if self.radio_n == 0 {
            return None;
        }
        let first = self.radio[0];
        self.radio.copy_within(1..self.radio_n, 0);
        self.radio_n -= 1;
        Some(first)
    }

    /// Collect this slot's completion only if it retires `want`, the one TRB its waiter has in flight
    /// (the disk, `msc::await_on_slot`). A filed completion for any other TRB on the slot is stale - a
    /// TD an earlier, abandoned wait left behind - and is dropped here rather than collected, because
    /// collecting it would end THIS stage before the device did its part. `Some(Err(trb))` reports the
    /// stale one so the caller can count it.
    pub(crate) fn take_trb(&mut self, sid: u32, want: u64) -> Option<Result<u32, u64>> {
        if sid < 32 && self.have & (1 << sid) != 0 {
            self.have &= !(1 << sid);
            self.ep0_have &= !(1 << sid);
            let i = sid as usize;
            return Some(if self.trb[i] == want { Ok(self.cc[i]) } else { Err(self.trb[i]) });
        }
        None
    }

    /// Collect this slot's completion if one was filed, clearing it. `None` means nothing is
    /// waiting - which is a different fact from "the transfer failed", and callers must keep them
    /// apart (a missing answer concludes nothing; §26.7).
    pub(crate) fn take(&mut self, sid: u32) -> Option<u32> {
        if sid < 32 && self.have & (1 << sid) != 0 {
            self.have &= !(1 << sid);
            return Some(self.cc[sid as usize]);
        }
        None
    }
}

// Scratchpad: the controller's own runtime DMA workspace. DCBAA[0] points at the
// Scratchpad Buffer Array (SBA) - an array of physical pointers to N page-aligned
// scratchpad buffers, where N = HCSPARAMS2.MaxScratchpadBufs. Real AMD xHCI needs
// 256 of them and malfunctions (devices drop, re-enumerate) without them. The SBA
// and the buffers are parts after the device slices (`Parts`), sized in the arena's
// size: the supervisor's `dma_pages` for `xhci`, which is the only statement of it.
// Hub enumeration needs several slices live at once - the hub's own slice plus each downstream
// device's - so MAX_SLICES is larger than MAX_HID (docs/usb-hub.md). The arena is 344 pages:
// the controller's 7 + 10 slices of 4 (40) + the SBA (1) = 48, then 256 of scratchpad, then the
// disk's 32 (`msc::DISK_REGION_BYTES`), then the dongle's 8 (`radio::RX_SLOTS`); `lay_out` refuses, naming the part, an arena that is short.
//
// Ten, not six, since 2026-10-25: a USB3 hub is TWO hubs to this driver, its USB2 half and its
// SuperSpeed half, each holding a slice. The Wyse has two such hubs, which is four slices before
// anything is plugged in, and a keyboard, the WiFi dongle and the boot stick made seven. The seventh
// had no slice. Ten leaves room for a mouse and a hub more.
const MAX_SLICES: usize = 10; // per-device DMA slices (bound HIDs + transient hub/enum)
const MAX_SCRATCHPAD: usize = 256; // arena room = 344 pages - 48 - the disk's 32 - the dongle's 8

/// Counter ticks in `ms` milliseconds, exactly as the SDK's `duration_cycles` computes them: never 0,
/// and 1 on a machine whose counter the kernel could not calibrate. For the tick-domain instruments
/// (the pass report, the work-segment accumulators); a WAIT is written on `gs::driver::wait`.
fn ms_ticks(ctx: &ServiceContext, ms: u64) -> u64 {
    let per_10ms = wait::ticks_per_10ms(ctx);
    if per_10ms == 0 { return 1; }
    (per_10ms.saturating_mul(ms) / 10).max(1)
}

/// Maximum HID devices bound on one controller at once (keyboard + mouse).
const MAX_HID: usize = 2;

// Typematic auto-repeat delays are CALIBRATED per-machine from the TSC rate at the keyboard-poll
// setup (`KeyRepeat::new_calibrated(wait::ticks_per_10ms(ctx))`), not hardcoded here: assuming ~2 GHz
// made one keypress repeat into `qqqqq` on the differently-clocked Goldmont+ Wyse. The counter is
// hardware-proven to advance (perf §22); `wait::ticks_per_10ms` is the kernel's PIT-calibrated rate.
// The four timing budgets that used to live here are now MILLISECONDS, next to `spin` below, because
// the cycle counts they were could not survive leaving x86. See `RESET_RECOVERY_MS` and friends.
const DEV_STRIDE: usize = 0x4000; // 4 pages: device ctx, EP0 ring, int ring, report; within `Parts::slices`
pub(crate) fn device_ctx_off(i: usize) -> usize {
    i * DEV_STRIDE
}
pub(crate) fn ep0_tr_off(i: usize) -> usize {
    i * DEV_STRIDE + 0x1000
}

/// Where the CONTROLLER thinks this device's EP0 ring has been consumed to, and with which cycle
/// state - read from the hardware, not inferred.
///
/// **This is the fix for the hot-plug bug that outlived seven others.** Hub port-status probes stop
/// being answered after enumeration: our write cursor climbs, the event ring does not move, and the
/// driver asks "is anything on hub port 2 now?" a thousand times without ever getting a reply
/// (`probes 317/1429`, the success count frozen). We were posting TRBs into ring space the controller
/// had already consumed and moved past, so it never came back for them.
///
/// The cursor was seeded from `hub_off`, a byte offset this driver RECORDED for itself at the end of
/// enumeration. That is our bookkeeping, and `control()` writes at caller-chosen offsets without
/// advancing any shared cursor, so nothing kept it in step with the hardware. The controller's own
/// answer has been sitting in memory we already own the whole time: the endpoint context holds a TR
/// Dequeue Pointer, updated by the hardware as it consumes the ring (xHCI 6.2.3, offset 0x08 of the
/// endpoint context; bit 0 is the Dequeue Cycle State, and the pointer is 16-byte aligned).
///
/// EP0 is DCI 1, so its endpoint context is one `ctx_size` past the slot context.
///
/// Returns `None` rather than a wrong answer when the pointer does not land inside this device's EP0
/// ring - a zeroed context, a slot that was never addressed, a controller that reset underneath us.
/// A caller that gets `None` should fall back to its recorded offset, because a plausible cursor beats
/// a fabricated one: the whole bug was a number nobody checked against the hardware.
pub(crate) fn ep0_hw_dequeue(
    dma: &Parts,
    dev: usize,
    ctx_size: usize,
    ring_bytes: usize,
) -> Option<(usize, u32)> {
    let deq = dma.slices.read64(device_ctx_off(dev) + ctx_size + 0x08);
    let cycle = (deq & 1) as u32;
    let phys = deq & !0xf;
    if phys == 0 {
        return None;
    }
    let base = dma.slices.phys_at(ep0_tr_off(dev));
    let off = phys.wrapping_sub(base) as usize;
    if off >= ring_bytes || off % TRB_SIZE != 0 {
        return None;
    }
    Some((off, cycle))
}
/// One page per ring in a device's slice, so an offset at or past this is not in the EP0 ring and
/// whatever produced it was not a dequeue pointer.
pub(crate) const EP0_RING_BYTES: usize = 0x1000;
pub(crate) fn int_tr_off(i: usize) -> usize {
    i * DEV_STRIDE + 0x2000
}
pub(crate) fn report_off(i: usize) -> usize {
    i * DEV_STRIDE + 0x3000
}

/// Fixed pool of the MAX_SLICES per-device DMA slices (§26.6, no heap - a bitmap). A bound HID and an
/// in-use hub HOLD their slice for the enumeration pass (a downstream device's routing depends on its
/// hub's device context staying put); a transient probe - a non-HID device - frees it. Each hot-plug
/// pass re-inits the controller and starts a fresh allocator, so nothing leaks across passes.
struct SliceAlloc {
    used: [bool; MAX_SLICES],
}
impl SliceAlloc {
    fn new() -> Self {
        Self {
            used: [false; MAX_SLICES],
        }
    }
    fn alloc(&mut self) -> Option<usize> {
        (0..MAX_SLICES)
            .find(|&i| !self.used[i])
            .inspect(|&i| self.used[i] = true)
    }
    fn free(&mut self, i: usize) {
        if i < MAX_SLICES {
            self.used[i] = false;
        }
    }
}

/// Free a slot back to the controller (Disable Slot) for a probed device we do not keep - a non-HID
/// downstream device - so controller slots do not leak across a hot-plug re-scan.
///
/// The completion is CHECKED, because this is the release half of a bounded resource. The controller
/// has `max_slots` of them (`HCSPARAMS1`, typically 32 or 64) and a hot-plug re-scan runs this on
/// every downstream device it probes and declines. A Disable Slot that silently failed would leak one
/// slot per pass until Enable Slot started refusing - and the refusal surfaces far away, as "Address
/// Device FAILED (route/TT)", which blames the topology for what is actually an exhausted pool. So a
/// failure is named HERE, at the leak, rather than left to be misread THERE, at the symptom (§26.7:
/// a recovery that itself fails is still a failure, and must stay as visible as the original).
#[allow(clippy::too_many_arguments)]
fn disable_slot(
    ctx: &ServiceContext,
    dma: &Parts,
    mmio: &Registers,
    dboff: usize,
    ir0: usize,
    slot: u32,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    cmd_idx: &mut usize,
) {
    let cmd_off = *cmd_idx * TRB_SIZE;
    *cmd_idx += 1;
    let done = run_command(
        ctx,
        dma,
        mmio,
        dboff,
        ir0,
        cmd_off,
        0,
        0,
        0,
        (TRB_DISABLE_SLOT << 10) | (slot << 24) | 1,
        ev_idx,
        ev_cycle,
    );
    match done {
        Some((1, _)) => {}
        Some((cc, _)) => ctx.log_fmt(format_args!(
            "xhci: Disable Slot {} REFUSED (completion={}) - that controller slot is now leaked",
            slot, cc
        )),
        None => ctx.log_fmt(format_args!(
            "xhci: Disable Slot {} never completed - that controller slot is now leaked",
            slot
        )),
    }
}

/// Decode ONE completed HID report for device `d` and push it to the console.
///
/// Extracted so that BOTH paths that observe a completed report can deliver it. The poll loop always
/// did. The other path - a hub port probe that consumes a keystroke completion while waiting for its
/// own event - re-armed the endpoint and threw the report away, with a comment calling it "a rare
/// dropped keystroke". It stopped being rare: probes run every `HUB_POLL_MS` across every hub port,
/// and a FAILING probe holds its window open for the whole `PROBE_ANSWER_MS`, so a real amount of
/// typing landed in those windows and was discarded. That is the dropped keys and the lag - a key that
/// never arrives is also a key that seems to arrive late, when the next one finally re-triggers.
///
/// The report was never lost, only unread: the transfer completed into the device's DMA buffer, so
/// this reads exactly what the poll loop would have read.
#[allow(clippy::too_many_arguments)]
fn deliver_hid_report(
    ctx: &ServiceContext,
    dma: &Parts,
    d: usize,
    devs: &[Hid; MAX_HID],
    kb_last: &mut [[u8; 6]; MAX_HID],
    kb_rep: &mut [godspeed_usb::hid::KeyRepeat; MAX_HID],
    kb_caps: &mut [bool; MAX_HID],
    mouse: &mut [godspeed_usb::hid::MouseTracker; MAX_HID],
) {
    let dev = devs[d].idx;
    let mut rep = [0u8; 8];
    for (j, b) in rep.iter_mut().enumerate() {
        *b = dma.slices.read8(report_off(dev) + j);
    }
    // An all-0xff report is a failed/stale DMA read from a device that vanished mid-transaction;
    // decoding it would push 0xff "keystrokes". The real disconnect is caught by the CCS check.
    if !godspeed_usb::hid::report_is_valid(&rep) {
        return;
    }
    if devs[d].is_mouse {
        mouse[d].feed(&rep, |_mask, _down| {}, |_dx, _dy| {});
    } else if godspeed_usb::hid::is_ctrl_alt_del(&rep) {
        // SEC-2: this driver holds no REBOOT. It SIGNALS the chord; the shell decides (§6.4).
        gs::driver::input::push(&ctx, godspeed_usb::hid::CTRL_ALT_DEL_SIGNAL);
    } else {
        godspeed_usb::hid::decode_keyboard(
            &rep,
            &mut kb_last[d],
            &mut kb_rep[d],
            &mut kb_caps[d],
            wait::ticks(ctx),
            |ch| gs::driver::input::push(&ctx, ch),
            |code| {
                ctx.log_fmt(format_args!(
                    "xhci: unmapped HID key usage {:#04x} (add to sdk hid_to_ascii)", code))
            },
        );
    }
}

/// Clear a HALTED endpoint and tell the controller where to resume: Reset Endpoint, then Set TR
/// Dequeue Pointer (xHCI 4.6.8 + 4.6.10). Returns true if both commands succeeded.
///
/// This is the repair for the state the hardware kept reaching: an errored transfer leaves the
/// endpoint HALTED, the controller stops executing its ring, and every later probe just adds TRBs
/// nothing will run - `cur` climbing while `ev_idx` stays frozen, which is what the log showed. The
/// endpoint never recovers on its own, so the keyboard behind it stayed dead until a reboot.
///
/// Both commands are required and in this order. Reset Endpoint clears the halt but leaves the
/// dequeue pointer wherever it stopped, which is mid-ring and pointing at TRBs the controller already
/// skipped; Set TR Dequeue is what makes the ring coherent again. The caller must reset ITS cursor to
/// match the pointer set here, or the two disagree about where the ring starts and it wedges again.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reset_endpoint(
    ctx: &ServiceContext,
    dma: &Parts,
    mmio: &Registers,
    dboff: usize,
    ir0: usize,
    slot: u32,
    dci: u32,
    ring_off: usize,
    dev_ctx_off: usize,
    ctx_size: usize,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    cmd_idx: &mut usize,
) -> bool {
    // READ the endpoint's state instead of assuming it.
    //
    // This repair guessed twice and was wrong twice. It first issued Reset Endpoint, legal only from
    // Halted, and got Context State Error - so the endpoint was not halted, despite a log line that
    // announced "endpoint stays halted" as fact. It then issued Stop Endpoint, legal only from
    // Running, and got Context State Error again. Two guesses, two commands the hardware refused,
    // and no repair either time.
    //
    // The state is a FIELD, three bits at the bottom of the endpoint context's first dword (xHCI
    // 6.2.3), sitting in memory we already own. Reading it costs one load and ends the guessing:
    // 0 Disabled, 1 Running, 2 Halted, 3 Stopped, 4 Error. The endpoint context for DCI n lives at
    // index n of the device context (the slot context is index 0).
    let ep_state = dma.slices.read32(dev_ctx_off + dci as usize * ctx_size) & 0x7;
    let cc = match ep_state {
        // Halted: Reset Endpoint is the command that clears it.
        2 => {
            let cmd_off = *cmd_idx * TRB_SIZE;
            *cmd_idx += 1;
            run_command(
                ctx, dma, mmio, dboff, ir0, cmd_off, 0, 0, 0,
                (TRB_RESET_ENDPOINT << 10) | (slot << 24) | (dci << 16) | 1,
                ev_idx, ev_cycle,
            )
        }
        // Running: quiesce it, because Set TR Dequeue is legal only from Stopped.
        1 => {
            let cmd_off = *cmd_idx * TRB_SIZE;
            *cmd_idx += 1;
            run_command(
                ctx, dma, mmio, dboff, ir0, cmd_off, 0, 0, 0,
                (TRB_STOP_ENDPOINT << 10) | (slot << 24) | (dci << 16) | 1,
                ev_idx, ev_cycle,
            )
        }
        // Already Stopped - which is precisely the state Set TR Dequeue wants. Nothing to do first,
        // and issuing either command here is what earned the Context State Errors above.
        3 => Some((1, slot)),
        // Disabled or Error: no endpoint command can rescue this. Say which, and let the caller fall
        // back to a full re-enumeration rather than pretending a repair happened (§26.7).
        _ => {
            ctx.log_fmt(format_args!(
                "xhci: endpoint slot {} dci {} is in state {} ({}) - no endpoint command repairs \
                 this; re-enumerating, which IS the defined recovery",
                slot, dci, ep_state,
                match ep_state { 0 => "disabled", 4 => "error", _ => "unknown" }));
            return false;
        }
    };
    // `run_command` yields (completion_code, slot); 1 = Success. The state read above chose the
    // right command, so a failure here is a real one rather than the Context State Error that a
    // guessed command earns.
    if !matches!(cc, Some((1, _))) {
        ctx.log_fmt(format_args!(
            "xhci: endpoint slot {} dci {} repair command FAILED (cc {:?}, state was {})",
            slot, dci, cc, ep_state));
        return false;
    }
    // Resume at the ring BASE with Dequeue Cycle State = 1, the state a fresh ring is in. The caller
    // resets its producer cursor to the same place, so both sides agree again.
    let bp = dma.slices.phys_at(ring_off);
    let cmd_off = *cmd_idx * TRB_SIZE;
    *cmd_idx += 1;
    let cc = run_command(
        ctx, dma, mmio, dboff, ir0, cmd_off,
        (bp as u32) | 1,          // low 32 bits | DCS=1
        (bp >> 32) as u32,
        0,
        (TRB_SET_TR_DEQUEUE << 10) | (slot << 24) | (dci << 16) | 1,
        ev_idx, ev_cycle,
    );
    if !matches!(cc, Some((1, _))) {
        ctx.log_fmt(format_args!(
            "xhci: Set TR Dequeue slot {} dci {} FAILED (cc {:?}) - ring left incoherent",
            slot, dci, cc));
        return false;
    }
    ctx.log_fmt(format_args!(
        "xhci: endpoint slot {} dci {} quiesced and dequeue re-pointed to the ring base - recovered",
        slot, dci));
    true
}

/// Configure the WiFi dongle's bulk IN endpoint (U2b) and its bulk OUTs (U2c): one Configure Endpoint
/// adding them all. The IN ring is the second half of the slice's report page (`radio::IN_RING_AT`); each
/// OUT ring sits in its middle (`radio::out_ring_at`), with a gap after it. Not the page after the EP0 ring: the
/// VL805 reads up to four TRBs past a ring's end into the next page (`XHCI_TRB_OVERFETCH`), and a live
/// ring there could be served from that stale read. The page after this ring is the next slice's device
/// context, which no endpoint fetches TRBs from. The slot context is built as `bind_msc` builds it.
#[allow(clippy::too_many_arguments)]
fn configure_radio_bulk(
    ctx: &ServiceContext, dma: &Parts, mmio: &Registers, dboff: usize, ir0: usize, ctx_size: usize,
    slot: u32, dev_idx: usize, speed: u32, route: u32, root_port: u32, in_dci: u32, mps: u16,
    out_dci: &[u32], out_mps: u16,
    ev_idx: &mut usize, ev_cycle: &mut u32, cmd_idx: &mut usize,
) -> bool {
    let ring = report_off(dev_idx) + radio::IN_RING_AT;
    for i in (0..radio::IN_RING_BYTES).step_by(4) {
        dma.slices.write32(ring + i, 0);
    }
    let islot = ctx_size;
    clear_input_ctx(dma, ctx_size);
    dma.input_ctx.write32(0, 0); // Drop flags
    let mut add = 1 | (1 << in_dci);
    let mut max_dci = in_dci;
    for &d in out_dci {
        add |= 1 << d;
        max_dci = max_dci.max(d);
    }
    dma.input_ctx.write32(4, add);
    dma.input_ctx.write32(islot, (max_dci << 27) | (speed << 20) | (route & 0xFFFFF));
    dma.input_ctx.write32(islot + 4, root_port << 16);
    dma.input_ctx.write32(islot + 8, 0); // a high-speed device: no transaction translator
    let rp = dma.slices.phys_at(ring);
    let iep = (1 + in_dci as usize) * ctx_size;
    dma.input_ctx.write32(iep, 0);
    dma.input_ctx.write32(iep + 4, (3 << 1) | (6 << 3) | ((mps as u32) << 16)); // CErr 3, bulk IN (6)
    dma.input_ctx.write32(iep + 8, (rp as u32 & !0xF) | 1);
    dma.input_ctx.write32(iep + 12, (rp >> 32) as u32);
    dma.input_ctx.write32(iep + 16, mps as u32);
    // The OUTs: bulk OUT is endpoint type 2 (xHCI 6.2.3). Each ring zeroed, its cycle starting at 1.
    for (i, &d) in out_dci.iter().enumerate() {
        let oring = report_off(dev_idx) + radio::out_ring_at(i);
        for b in (0..radio::OUT_RING_BYTES).step_by(4) {
            dma.slices.write32(oring + b, 0);
        }
        let op = dma.slices.phys_at(oring);
        let oep = (1 + d as usize) * ctx_size;
        dma.input_ctx.write32(oep, 0);
        dma.input_ctx.write32(oep + 4, (3 << 1) | (2 << 3) | ((out_mps as u32) << 16));
        dma.input_ctx.write32(oep + 8, (op as u32 & !0xF) | 1);
        dma.input_ctx.write32(oep + 12, (op >> 32) as u32);
        dma.input_ctx.write32(oep + 16, out_mps as u32);
    }
    let cmd_off = *cmd_idx * TRB_SIZE;
    *cmd_idx += 1;
    let in_phys = dma.input_ctx.phys();
    let ce = run_command(
        ctx, dma, mmio, dboff, ir0, cmd_off, in_phys as u32, (in_phys >> 32) as u32, 0,
        (TRB_CONFIGURE_ENDPOINT << 10) | (slot << 24) | 1, ev_idx, ev_cycle,
    )
    .map(|(c, _)| c)
    .unwrap_or(0);
    if ce != 1 {
        ctx.log_fmt(format_args!(
            "xhci: the bound device's bulk Configure Endpoint failed (completion={}) - receive and send will not start", ce));
        return false;
    }
    true
}

/// A bound HID device: its slot, interrupt-endpoint DCI, root-hub port (for
/// disconnect detection), per-device DMA slice index, and whether it's a mouse.
///
/// For a device BEHIND a hub, `port` is the hub's root port (which never changes on the device's own
/// unplug), so the root-PORTSC disconnect check cannot see it leave. The `hub_*` fields carry the
/// parent hub's coordinates so the poll loop can instead GET_STATUS the hub's downstream port to notice
/// the unplug: `hub_slot` = the hub's xHC slot (0 = the device is on a root port, not behind a hub),
/// `hub_dev` = the hub's DMA slice (its EP0 ring), `hub_port` = the downstream port on the hub, and
/// `hub_off` = the EP0-ring byte offset just past enumeration where those status polls resume.
#[derive(Clone, Copy)]
struct Hid {
    slot: u32,
    dci: u32,
    port: u32,
    idx: usize,
    is_mouse: bool,
    hub_slot: u32,
    hub_dev: u32,
    hub_port: u32,
    hub_off: usize,
    hub_nports: u32, // parent hub's downstream port count (0 = root device); for the new-device re-scan
}

impl Hid {
    /// What `hardware usb` calls it.
    fn kind(&self) -> u8 {
        if self.is_mouse { godspeed_usb::devlist::MOUSE } else { godspeed_usb::devlist::KEYBOARD }
    }
}

/// A hub this enumeration pass configured: its slot, its DMA slice (its EP0 ring) and its port count.
///
/// Kept so the poll loop can ask EVERY hub about its empty ports, whatever is bound behind it
/// (`backlog/78`, 2026-10-20). A device plugged in behind a hub changes no root register, so it is seen only
/// by asking the hub; the loop asked the hubs a HID was behind, and with no HID the disk's hub alone - on
/// the Wyse the back ports' hub was neither once the keyboard left it, and a replug there was never seen,
/// though enumeration had said it was KEEPING the hub "so an arrival can be seen".
#[derive(Clone, Copy)]
struct KeptHub {
    slot: u32,
    /// The root port it is on, for the number its sockets go by (`sockets`).
    root: u32,
    dev: usize,
    nports: u32,
    /// The ports this pass's walk did NOT reach because this driver ran out of room - its device slices,
    /// its HID table or the hub's ring - by port number, bit `n` for port `n`. Something connected there
    /// is not an arrival: a re-enumeration would run out of room at the same place, and on the Wyse it
    /// did, resetting the controller every 3.5 s under the keyboard (2026-10-25). A port that reads
    /// disconnected loses its bit (`unstarve`), so a device plugged in there later is still seen.
    starved: u64,
}
const KEPT_HUB_NONE: KeptHub = KeptHub { slot: 0, root: 0, dev: 0, nports: 0, starved: 0 };

/// Whether port `port` of the hub on `slot` was left unwalked for want of room (`KeptHub::starved`).
fn starved(hubs: &[KeptHub], slot: u32, port: u32) -> bool {
    port < 64 && hubs.iter().any(|h| h.slot == slot && h.starved & (1u64 << port) != 0)
}

/// The root port the hub on `slot` is on, 0 for one not kept.
fn root_of(hubs: &[KeptHub], slot: u32) -> u32 {
    hubs.iter().find(|h| h.slot == slot).map_or(0, |h| h.root)
}

/// The port reads disconnected: what was left unwalked there is gone, so its next connection is an arrival.
fn unstarve(hubs: &mut [KeptHub], slot: u32, port: u32) {
    if port >= 64 { return; }
    for h in hubs.iter_mut().filter(|h| h.slot == slot) {
        h.starved &= !(1u64 << port);
    }
}

/// Bits `from..=to` of a port mask (ports past 63 are not recorded, as everywhere else here).
fn ports_from(from: u32, to: u32) -> u64 {
    (from..=to.min(63)).fold(0u64, |m, p| m | (1u64 << p))
}
/// Hubs recorded per pass: one per slice at most, since every hub holds one.
const MAX_HUBS: usize = MAX_SLICES;

/// A position signature unique per PHYSICAL device location, for telling a genuinely new plug from a
/// survivor the re-init merely re-bound. A root device keys on its root port; a device behind a hub also
/// keys on (hub slot, hub downstream port), so two devices behind the SAME hub (a keyboard on hub port 3,
/// a mouse on hub port 4) are DISTINCT - and a replug of one is "new" even though the other keeps the
/// shared root port bound. Keying on the root port alone (the old prev_ports bitmask) suppressed the
/// "connected" notice for every behind-hub replug, since the hub's root port never leaves.
fn dev_sig(d: &Hid) -> u32 {
    ((d.hub_slot & 0xFF) << 16) | ((d.hub_port & 0xFF) << 8) | (d.port & 0xFF)
}

const EVENT_RING_TRBS: usize = 16;
pub(crate) const TRB_SIZE: usize = 16;

pub(crate) const TRB_NORMAL: u32 = 1;
pub(crate) const TRB_SETUP_STAGE: u32 = 2;
pub(crate) const TRB_DATA_STAGE: u32 = 3;
pub(crate) const TRB_STATUS_STAGE: u32 = 4;
pub(crate) const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_DISABLE_SLOT: u32 = 10;
/// Reset Endpoint (xHCI 4.6.8) - clears the HALTED state an errored transfer left on an endpoint.
const TRB_RESET_ENDPOINT: u32 = 14;
/// Stop Endpoint (xHCI 4.6.9) - moves a RUNNING endpoint to Stopped, which is the state Set TR
/// Dequeue requires. The counterpart to Reset Endpoint: reset repairs a Halted endpoint, stop
/// quiesces a running one. Confusing the two costs a Context State Error and no repair at all.
const TRB_STOP_ENDPOINT: u32 = 15;
/// Set TR Dequeue Pointer (xHCI 4.6.10) - tells the controller where to resume on that endpoint.
const TRB_SET_TR_DEQUEUE: u32 = 16;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_NO_OP_COMMAND: u32 = 23;
const TRB_CONFIGURE_ENDPOINT: u32 = 12;
pub(crate) const TRB_TRANSFER_EVENT: u32 = 32;
const TRB_CMD_COMPLETION: u32 = 33;
const TRB_PORT_STATUS_CHANGE: u32 = 34;

/// Wait for a controller register to reach a state, with a bound and a NAME.
///
/// Two things were wrong with the bare `while !cond() && n < 5_000_000` this replaces, and only one
/// of them was a portability problem.
///
/// The portability one: **a count is not a duration** (§26.6). Five million iterations of an MMIO
/// read is a few hundred milliseconds on an x86 machine whose uncached reads are ~50 ns, and several
/// SECONDS on a board reaching a PCIe endpoint across a root complex. The same literal cannot mean
/// both, so the bound is expressed in milliseconds and converted by the machine's own calibration.
///
/// The other one applies everywhere and was always a bug: expiry was **silent**. A controller that
/// never cleared `CNR` produced no line at all, and the next step ran anyway on a device that was
/// not ready - a failure discovered several registers later, as nonsense. §26.7 asks for the
/// opposite, so expiry now says which wait gave up. `what` is the register condition in words; a
/// caller passing something vague is passing up the whole point.
///
/// The wait itself is `godspeed::driver::wait` (`docs/driver-library.md`), and the line is still this
/// driver's: the library never logs, because only the driver knows which wait it was. Moving it there
/// fixed the one case this got wrong - on an uncalibrated clock `duration_cycles` floors to one tick,
/// so every wait here gave up after a single look; the library bounds that case by a count of looks.
fn spin<F: Fn() -> bool>(ctx: &ServiceContext, what: &str, ms: u64, cond: F) -> bool {
    match wait::until(ctx, Budget::ms(ms), cond) {
        Ok(_) => true,
        Err(wait::TimedOut) => {
            ctx.log_fmt(format_args!(
                "xhci: TIMEOUT after ~{} ms waiting for {} - the controller did not answer",
                ms, what
            ));
            false
        }
    }
}

// Timing budgets, in milliseconds, converted per machine at the point of use.
//
// These were raw TSC-cycle literals chosen for a ~2 GHz x86 (`100_000_000` meaning "~50 ms"). A
// cycle is not a portable unit - the AArch64 generic timer runs at 54 MHz on a Pi 4, where that same
// literal asks for nearly two seconds and the hub rescan's (now `HUB_RESCAN_MS`) asks for the better part of a minute. So the
// numbers below are DURATIONS, converted through the kernel's own calibration - by `gs::driver::wait`
// and `delay` for waits and holds, by `gs::task::sleep_ms` for the remaining sleeps, and by `ms_ticks`
// and `wait::Since` for the report intervals - never a cycle literal, which is exactly this mistake.
//
/// Recovery hold after a root-port reset before addressing the device. USB 2.0 requires a
/// reset-recovery interval (TRSTRCY >= 10 ms) before a device can accept transactions; without it a
/// high-speed root-port device NAKs the Address Device SET_ADDRESS and returns a Transaction Error.
/// Matches the behind-a-hub reset hold.
const RESET_RECOVERY_MS: u64 = 55;
/// How long to hold a hub's downstream port in reset. USB 2.0 asks for at least 10 ms; hubs and
/// devices vary, and being generous here costs one enumeration, not a running system.
const PORT_RESET_HOLD_MS: u64 = 60;
/// How long to let a hub's port power settle before resetting anything on it.
const PORT_POWER_SETTLE_MS: u64 = 200;

/// The least a hub's ports stay unpowered in a cold start (`HubCut`), for a device's own capacitance to
/// drain. A hub whose power-good time is longer gets twice that instead (bPwrOn2PwrGood reaches 510 ms;
/// this one reports 100). Paid once per wedge.
const HUB_CUT_OFF_MS: u64 = 1000;

/// A hub's ports cut and powered again, for a device behind it that no port reset revives (backlog/fixed/83).
/// A walk that finds such a device asks for it; the re-scan's walk of that hub does it before addressing
/// anything; a walk of THAT hub in which every connected port was tried and answered ends the episode.
/// Kept per hub, by its root port: a second hub walking clean says nothing about the first.
///
/// One cut per wedge, and no cap on how many wedges. The bound is the truth a cut returns: a wedge that
/// survives one ends the cutting. A count of cuts would bind only the case where they WORK - a device
/// revived and wedged again by its next failed download - and giving up there loses the disk beside it,
/// which fails to address while the dongle is wedged. Unbounded as the supervisor's respawn is (CLAUDE.md
/// 6.2): each cut costs what the last did and says so with a running count. Should that count climb, the
/// bound belongs on the device that keeps failing - not starting it - rather than on the cure.
struct HubCut {
    /// The root port of the hub a cut was MADE on for the wedge now in progress, 0 for none, so a walk of it
    /// that still fails asks for no other. Set by the cut, not by the asking: a request whose hub did not
    /// come back to be cut has spent nothing.
    spent: u32,
    /// Cuts this instance has made, reported with each one.
    made: u32,
    /// The root port of the hub the next walk cuts, 0 for none. Cleared at the end of every pass, so a
    /// request whose hub did not appear in the pass that should have consumed it does not linger.
    wanted: u32,
    /// The ports that did not answer (bit = port), cut alone where the hub switches ports one at a time.
    ports: u32,
    /// Set by the walk that asked: the pass re-scans at once, before anything it bound is used.
    rescan: bool,
    /// What the hub reported after the last cut: `Some(true)` when every port it cut read unpowered and
    /// nothing on them stayed connected, `Some(false)` when it did not, `None` when it could not be read.
    /// That is the hub's LOGICAL port state (USB 2.0 11.24.2.7.1.6: PORT_POWER "may or may not represent
    /// whether power is applied"), so `Some(true)` is not proof the power dropped - a hub with VBUS wired on
    /// reads the same. `Some(false)` IS proof it did not: the hub itself says the port is still powered.
    cold: Option<bool>,
}
/// TRSTRCY - the recovery interval a device is owed AFTER its port reset completes, before it can be
/// addressed (USB 2.0 §7.1.7.5 gives 10 ms). 20 for margin: the cost is 20 ms per downstream port at
/// enumeration, and the alternative is a device that never enumerates at all.
const PORT_RECOVERY_MS: u64 = 20;
/// What a device is owed after it takes its new address, before anything is asked at it: USB 2.0 9.2.6.3
/// gives it 2 ms, and Linux waits 10. It was asked at once until 2026-12-27. The pause does not cure the WiFi dongle
/// that stops taking an address (`backlog/160`).
const ADDRESS_RECOVERY_MS: u64 = 10;

/// How long to wait for USBCMD.HCRST to clear after a reset is requested.
///
/// WAS 250 ms, and that is the number this port timed out on 24 times in one `chaos max-carnage`
/// run. The reason is specific to being killed and respawned: the kernel's kill-path quiesce clears
/// PCI Bus-Master-Enable, and this board's xHCI is a PLATFORM device at MMIO 0x10110000 with no BDF,
/// so nothing stops it when the driver dies. The next instance therefore resets a controller that
/// was mid-flight rather than idle, and a reset from that state legitimately takes longer.
///
/// 250 ms is the SHORT end of what a real driver allows; Linux carries a second, far longer reset
/// timeout for controllers that need it, because the spec sets no upper bound the host must meet.
/// This is the silicon's requirement, not a guess dressed as one (§26.14) - and the cost of being
/// generous is paid only on a path that is already failing.
const HCRST_CLEAR_MS: u64 = 1000;
/// How long a Command Abort may take to stop the command ring. Linux's `xhci_abort_cmd_ring` waits 5 s,
/// and the abort waits for the USB transaction the command is in to end, so it is not short on any machine.
const CMD_ABORT_MS: u64 = 5000;
/// How many times to re-attempt the whole controller re-init when the reset does not complete,
/// before giving up on resetting it and saying so. Bounded, because an unbounded retry against a
/// genuinely dead controller is a spin, not a recovery (§26.6).
const HCRST_RETRIES: u32 = 3;

/// How often the poll loop GET_STATUSes a hub's downstream port to notice a device unplugged from
/// behind it (no root PORTSC reflects that). Responsive enough for a "keyboard disconnected" notice,
/// infrequent enough not to load the hub or eat keystrokes off the shared event ring - the check runs
/// a control transfer, and between checks the keyboard endpoint has the ring to itself.
const HUB_POLL_MS: u64 = 500;
/// How often the driver says it is still alive. See the heartbeat's comment in the poll loop: this
/// exists because a STOPPED loop is otherwise indistinguishable from a quiet one, and every failure
/// detector here counts failures that a stopped loop never produces.
/// It was TEMPORARILY 5 s, while correcting this port's cycle-counter rate had made the poll loop go
/// from ~45 passes a second to roughly one per 45 SECONDS - so the minute-long heartbeat, checked once
/// per pass, stopped printing and took the only breakdown of where the time goes with it. It is back
/// at 60 s.
const HEARTBEAT_MS: u64 = 60_000;

/// How often the PASS COUNTER reports, in milliseconds of wall clock.
///
/// **A wall clock, and not a pass count, and that distinction is the whole point of this
/// instrument.** Every measurement in this investigation so far has been checked once per pass at
/// the BOTTOM of the poll loop - the heartbeat, the `[wait]` overshoot line - and neither has ever
/// printed on this board, while topology changes log normally. Six hypotheses were eliminated
/// against instruments that cannot fire when a pass leaves early, and the poll loop has six ways to
/// leave early: four `break 'poll` and two `continue 'reenum`, all of them ahead of the heartbeat.
///
/// So this is checked at the TOP, before anything in a pass can exit it, and paced by time rather
/// than by iterations. The two numbers it prints answer the question the others could not: whether
/// the driver is spinning through passes and finding nothing, or sitting inside ONE pass for tens of
/// seconds. Those have opposite fixes and no earlier log could tell them apart.
///
/// **It answered that, so it is now paced for a machine rather than for an investigation.** At two
/// seconds it produced 80 lines in a 150-second boot - 22% of the whole log, each one a synchronous
/// write to a 115200-baud port - which is an instrument heavy enough to change what it measures,
/// and exactly the wrong thing to carry into a chaos run. It is KEPT rather than deleted because
/// its PLACEMENT is the part that was hard to get right: it is the only counter in this loop that a
/// pass cannot exit past, so it is what the next latency question should be asked with, and working
/// that out again would cost the same several boots it cost this time.
const PASS_REPORT_MS: u64 = 60_000;
/// How long the "a hub is present but nothing usable is behind it" wait sleeps before re-walking the
/// hub. A device replugged BEHIND a hub changes no root PORTSC, so the root-port wait would miss it.
/// Only runs while NO HID is bound.
const HUB_RESCAN_MS: u64 = 1_500;

/// How long a hub gets to answer a port-status probe - a REAL DURATION (see `hub_port_status`).
///
/// A hub answers GET_STATUS in about a millisecond. This is the bound for one that does not, and it
/// is deliberately small: the probe runs per port per pass, so this is a direct input-latency cost
/// whenever a hub is unresponsive.
const PROBE_ANSWER_MS: u64 = 10;

/// How long to let the root ports settle after starting the controller before believing a census
/// that says nothing is attached.
///
/// Two hundred milliseconds: the USB 2.0 spec allows a hundred for a port to report a connection
/// after power is valid, and this is after a controller reset rather than a cold power-up, so double
/// it and stop. It is a bound on a WAIT, not a guess at a duration - the loop returns the instant any
/// port reports a connection, so the only machine that pays it in full is one with nothing plugged in.
const ROOT_PORT_SETTLE_MS: u64 = 200;

/// Cap on how many messages one drain retires before it gives up the pass.
///
/// The endpoint queue is 16 deep (CLAUDE.md 8.5), so any bound well above that is not a throttle -
/// it is a storm detector. A sender enqueuing as fast as we dequeue would otherwise keep an
/// unbounded drain running forever, and while it runs the USB poll loop is NOT polling: the keyboard
/// stops. The event drain in this file already carries this exact bound and this exact reasoning;
/// the message drain is the same shape with a different producer, and was missing it.
const MSG_DRAIN_MAX: u32 = 256;

// `PROBE_ANSWER_MS`'s history (it is defined above, and is 10), newest first - so the later
// paragraphs, which argue for 50 and recall 5, describe values it no longer has.
//
// 10, cut from 50, because the budget is spent WAITING FOR AN ANSWER THAT DOES NOT COME.
//
// Measured: the hub segment burns ~10 s of wall time per minute, i.e. the probes time out almost
// every time. They do not get their completion because the poll loop's drain consumes it first (one
// event ring, several consumers, no correlation) - so the budget is not "how long the hub may take",
// it is "how long we wait before admitting we were not going to hear back".
//
// That wait BLOCKS THE INPUT LOOP. Auto-repeat is synthesised by this loop, so a held key stutters
// every time a probe runs: a gap of the whole budget, every HUB_POLL_MS. Cutting 50 to 10 shrinks
// that gap fivefold and loses nothing, because a probe that WILL answer answers in about a
// millisecond and one that will not was never going to.
//
// This is mitigation, not the fix. The fix is to correlate a completion with its requester so the
// probe gets its answer at all - the same problem docs/net-tags-design.md describes for net-stack,
// one layer down. Then the budget stops mattering.
//
// (Was 50 for a reason that no longer applies: a service runs on a 10 ms quantum, so a 5 ms deadline
// could expire while descheduled. 10 ms is one quantum, and the probe now SLEEPS rather than spins,
// so being descheduled is the normal case rather than a hazard.)
//
// 5 ms was chosen while this driver was IN THE KERNEL, where the only thing between posting a
// transfer and seeing its completion was the controller. As a userspace SERVICE it runs on a 10 ms
// quantum (§9.1), so a 5 ms wall-clock deadline can elapse ENTIRELY while the service is descheduled.
// It was measuring our scheduling, not the hardware: 832 failed probes in one idle session.
//
// That is why this matters beyond noise. A failed probe no longer invents a removal (correct), so a
// probe that cannot complete makes a REAL removal invisible - the reported "unplugged the stick, no
// INFO; unplugged the keyboard, no INFO, and it did not rebind". The absence rule was fixed; the
// thing it depends on was still broken.
//
// 50 ms is five quanta, so the answer survives being preempted a few times, and it is still a real
// duration that means the same on any board. The cost is bounded and paid only when a hub does not
// answer, since a healthy probe returns as soon as the event lands.

/// Idle-wait pacing for the paths that have NO device to service (`idle`, `wait_for_port`, the hub
/// re-walk). These used `yield_cpu`, which does not sleep - it pegs the core at ~100% forever, which
/// is exactly what showed up as ~85k scheduler quanta/s on the T630 (its keyboard is on ehci, so
/// xhci sits here permanently). `sleep` PARKS the task instead: the core can halt, and with the
/// Phase 2a idle-tick slowdown it can also stretch its timer.
///
/// This deliberately keeps the SELF-DRIVEN poll these loops were built around - we still `try_recv`
/// on our own schedule and need no cross-core wake, so the flood-storm drain property the previous
/// comments relied on is preserved (a deeply-blocked `recv` on an AP was the unreliable part, and we
/// still never do that). Granularity is one scheduler quantum, so this value only sets a floor.
const IDLE_WAIT_MS: u64 = 5;

/// Wait until a port reports a *newly* connected device, then return so the caller
/// re-scans. Snapshots the ports already connected on entry (e.g. the USB boot
/// drive, which is always present and is not a HID) and only returns when a port
/// that was NOT connected becomes connected - otherwise an always-present non-HID
/// device would make the hot-plug loop spin (re-scan → not a keyboard → wait →
/// still connected → re-scan …).
fn wait_for_port(ctx: &ServiceContext, mmio: &Registers, op: usize, max_ports: u32, socks: &mut sockets::Sockets) {
    let connected =
        |p: u32| mmio.read32(op + OP_PORTSC_BASE + (p as usize - 1) * 0x10) & PORT_CCS != 0;
    let mut base = 0u32;
    for p in 1..=max_ports {
        if connected(p) {
            base |= 1 << p;
        }
    }
    loop {
        for p in 1..=max_ports {
            let c = connected(p);
            socks.seen(ctx, p, 0, Some(c));
            if c && base & (1 << p) == 0 {
                return; // a new device appeared on port p
            }
            if !c {
                base &= !(1 << p);
            } // a known device left; its port can be reused
        }
        // Drain our IPC endpoint while we idle here. This wait - NOT the 'poll loop - is where a driver
        // with no HID attached lives, and 'poll is the only other place we drain. Without this, a chaos
        // flood-storm (or any stray send) fills our 16-deep queue and it sits at 16/16 FOREVER, exactly
        // `events` stub bug in another guise. try_recv is non-blocking, so the port poll is unaffected.
        {
            // BOUNDED: see MSG_DRAIN_MAX. "it stops when the sender stops" is not a bound.
            let mut drained = 0u32;
            while let Some(m) = gs::ipc::try_recv(&ctx) {
                // A radio request is answered "no device" - nothing is enumerated here (U2a).
                let from = gs::ipc::Request::of(ctx, m);
                if !socks.request(ctx, &from) { radio::answer_absent(ctx, &from); }
                drained += 1;
                if drained >= MSG_DRAIN_MAX {
                    ctx.log("xhci: message drain hit its bound - a sender is enqueuing as fast as we retire (storm?)");
                    break;
                }
            }
        }
        if socks.pending() { return; } // `hardware <device> on`, with nothing else in use
        socks.report(ctx);
        gs::task::sleep_ms(ctx, IDLE_WAIT_MS);
    }
}

/// THE DONGLE'S FAULT STAYS AT ITS PORT. Its control endpoint failed and could not be repaired: release
/// its slot, and leave it alone until it leaves its port or this service restarts.
///
/// This used to re-scan the bus. Every re-scan resets the hub the dongle is behind, so one device's fault
/// dropped the disk and the keyboard with it, and on the Pi 4 the dongle failed its firmware download
/// again on every pass, which resets them again (backlog/fixed/83). A device that does not answer has
/// nothing to gain from its neighbours being reset: the rescans of 2026-10-12 and 13 revived it in none
/// of dozens of passes, and an unplug and replug revived it twice in two tries. Nothing else is touched
/// here - every other slot, binding and ring stays as it is.
///
/// - Disable Slot: the controller schedules nothing more for it.
/// - On a root port, the port is disabled too (`PORT_PED` is write-1-to-clear; the change bits are
///   written 0 so none is lost). Behind a hub, the hub's port is left enabled: clearing it is a control
///   transfer on the hub's EP0, whose ring the HID probes share and track, and with the device's slot
///   gone nothing reaches it anyway. The port is marked tried, so the hub watchdog does not take a
///   still-connected dongle for a new arrival; it reading empty, an unplug, clears that as for any port.
/// - Reported gone, as an unplug is: the supervisor stops its driver.
///
/// Retried by unplugging it and plugging it in again, which the watchdog sees as an arrival, by
/// `hardware <device> on`, or by `kill xhci`.
#[allow(clippy::too_many_arguments)]
fn contain_radio(
    ctx: &ServiceContext, dma: &Parts, mmio: &Registers, op: usize, dboff: usize, ir0: usize,
    radio: &mut Option<radio::Radio>, hub_tried: &mut u64, socks: &mut sockets::Sockets,
    ev_idx: &mut usize, ev_cycle: &mut u32, cmd_idx: &mut usize,
) {
    let Some(r) = radio.take() else { return };
    socks.give_up(r.port, r.hub_port);
    disable_slot(ctx, dma, mmio, dboff, ir0, r.slot, ev_idx, ev_cycle, cmd_idx);
    if r.hub_slot == 0 {
        let off = op + OP_PORTSC_BASE + (r.port as usize - 1) * 0x10;
        let v = mmio.read32(off);
        mmio.write32(off, (v & !PORT_RW1C & !PORT_PR) | PORT_PED);
    } else if r.hub_port < 64 {
        *hub_tried |= 1u64 << r.hub_port;
    }
    if r.hub_slot == 0 {
        ctx.log_fmt(format_args!(
            "xhci: {} on root port {} (slot {}) does not answer on its control endpoint - its slot released and its port disabled; nothing else is reset. Unplug it and plug it in again to retry it", r.what(),
            r.port, r.slot));
    } else {
        ctx.log_fmt(format_args!(
            "xhci: {} behind hub slot {} port {} (slot {}) does not answer on its control endpoint - its slot released and the port left alone; nothing else is reset. Unplug it and plug it in again to retry it", r.what(),
            r.hub_slot, r.hub_port, r.slot));
    }
    radio::report_device(ctx, None);
    let dongle = r.what() == "the WiFi dongle";
    radio::forget(ctx, Some(r));
    notify(ctx, if dongle { "WiFi dongle stopped answering - left alone (xhci)" } else { "USB device stopped answering - left alone (xhci)" });
}

/// Print a hot-plug notice on the console, then nudge the shell to redraw its
/// prompt. The notice is asynchronous output that lands wherever the cursor was,
/// leaving the prompt scrolled up; pushing `NOTICE_SIGNAL` into the input ring
/// (which this driver already feeds) makes the shell end the notice's line and print
/// a fresh `gsh> ` with the line being typed. The leading "\n" starts the notice on
/// its own line. It pushed a newline until 2026-10-24, which answered any question
/// waiting on the console.
fn notify(ctx: &ServiceContext, msg: &str) {
    // Leading "\n " - the space is sacrificial: the framebuffer drops the first
    // glyph drawn on a freshly-scrolled line, so we let it eat a space, not the
    // 'U' of "USB:". (Serial is unaffected.)
    gs::io::print(ctx, "\n USB: ");
    gs::io::print(ctx, msg);
    // The prompt back under the notice: a signal the shell redraws on, not an Enter, which would answer a
    // `[y/N]` question waiting on the console (a plug answered `godspeed install` N, VisionFive 2026-10-24).
    gs::driver::input::notice_shown(&ctx);
}

fn idle(ctx: &ServiceContext) -> ! {
    // Degraded terminal path (no controller / no DMA / no keyboard). Still report
    // input-ready so the shell's boot-screen auto-clear fires - boot is "done" as
    // far as the input subsystem is concerned, even if there's no usable keyboard.
    gs::driver::input::ready(&ctx);
    // DRAIN our IPC endpoint forever, never just yield: a registered driver that idles here without
    // recv'ing lets a flood-storm (or any stray send) fill its 16-deep queue and sit at 16/16 FOREVER -
    // `events` stub bug, and the exact gap the flood-endpoint sweep missed for xhci's no-controller path.
    // We POLL (try_recv) rather than block on recv: a cross-core flood that must WAKE a deeply-blocked recv
    // on an AP is unreliable under QEMU TCG (the drain flaked in the flood-storm pin); the self-driven poll
    // drains every quantum with no wake needed (mirrors wait_for_port above + ehci idle_draining). Pinned by
    // the shell-test `chaos flood-storm xhci` step (xhci has no controller in QEMU, so it sits in this path).
    loop {
        {
            // BOUNDED: see MSG_DRAIN_MAX. "it stops when the sender stops" is not a bound.
            let mut drained = 0u32;
            while let Some(m) = gs::ipc::try_recv(&ctx) {
                // A radio request is answered "no device" - nothing is enumerated here (U2a).
                radio::answer_absent(ctx, &gs::ipc::Request::of(ctx, m));
                drained += 1;
                if drained >= MSG_DRAIN_MAX {
                    ctx.log("xhci: message drain hit its bound - a sender is enqueuing as fast as we retire (storm?)");
                    break;
                }
            }
        }
        gs::task::sleep_ms(ctx, IDLE_WAIT_MS);
    }
}

/// `next_event`, but also yielding the TRB POINTER the event refers to.
///
/// A Transfer Event's first eight bytes are the address of the TRB that completed. `next_event`
/// discarded them, so a caller could only match an event by SLOT - and a slot is not a question. The
/// hub's four downstream ports are probed one after another through the same endpoint, the same ring
/// and the same data buffer, so a completion for port 2's probe is indistinguishable from port 3's
/// once the pointer is thrown away. The reply is then read out of a buffer holding somebody else's
/// answer.
///
/// That is what made a connected disk report DISCONNECTED twice in a row and get dropped: not a bad
/// read, a MISATTRIBUTED one - which is also why the two-consecutive-reads guard never caught it. Two
/// stale answers are as easy to get as one.
pub(crate) fn next_event_at(
    dma: &Parts,
    mmio: &Registers,
    ir0: usize,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    max_tries: u32,
) -> Option<(u32, u32, u32, u64, u32, u32)> {
    let mut tries = 0u32;
    while tries < max_tries {
        tries += 1;
        let off = *ev_idx * TRB_SIZE;
        let ctrl = dma.event_ring.read32(off + 12);
        if (ctrl & 1) != *ev_cycle {
            continue;
        }
        let trb_type = (ctrl >> 10) & 0x3F;
        let completion = dma.event_ring.read32(off + 8) >> 24;
        // A transfer event's residual (bits 23:0) and endpoint ID (bits 20:16 of the control word):
        // which endpoint of the slot completed, and how much of its TD did not transfer (U2b).
        let residual = dma.event_ring.read32(off + 8) & 0x00FF_FFFF;
        let ep_id = (ctrl >> 16) & 0x1F;
        let slot_id = (ctrl >> 24) & 0xFF;
        let ptr = (dma.event_ring.read32(off) as u64) | ((dma.event_ring.read32(off + 4) as u64) << 32);
        *ev_idx += 1;
        if *ev_idx == EVENT_RING_TRBS {
            *ev_idx = 0;
            *ev_cycle ^= 1;
        }
        wr64(
            mmio,
            ir0 + 0x18,
            dma.event_ring.phys_at(*ev_idx * TRB_SIZE) | (1 << 3),
        );
        return Some((trb_type, completion, slot_id, ptr, ep_id, residual));
    }
    None
}

/// Poll the event ring for the next event TRB. Returns (trb_type, completion, slot_id) and advances
/// the dequeue pointer, or None.
///
/// `max_tries` bounds how many looks to take for an event whose cycle bit has flipped: the command
/// path passes a large budget (it just rang a doorbell and expects a completion imminently); the
/// **poll loop passes 1** so it is fully non-blocking - otherwise, while a key is held (no new
/// transfer events), this would busy-spin millions of times before returning `None`, starving the
/// typematic auto-repeat poll at the bottom of the loop.
///
/// The three fields every other caller wants. Delegates, so there is ONE event-ring walk: two copies
/// of a ring dequeue that must advance exactly once is a bug waiting for the second one to drift.
pub(crate) fn next_event(
    dma: &Parts,
    mmio: &Registers,
    ir0: usize,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    max_tries: u32,
) -> Option<(u32, u32, u32)> {
    next_event_at(dma, mmio, ir0, ev_idx, ev_cycle, max_tries).map(|(t, c, s, _, _, _)| (t, c, s))
}

/// Issue a command TRB and wait for its Command Completion Event, skipping any
/// intervening events (e.g. Port Status Change). Returns (completion, slot_id).
#[allow(clippy::too_many_arguments)]
fn run_command(
    ctx: &ServiceContext,
    dma: &Parts,
    mmio: &Registers,
    dboff: usize,
    ir0: usize,
    cmd_trb_off: usize,
    d0: u32,
    d1: u32,
    d2: u32,
    d3: u32,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
) -> Option<(u32, u32)> {
    dma.cmd_ring.write32(cmd_trb_off, d0);
    dma.cmd_ring.write32(cmd_trb_off + 4, d1);
    dma.cmd_ring.write32(cmd_trb_off + 8, d2);
    dma.cmd_ring.write32(cmd_trb_off + 12, d3);
    mmio.write32(dboff, 0); // command doorbell: DB Target must be 0 (the command ring), NOT a DCI like the slot doorbells (dboff + slot*4, target = endpoint DCI) elsewhere in this file

    // MATCH THE COMPLETION TO THIS COMMAND. A Command Completion Event carries the address of the
    // command TRB it completes, and this took the first completion of any command as its own. A
    // command that times out here still completes later, so its completion was read as the NEXT
    // command's, and every command after it as the one before. On the Pi 4 a retry's Enable Slot
    // reported "REFUSED (completion=4)", which Enable Slot cannot return and a dead dongle's late
    // Address Device would, and the keyboard on the next port was lost in the same walk
    // (docs/wifi-usb.md 32). `hub_port_status` matches its transfers the same way.
    let want = dma.cmd_ring.phys_at(cmd_trb_off) & !0xF;
    for _ in 0..8 {
        match next_event_at(dma, mmio, ir0, ev_idx, ev_cycle, 10_000_000) {
            Some((TRB_CMD_COMPLETION, completion, slot, ptr, _, _)) if ptr & !0xF == want => {
                return Some((completion, slot))
            }
            Some((TRB_CMD_COMPLETION, completion, _, ptr, _, _)) => {
                ctx.log_fmt(format_args!(
                    "xhci: a completion for an earlier command arrived late (completion={}, TRB {:#x}) - discarded, not taken as this one's",
                    completion, ptr));
            }
            Some((TRB_PORT_STATUS_CHANGE, _, _, _, _, _)) => {
                ctx.log("xhci: (port status change event)");
            }
            Some((t, _, _, _, _, _)) => {
                ctx.log_fmt(format_args!("xhci: (event type {})", t));
            }
            None => {
                // Said, because every caller turns this into a silent `None` with `?`.
                ctx.log_fmt(format_args!(
                    "xhci: command type {} got no completion within its bound - its completion, if it comes, will be discarded",
                    (d3 >> 10) & 0x3F));
                abort_command(ctx, dma, mmio, ir0, cmd_trb_off, d3, ev_idx, ev_cycle);
                return None;
            }
        }
    }
    ctx.log_fmt(format_args!(
        "xhci: command type {} - eight other events and no completion of its own; giving up on it",
        (d3 >> 10) & 0x3F));
    abort_command(ctx, dma, mmio, ir0, cmd_trb_off, d3, ev_idx, ev_cycle);
    None
}

/// Abort the command that got no completion, so the commands after it can run (xHCI 4.6.1.2).
///
/// **A command the controller never finished blocks the command ring**: the controller runs commands in
/// order, so every command queued after it waits behind it. This driver gave up on such a command and
/// went on issuing others, and they all got no completion too. On the T630 (2026-12-16, a chaos run) a
/// WiFi dongle killed mid-request stopped answering, Address Device to it never finished, and the Disable
/// Slot and Enable Slot after it were the "no completion" lines that followed (`backlog/fixed/131`).
///
/// The upper half of CRCR is written with the next command's address, as Linux does: some controllers act
/// on the abort only when all 64 bits are written, and one that has already stopped takes the pointer, so it
/// must name the command this driver writes next. The aborted TRB becomes a No Op, so a controller whose
/// dequeue pointer stayed on it runs nothing when the ring restarts. Its completion, and the Command Ring
/// Stopped event, are read here; anything else is left for `run_command`, which discards a completion that
/// is not its own. Returns whether the ring stopped. One that would not is a controller stuck on the
/// command's USB transaction; the caller decides what that means.
#[allow(clippy::too_many_arguments)]
fn abort_command(
    ctx: &ServiceContext,
    dma: &Parts,
    mmio: &Registers,
    ir0: usize,
    cmd_trb_off: usize,
    d3: u32,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
) -> bool {
    let op = (mmio.read32(CAP_CAPLEN_VERSION) & 0xFF) as usize;
    if mmio.read32(op + OP_CRCR) & CRCR_CRR == 0 {
        ctx.log("xhci: the command ring is not running - nothing to abort");
        return true;
    }
    let next = dma.cmd_ring.phys_at(cmd_trb_off + TRB_SIZE);
    wr64(mmio, op + OP_CRCR, (next & !0x3F) | CRCR_CA as u64 | 1);
    let stopped = spin(ctx, "CRCR.CRR to clear after Command Abort", CMD_ABORT_MS, || {
        mmio.read32(op + OP_CRCR) & CRCR_CRR == 0
    });
    if !stopped {
        ctx.log_fmt(format_args!(
            "xhci: command type {} could not be aborted - the controller is stuck on it, most likely on a device that stopped answering",
            (d3 >> 10) & 0x3F));
        return false;
    }
    dma.cmd_ring.write32(cmd_trb_off, 0);
    dma.cmd_ring.write32(cmd_trb_off + 4, 0);
    dma.cmd_ring.write32(cmd_trb_off + 8, 0);
    dma.cmd_ring.write32(cmd_trb_off + 12, (TRB_NO_OP_COMMAND << 10) | (d3 & 1));
    // The abort's own events: Command Aborted (25) on the command, Command Ring Stopped (24). Bounded.
    let mut codes = [0u32; 2];
    let mut n = 0;
    while n < codes.len() {
        match next_event_at(dma, mmio, ir0, ev_idx, ev_cycle, 1_000_000) {
            Some((TRB_CMD_COMPLETION, completion, _, _, _, _)) => { codes[n] = completion; n += 1; }
            Some(_) => {}
            None => break,
        }
    }
    ctx.log_fmt(format_args!(
        "xhci: command type {} aborted - the ring stopped and will restart at the next command (completions {:?}; 25 aborted, 24 ring stopped)",
        (d3 >> 10) & 0x3F, &codes[..n]));
    true
}

/// Switch one root port's power, where the controller can (`HCC1_PPC`). False where it cannot.
fn root_port_power(mmio: &Registers, op: usize, port: u32, on: bool) -> bool {
    if mmio.read32(CAP_HCCPARAMS1) & HCC1_PPC == 0 {
        return false;
    }
    let off = op + OP_PORTSC_BASE + (port as usize - 1) * 0x10;
    let v = mmio.read32(off) & !PORT_RW1C & !PORT_PR & !PORT_PED;
    mmio.write32(off, if on { v | PORT_PP } else { v & !PORT_PP });
    true
}

/// Let go of every device on the root ports: cut their power for `HUB_CUT_OFF_MS` where the controller
/// can switch it, and disable the ports where it cannot. Software's form of pulling the plug.
///
/// **Why.** A controller stuck on a USB transaction to a device that stopped answering does not halt, and
/// does not reset (HCRST never clears) - the T630 for fifteen minutes on 2026-10-08 (`docs/wifi-usb.md`)
/// and again on 2026-12-16, both times with the WiFi dongle on it. Pulling the dongle out ended it at once
/// on 2026-12-16 (`backlog/fixed/131`). Cutting the power also starts the device's own firmware from cold, which a
/// port reset does not. Returns how many ports it released.
fn release_root_ports(ctx: &ServiceContext, mmio: &Registers, op: usize, max_ports: u32) -> u32 {
    let ppc = mmio.read32(CAP_HCCPARAMS1) & HCC1_PPC != 0;
    let mut released = 0u32;
    let mut cut = 0u64;
    for p in 1..=max_ports {
        let off = op + OP_PORTSC_BASE + (p as usize - 1) * 0x10;
        let v = mmio.read32(off);
        if v & PORT_CCS == 0 {
            continue;
        }
        released += 1;
        if ppc && root_port_power(mmio, op, p, false) {
            if p < 64 { cut |= 1u64 << p; }
        } else {
            mmio.write32(off, (v & !PORT_RW1C & !PORT_PR) | PORT_PED);
        }
    }
    if released == 0 {
        ctx.log("xhci: no device on any root port to release");
        return 0;
    }
    ctx.log_fmt(format_args!(
        "xhci: releasing {} root port(s) with a device on them - {}",
        released,
        if ppc { "their power cut for a second, as an unplug would" }
        else { "disabled; this controller cannot switch port power, so only an unplug restarts the device itself" }));
    if cut != 0 {
        delay::hold(ctx, Budget::ms(HUB_CUT_OFF_MS));
        for p in 1..=max_ports.min(63) {
            if cut & (1u64 << p) != 0 {
                root_port_power(mmio, op, p, true);
            }
        }
    }
    released
}

/// Clear the whole Input Context before building one.
///
/// The input context (`Parts::input_ctx`) is a SINGLE buffer reused for every device and every command. Each path writes
/// only the dwords it cares about, so everything it does not write keeps whatever the PREVIOUS
/// device left there - `islot+12`, the endpoint contexts' dword0, the tail of the Input Control
/// Context. The xHCI spec requires unused fields to be zero and the xHC VALIDATES them, so a stale
/// bit is not a harmless leftover: it is a Parameter Error (completion 17) attributed to the device
/// that inherited it.
///
/// The Pi 4 made this visible. A low-speed keyboard behind the internal hub failed Address Device
/// with completion 17 while a high-speed stick on the same hub succeeded - and the keyboard is
/// addressed AFTER the stick and the hub, so it is the one that inherits the most debris.
///
/// One Input Control Context + 32 endpoint contexts is the most any command here uses.
fn clear_input_ctx(dma: &Parts, ctx_size: usize) {
    for off in (0..(33 * ctx_size)).step_by(4) {
        dma.input_ctx.write32(off, 0);
    }
}

/// EP0's Max Packet Size for a device's link speed, as the USB and xHCI specs REQUIRE it.
///
/// These are not preferences the driver gets to choose. USB 2.0 mandates 64 bytes for a high-speed
/// control endpoint and 8 for low-speed; SuperSpeed uses 512. The xHC VALIDATES the value in an
/// Address Device input context and answers an illegal one with **Parameter Error (completion 17)**.
///
/// **Full-speed starts at 8, not 64.** For FS the real value is 8, 16, 32 or 64 and is only
/// discoverable by READING the device descriptor, so xHCI 4.3.3 has software address the device with
/// 8 first and correct it afterwards. Putting 64 there is not a generous guess - it is an illegal
/// initial value the xHC answers with Parameter Error, the same completion 17 that a high-speed
/// device got from an EP0 of 8. Low-speed is always 8, high-speed always 64, SuperSpeed always 512;
/// full-speed is the one that is not simply a property of the link.
///
/// This exists as ONE function because it was three copies, and one of them had drifted: the
/// downstream (behind-a-hub) path said `_ => 8`, so every high-speed device behind the Pi 4's
/// internal VL817 hub - which is where its keyboard and its USB stick actually live - was addressed
/// with an illegal 8-byte EP0 and refused. The two root-port copies were correct, which is exactly
/// why it survived: the hub itself enumerated perfectly and only the devices behind it failed.
///
/// Commandment III: one truth, derived views. Three hand-maintained copies of a spec constant is
/// three chances to be wrong, and being wrong here is not a subtle degradation - it is a hard refusal
/// on the only devices a user actually plugs in.
fn ep0_max_packet(speed: u32) -> u32 {
    match speed {
        1 => 8,   // FULL-speed: see below - 8 INITIALLY, not 64
        2 => 8,   // low-speed: always 8
        4 => 512, // super-speed: always 512
        3 => 64,  // high-speed: always 64, mandated by USB 2.0
        _ => 8,   // unknown speed: the conservative value, never the largest
    }
}

/// Issue a control transfer on EP0 at `ep0_off` in device `dev`'s EP0 transfer
/// ring (Setup, optional IN Data, Status). `wlen == 0` means a no-data transfer.
/// Returns true on success/short-packet completion.
#[allow(clippy::too_many_arguments)]
fn control(
    dma: &Parts,
    mmio: &Registers,
    dboff: usize,
    ir0: usize,
    slot: u32,
    dev: usize,
    ep0_off: usize,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    bmreq: u32,
    breq: u32,
    wval: u32,
    widx: u32,
    wlen: u32,
    data_off: usize,
) -> bool {
    let tr = ep0_tr_off(dev) + ep0_off;
    dma.slices.write32(tr, bmreq | (breq << 8) | (wval << 16));
    dma.slices.write32(tr + 4, widx | (wlen << 16));
    dma.slices.write32(tr + 8, 8);
    let trt = if wlen > 0 { 3 } else { 0 }; // 3 = IN data stage, 0 = no data
    dma.slices.write32(
        tr + 12,
        1 | (1 << 6) | (TRB_SETUP_STAGE << 10) | (trt << 16),
    );
    let mut off = tr + 16;
    if wlen > 0 {
        let dp = dma.data_buf.phys_at(data_off);
        dma.slices.write32(off, dp as u32);
        dma.slices.write32(off + 4, (dp >> 32) as u32);
        dma.slices.write32(off + 8, wlen);
        dma.slices.write32(off + 12, 1 | (TRB_DATA_STAGE << 10) | (1 << 16)); // DIR=IN
        off += 16;
    }
    let sdir = if wlen > 0 { 0 } else { 1 }; // status dir opposite of data; no-data → IN
    dma.slices.write32(off, 0);
    dma.slices.write32(off + 4, 0);
    dma.slices.write32(off + 8, 0);
    dma.slices.write32(
        off + 12,
        1 | (1 << 5) | (TRB_STATUS_STAGE << 10) | (sdir << 16),
    );
    mmio.write32(dboff + slot as usize * 4, 1);
    for _ in 0..8 {
        match next_event(dma, mmio, ir0, ev_idx, ev_cycle, 10_000_000) {
            Some((TRB_TRANSFER_EVENT, c, _)) => return c == 1 || c == 13,
            Some(_) => {}
            None => return false,
        }
    }
    false
}

/// GET_STATUS a hub's downstream port over the hub's EP0, to notice a device unplugged from behind the
/// hub (which changes no root PORTSC). Returns `Some(connected_bit)` (wPortStatus bit 0), or `None` on
/// a transfer failure (treated as "unknown", not a disconnect). The hub's EP0 ring is managed with a
/// persistent producer cursor `cur` + cycle `pcs` and a Link TRB at the ring tail, so the check can run
/// indefinitely without overrunning the one-page ring. Only the hub's own completion - the TRB it
/// posted - is accepted. Any other transfer event (a keystroke, or a late answer to an earlier probe)
/// is filed in the mailbox and the probe ABANDONED, so the caller delivers it at once
/// (`deliver_hid_report`) rather than misreading it as status.
#[allow(clippy::too_many_arguments)]
fn hub_port_status(
    ctx: &ServiceContext,
    dma: &Parts,
    mmio: &Registers,
    dboff: usize,
    ir0: usize,
    hub_slot: u32,
    hub_dev: usize,
    hub_port: u32,
    cur: &mut usize,
    pcs: &mut u32,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    eaten: &mut EvMail,
    // Set when the probe gave up its own transfer to deliver someone else's completion. NOT a
    // failure: it is evidence of nothing, and must never feed an absence or wedge counter.
    abandoned: &mut bool,
    // Latch so a FAILED transfer completion is reported once per hub rather than once per probe.
    cc_logged: &mut bool,
    // Consecutive hub-probe failures across ALL ports of a hub. A halt is a property of the shared
    // EP0 endpoint, so every port's probe fails together - which makes any of them evidence, and the
    // count meaningful only when unbroken (a single success resets it). Owned above `'reenum`, not a
    // static (Invariant 9, backlog/fixed/80 D9).
    probe_fails: &mut u32,
) -> Option<bool> {
    const RING: usize = 0x1000;
    let base = ep0_tr_off(hub_dev);
    // If the 3-TRB GET_STATUS would not fit before the ring end, wrap: write a Link TRB AT the current
    // cursor (which is where the controller's dequeue sits - so no stale gap for it to stop on),
    // pointing back to base with Toggle Cycle, then reset the cursor + flip the producer cycle. The
    // `>=` keeps the cursor strictly below RING, so the Link (16 bytes) always fits at the tail.
    if *cur + 3 * 0x10 >= RING {
        let bp = dma.slices.phys_at(base);
        dma.slices.write32(base + *cur, bp as u32);
        dma.slices.write32(base + *cur + 4, (bp >> 32) as u32);
        dma.slices.write32(base + *cur + 8, 0);
        dma.slices.write32(base + *cur + 12, (TRB_LINK << 10) | (1 << 1) | *pcs);
        *cur = 0;
        *pcs ^= 1;
    }
    // RESYNCHRONISE before asking again.
    //
    // A probe that gave up leaves an UNRETIRED TD on this hub's EP0. Its completion lands later and
    // is filed in the mailbox by whichever consumer dequeues it. If we post a fresh TD without
    // clearing that, the next completion we accept is the PREVIOUS question's answer - about a
    // possibly different port, with a stale data buffer - and every probe from then on is one
    // behind. That is a lockstep desync, and it is exactly the bug `fs` had (replies matched by
    // arrival order: "run `ls` twice and it is out of step").
    //
    // So: take any pending answer for this hub and DISCARD it explicitly. It answers a question we
    // already abandoned, and acting on it would be worse than not having it.
    if let Some(stale) = eaten.take(hub_slot) {
        let _ = stale;
    }
    let tr = base + *cur;
    let c = *pcs;
    // Setup: GET_STATUS(port) - bmRequestType 0xA3 (class, other, IN), bRequest 0, wValue 0,
    // wIndex = port, wLength 4.
    dma.slices.write32(tr, 0xA3);
    dma.slices.write32(tr + 4, hub_port | (4 << 16));
    dma.slices.write32(tr + 8, 8);
    dma.slices.write32(tr + 12, c | (1 << 6) | (TRB_SETUP_STAGE << 10) | (3 << 16)); // IDT, TRT=IN
                                                                              // Data: 4 bytes IN into the probe's own landing area (`Parts::probe`).
    let dp = dma.probe.phys();
    dma.slices.write32(tr + 16, dp as u32);
    dma.slices.write32(tr + 20, (dp >> 32) as u32);
    dma.slices.write32(tr + 24, 4);
    dma.slices.write32(tr + 28, c | (TRB_DATA_STAGE << 10) | (1 << 16)); // DIR=IN
                                                                  // Status: OUT (opposite of the IN data stage), IOC.
    dma.slices.write32(tr + 32, 0);
    dma.slices.write32(tr + 36, 0);
    dma.slices.write32(tr + 40, 0);
    dma.slices.write32(tr + 44, c | (1 << 5) | (TRB_STATUS_STAGE << 10));
    // THE ADDRESS OF THE TRB THAT WILL COMPLETE. IOC is on the status stage, so the Transfer Event
    // this probe is waiting for carries exactly this pointer - and matching on it is what tells our
    // answer apart from the previous port's. See `next_event_at`.
    let want_trb = dma.slices.phys_at(tr + 32);
    *cur += 3 * 0x10;
    mmio.write32(dboff + hub_slot as usize * 4, 1); // ring the hub's EP0 doorbell (DCI 1)
    for _ in 0..8 {
        // A hub port-status probe that will FAIL should fail fast.
        //
        // This ran to 5_000_000 poll iterations, eight times over - and a probe against a port whose
        // device has been pulled fails EVERY time, every hub poll, on the loop that also polls the
        // keyboard. So an unplugged stick did not merely stop working, it made typing worse for as
        // long as it stayed unplugged, which is exactly the "keyboard gets laggy after a while" this
        // driver kept being reported for.
        //
        // 64k iterations is ample for a hub that is going to answer - it answers in the first few -
        // and cheap for one that is not. The removal is still detected; it just costs a fraction of
        // the time to conclude.
        // Wait on the CLOCK, not on an iteration count.
        //
        // This read `next_event(.., 65_536)`, and the comment above defended it: "64k iterations is
        // ample for a hub that is going to answer." That is the count-is-not-a-duration error, for
        // the seventh time on this port. 64k reads of DMA memory take however long 64k reads happen
        // to take - and that shrinks exactly when the keyboard's interrupt traffic is competing for
        // the same event ring. So the probe gave up BEFORE a transfer that was still in flight.
        //
        // The evidence is decisive: the boot with the stick already attached logged ZERO probe
        // failures, and the loaded run logged 1530. Same code, same board, different amount of
        // competing traffic. It also explains why `chaos max-carnage` fixed it - a re-init quiets
        // the ring long enough for 64k spins to once again outlast a 1 ms transfer.
        //
        // 10 ms is generous for a hub that answers in about one, and it is the same 10 ms on a fast
        // board and a slow one. It stays SHORT deliberately: this runs per port per pass, and a long
        // wait on a hub that will never answer is what made typing lag while the stick was out.
        //
        // The deadline is `gs::driver::wait`'s, PACED: it sleeps the millisecond itself (`pause`), so
        // on an uncalibrated clock the bound is the ten looks that fit the budget. Built by hand from
        // `duration_cycles` it floored to one tick there, and the probe gave up after one look.
        let mut deadline =
            wait::Deadline::paced(ctx, Budget::ms(PROBE_ANSWER_MS), Budget::ms(1));
        let mut ev;
        loop {
            ev = next_event_at(dma, mmio, ir0, ev_idx, ev_cycle, 4_096);
            if ev.is_some() || deadline.expired() {
                break;
            }
            // SLEEP between polls - not yield, and not spin.
            //
            // Three versions of this loop, and the middle one was mine and the worst:
            //   spin        -> 50 ms of this task burning a core          (~15%)
            //   yield_cpu   -> 50 ms of SCHEDULER THRASH                  (~70%)
            //   sleep       -> the task is not runnable at all            (this)
            //
            // `yield_cpu` hands the core back but leaves the task READY, so the scheduler picks it
            // straight back up and it yields again - same wall time, now with a scheduler round trip
            // per iteration, and the task charged for every tick it is scheduled. It measured WORSE
            // than the busy-wait it replaced, which is the honest reason this comment exists.
            //
            // `pause` sleeps one 1 ms pace, which the kernel floors to one 10 ms tick
            // (`cycles_to_ticks` clamps sub-quantum requests), so the core is genuinely free. Against
            // the 10 ms budget a hub gets a look before the sleep and one after - ample, because a probe
            // that is going to answer answers in about a millisecond, and one that is not was going to
            // burn the whole budget either way.
            //
            // Measured, after four measurements that each refuted something else: of 10064 ms of work
            // in 60 s, the hub segment held 10061 - 99.97% - at ~60 ms per pass, which is
            // PROBE_ANSWER_MS plus overhead. So a probe that does not get an immediate answer spins
            // its ENTIRE budget (50 ms then) at full tilt, on nearly every pass. That is the 13-16% CPU, and
            // it is why adjusting wake rates never moved it: the cost was never how OFTEN the loop
            // ran, it was one busy-wait inside it.
            //
            // Sleeping keeps the deadline exactly as it was - the wait is still bounded by the clock
            // and still returns the same answers (Commandment VIII) - while letting the core run
            // something else, or idle. The same fix this driver already received once, on the Wyse,
            // where a busy-spin held a core at 100%.
            deadline.pause();
        }
        match ev {
            // SLOT AND TRB, not slot alone. A hub's four downstream ports are probed one after
            // another through the same endpoint, the same ring and the same data buffer, so an event
            // for the PREVIOUS port's probe matches on slot perfectly - and the buffer then holds
            // that port's answer, read as this one's. A connected disk reported DISCONNECTED twice
            // running and was dropped; the two-consecutive-reads guard could not help, because two
            // misattributed answers are no harder to get than one.
            Some((TRB_TRANSFER_EVENT, cc, sid, ptr, _, _)) if sid == hub_slot && ptr == want_trb => {
                if cc == 1 || cc == 13 {
                    return Some(dma.probe.read16(0) & 1 != 0); // wPortStatus bit0 = connect
                }
                // The transfer came back FAILED, and this used to return a bare `None` - identical
                // to "no answer arrived", which is a completely different fact (§26.7: a failure
                // must not be indistinguishable from an absence).
                //
                // It matters here specifically: a STALL halts EP0, and a halted endpoint retires
                // NOTHING afterwards, so every later probe on this hub times out forever. That looks
                // exactly like "the answers are being eaten" from the outside, and the two want
                // opposite fixes. Printing the completion code separates them in one line.
                //
                // Once per hub, not per probe: a halted endpoint fails every probe, and this must
                // report a fault, not become one.
                if !*cc_logged {
                    *cc_logged = true;
                    // Carry the RING POSITION, because that is what distinguishes the two live
                    // theories about why the controller calls our TRB malformed, and no amount of
                    // re-reading the TRB construction separates them:
                    //
                    //   - `cur` just past a wrap (small, with pcs 0) points at the Link TRB / cycle
                    //     handover - the probe and the enumeration path share this ring and write
                    //     the cycle bit by different rules;
                    //   - `cur` anywhere, pcs 1, points at the TRB fields themselves or the data
                    //     buffer, and the wrap is innocent.
                    //
                    // Two numbers already in hand, on a line that already prints. This is the fourth
                    // time here that a measurement settled in one boot what argument could not.
                    ctx.log_fmt(format_args!(
                        "xhci: hub slot {} port {} status transfer FAILED (cc {}) at ring cur={:#x} \
                         pcs={} - not a timeout; repairing the endpoint now",
                        hub_slot, hub_port, cc, *cur, *pcs
                    ));
                }
                // REPAIR NOW. A failed completion halts EP0, and a halted endpoint retires nothing
                // afterwards - so every later probe on this hub times out and hot-plug is dead until
                // something else resets it.
                //
                // The caller already has that repair (reset_endpoint + Set TR Dequeue + reseed the
                // cursor); it just fires on 200 consecutive silent failures, which at this probe rate
                // is ~35 seconds of dead detection. That threshold is right for INFERRING a halt from
                // silence, and it must stay: an abandoned or merely slow probe is evidence of
                // nothing, and a low threshold would reset a healthy endpoint because someone typed.
                //
                // But this is not an inference. The controller has just told us the transfer failed,
                // which is positive evidence, so the wait buys nothing. Arming the counter one short
                // of its threshold makes the caller's existing check fire on this very probe -
                // reusing the proven repair rather than adding a second path to the same place.
                *probe_fails = 199;
                return None;
            }
            // A transfer event that is NOT this probe's. Two kinds land here now:
            //   - a stray HID transfer event (a keystroke landing in this check window), which is
            //     what this arm was written for;
            //   - a transfer event on our OWN hub slot whose TRB pointer is somebody else's probe -
            //     the late answer to a port we already gave up on. It used to be accepted as this
            //     port's answer, buffer and all, which is the misattribution being fixed.
            // Both are handled the same way: record the slot so the caller re-arms that endpoint,
            // and do not treat it as an answer to the question actually asked.
            Some((TRB_TRANSFER_EVENT, cc, sid, ptr, ep, res)) => {
                eaten.put(sid, ep, cc, res, ptr);
                // ABANDON THE PROBE and let the caller deliver the keystroke NOW.
                //
                // This used to keep waiting for its own event, so a key pressed during a probe sat
                // undelivered until the probe finished - up to PROBE_ANSWER_MS (50 ms then) later. That is
                // the stutter felt while typing continuously: a 13 ms poll cadence with occasional
                // 50 ms hitches on top.
                //
                // The report is not lost either way (the caller delivers every `eaten` slot before
                // re-arming, 6ab4a926); the difference is WHEN. Returning immediately puts it on
                // screen this pass instead of after the wait.
                //
                // Cost: the probe is abandoned, so a hub port is not checked this cycle. That is
                // cheap - probes run every HUB_POLL_MS and a `None` concludes NOTHING (a failed
                // question is not an answer, 9af9ab4b), so the next cycle simply asks again. Input
                // is the interactive path; a removal noticed 500 ms later is not felt.
                //
                // FLAGGED as abandoned, because the caller cannot tell otherwise and the guard I
                // first wrote (`None if eaten.have != 0`) did not work: `eaten` is re-zeroed every pass
                // (see its declaration), so a probe abandoned on pass N looked like a genuine failure
                // on pass N+1. The counters then walked to 200, declared a HALTED endpoint that was
                // running perfectly well, and the Reset Endpoint came back Context State Error - the
                // controller telling us the endpoint was never halted. The disk was dropped and the
                // whole controller re-initialised, every ~195 s. That was this change's doing.
                *abandoned = true;
                return None;
            }
            Some(_) => {} // a non-transfer event (port change, command) - ignore; keep waiting
            None => {
                // A probe that got no completion. NOT logged per occurrence any more.
                //
                // This printed cursor/cycle state on every failure while the dequeue desync was being
                // hunted, and it earned that: the frozen `ev_idx` against a climbing `cur` is what
                // identified a halted endpoint. But a transient failure is now harmless and handled,
                // so the line had no consumer left - 550 of them in one session, 4% of the serial log,
                // emitted from the loop that also polls the keyboard.
                //
                // The escalations still report themselves, which is where the information belongs:
                // `unreachable 20x` when it starts looking persistent, and `unreachable 200x -
                // resetting it` when the endpoint is repaired. Silence here means "transient, and
                // something is counting".
                return None;
            }
        }
    }
    None
}

/// Configure an already-addressed device AS A HUB so the controller will route downstream traffic
/// through it: a Configure Endpoint command that sets the slot-context Hub bit, Number of Ports, MTT
/// (multi-TT), and TT Think Time (xHCI 4.6.5 / 6.2.2). Runs after the hub is Address'd +
/// Set_Configuration'd. `route` is 0 for a hub on a root port (recursion passes the parent's route).
#[allow(clippy::too_many_arguments)]
fn configure_as_hub(
    ctx: &ServiceContext,
    dma: &Parts,
    mmio: &Registers,
    dboff: usize,
    ir0: usize,
    ctx_size: usize,
    slot: u32,
    dev_idx: usize,
    speed: u32,
    route: u32,
    root_port: u32,
    nports: u8,
    mtt: bool,
    ttt: u32,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    cmd_idx: &mut usize,
) -> bool {
    let islot = ctx_size;
    let iep0 = 2 * ctx_size;
    clear_input_ctx(dma, ctx_size);
    dma.input_ctx.write32(0, 0); // Drop flags
    dma.input_ctx.write32(4, 0b11); // Add: slot + EP0
                                          // Slot dword0: Context Entries=1, Hub=1 (bit 26), MTT (bit 25), Speed (bits 23:20), Route (19:0).
    dma.input_ctx.write32(
        islot,
        (1 << 27) | (1 << 26) | (if mtt { 1 << 25 } else { 0 }) | (speed << 20) | (route & 0xFFFFF),
    );
    // Slot dword1: Number of Ports [31:24], Root Hub Port Number [23:16].
    dma.input_ctx.write32(islot + 4, ((nports as u32) << 24) | (root_port << 16));
    // Slot dword2: TT Think Time [17:16].
    dma.input_ctx.write32(islot + 8, (ttt & 0x3) << 16);
    // Re-specify EP0 (Add A1 set) so the command carries a valid endpoint-0 context.
    let ep0_tr = dma.slices.phys_at(ep0_tr_off(dev_idx));
    let max_packet = ep0_max_packet(speed);
    dma.input_ctx.write32(iep0 + 4, (3 << 1) | (4 << 3) | (max_packet << 16));
    dma.input_ctx.write32(iep0 + 8, (ep0_tr as u32 & !0xF) | 1);
    dma.input_ctx.write32(iep0 + 12, (ep0_tr >> 32) as u32);
    dma.input_ctx.write32(iep0 + 16, 8);
    let in_phys = dma.input_ctx.phys();
    let cmd_off = *cmd_idx * TRB_SIZE;
    *cmd_idx += 1;
    let ce = run_command(
        ctx,
        dma,
        mmio,
        dboff,
        ir0,
        cmd_off,
        in_phys as u32,
        (in_phys >> 32) as u32,
        0,
        (TRB_CONFIGURE_ENDPOINT << 10) | (slot << 24) | 1,
        ev_idx,
        ev_cycle,
    )
    .map(|(c, _)| c)
    .unwrap_or(0);
    ctx.log_fmt(format_args!(
        "xhci: hub configure (Hub bit, {} ports, mtt={}, ttt={}) completion={}",
        nports, mtt, ttt, ce
    ));
    ce == 1
}

/// Address a device that sits BEHIND a hub, into per-device slice `dev_idx`, via a **route string**
/// (the path of hub-port numbers) and - for a low/full-speed device behind a high-speed hub - the
/// **parent-TT** fields (the hub's slot + port), so the controller runs split transactions for it
/// (xHCI 6.2.2). Enable Slot -> build the input slot context (route, speed, root port, TT) -> Address
/// Device -> read the device descriptor. Returns `(slot, vid, pid, class)` on success. This is the
/// downstream analogue of `enumerate_one`'s root-port addressing; the hard, fiddly part of hub support.
#[allow(clippy::too_many_arguments)]
fn address_downstream(
    ctx: &ServiceContext,
    dma: &Parts,
    mmio: &Registers,
    dboff: usize,
    ir0: usize,
    ctx_size: usize,
    dev_idx: usize,
    route: u32,
    root_port: u32,
    speed: u32,
    parent_slot: u32,
    parent_port: u32,
    ttt: u32,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    cmd_idx: &mut usize,
) -> Option<(u32, u16, u16, u8)> {
    // Enable Slot.
    let cmd_off = *cmd_idx * TRB_SIZE;
    *cmd_idx += 1;
    let (comp, slot) = run_command(
        ctx,
        dma,
        mmio,
        dboff,
        ir0,
        cmd_off,
        0,
        0,
        0,
        (TRB_ENABLE_SLOT << 10) | 1,
        ev_idx,
        ev_cycle,
    )?;
    if comp != 1 {
        // Name the RESOURCE failure here. The caller's only report is "Address Device FAILED
        // (route/TT)", which points at the route string and the transaction translator - the two
        // genuinely hard things to get right, and so the two a reader will go and re-derive. But
        // Enable Slot runs BEFORE either is used: completion 9 is No Slots Available, and the honest
        // reading of it is "the controller has no slot left", usually because a Disable Slot failed
        // and leaked them. Report the layer that actually refused, not the one that looks guilty.
        ctx.log_fmt(format_args!(
            "xhci: Enable Slot REFUSED (completion={}) for the device on hub port {} - {}",
            comp,
            parent_port,
            if comp == 9 {
                "controller has NO SLOTS LEFT (see any leaked-slot lines above); NOT a route/TT fault"
            } else {
                "the controller rejected the request; NOT a route/TT fault"
            }
        ));
        return None;
    }
    // Input context: Add slot + EP0.
    let islot = ctx_size;
    let iep0 = 2 * ctx_size;
    clear_input_ctx(dma, ctx_size);
    dma.input_ctx.write32(0, 0);
    dma.input_ctx.write32(4, 0b11);
    // Slot dword0: Context Entries=1, Speed [23:20], Route String [19:0]. (Not a hub, no MTT.)
    dma.input_ctx.write32(islot, (1 << 27) | (speed << 20) | (route & 0xFFFFF));
    // Slot dword1: Root Hub Port Number [23:16] (the root port the whole chain hangs off).
    dma.input_ctx.write32(islot + 4, root_port << 16);
    // Slot dword2: TT fields for a low/full-speed device (speed 1 or 2) behind a high-speed hub -
    // TT Hub Slot ID [7:0], TT Port Number [15:8], TT Think Time [17:16].
    // TT Hub Slot ID [7:0] and TT Port Number [15:8] name the high-speed hub that translates for this
    // low/full-speed device. TT Think Time [17:16] is deliberately NOT set here.
    //
    // xHCI 6.2.2 is explicit: TTT "shall be '0' if this device is not a High-speed hub". It is a
    // property of the HUB, and it belongs in the HUB's own slot context - which `configure_as_hub`
    // already sets. Stamping it into the DEVICE's slot context is an illegal field value, answered
    // with Parameter Error (completion 17).
    //
    // That is exactly the shape the Pi 4 showed: the high-speed stick on the same hub enumerated
    // fine because its whole TT block is zero, while the low-speed keyboard - the only device that
    // populates these fields at all - was refused. The dump proved it, after two fixes aimed at EP0
    // from reasoning alone had missed:
    //
    //     slot 0x08200004 0x00010000 0x00030401   <- dword2 bits 17:16 = 3, and must be 0
    //
    // Every other field in that dump was already correct.
    let tt = if speed == 1 || speed == 2 {
        let _ = ttt; // the hub's think time; NOT this device's business (see above)
        (parent_slot & 0xFF) | ((parent_port & 0xFF) << 8)
    } else {
        0
    };
    dma.input_ctx.write32(islot + 8, tt);
    // EP0 context.
    let ep0_tr = dma.slices.phys_at(ep0_tr_off(dev_idx));
    let max_packet = ep0_max_packet(speed);
    dma.input_ctx.write32(iep0 + 4, (3 << 1) | (4 << 3) | (max_packet << 16));
    dma.input_ctx.write32(iep0 + 8, (ep0_tr as u32 & !0xF) | 1);
    dma.input_ctx.write32(iep0 + 12, (ep0_tr >> 32) as u32);
    dma.input_ctx.write32(iep0 + 16, 8);
    dma.dcbaa.write64(
        slot as usize * 8,
        dma.slices.phys_at(device_ctx_off(dev_idx)),
    );
    // Address Device.
    let in_phys = dma.input_ctx.phys();
    let cmd_off = *cmd_idx * TRB_SIZE;
    *cmd_idx += 1;
    let (comp, _) = match run_command(
        ctx,
        dma,
        mmio,
        dboff,
        ir0,
        cmd_off,
        in_phys as u32,
        (in_phys >> 32) as u32,
        0,
        (TRB_ADDRESS_DEVICE << 10) | (slot << 24) | 1,
        ev_idx,
        ev_cycle,
    ) {
        Some(r) => r,
        // No completion at all: the slot Enable Slot gave is still the controller's, as on a failure.
        None => {
            ctx.log_fmt(format_args!(
                "xhci: downstream Address Device got no completion (route={:#x}) - releasing slot {}", route, slot));
            disable_slot(ctx, dma, mmio, dboff, ir0, slot, ev_idx, ev_cycle, cmd_idx);
            return None;
        }
    };
    if comp != 1 {
        ctx.log_fmt(format_args!(
            "xhci: downstream Address Device failed (completion={}, route={:#x}, speed={}, ep0_mps={}; releasing slot {})",
            comp, route, speed, ep0_max_packet(speed), slot
        ));
        // Completion 17 is Parameter Error: the xHC rejected a FIELD, and it does not say which. Dump
        // the context we built so the answer is read off the log rather than reasoned toward. The slot
        // dwords carry route/speed/context-entries, the root port, and the TT triple that only a
        // low/full-speed device behind a high-speed hub uses - which is precisely the case that fails
        // here while a high-speed device on the same hub succeeds.
        let islot = ctx_size;
        let iep0 = 2 * ctx_size;
        ctx.log_fmt(format_args!(
            "xhci:   input ctrl add={:#010x} drop={:#010x} | slot {:#010x} {:#010x} {:#010x} {:#010x}",
            dma.input_ctx.read32(4), dma.input_ctx.read32(0),
            dma.input_ctx.read32(islot), dma.input_ctx.read32(islot + 4), dma.input_ctx.read32(islot + 8), dma.input_ctx.read32(islot + 12)));
        ctx.log_fmt(format_args!(
            // Print what was WRITTEN, decoded from the slot context - not the arguments that went
            // in. The first version printed `ttt` the parameter beside the dumped dwords, and I read
            // it as the field's value: it showed 3 while the context correctly held 0, and I spent a
            // night believing a fix had not applied when it had. A diagnostic that mixes inputs with
            // observations is worse than one that omits them.
            "xhci:   ep0 {:#010x} {:#010x} {:#010x} {:#010x} {:#010x} | written tt_slot={} tt_port={} ttt={} (hub's own ttt={})",
            dma.input_ctx.read32(iep0), dma.input_ctx.read32(iep0 + 4), dma.input_ctx.read32(iep0 + 8),
            dma.input_ctx.read32(iep0 + 12), dma.input_ctx.read32(iep0 + 16),
            dma.input_ctx.read32(islot + 8) & 0xFF,
            (dma.input_ctx.read32(islot + 8) >> 8) & 0xFF,
            (dma.input_ctx.read32(islot + 8) >> 16) & 0x3,
            ttt));
        // RELEASE THE SLOT. Enable Slot succeeded, so the controller holds one for this device. With three
        // attempts per port, a failed port held three slots until the next controller reset, and a hub with
        // several failed ports could run a pass short of them. Linux frees the device, and its slot, each
        // time a `hub_port_connect` attempt fails.
        disable_slot(ctx, dma, mmio, dboff, ir0, slot, ev_idx, ev_cycle, cmd_idx);
        return None;
    }
    delay::hold_parked(ctx, Budget::ms(ADDRESS_RECOVERY_MS));
    // Read the device descriptor over the downstream slice's EP0 ring (offset 0).
    if !control(
        dma,
        mmio,
        dboff,
        ir0,
        slot,
        dev_idx,
        0,
        ev_idx,
        ev_cycle,
        0x80,
        6,
        0x0100,
        0,
        18,
        0,
    ) {
        // Addressed but silent: the same slot, released for the same reason.
        ctx.log_fmt(format_args!(
            "xhci: downstream device on hub port {} addressed but its device descriptor did not arrive - releasing slot {}",
            parent_port, slot));
        disable_slot(ctx, dma, mmio, dboff, ir0, slot, ev_idx, ev_cycle, cmd_idx);
        return None;
    }
    let ids = dma.data_buf.read32(8);
    let class = dma.data_buf.read8(4);
    Some((slot, (ids & 0xFFFF) as u16, (ids >> 16) as u16, class))
}

/// Given a device that already has an addressed slot and a working EP0 - either a root-port device
/// addressed by `enumerate_one` or a downstream device addressed by `address_downstream` - read its
/// configuration descriptor and, if it exposes a boot-protocol HID interrupt-IN endpoint, Configure
/// Endpoint + Set Configuration + Set Protocol(boot) + arm the interrupt ring. Returns
/// `(Some(Hid), cfg_val)` when a keyboard/mouse was bound, `(None, cfg_val)` when the device has no
/// boot-HID endpoint (a hub - the caller reuses `cfg_val` for its own Set_Configuration), or
/// `(None, 0)` if the config descriptor could not be read.
///
/// The slot-context fields (`route`, `root_port`, `parent_slot`, `parent_port`, `ttt`) are threaded
/// through because Configure Endpoint re-supplies the slot context (its Context Entries grows to cover
/// the new endpoint), and a downstream device's routing depends on that context still carrying its
/// route string + parent-TT. A root-port device passes route=0, root_port=port, parent_*=0, ttt=0, so
/// this reduces to the plain (no-route, no-TT) form.
#[allow(clippy::too_many_arguments)]
fn read_config_and_bind(
    ctx: &ServiceContext,
    dma: &Parts,
    mmio: &Registers,
    dboff: usize,
    ir0: usize,
    ctx_size: usize,
    slot: u32,
    dev_idx: usize,
    speed: u32,
    port: u32,
    route: u32,
    root_port: u32,
    parent_slot: u32,
    parent_port: u32,
    ttt: u32,
    // The device descriptor's ID word (VID low, PID high): the WiFi dongle is bound by it (U2a).
    ids: u32,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    cmd_idx: &mut usize,
) -> (Option<Hid>, Option<msc::Disk>, Option<radio::Radio>, u8) {
    // Get Configuration Descriptor (64 bytes) at EP0 ring offset 48 - contiguous after the 3-TRB
    // device-descriptor read at offset 0 - then walk it for the boot-HID interrupt-IN endpoint.
    let cfg_phys = dma.config_buf.phys();
    let tr = ep0_tr_off(dev_idx) + 48;
    dma.slices.write32(tr, 0x80 | (6 << 8) | (0x0200 << 16));
    dma.slices.write32(tr + 4, 64 << 16);
    dma.slices.write32(tr + 8, 8);
    dma.slices.write32(tr + 12, 1 | (1 << 6) | (TRB_SETUP_STAGE << 10) | (3 << 16));
    dma.slices.write32(tr + 16, cfg_phys as u32);
    dma.slices.write32(tr + 20, (cfg_phys >> 32) as u32);
    dma.slices.write32(tr + 24, 64);
    dma.slices.write32(tr + 28, 1 | (TRB_DATA_STAGE << 10) | (1 << 16));
    dma.slices.write32(tr + 32, 0);
    dma.slices.write32(tr + 36, 0);
    dma.slices.write32(tr + 40, 0);
    dma.slices.write32(tr + 44, 1 | (1 << 5) | (TRB_STATUS_STAGE << 10));
    mmio.write32(dboff + slot as usize * 4, 1);
    let mut cfg_ok = false;
    for _ in 0..8 {
        match next_event(dma, mmio, ir0, ev_idx, ev_cycle, 10_000_000) {
            Some((TRB_TRANSFER_EVENT, c, _)) => {
                cfg_ok = c == 1 || c == 13;
                break;
            }
            Some(_) => {}
            None => break,
        }
    }
    if !cfg_ok {
        ctx.log("xhci: Get Config Descriptor failed");
        return (None, None, None, 0);
    }
    // Walk config -> interface -> endpoint; bind the boot keyboard (class 3, proto 1) or mouse
    // (proto 2) interface's interrupt-IN endpoint, not whichever endpoint comes last.
    let total = ((dma.config_buf.read32(0) >> 16) & 0xFFFF) as usize;
    let mut i = 0usize;
    let mut ep_addr = 0u8;
    let mut ep_mps = 0u16;
    let mut ep_interval = 0u8;
    let mut cfg_val = 0u8;
    let mut hid_proto = 0u8;
    let mut kbd_iface = 0u8;
    let mut cur_hid = false;
    // The FIRST interface class seen, kept only so the give-up path below can say what this was. The
    // loop already reads it to decide `cur_hid`; nothing else needed it until a device nothing claims
    // had to be reported rather than dropped.
    let mut first_iclass: Option<u8> = None;
    while i + 2 <= total && i < 200 {
        let blen = dma.config_buf.read8(i) as usize;
        let dtype = dma.config_buf.read8(i + 1);
        if blen == 0 {
            break;
        }
        match dtype {
            2 => cfg_val = dma.config_buf.read8(i + 5),
            4 => {
                let iclass = dma.config_buf.read8(i + 5);
                let iproto = dma.config_buf.read8(i + 7);
                if first_iclass.is_none() {
                    first_iclass = Some(iclass);
                }
                cur_hid = iclass == 3 && (iproto == 1 || iproto == 2);
                if cur_hid {
                    hid_proto = iproto;
                    kbd_iface = dma.config_buf.read8(i + 2);
                }
            }
            5 => {
                let addr = dma.config_buf.read8(i + 2);
                let attr = dma.config_buf.read8(i + 3);
                if cur_hid && attr & 0x3 == 0x3 && addr & 0x80 != 0 && ep_addr == 0 {
                    ep_addr = addr;
                    ep_mps = dma.config_buf.read16(i + 4);
                    ep_interval = dma.config_buf.read8(i + 6);
                }
            }
            _ => {}
        }
        i += blen;
    }
    if ep_addr == 0 {
        // THE WIFI DONGLE (U2a), by its VID:PID - a vendor-class device has no class to match on. It is
        // configured and KEPT, its slot and slice with it, and served to `wifi-usb` (`radio.rs`): EP0 for
        // its registers, and the bulk endpoints configured below for its frames (U2b, U2c).
        // AND ANY VENDOR-SPECIFIC DEVICE, for an installed driver package that names it (`radio::binds`). It is bound
        // exactly as the dongle is - the same slot, slice, rings and `usbfn` - and the supervisor decides from the
        // host's report which driver it gets, if any. The log names it by what it is (`radio::what`): the dongle keeps the
        // wording documents quote, and any other device is "the bound USB device".
        if radio::binds(ids, first_iclass) {
            if control(
                dma, mmio, dboff, ir0, slot, dev_idx, 96, ev_idx, ev_cycle, 0x00, 9, cfg_val as u32, 0, 0, 0,
            ) {
                if radio::is_radio(ids) {
                    ctx.log_fmt(format_args!(
                        "xhci: the WiFi dongle {:04x}:{:04x} on port {} (slot {}) - configured, bound as the radio for wifi-usb (U2a)",
                        ids & 0xFFFF, ids >> 16, port, slot));
                } else {
                    ctx.log_fmt(format_args!(
                        "xhci: USB device {:04x}:{:04x} on port {} (slot {}), vendor-specific - configured, bound for a driver of its own",
                        ids & 0xFFFF, ids >> 16, port, slot));
                }
                // THE PAGE AFTER ITS EP0 RING IS ZEROED, because the dongle's EP0 ring wraps (every other
                // device's runs a few transfers and never reaches its end) and the VL805 reads past a
                // ring's end: up to four TRBs from the next page, even past a Link TRB on a page boundary,
                // and may use them later without reading them again. Linux enables a quirk for exactly
                // this on the VL805 (`XHCI_TRB_OVERFETCH`, a dummy page after every ring segment). Here the
                // next page is this slice's interrupt-ring page, which the dongle has no interrupt endpoint
                // for (since U2b it is the bulk IN's receive buffer, never a ring) and an earlier device's
                // TRBs may still fill. It was added for the Pi 4's TRB Error at the wrap and did
                // NOT cure it (the cause is below); kept because the overfetch is documented for this part.
                for i in (0..0x1000).step_by(4) {
                    dma.slices.write32(int_tr_off(dev_idx) + i, 0);
                }
                // AND THE REST OF ITS OWN EP0 RING, from where `radio.rs` starts writing to the page's
                // end. A ring's unwritten slots must read as not yet given to the controller - cycle 0
                // against our 1, as Linux gets by zeroing every ring it allocates - and this page is a
                // reused slice's: what an earlier device left there can carry cycle 1. The Pi 4 showed it
                // (2026-10-06): the controller finished the TD before 0xff0, went on to 0xff0 before this
                // host had written its Link there, found a leftover TRB it was allowed to run, and stopped
                // on it with a TRB Error - its dequeue pointer at 0xff0, cycle 1. Every other device's
                // EP0 ring stays near its start, which is why only the dongle, the one that wraps, met it.
                for i in (radio::EP0_RUNTIME_START..0x1000).step_by(4) {
                    dma.slices.write32(ep0_tr_off(dev_idx) + i, 0);
                }
                let mut r = radio::Radio::new(slot, dev_idx, port, ids);
                // U2b: its bulk IN, found in the configuration descriptor read above and configured, so
                // frames can be received. Bound either way: `wifi-usb` reaches the chip over EP0 without
                // it, and says itself that receive did not start.
                // U2c: and its bulk OUTs, in the same Configure Endpoint, so frames can be sent.
                let eps = radio::parse_eps(&dma.config_buf, 0, 64);
                if eps.in_addr == 0 {
                    ctx.log_fmt(format_args!("xhci: {}'s configuration names no bulk IN - receive will not start", radio::what(ids)));
                } else {
                    let in_dci = (eps.in_addr & 0xF) as u32 * 2 + 1;
                    let mut out_dci = [0u32; 3];
                    for (i, &a) in eps.outs[..eps.n_out].iter().enumerate() {
                        out_dci[i] = (a & 0xF) as u32 * 2;
                    }
                    if configure_radio_bulk(ctx, dma, mmio, dboff, ir0, ctx_size, slot, dev_idx, speed, route,
                                            root_port, in_dci, eps.in_mps, &out_dci[..eps.n_out], eps.out_mps,
                                            ev_idx, ev_cycle, cmd_idx) {
                        r.set_bulk_in(in_dci, eps.in_mps);
                        r.set_bulk_out(&out_dci[..eps.n_out]);
                        ctx.log_fmt(format_args!(
                            "xhci: {}'s bulk IN {:#04x} (DCI {}, mps {}) and {} bulk OUT(s) {:?} (mps {}) configured - receive and send ready (U2b, U2c)",
                            radio::what(ids), eps.in_addr, in_dci, eps.in_mps, eps.n_out, &out_dci[..eps.n_out], eps.out_mps));
                    }
                }
                return (None, None, Some(r), cfg_val);
            }
            ctx.log_fmt(format_args!(
                "xhci: {} on port {} (slot {}) did not take Set Configuration - not bound", radio::what(ids), port, slot));
            return (None, None, None, cfg_val);
        }
        // No boot-HID interrupt-IN endpoint. Before giving up on the device, check whether it is a
        // MASS-STORAGE one - that is the capability whose absence kept a USB stack in the kernel, so
        // "not a keyboard" must no longer mean "not ours".
        if let Some(m) = msc::parse_msc(&dma.config_buf, 0, 64) {
            let disk = bind_msc(
                ctx,
                dma,
                mmio,
                dboff,
                ir0,
                ctx_size,
                slot,
                dev_idx,
                speed,
                port,
                route,
                root_port,
                parent_slot,
                parent_port,
                ttt,
                &m,
                ev_idx,
                ev_cycle,
                cmd_idx,
            );
            return (None, disk, None, cfg_val);
        }
        // A hub (the caller walks it with cfg_val) or a device this driver does not speak for.
        //
        // NAME THE INTERFACE CLASS, which no line in the log did. The VERDICT was never missing - the
        // caller already prints "port N device is not a keyboard, mouse, hub or disk - releasing it",
        // and it has for as long as that path existed. What was missing is the one byte that says what
        // the device IS, and the T630 shows why it matters:
        //
        //     xhci: DEVICE DESCRIPTOR class=0x00 VID=0x0bda PID=0x8176      <- pre-existing
        //     xhci: port 7 (slot 2) interface class 0xff - no driver ...     <- this line
        //
        // `class=0x00` in a DEVICE descriptor is not a class at all: it means "read the INTERFACE
        // descriptor for it". So for a composite or vendor-specific device the pre-existing line says
        // nothing about what was plugged in, and an operator identifying hardware (`docs/wifi.md`
        // phase 0 is exactly this task) had no way to get the class off the console.
        //
        // The verdict is deliberately NOT repeated here - the caller gives it, and two lines saying
        // "I cannot drive this" is noise. A hub is named as a hub because the caller walks it next
        // using the `cfg_val` returned here, so it must not read as a rejection.
        match first_iclass {
            Some(9) => ctx.log_fmt(format_args!(
                "xhci: port {} (slot {}) is a hub - walking it for downstream devices", port, slot)),
            Some(c) => ctx.log_fmt(format_args!(
                "xhci: port {} (slot {}) interface class {:#04x} - no driver here for that class",
                port, slot, c)),
            None => ctx.log_fmt(format_args!(
                "xhci: port {} (slot {}) exposed no interface descriptor", port, slot)),
        }
        return (None, None, None, cfg_val);
    }
    let is_mouse = hid_proto == 2;
    let ep_num = (ep_addr & 0x0F) as u32;
    let dci = ep_num * 2 + 1;
    ctx.log_fmt(format_args!(
        "xhci: {} found on port {} (slot {}, DCI {}, mps={} interval={} cfg_val={})",
        if is_mouse { "mouse" } else { "keyboard" },
        port,
        slot,
        dci,
        ep_mps,
        ep_interval,
        cfg_val
    ));

    // Configure Endpoint (add the interrupt-IN endpoint). The slot context is re-supplied with the
    // updated Context Entries AND this device's route/speed/root-port/TT, so a downstream device keeps
    // routing (a root-port device passes route=0 / parent_*=0, reducing to the plain form).
    let int_tr = dma.slices.phys_at(int_tr_off(dev_idx));
    let islot = ctx_size;
    clear_input_ctx(dma, ctx_size);
    dma.input_ctx.write32(0, 0); // Drop flags
    dma.input_ctx.write32(4, 1 | (1 << dci)); // Add: slot + interrupt endpoint
    dma.input_ctx.write32(islot, (dci << 27) | (speed << 20) | (route & 0xFFFFF)); // Context Entries=dci, speed, route
    dma.input_ctx.write32(islot + 4, root_port << 16);
    // TT Hub Slot ID [7:0] and TT Port Number [15:8] name the high-speed hub that translates for this
    // low/full-speed device. TT Think Time [17:16] is deliberately NOT set here.
    //
    // xHCI 6.2.2 is explicit: TTT "shall be '0' if this device is not a High-speed hub". It is a
    // property of the HUB, and it belongs in the HUB's own slot context - which `configure_as_hub`
    // already sets. Stamping it into the DEVICE's slot context is an illegal field value, answered
    // with Parameter Error (completion 17).
    //
    // That is exactly the shape the Pi 4 showed: the high-speed stick on the same hub enumerated
    // fine because its whole TT block is zero, while the low-speed keyboard - the only device that
    // populates these fields at all - was refused. The dump proved it, after two fixes aimed at EP0
    // from reasoning alone had missed:
    //
    //     slot 0x08200004 0x00010000 0x00030401   <- dword2 bits 17:16 = 3, and must be 0
    //
    // Every other field in that dump was already correct.
    let tt = if speed == 1 || speed == 2 {
        let _ = ttt; // the hub's think time; NOT this device's business (see above)
        (parent_slot & 0xFF) | ((parent_port & 0xFF) << 8)
    } else {
        0
    };
    dma.input_ctx.write32(islot + 8, tt);
    let iep = (1 + dci as usize) * ctx_size;
    // xHCI Endpoint Context Interval encoding is speed-dependent (xHCI 6.2.3.6).
    let xhci_interval = match speed {
        1 | 2 => {
            let bi = if ep_interval == 0 {
                1
            } else {
                ep_interval as u32
            };
            (3 + (31 - bi.leading_zeros())).clamp(3, 10)
        }
        _ => {
            if ep_interval > 1 {
                (ep_interval - 1) as u32
            } else {
                0
            }
        }
    };
    dma.input_ctx.write32(iep, xhci_interval << 16);
    dma.input_ctx.write32(iep + 4, (3 << 1) | (7 << 3) | ((ep_mps as u32) << 16));
    dma.input_ctx.write32(iep + 8, (int_tr as u32 & !0xF) | 1);
    dma.input_ctx.write32(iep + 12, (int_tr >> 32) as u32);
    dma.input_ctx.write32(iep + 16, ep_mps as u32 | ((ep_mps as u32) << 16));
    let cmd_off = *cmd_idx * TRB_SIZE;
    *cmd_idx += 1;
    let in_phys = dma.input_ctx.phys();
    let ce = run_command(
        ctx,
        dma,
        mmio,
        dboff,
        ir0,
        cmd_off,
        in_phys as u32,
        (in_phys >> 32) as u32,
        0,
        (TRB_CONFIGURE_ENDPOINT << 10) | (slot << 24) | 1,
        ev_idx,
        ev_cycle,
    )
    .map(|(c, _)| c)
    .unwrap_or(0);
    ctx.log_fmt(format_args!("xhci: Configure Endpoint completion={}", ce));

    // Set Configuration, then Set Protocol (boot) on EP0 (offsets 96, 128 - contiguous after the
    // config-descriptor read that ended at 96).
    if control(
        dma,
        mmio,
        dboff,
        ir0,
        slot,
        dev_idx,
        96,
        ev_idx,
        ev_cycle,
        0x00,
        9,
        cfg_val as u32,
        0,
        0,
        0,
    ) {
        ctx.log("xhci: Set Configuration OK");
    } else {
        ctx.log("xhci: Set Configuration failed");
    }
    // SET_PROTOCOL: boot (wValue=0) on the HID interface. Best-effort (most keyboards default to boot
    // mode), but log the outcome - a keyboard that needs it and didn't get it is otherwise an
    // undiagnosable dead keyboard.
    if control(
        dma,
        mmio,
        dboff,
        ir0,
        slot,
        dev_idx,
        128,
        ev_idx,
        ev_cycle,
        0x21,
        0x0B,
        0,
        kbd_iface as u32,
        0,
        0,
    ) {
        ctx.log("xhci: Set Protocol (boot) OK");
    } else {
        ctx.log("xhci: Set Protocol (boot) failed - keyboard may report in non-boot mode");
    }

    // Arm the interrupt transfer ring: the Link TRB closes the 16-entry ring.
    let ring_phys = dma.slices.phys_at(int_tr_off(dev_idx));
    let link = int_tr_off(dev_idx) + 15 * 16;
    dma.slices.write32(link, ring_phys as u32);
    dma.slices.write32(link + 4, (ring_phys >> 32) as u32);
    dma.slices.write32(link + 8, 0);
    dma.slices.write32(link + 12, (TRB_LINK << 10) | (1 << 1) | 1);

    // hub_* default to 0/direct; the downstream caller patches them for a device behind a hub.
    (
        Some(Hid {
            slot,
            dci,
            port,
            idx: dev_idx,
            is_mouse,
            hub_slot: 0,
            hub_dev: 0,
            hub_port: 0,
            hub_off: 0,
            hub_nports: 0,
        }),
        None,
        None,
        cfg_val,
    )
}

/// Answer a received message IF it is a block-IPC request; otherwise let it go.
///
/// The discriminator is the **reply cap**, not the payload. An interrupt wakeup from the kernel
/// carries no reply cap and nothing that needs answering, so it is discarded exactly as before; a
/// `gs::call::request_once` from `block-driver` carries one, and something is blocked awaiting the
/// answer. Guessing from the payload instead would mean an interrupt wakeup whose first byte
/// happened to be 1 got treated as a sector read.
///
/// NOTE on the shared event ring: serving a request consumes transfer events, and a HID completion
/// that lands in that window is filed in `eaten` by `await_on_slot`; the caller delivers it and
/// re-arms that endpoint (see the `eaten` parameter - it was once thrown away, and that cost the
/// keyboard, not one keystroke).
#[allow(clippy::too_many_arguments)]
fn serve_if_block(
    ctx: &ServiceContext,
    dma: &Parts,
    mmio: &Registers,
    dboff: usize,
    ir0: usize,
    disk: &mut Option<msc::Disk>,
    from: &gs::ipc::Request,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    // HID slots whose transfer events this disk operation consumed. The caller MUST re-arm them.
    //
    // This was a local variable, thrown away - and the comment above it called the loss "a rare
    // dropped keystroke, not a stalled endpoint". That was wrong, and the Pi 4 proved it: the
    // keyboard typed a few characters and then died. An interrupt endpoint's completion is what
    // retires its in-flight TRB, so whoever consumes that event owes the re-arm. Swallowing it here
    // meant the endpoint was never queued again and the keyboard was gone for good - not a lost
    // report, a lost DEVICE.
    eaten: &mut EvMail,
    // Block requests dropped for arriving with no reply cap. OWNED by the caller's loop and passed in
    // rather than kept in a module-level `static`, which is the anonymous singleton Invariant 9 and
    // Commandment VI forbid. The excuse for the static - that the counter it replaced was already a
    // function-local one - is not an excuse: a `static` in a service is unowned state whichever scope
    // it hides in. The main loop already owns `passes`, `msi_count` and the rest as plain locals above
    // `'reenum`; this belongs with them, and now the code that REPORTS it and the code that
    // INCREMENTS it are looking at one variable rather than two views of a hidden one.
    no_cap: &mut u64,
    // Whether "no disk is bound" has been said since a disk was last served (`msc::serve_block`).
    no_disk_said: &mut bool,
    // `false` = the disk stopped answering a DATA operation, so the caller should drop it and
    // re-scan. Returning this rather than swallowing it is what turns an unplugged stick from "the
    // machine hangs" into "the disk went away".
) -> bool {
    // A message ARRIVED. Logged (bounded, first few only) because the Pi 4 showed block requests
    // getting no reply at all while NEITHER failure path inside `serve_block` logged - which means
    // it was never reached, and the two ways that can happen need different fixes: the poll loop is
    // not running (no message ever arrives here), or a message arrives WITHOUT a reply cap and this
    // function returns silently. Guessing between them has already cost two boots.
    // `SEEN` lived here: an atomic counter incremented into `let _n = ...` and read by nothing, kept
    // on the grounds that a future diagnostic might want it. Both halves of that are wrong under the
    // constitution - it is unowned state in a service (Invariant 9 / Commandment VI), and it is a
    // feature held open for a hypothetical caller, which §26.2 answers with "not implemented; will be
    // implemented when a test requires it". Deleted. The count is trivially recoverable if something
    // ever does need it, and `msg_count` in the main loop already owns the arrival tally.
    // The "block-path message #N arrived" trace is GONE, and the refusal below now speaks ONCE.
    //
    // Both were bounded per instance (`n <= 8`), which looked fine and was not: a 10-hour soak logged
    // 477 of them in a seven-minute window, because chaos restarted services 501 times there and every
    // fresh instance gets its own first-8. A per-instance bound is no bound at all on a machine whose
    // whole purpose is restarting services.
    //
    // The arrival trace existed to prove the block path worked at all; it does, and has for a day of
    // hardware testing. The refusal is worth keeping - a request with no reply cap leaves its caller
    // waiting - but once per instance says everything a hundred repeats do, and this is the loop that
    // also polls the keyboard.
    // Is this OURS? Every block request carries an opcode in `1..=5` as its first byte, and arrives
    // through `gs::call::request_once`, which always embeds a reply cap. Anything else that
    // wakes this service - a `chaos` flood, a stray notification - is a plain `send` with no cap and
    // no opcode, and is simply not addressed to this path.
    //
    // The check used to be absent, and this function ran on EVERY message. So all that unrelated
    // traffic reached the branch below and was reported as "block request had NO reply cap - dropping
    // it (the caller will block)": three claims, none of them true of a flood packet. A 50-round
    // carnage run put the count at 697. That number is not the failure it names - and worse, a real
    // one would have been a single line among those hundreds.
    //
    // With the guard in place the next run answered what the real ones are: 11 events, every one an
    // OP_READ_BLOCK, and every one within a millisecond of a `kill_task` line (the outlier landed
    // inside a supervisor mass-respawn). So the caller DIED between sending and being served, the
    // kernel reclaimed its caps - the reply cap among them - and this dequeued an orphan. Dropping it
    // is not damage control, it is the only correct action: there is no longer anybody to reply to.
    // The line said "its caller is stranded in `call` with no reply coming", which was wrong in the
    // same way the pre-guard version was, one level down. Nobody is waiting.
    //
    // So the opcode is checked FIRST, and the loud line below now means only what it says. Same rule
    // as naming the layer that refused instead of the one that looks guilty: a diagnostic that fires
    // on the wrong population is not a small inaccuracy, it is the thing that hides the real one.
    // Listed by NAME rather than as a numeric range: a range over two constants quietly excludes any
    // opcode added later, and the cost of that is this whole bug back again. A new op has to be added
    // here, which is a decision someone makes rather than one the ordering makes for them.
    let msg = &from.msg;
    let op = msg.payload_bytes().first().copied().unwrap_or(0);
    if !msc::is_block_op(op) {
        if let Some(c) = from.reply { gs::cap::remove(ctx, c); }
        return true; // not a block request; the disk is unaffected
    }
    let Some(reply) = from.reply else {
        // Counted SEPARATELY from `n`, which counts every block-path message. Gating on `n == 1`
        // could only ever fire if the very FIRST message a fresh instance saw was the malformed one -
        // a guard whose trigger cannot occur in the failing case, which is the eighth instance of that
        // shape this cycle and one I introduced while fixing the log spam an hour earlier.
        let first = *no_cap == 0;
        *no_cap += 1;
        if first {
            ctx.log_fmt(format_args!(
                "xhci: block request (op {}) arrived with NO reply cap - dropping it; its caller died between sending and being served, so there is nobody left to reply to", op))
        }
        return true;
    };
    let mut out = [0u8; msc::REPLY_MAX];
    let n = msc::serve_block(
        ctx,
        dma, mmio, dboff, ir0, disk, msg.payload_bytes(), &mut out, ev_idx, ev_cycle, eaten, no_disk_said,
    );
    // A9-1: TRY_send the reply, and do NOT discard the verdict.
    //
    // This was a blocking `send` into a queue the caller cannot drain: `block-driver` is parked in
    // `gs::call::request_once` waiting for exactly this reply, so if its 16-deep queue is full, it waits
    // for us and we wait for it. §8.9 is explicit - where two services send to each other, at least
    // one direction MUST be non-blocking - and neither was. It is reachable: `chaos` floods every
    // service, and the one that wedges here owns the KEYBOARD.
    //
    // A dropped reply is recoverable and a deadlock is not: the caller's own deadline fires, it
    // reacquires and retries (§14.3). So a full queue costs one retry instead of the machine.
    // `reply` sends non-blocking and then gives the one-shot cap back, on every path.
    if let Err(e) = gs::ipc::reply(ctx, reply, &gs::ipc::Message::from_bytes(&out[..n])) {
        // Reported, never swallowed (§26.7). The caller will time out and retry; this line is how an
        // operator knows WHY a block request went unanswered rather than inferring it.
        ctx.log_fmt(format_args!(
            "xhci: block reply not delivered ({:?}) - caller's queue full or gone; it will retry", e));
    }
    // A data operation that FAILED means the device stopped answering - which on this board is
    // usually that it was unplugged. Report it so the caller can re-enumerate rather than answer
    // errors forever against a device that is no longer there: an unplugged stick left the disk
    // "bound", every request paying the full transfer timeout before failing, which reads as the
    // whole machine hanging rather than as a removed disk.
    // OP_CAPACITY is NOT one: it does no device I/O (see `serve_block`), so it cannot report that
    // the device stopped answering, and treating its failure that way dropped a live disk.
    let was_data_op = matches!(msg.payload_bytes().first(),
        Some(&msc::OP_READ_BLOCK) | Some(&msc::OP_WRITE_BLOCK) | Some(&msc::OP_WRITE_ZEROS)
            | Some(&msc::OP_WRITE_BLOCKS) | Some(&msc::OP_READ_BLOCKS));
    // ... AND only while a disk is still bound.
    //
    // Once it has been dropped, `serve_block` answers STATUS_NO_DISK for the honest reason "no disk" -
    // and reading THAT as "the disk just stopped answering" restarts the whole enumeration again.
    // `fs` retries, so every retry triggered another re-init: a storm every ~450 ms that tore down
    // and rebound the KEYBOARD each time, which is how an unplugged stick presented as typing going
    // laggy and then dead.
    //
    // A device can only stop answering once. The second report is not news, it is an echo.
    !(was_data_op && out[0] == msc::STATUS_ERR && disk.is_some())
}

/// Configure an addressed mass-storage device's two BULK endpoints and read its geometry.
///
/// The shape mirrors the HID path exactly - one Configure Endpoint carrying the slot context plus the
/// endpoints being added, then Set Configuration - with two differences that matter:
///
/// * **Two endpoints in one command, not one.** Bulk transport needs both directions, and adding them
///   in a single Configure Endpoint is what keeps the device's context consistent; adding them in two
///   commands would leave a window where the device is half-configured.
/// * **Endpoint type is directional.** Bulk OUT is type 2 and bulk IN is type 6 (xHCI 6.2.3). Getting
///   this wrong does not fail loudly - it configures a pipe that accepts TRBs and never completes them.
///
/// Returns the bound `Disk` only if it also answered READ CAPACITY, because a disk whose size is
/// unknown is not usable and reporting one as present would push the failure to the first read.
#[allow(clippy::too_many_arguments)]
fn bind_msc(
    ctx: &ServiceContext,
    dma: &Parts,
    mmio: &Registers,
    dboff: usize,
    ir0: usize,
    ctx_size: usize,
    slot: u32,
    dev_idx: usize,
    speed: u32,
    port: u32,
    route: u32,
    root_port: u32,
    parent_slot: u32,
    parent_port: u32,
    ttt: u32,
    m: &msc::MscInfo,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    cmd_idx: &mut usize,
) -> Option<msc::Disk> {
    let mut disk = msc::Disk::new(slot, m.out_ep, m.in_ep, port, m.mps as u32);
    let (out_dci, in_dci) = (disk.out_dci(), disk.in_dci());
    let max_dci = out_dci.max(in_dci);
    ctx.log_fmt(format_args!(
        "xhci: USB mass storage on port {} (slot {}, bulk OUT DCI {} / IN DCI {}, mps={})",
        port, slot, out_dci, in_dci, m.mps
    ));

    // Input context: add the slot plus BOTH bulk endpoints.
    let islot = ctx_size;
    clear_input_ctx(dma, ctx_size);
    dma.input_ctx.write32(0, 0); // Drop flags
    dma.input_ctx.write32(4, 1 | (1 << out_dci) | (1 << in_dci));
    dma.input_ctx.write32(islot, (max_dci << 27) | (speed << 20) | (route & 0xFFFFF));
    dma.input_ctx.write32(islot + 4, root_port << 16);
    // TT Hub Slot ID [7:0] and TT Port Number [15:8] name the high-speed hub that translates for this
    // low/full-speed device. TT Think Time [17:16] is deliberately NOT set here.
    //
    // xHCI 6.2.2 is explicit: TTT "shall be '0' if this device is not a High-speed hub". It is a
    // property of the HUB, and it belongs in the HUB's own slot context - which `configure_as_hub`
    // already sets. Stamping it into the DEVICE's slot context is an illegal field value, answered
    // with Parameter Error (completion 17).
    //
    // That is exactly the shape the Pi 4 showed: the high-speed stick on the same hub enumerated
    // fine because its whole TT block is zero, while the low-speed keyboard - the only device that
    // populates these fields at all - was refused. The dump proved it, after two fixes aimed at EP0
    // from reasoning alone had missed:
    //
    //     slot 0x08200004 0x00010000 0x00030401   <- dword2 bits 17:16 = 3, and must be 0
    //
    // Every other field in that dump was already correct.
    let tt = if speed == 1 || speed == 2 {
        let _ = ttt; // the hub's think time; NOT this device's business (see above)
        (parent_slot & 0xFF) | ((parent_port & 0xFF) << 8)
    } else {
        0
    };
    dma.input_ctx.write32(islot + 8, tt);

    // Endpoint contexts. Interval is 0 for bulk (it is not a periodic endpoint); CErr = 3 is the
    // standard retry count; Average TRB Length is the max packet size, which is what BOT transfers
    // are built from.
    for (dci, ep_type) in [(out_dci, 2u32), (in_dci, 6u32)] {
        let ring = if ep_type == 2 {
            disk.out_ring_phys(dma)
        } else {
            disk.in_ring_phys(dma)
        };
        let iep = (1 + dci as usize) * ctx_size;
        dma.input_ctx.write32(iep, 0);
        dma.input_ctx.write32(iep + 4, (3 << 1) | (ep_type << 3) | ((m.mps as u32) << 16));
        // Bit 0 is the Dequeue Cycle State, which must match the ring's initial producer cycle (1).
        dma.input_ctx.write32(iep + 8, (ring as u32 & !0xF) | 1);
        dma.input_ctx.write32(iep + 12, (ring >> 32) as u32);
        dma.input_ctx.write32(iep + 16, m.mps as u32);
    }

    let cmd_off = *cmd_idx * TRB_SIZE;
    *cmd_idx += 1;
    let in_phys = dma.input_ctx.phys();
    let ce = run_command(
        ctx,
        dma,
        mmio,
        dboff,
        ir0,
        cmd_off,
        in_phys as u32,
        (in_phys >> 32) as u32,
        0,
        (TRB_CONFIGURE_ENDPOINT << 10) | (slot << 24) | 1,
        ev_idx,
        ev_cycle,
    )
    .map(|(c, _)| c)
    .unwrap_or(0);
    if ce != 1 {
        ctx.log_fmt(format_args!(
            "xhci: mass storage Configure Endpoint failed (completion={}) - disk not bound",
            ce
        ));
        return None;
    }

    // Set Configuration at EP0 ring offset 96, past the 3-TRB config-descriptor read at 48.
    if !control(
        dma,
        mmio,
        dboff,
        ir0,
        slot,
        dev_idx,
        96,
        ev_idx,
        ev_cycle,
        0x00,
        9,
        m.cfg_value as u32,
        0,
        0,
        0,
    ) {
        ctx.log("xhci: mass storage Set Configuration failed - disk not bound");
        return None;
    }

    // TEST UNIT READY is allowed to fail a few times: a stick that has just been configured is often
    // still spinning up its controller and answers NOT READY until it is. Bounded, and the bound is a
    // COUNT of attempts here only because each attempt already carries its own generous transfer
    // budget - the loop cannot outlive the device's own answer.
    let mut eaten = EvMail::new();
    let mut ready = false;
    // A9-5: bounded by the CLOCK as well as the count.
    //
    // The comment above argued the count was safe because "each attempt carries its own generous
    // transfer budget". That is exactly what makes it unsafe: the budget is 30 s, so 16 attempts is
    // up to EIGHT MINUTES of a driver that answers nothing - and this driver owns the keyboard. A
    // per-attempt bound multiplied by a retry count is a total, and the total is what the user waits.
    // 20 s covers a stick that is genuinely still spinning up; past that it is not coming.
    //
    // Checked between attempts, so it does not sleep. On an uncalibrated clock the hand-built deadline
    // was one tick and had passed before the first check, so a stick was given up on without being
    // asked once; `gs::driver::wait` bounds that case by its look count, and the 16 attempts bind first.
    let mut spinup_deadline = wait::Deadline::start(ctx, Budget::ms(20_000));
    for _ in 0..16 {
        if spinup_deadline.expired() {
            ctx.log("xhci: mass storage still not ready after 20s - giving up on this bind");
            break;
        }
        if msc::test_unit_ready(
            ctx,
        dma, mmio, dboff, ir0, &mut disk, ev_idx, ev_cycle, &mut eaten,
        ) {
            ready = true;
            break;
        }
    }
    if !ready {
        ctx.log("xhci: mass storage never reported ready - disk not bound");
        return None;
    }

    match msc::read_capacity(
        ctx,
        dma, mmio, dboff, ir0, &mut disk, ev_idx, ev_cycle, &mut eaten,
    ) {
        Some(n) => {
            disk.sectors = n;
            ctx.log_fmt(format_args!(
                "xhci: USB disk ready - {} sectors of {} B ({} MiB)",
                n,
                msc::SECTOR,
                (n * msc::SECTOR as u64) / (1024 * 1024)
            ));
            // NOT announced here. This runs on the boot pass too, and the boot devices are
            // deliberately silent - a keyboard present at power-on does not announce itself either
            // (`announce` stays false for the first pass). Saying "storage connected" before the
            // prompt reports a plug event that did not happen. The announce moved to the enumeration
            // caller, which knows whether this pass is a boot or a hot-plug.
            Some(disk)
        }
        None => {
            // Either the command failed or the device reported a sector size this driver does not
            // speak. Both are "unusable", and saying so beats binding a disk whose geometry is a guess.
            ctx.log_fmt(format_args!(
                "xhci: USB disk READ CAPACITY failed or block size is not {} - disk not bound",
                msc::SECTOR
            ));
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Write a 64-bit xHCI register as TWO 32-BIT WRITES, low half first.
///
/// `Registers::write64` (the SDK's `Mmio::write64` beneath it) emits a single 64-bit store. The in-kernel driver this replaced (deleted 2026-08-09; read it in git history) - the one that had
/// always driven this exact VL805 on the Pi 4 - has never done that: its `wr64` is two 32-bit writes,
/// and the difference had never been tested because QEMU accepts either.
///
/// It matters because these registers live behind the BCM2711's PCIe bridge, not in the SoC's own
/// peripheral space, and a 64-bit store to a device BAR is not guaranteed to cross a bridge intact.
/// The xHCI spec's own guidance is that software may only use a single 64-bit access where the
/// controller declares support for it; two 32-bit writes are always legal.
///
/// Low half first is required, not stylistic: several of these registers (CRCR especially) latch on
/// the write of the HIGH half, so writing high-then-low latches a half-updated pointer.
fn wr64(mmio: &Registers, off: usize, val: u64) {
    mmio.write32(off, val as u32);
    mmio.write32(off + 4, (val >> 32) as u32);
}

/// One-line reminder of what the dump below distinguishes, so a log reader does not have to hold the
/// xHCI spec in their head. Kept as a constant so it cannot drift from `dump_ring_state`.
const DIAG_HINT: &str = "command diagnosis - CRR=0 means the controller never started the command ring; TRB readback wrong means our write is not reaching RAM the device sees; EVT cycle unchanged means it never posted a completion";

/// Dump the DMA-side state a "no completion" failure turns on, because USBSTS alone cannot tell the
/// three causes apart and they need completely different fixes:
///
/// * **CRCR.CRR = 0** - the controller is not running the command ring at all. Our CRCR programming
///   or the ring's physical address is wrong.
/// * **The command TRB does not read back as written** - our stores are not landing in memory the
///   device can see. On AArch64 that is the arena's cache attributes (it must be Device/nC), which
///   is exactly the class that makes MMIO look perfect while every DMA silently fails.
/// * **Both fine, event ring untouched** - the controller consumed the command and never posted a
///   completion, or posted one we cannot see because the event ring or its cycle bit is misprogrammed.
///
/// This exists because the Pi 4's first userspace-USB boot failed at the very first Enable Slot with
/// a HEALTHY controller (HCH=0 HSE=0 HCE=0), and no amount of reasoning from that line alone can
/// choose between the three. Measure, do not guess.
#[allow(clippy::too_many_arguments)]
fn dump_ring_state(
    ctx: &ServiceContext, dma: &Parts, mmio: &Registers, op: usize, ir0: usize,
    cmd_off: usize, ev_idx: usize, ev_cycle: u32,
) {
    let crcr_lo = mmio.read32(op + OP_CRCR);
    let dcbaap_lo = mmio.read32(op + OP_DCBAAP);
    ctx.log_fmt(format_args!(
        "xhci: CRCR={:#010x} (CRR={}) DCBAAP={:#010x} cmd_ring_phys={:#x}",
        crcr_lo, (crcr_lo & (1 << 3) != 0) as u8, dcbaap_lo, dma.cmd_ring.phys()));
    ctx.log_fmt(format_args!(
        "xhci: cmd TRB @{:#x} readback {:#010x} {:#010x} {:#010x} {:#010x}",
        cmd_off,
        dma.cmd_ring.read32(cmd_off), dma.cmd_ring.read32(cmd_off + 4),
        dma.cmd_ring.read32(cmd_off + 8), dma.cmd_ring.read32(cmd_off + 12)));
    ctx.log_fmt(format_args!(
        "xhci: ERSTSZ={} ERSTBA={:#010x} erst_phys={:#x} erst[0]={:#010x} size={}",
        mmio.read32(ir0 + 0x08), mmio.read32(ir0 + 0x10), dma.erst.phys(),
        dma.erst.read32(0), dma.erst.read32(8)));
    let ev = ev_idx * TRB_SIZE;
    ctx.log_fmt(format_args!(
        "xhci: EVT[{}] @{:#x} ctrl={:#010x} (want cycle {}) ERDP={:#010x} ev_ring_phys={:#x}",
        ev_idx, ev, dma.event_ring.read32(ev + 12), ev_cycle,
        mmio.read32(ir0 + 0x18), dma.event_ring.phys()));
}

/// After a command failed or got no completion, read USBSTS and log it (HCH/HSE/HCE/CNR), returning
/// `true` if the controller has WEDGED (Item 3, Fix 1). A wedged HC does not just fail this one command
/// - it stops executing entirely, including an already-bound keyboard's interrupt transfers, so the
/// caller must poison the offending port and re-initialise the controller rather than issue more doomed
/// commands. Pure diagnosis when it returns false (e.g. a device-level Transaction Error with the HC
/// still running); the log is the breadcrumb that tells us, on the Wyse, which case a port hit.
fn hc_wedged_now(ctx: &ServiceContext, mmio: &Registers, op: usize, hint_said: &mut bool) -> bool {
    let sts = mmio.read32(op + OP_USBSTS);
    let wedged = sts & STS_WEDGED != 0;
    // ONCE. This is 200 characters of FIXED explanatory text - it says what the numbers below mean,
    // and it means the same thing every time. It was printed on all 42 command failures in one Wyse
    // boot, roughly 8 KB of serial for one sentence's worth of information. The keystroke echo does a
    // synchronous polled UART write, so every repetition is time the keyboard spends waiting.
    //
    // The USBSTS line below is NOT gated: it carries the actual per-failure state, which differs.
    // Bounding the explanation is not hiding the failure (26.7) - each failure still reports itself.
    if !core::mem::replace(hint_said, true) {
        ctx.log_fmt(format_args!("xhci: {}", DIAG_HINT));
    }
    ctx.log_fmt(format_args!(
        "xhci: post-command USBSTS={:#010x} (HCH={} HSE={} HCE={} CNR={}){}",
        sts,
        (sts & STS_HCH != 0) as u8,
        (sts & STS_HSE != 0) as u8,
        (sts & STS_HCE != 0) as u8,
        (sts & STS_CNR != 0) as u8,
        if wedged {
            " - HC WEDGED, re-initialising"
        } else {
            ""
        },
    ));
    wedged
}

/// Walk the xHCI Extended Capabilities (xECP pointer in HCCPARAMS1[31:16]) and return a bitmask of the
/// root ports that belong to a USB 3.x (SuperSpeed) Supported Protocol Capability (Item 3, Fix 2).
///
/// On xHCI each physical USB3 connector is exposed as TWO logical root ports: a USB2 port and a USB3
/// (SuperSpeed) companion. Boot HID devices (keyboard/mouse) are always reached through the USB2 ports;
/// the SuperSpeed companions carry nothing the boot path needs, and the driver's SuperSpeed Address
/// Device path does not yet complete on the Wyse (it returns "no completion" while the HC stays healthy,
/// HCH=0 - see Fix 1's USBSTS log). Enumerating them only issues doomed commands and churns the shared
/// event ring, so the caller skips the ports this returns. Bit `p` = root port `p` (1-based, matching the
/// enumerate loop's `1..=max_ports`). Bounded walk: a malformed Next-pointer chain can neither loop
/// forever nor read far outside the cap region (§26.6). Returns 0 if there is no xECP list (all ports
/// enumerated as before).
fn usb3_port_mask(mmio: &Registers, hcc1: u32, max_ports: u32) -> u64 {
    let mut mask = 0u64;
    let mut ptr = ((hcc1 >> 16) & 0xFFFF) as usize; // xECP, in dwords from the MMIO base (0 = none)
    let mut guard = 0u32;
    while ptr != 0 && guard < 64 && ptr * 4 + 8 < 0x1_0000 {
        guard += 1;
        let d0 = mmio.read32(ptr * 4);
        // Extended Capability: [7:0]=Cap ID, [15:8]=Next Cap Pointer (dwords, relative; 0 = end).
        if d0 & 0xFF == 2 {
            // Supported Protocol Capability: [31:24] of d0 = Major Revision (2 = USB2, 3 = USB3).
            // dword 2 (+8): [7:0]=Compatible Port Offset (1-based), [15:8]=Compatible Port Count.
            let major = (d0 >> 24) & 0xFF;
            let d2 = mmio.read32(ptr * 4 + 8);
            let port_off = d2 & 0xFF;
            let port_cnt = (d2 >> 8) & 0xFF;
            if major >= 3 {
                let mut p = port_off;
                while p < port_off.saturating_add(port_cnt) {
                    if p >= 1 && p <= max_ports && p < 64 {
                        mask |= 1u64 << p;
                    }
                    p += 1;
                }
            }
        }
        let next = (d0 >> 8) & 0xFF;
        if next == 0 {
            break;
        }
        ptr += next as usize;
    }
    mask
}

/// Enumerate whatever is attached to root-hub `port`, binding every boot HID it finds - directly on
/// the port, or behind a hub on the port - into `devs` (up to MAX_HID). A DMA slice is allocated per
/// device from `sa`; a bound HID and an active (HID-bearing) hub keep their slice for the pass, while a
/// transient probe - a non-HID device, or a hub with nothing usable behind it - frees its slice and
/// Disable-Slots its controller slot so neither leaks. A hub is configured AS a hub and its downstream
/// ports walked with route-string addressing + parent-TT, so a keyboard on a BACK port (behind the Wyse
/// 5070's internal Realtek hub) is reached and bound (docs/usb-hub.md). Shares the command and event
/// rings via the mutable bookkeeping refs.
fn enumerate_one(
    ctx: &ServiceContext,
    dma: &Parts,
    mmio: &Registers,
    dboff: usize,
    ir0: usize,
    op: usize,
    ctx_size: usize,
    port: u32,
    sa: &mut SliceAlloc,
    devs: &mut [Hid; MAX_HID],
    ndev: &mut usize,
    saw_hub: &mut bool,
    // The bound mass-storage device, if this port produced one. An out-param rather than a return
    // value because a port can yield a HID *and* (behind a hub) a disk - one pass, two results.
    disk: &mut Option<msc::Disk>,
    // The bound WiFi dongle, if this port produced it (U2a) - an out-param for the reason `disk` is one.
    radio: &mut Option<radio::Radio>,
    ev_idx: &mut usize,
    ev_cycle: &mut u32,
    cmd_idx: &mut usize,
    hc_wedged: &mut bool,
    // Whether the one-shot ring-state dump has already been printed. See its declaration, above
    // `'reenum` - a latch reset by the re-enumeration it reports is not a latch.
    diag_dumped: &mut bool,
    // Set when this port could not be enumerated (Enable Slot or Address Device failed) WITHOUT the
    // host controller wedging. Distinct from `hc_wedged` on purpose: a wedge is catastrophic and
    // poisons the port at once, while this is a port that simply will not come up - which must still
    // be BOUNDED, because retrying it forever is what produces the ~1 s re-enumeration every ~12 s.
    enum_failed: &mut bool,
    // The bounded cold start of a hub's ports (`HubCut`). Owned above `'reenum`, so it outlives the
    // re-scan it asks for.
    hub_cut: &mut HubCut,
    // Whether the fixed command-failure hint has been said (`hc_wedged_now`). Owned above `'reenum`
    // with `diag_dumped`, not a static (Invariant 9, backlog/fixed/80 D9).
    hint_said: &mut bool,
    // Every hub this pass keeps (`KeptHub`), for the poll loop's arrival watch.
    hubs: &mut [KeptHub; MAX_HUBS],
    nhubs: &mut usize,
    // What is in each socket, and which are switched off (`sockets`).
    socks: &mut sockets::Sockets,
) {
    *hc_wedged = false;
    *enum_failed = false;
    let portsc_off = op + OP_PORTSC_BASE + (port as usize - 1) * 0x10;
    let psc = mmio.read32(portsc_off);
    if psc & PORT_CCS == 0 {
        return; // nothing connected on this port
    }
    if socks.is_off(port, 0) {
        ctx.log_fmt(format_args!("xhci: port {}: its device is switched off - left alone", port));
        return;
    }
    // A per-device DMA slice for this root-port device (freed below unless it's a kept HID or a hub
    // with a HID behind it). Out of slices = stop cleanly (bounded arena, no heap - Commandment on
    // bounded behaviour, CLAUDE.md 26.6).
    let dev_idx = match sa.alloc() {
        Some(i) => i,
        None => {
            ctx.log("xhci: out of DMA slices - cannot enumerate more devices");
            return;
        }
    };
    ctx.log_fmt(format_args!(
        "xhci: enumerating port {} PORTSC={:#010x} into dev slice {}",
        port, psc, dev_idx
    ));

    // Enable the port. USB3 (SuperSpeed) ports auto-train and are already enabled (PED=1); issuing the
    // USB2 port-reset (PR) bit *disables* them. So only reset a not-yet-enabled (USB2) port.
    if psc & PORT_PED == 0 {
        mmio.write32(portsc_off, (psc & !PORT_RW1C) | PORT_PR);
        spin(ctx, "PORTSC.PED after a root-port reset", 250, || {
            mmio.read32(portsc_off) & PORT_PED != 0
        });
        // Reset-recovery hold before we address the device (Fix 3): PED asserting does not mean the
        // device is ready for the SET_ADDRESS of Address Device. A high-speed root-port device (the
        // Wyse's port 6) returns a Transaction Error (completion=4) without this; the behind-a-hub path
        // already holds here. A hold, not a wait: nothing reports the recovery is over
        // (`gs::driver::delay`, which on an uncalibrated clock sleeps rather than holding for nothing).
        delay::hold(ctx, Budget::ms(RESET_RECOVERY_MS));
    }
    let psc = mmio.read32(portsc_off);
    let speed = (psc >> 10) & 0xF;
    let max_packet = ep0_max_packet(speed);
    ctx.log_fmt(format_args!(
        "xhci: port {} ready; PORTSC={:#010x} speed={} max_packet={}",
        port, psc, speed, max_packet
    ));

    // Enable Slot.
    let cmd_off = *cmd_idx * TRB_SIZE;
    *cmd_idx += 1;
    let (comp, slot) = match run_command(
        ctx,
        dma,
        mmio,
        dboff,
        ir0,
        cmd_off,
        0,
        0,
        0,
        (TRB_ENABLE_SLOT << 10) | 1,
        ev_idx,
        ev_cycle,
    ) {
        Some(r) => r,
        None => {
            ctx.log("xhci: Enable Slot - no completion");
            *enum_failed = true;
            // The FIRST command on a fresh controller. If this one gets no completion, nothing about
            // the DMA side has ever been proven, so dump it rather than guess (see `dump_ring_state`).
            if !*diag_dumped {
                *diag_dumped = true;
                dump_ring_state(ctx, dma, mmio, op, ir0, cmd_off, *ev_idx, *ev_cycle);
            }
            *hc_wedged = hc_wedged_now(ctx, mmio, op, hint_said);
            sa.free(dev_idx);
            return;
        }
    };
    if comp != 1 {
        *enum_failed = true;
        ctx.log_fmt(format_args!(
            "xhci: Enable Slot failed (completion={})",
            comp
        ));
        *hc_wedged = hc_wedged_now(ctx, mmio, op, hint_said);
        sa.free(dev_idx);
        return;
    }
    ctx.log_fmt(format_args!("xhci: slot {} enabled", slot));

    // Build the Input Context and Address Device (root port, no route string).
    //
    // CLEARED FIRST, as every other writer of this one shared input context clears it. This path set
    // only the words it cared about, so a root-port device enumerated after a low- or full-speed device
    // behind a hub inherited that device's slot dword2 - the hub's slot and port as its transaction
    // translator (0x0401 for the Wyse's keyboard on hub slot 1, port 4). On the Wyse every high-speed
    // device enumerated after it failed Address Device with Transaction Error (completion 4) - the WiFi
    // dongle on port 4, and the device on port 6 on every boot. The SuperSpeed devices on ports 10 and
    // 15, enumerated in the same position, got no completion at all and blocked every later command;
    // the Wyse card confirmed it was the same cause (`docs/wifi-usb.md` 41). On the T630 the
    // dongle was always the first device found, so nothing before it had written the word.
    let islot = ctx_size;
    let iep0 = 2 * ctx_size;
    clear_input_ctx(dma, ctx_size);
    dma.input_ctx.write32(0, 0); // Drop Context flags: none
    dma.input_ctx.write32(4, 0b11); // Add Context flags: slot + EP0
    dma.input_ctx.write32(islot, (1 << 27) | (speed << 20));
    dma.input_ctx.write32(islot + 4, port << 16);
    let ep0_tr = dma.slices.phys_at(ep0_tr_off(dev_idx));
    dma.input_ctx.write32(iep0 + 4, (3 << 1) | (4 << 3) | (max_packet << 16));
    dma.input_ctx.write32(iep0 + 8, (ep0_tr as u32 & !0xF) | 1);
    dma.input_ctx.write32(iep0 + 12, (ep0_tr >> 32) as u32);
    dma.input_ctx.write32(iep0 + 16, 8);
    dma.dcbaa.write64(
        slot as usize * 8,
        dma.slices.phys_at(device_ctx_off(dev_idx)),
    );
    let in_phys = dma.input_ctx.phys();
    let cmd_off = *cmd_idx * TRB_SIZE;
    *cmd_idx += 1;
    let (comp, _) = match run_command(
        ctx,
        dma,
        mmio,
        dboff,
        ir0,
        cmd_off,
        in_phys as u32,
        (in_phys >> 32) as u32,
        0,
        (TRB_ADDRESS_DEVICE << 10) | (slot << 24) | 1,
        ev_idx,
        ev_cycle,
    ) {
        Some(r) => r,
        None => {
            ctx.log("xhci: Address Device - no completion");
            *enum_failed = true;
            // A command ring still running is one the abort in `run_command` could not stop: the
            // controller is stuck on this device, and nothing short of a re-init (which releases it) helps.
            let ring_stuck = mmio.read32(op + OP_CRCR) & CRCR_CRR != 0;
            let wedged = hc_wedged_now(ctx, mmio, op, hint_said) || ring_stuck;
            sa.free(dev_idx);
            // Only try to disable the slot if the HC is still executing; on a wedged HC the command
            // would just be another doomed "no completion". The re-init reclaims the slot anyway.
            if !wedged {
                disable_slot(ctx, dma, mmio, dboff, ir0, slot, ev_idx, ev_cycle, cmd_idx);
                // A device that does not answer SET_ADDRESS after a port reset has firmware a reset does
                // not reach (the WiFi dongle killed mid-request, `backlog/fixed/131`). Its power, cut for a
                // second, starts it from cold before the next attempt, where this controller can switch it.
                if root_port_power(mmio, op, port, false) {
                    delay::hold(ctx, Budget::ms(HUB_CUT_OFF_MS));
                    root_port_power(mmio, op, port, true);
                    ctx.log_fmt(format_args!(
                        "xhci: port {} power cut for a second so the device starts from cold before it is tried again", port));
                }
            }
            *hc_wedged = wedged;
            return;
        }
    };
    if comp != 1 {
        *enum_failed = true;
        ctx.log_fmt(format_args!(
            "xhci: Address Device failed (completion={})",
            comp
        ));
        let wedged = hc_wedged_now(ctx, mmio, op, hint_said);
        sa.free(dev_idx);
        if !wedged {
            disable_slot(ctx, dma, mmio, dboff, ir0, slot, ev_idx, ev_cycle, cmd_idx);
        }
        *hc_wedged = wedged;
        return;
    }
    ctx.log_fmt(format_args!(
        "xhci: Address Device OK - device on port {} addressed (slot {})",
        port, slot
    ));
    delay::hold_parked(ctx, Budget::ms(ADDRESS_RECOVERY_MS));

    // Get Device Descriptor (18 bytes) over EP0 at ring offset 0 - for the device class (0x09 = hub).
    let data_phys = dma.data_buf.phys();
    let tr0 = ep0_tr_off(dev_idx);
    dma.slices.write32(tr0, 0x80 | (6 << 8) | (0x0100 << 16));
    dma.slices.write32(tr0 + 4, 18 << 16);
    dma.slices.write32(tr0 + 8, 8);
    dma.slices.write32(tr0 + 12, 1 | (1 << 6) | (TRB_SETUP_STAGE << 10) | (3 << 16));
    dma.slices.write32(tr0 + 16, data_phys as u32);
    dma.slices.write32(tr0 + 20, (data_phys >> 32) as u32);
    dma.slices.write32(tr0 + 24, 18);
    dma.slices.write32(tr0 + 28, 1 | (TRB_DATA_STAGE << 10) | (1 << 16));
    dma.slices.write32(tr0 + 32, 0);
    dma.slices.write32(tr0 + 36, 0);
    dma.slices.write32(tr0 + 40, 0);
    dma.slices.write32(tr0 + 44, 1 | (1 << 5) | (TRB_STATUS_STAGE << 10));
    mmio.write32(dboff + slot as usize * 4, 1);
    let mut ok = false;
    for _ in 0..8 {
        match next_event(dma, mmio, ir0, ev_idx, ev_cycle, 10_000_000) {
            Some((TRB_TRANSFER_EVENT, c, _)) => {
                ok = c == 1 || c == 13;
                break;
            }
            Some(_) => {}
            None => break,
        }
    }
    if !ok {
        ctx.log("xhci: Get Device Descriptor failed");
        sa.free(dev_idx);
        disable_slot(ctx, dma, mmio, dboff, ir0, slot, ev_idx, ev_cycle, cmd_idx);
        return;
    }
    let ids = dma.data_buf.read32(8);
    let dclass = dma.data_buf.read8(4); // bDeviceClass: 0x09 = Hub
    let dproto = dma.data_buf.read8(6); // bDeviceProtocol: on a hub, 2 = multi-TT
    ctx.log_fmt(format_args!(
        "xhci: DEVICE DESCRIPTOR class={:#04x} VID={:#06x} PID={:#06x}",
        dclass,
        ids & 0xFFFF,
        (ids >> 16) & 0xFFFF
    ));

    // Read the config descriptor and bind if it's a boot HID (root device: route=0, parent_*=0).
    let (bound, found_disk, found_radio, cfg_val) = read_config_and_bind(
        ctx, dma, mmio, dboff, ir0, ctx_size, slot, dev_idx, speed, port, 0, port, 0, 0, 0, ids, ev_idx,
        ev_cycle, cmd_idx,
    );
    // The WiFi dongle keeps its slice and its slot, as the disk does. One per host for now: a second
    // is released and said (`utilities/56_wifi.md` 11 - more than one dongle is named, not yet built).
    if let Some(r) = found_radio {
        let kind = if radio.is_none() { godspeed_usb::devlist::FUNCTION } else { godspeed_usb::devlist::OTHER };
        socks.found(ctx, port, 0, ids, kind);
        if radio.is_none() {
            *radio = Some(r);
        } else {
            ctx.log_fmt(format_args!(
                "xhci: a second WiFi dongle on port {} - one radio per host for now; releasing it", port));
            sa.free(dev_idx);
            disable_slot(ctx, dma, mmio, dboff, ir0, slot, ev_idx, ev_cycle, cmd_idx);
        }
        return;
    }
    // First disk wins. A second one is left unbound rather than silently replacing the first, which
    // would swap the filesystem's device out from under it.
    if disk.is_none() {
        *disk = found_disk;
    }
    if let Some(hid) = bound {
        socks.found(ctx, port, 0, ids, if *ndev < MAX_HID { hid.kind() } else { godspeed_usb::devlist::OTHER });
        if *ndev < MAX_HID {
            devs[*ndev] = hid;
            *ndev += 1;
        } else {
            sa.free(dev_idx);
            disable_slot(ctx, dma, mmio, dboff, ir0, slot, ev_idx, ev_cycle, cmd_idx);
        }
        return;
    }
    // A device this pass bound AS THE DISK keeps its slice and its slot. Everything below tears down
    // a device the driver has no use for, and until mass storage existed that included every disk -
    // the old comment here said so outright ("e.g. the mass-storage boot drive"). Releasing the slot
    // now would disable the endpoints that were just configured, so the disk would report its
    // capacity and then answer nothing, which reads as a broken device rather than a driver that
    // threw it away.
    if disk.as_ref().is_some_and(|d| d.slot == slot) {
        socks.found(ctx, port, 0, ids, godspeed_usb::devlist::STORAGE);
        return;
    }
    if dclass != 0x09 {
        socks.found(ctx, port, 0, ids, godspeed_usb::devlist::OTHER);
        // Not a HID, not a hub, and not a disk - release the slice + slot so neither leaks.
        ctx.log_fmt(format_args!(
            "xhci: port {} device is not a keyboard, mouse, hub or disk - releasing it",
            port
        ));
        sa.free(dev_idx);
        disable_slot(ctx, dma, mmio, dboff, ir0, slot, ev_idx, ev_cycle, cmd_idx);
        return;
    }

    // --- It's a USB hub. Read the hub descriptor, configure the device AS a hub, then walk its
    // downstream ports. Its slice is KEPT while we walk (downstream routing depends on the hub's
    // device context staying put); it is released at the end only if nothing usable was found behind
    // it. The Wyse 5070 routes its BACK ports through such a hub - this is how the back-port keyboard
    // is reached (docs/usb-hub.md). The EP0 ring must stay CONTIGUOUS: each transfer starts where the
    // previous ended. Config read ended at 96; Set_Configuration (no-data, 2 TRBs) ends at 128; the
    // hub descriptor starts at 128.
    let _ = control(
        dma,
        mmio,
        dboff,
        ir0,
        slot,
        dev_idx,
        96,
        ev_idx,
        ev_cycle,
        0x00,
        9,
        cfg_val as u32,
        0,
        0,
        0,
    );
    let hub_ok = control(
        dma,
        mmio,
        dboff,
        ir0,
        slot,
        dev_idx,
        128,
        ev_idx,
        ev_cycle,
        0xA0,
        6,
        0x29 << 8,
        0,
        8,
        0,
    );
    let mut nports = if hub_ok { dma.data_buf.read8(2) } else { 0 };
    // A SUPERSPEED hub answers descriptor type 0x2A, not 0x29, and returns nothing for the 0x29 we
    // just asked for. The Pi 4's USB-A sockets are the SuperSpeed side of its internal hub, so
    // refusing to walk one meant nothing plugged into a blue port was ever seen - not a regression,
    // a capability this driver never had, hidden for as long as everything landed on the USB2 side.
    //
    // The two descriptors agree on the fields used here: bNbrPorts at offset 2, wHubCharacteristics
    // at 3. Only the TYPE differs, so this is a second request, not a second parser.
    //
    // The retry consumes another 3 TRBs of the EP0 ring, which is why `hoff` starts past it below.
    let mut ss_hub = false;
    let mut retried = false;
    if nports == 0 {
        retried = true;
        let ok2 = control(
            dma, mmio, dboff, ir0, slot, dev_idx, 176,
            ev_idx, ev_cycle, 0xA0, 6, 0x2A << 8, 0, 12, 0,
        );
        if ok2 {
            nports = dma.data_buf.read8(2);
            ss_hub = nports != 0;
        }
    }
    // AND BY ITS PROTOCOL, as Linux decides it (`hub_is_superspeed`: bDeviceProtocol 3). The descriptor a
    // hub answers is not a reliable test: the Wyse's Realtek USB3 hub (0bda:0415, on a SuperSpeed root
    // port) answers the USB2 descriptor with its port count, so it was walked as a USB2 hub - its ports'
    // status read with USB2 bits, its device addressed at the wrong speed, and no Set Hub Depth sent
    // (`docs/wifi-usb.md` 44). The two descriptors agree on the fields read here, so which one answered
    // does not matter once the hub is known for what it is.
    if dproto == 3 {
        ss_hub = true;
    }
    let whubchar = dma.data_buf.read16(3); // wHubCharacteristics
    // A SuperSpeed hub has NO transaction translator - a TT exists to carry low/full-speed traffic
    // across a high-speed link, and there is no such thing below a SuperSpeed one. Reporting a TT it
    // does not have is the same class of illegal field that made the low-speed keyboard fail
    // Address Device, so both are forced to zero rather than parsed out of wHubCharacteristics.
    let ttt = if ss_hub { 0 } else { ((whubchar >> 5) & 0x3) as u32 };
    let mtt = !ss_hub && dproto == 2; // bDeviceProtocol 2 = multi-TT hub
    // HOW THIS HUB SWITCHES PORT POWER (wHubCharacteristics bits 1:0, USB 2.0 11.23.2.1): 00 ganged - one
    // switch for every port; 01 individual - each port its own; 1x none. And bPwrOn2PwrGood (offset 5, in
    // 2 ms units): how long after power-on a port's power is good. Only an individual hub can cold-start
    // ONE device without taking the others' power with it, which is what a wedged device needs (below).
    // A SuperSpeed hub's descriptor has the same two bits, but it is treated as ganged here: its ports are
    // not cut one at a time until a card has shown how one answers.
    let per_port_power = !ss_hub && whubchar & 0x3 == 0x1;
    let pwr_good_ms = dma.data_buf.read8(5) as u64 * 2;
    ctx.log_fmt(format_args!(
        "xhci: USB{} hub on port {} (slot {}, {} downstream ports, mtt={}, ttt={}, port power {}, power good after {} ms)",
        if ss_hub { "3 SuperSpeed" } else { "2" }, port, slot, nports, mtt, ttt,
        match whubchar & 0x3 {
            0 => "ganged",
            1 if ss_hub => "per port (treated as ganged: SuperSpeed)",
            1 => "per port",
            _ => "not switched",
        }, pwr_good_ms
    ));
    // Neither descriptor produced a port count. Now it really is unusable.
    if nports == 0 {
        ctx.log("xhci: hub reports 0 ports on both descriptor 0x29 and 0x2A - not walking");
        sa.free(dev_idx);
        disable_slot(ctx, dma, mmio, dboff, ir0, slot, ev_idx, ev_cycle, cmd_idx);
        return;
    }
    // A real hub is present. Record it so the "no HID bound" wait re-walks periodically (a device
    // replugged behind a hub changes no root PORTSC - see the reenum loop).
    *saw_hub = true;
    // Configure the device AS a hub so the controller routes downstream traffic through it.
    configure_as_hub(
        ctx, dma, mmio, dboff, ir0, ctx_size, slot, dev_idx, speed, 0, port, nports, mtt, ttt,
        ev_idx, ev_cycle, cmd_idx,
    );
    // POWER every downstream port. The EP0 cursor stays contiguous (hub descriptor ended at ~176);
    // bounded so a many-port hub cannot overrun the one-page ring.
    // Past the hub-descriptor read, and past the SuperSpeed retry if one was issued - each is 3 TRBs
    // of 16 bytes. Overlapping them would rewrite a TRB the controller may not have consumed.
    let mut hoff = if retried { 224usize } else { 176usize };
    // SET HUB DEPTH, for a SuperSpeed hub: it routes by the route string, and needs to be told which tier
    // of it is its own before it can send anything to a port below it. USB 3 hub class request 12, sent
    // after Set Configuration as Linux's `hub_activate` sends it, with the hub's level less one - 0 here,
    // because this walk runs on a hub on a ROOT port. The device behind the Wyse's USB3 hub never answered
    // its Address Device; this, the USB2 port-status bits and the wrong speed were all read as causes from
    // the code (`docs/wifi-usb.md` 44), and which of them it was is for the Wyse card to show.
    if ss_hub {
        let ok = control(
            dma, mmio, dboff, ir0, slot, dev_idx, hoff, ev_idx, ev_cycle, 0x20, 12, 0, 0, 0, 0,
        );
        hoff += 32;
        ctx.log_fmt(format_args!(
            "xhci: Set Hub Depth 0 on the SuperSpeed hub on port {} - {}",
            port, if ok { "OK" } else { "FAILED (its downstream ports may not route)" }));
    }
    // THE COLD START a previous walk asked for (`HubCut`, backlog/fixed/83): cut the power, let it drain, and
    // fall through to the power-on below, which every walk does anyway. Done here, before anything on this
    // hub is addressed, so nothing bound this pass is cut from under it, and where the EP0 ring has room.
    if hub_cut.wanted == port {
        hub_cut.wanted = 0;
        hub_cut.spent = port;
        let ports = if per_port_power { hub_cut.ports } else { u32::MAX };
        let mut cut = 0u32;
        for dp in 1..=nports {
            if dp >= 32 || ports & (1u32 << dp) == 0 || hoff + 32 > 0xF00 {
                continue;
            }
            if control(
                dma, mmio, dboff, ir0, slot, dev_idx, hoff, ev_idx, ev_cycle, 0x23, 1, 8, dp as u32, 0, 0,
            ) {
                // Clear_Feature(PORT_POWER = 8)
                cut += 1;
            }
            hoff += 32;
        }
        let off_ms = HUB_CUT_OFF_MS.max(2 * pwr_good_ms);
        gs::task::sleep_ms(ctx, off_ms);
        // WHAT THE HUB SAYS NOW: the port's power bit (8 on a USB2 hub, 9 on a USB3 one) and whether a
        // device is still connected. Both are the hub's LOGICAL port state (`HubCut::cold`), so a hub that
        // reads its ports still powered has proved the cut did nothing, while one that reads them off has
        // proved only that it took the request - whether VBUS dropped shows in what comes back.
        let power_bit = if ss_hub { 1u16 << 9 } else { 1u16 << 8 };
        let (mut unpowered, mut connected, mut read) = (0u32, 0u32, 0u32);
        for dp in 1..=nports {
            if hoff + 64 > 0xF00 {
                break;
            }
            if dp >= 32 || ports & (1u32 << dp) == 0 {
                continue;
            }
            let ok = control(
                dma, mmio, dboff, ir0, slot, dev_idx, hoff, ev_idx, ev_cycle, 0xA3, 0, 0, dp as u32, 4,
                0,
            );
            hoff += 48;
            if ok {
                let st = dma.data_buf.read16(0);
                read += 1;
                unpowered += (st & power_bit == 0) as u32;
                connected += (st & 1 != 0) as u32;
            }
        }
        ctx.log_fmt(format_args!(
            "xhci: hub on port {}: power cut on {} port(s) for {} ms - the hub reports {} of {} read port(s) unpowered and {} still connected (its logical state); powering them again",
            port, cut, off_ms, unpowered, read, connected));
        hub_cut.cold = if read == 0 { None } else { Some(unpowered == read && connected == 0) };
    }
    for dp in 1..=nports {
        if hoff + 32 > 0xF00 {
            break;
        }
        let _ = control(
            dma, mmio, dboff, ir0, slot, dev_idx, hoff, ev_idx, ev_cycle, 0x23, 3, 8, dp as u32, 0,
            0,
        ); // Set_Feature(PORT_POWER = 8)
        hoff += 32;
    }
    // Let power settle before touching any port.
    //
    // The in-kernel driver waited 200 ms here and mine waited none. A port is powered, not ready: a
    // device has to see VBUS, pull its speed-signalling resistor up, and be DETECTED by the hub
    // before a reset can enable it. Reset it too early and the port answers "connected, powered, not
    // enabled" - status 0x0301, exactly what the Pi 4 reported seven times over sixteen seconds
    // before the device finally came up on a later re-scan.
    //
    // bPwrOn2PwrGood in the hub descriptor gives this in 2 ms units and is read above (`pwr_good_ms`)
    // and logged, but this wait does not use it: 200 ms is the reference driver's figure and covers every
    // hub it has met. Paid once per hub at enumeration.
    gs::task::sleep_ms(ctx, PORT_POWER_SETTLE_MS);
    // For each CONNECTED downstream port: reset it, read its speed, Address Device it with a route
    // string (this hub port, tier 1) + parent-TT into its OWN slice, then read its config and bind it
    // if it's a boot HID - exactly like a root-port device (read_config_and_bind). This is what makes
    // the back-port keyboard work.
    let ndev_before = *ndev;
    // The ports whose device did not answer Address Device this walk (bit = port number).
    let mut unanswered = 0u32;
    // Whether some connected port was NOT tried to the end this walk - its status unread, its reset not
    // enabling it, the ring or the slices run out, a port past 31. Such a walk does not end a wedge: a port
    // that was never asked has not answered.
    let mut inconclusive = false;
    // The ports this walk could not reach for want of room (`KeptHub::starved`), recorded on the hub.
    let mut starved_ports = 0u64;
    // Whether a disk was already bound BEFORE walking this hub. A disk found behind it counts as
    // "something usable is down there" exactly as a HID does - see the release check below.
    let disk_before = disk.is_some();
    for dp in 1..=nports {
        if *ndev >= MAX_HID {
            inconclusive = true;
            starved_ports |= ports_from(dp as u32, nports as u32);
            break;
        }
        if hoff + 48 > 0xD00 {
            inconclusive = true;
            starved_ports |= ports_from(dp as u32, nports as u32);
            break;
        }
        let ok = control(
            dma,
            mmio,
            dboff,
            ir0,
            slot,
            dev_idx,
            hoff,
            ev_idx,
            ev_cycle,
            0xA3,
            0,
            0,
            dp as u32,
            4,
            0,
        ); // Get_Status(port)
        hoff += 48;
        // A failed read is not an empty port, and it used to be skipped as one in silence: the keyboard
        // on the Pi 4's hub port 4 went missing from a walk with no line saying why (docs/wifi-usb.md 32).
        if !ok {
            ctx.log_fmt(format_args!(
                "xhci: hub port {} status read failed - not scanned this pass", dp));
            inconclusive = true;
        }
        let st = if ok { dma.data_buf.read16(0) } else { 0 };
        socks.seen(ctx, port, dp as u32, ok.then_some(st & 1 != 0));
        if st & 1 == 0 {
            continue; // nothing connected on this downstream port
        }
        if socks.is_off(port, dp as u32) {
            ctx.log_fmt(format_args!("xhci: hub port {}: its device is switched off - left alone", dp));
            continue;
        }
        // Reset the port, hold, clear the reset-change, re-read status for the device speed.
        let _ = control(
            dma, mmio, dboff, ir0, slot, dev_idx, hoff, ev_idx, ev_cycle, 0x23, 3, 4, dp as u32, 0,
            0,
        ); // Set_Feature(PORT_RESET = 4)
        hoff += 32;
        // POLL the port until it reports ENABLED, rather than holding for a fixed time and hoping.
        //
        // Taken from the in-kernel driver, since deleted (`arch/aarch64/xhci.rs`, in git history), which had
        // driven this exact hub for weeks. I had been re-deriving this sequence from the spec and
        // getting it subtly wrong; the working version was sitting in the repo the whole time.
        //
        // A fixed hold is wrong in both directions: too short and the device is addressed before it
        // is ready (completion 4, which is what the Pi 4 showed), too long and every enumeration
        // pays for the slowest device on the bus. The port itself says when it is ready.
        // FEWER, LONGER polls - because each one costs EP0 RING, not just time.
        //
        // Every status poll is a 3-TRB control transfer that advances `hoff`, and the ring is one
        // page. At 100 polls x 48 bytes a single slow port consumed 4800 bytes of it, so later ports
        // hit the `hoff` guard and were silently skipped. On the Pi 4 the disk sits on an early hub
        // port and the keyboard on a later one, which is exactly why plugging the stick back in made
        // the KEYBOARD disappear: the pass found the disk, ran out of ring, and never walked far
        // enough to reach the keyboard - logging "0 HID device(s) bound" as though none were there.
        //
        // 12 polls at 20 ms is the same ~240 ms of patience for a port that is genuinely slow, at a
        // twelfth of the ring cost. The budget was never the scarce resource; the ring was.
        let mut pstatus = 0u16;
        for _ in 0..12 {
            gs::task::sleep_ms(ctx, 20);
            let ok = control(
                dma, mmio, dboff, ir0, slot, dev_idx, hoff, ev_idx, ev_cycle, 0xA3, 0, 0,
                dp as u32, 4, 0,
            );
            hoff += 48;
            // Ring exhausted. Say so - this used to break out silently, and a port skipped for lack
            // of ring is indistinguishable in the log from a port with nothing plugged into it.
            if hoff + 64 > 0xF00 {
                ctx.log_fmt(format_args!(
                    "xhci: EP0 ring exhausted walking hub port {} - remaining ports not scanned this pass", dp));
                break;
            }
            if !ok { break; }
            pstatus = dma.data_buf.read16(0);
            if pstatus & 0x2 != 0 { break; } // PORT_ENABLE
        }
        let _ = control(
            dma, mmio, dboff, ir0, slot, dev_idx, hoff, ev_idx, ev_cycle, 0x23, 1, 0x14, dp as u32,
            0, 0,
        ); // Clear_Feature(C_PORT_RESET = 20)
        hoff += 32;
        // TRSTRCY: a device is NOT addressable the instant its port reset completes. USB 2.0 §7.1.7.5
        // gives it 10 ms to recover before it will answer on address 0, and this code went straight
        // from clearing C_PORT_RESET into Address Device.
        //
        // That is what a completion 4 (Transaction Error) means here: the input context was ACCEPTED
        // and the device did not answer - not an illegal field, not a flaky link. It also explains
        // why retrying immediately could not help: three attempts 15 ms apart all land inside the
        // recovery window, which is exactly what the Pi 4 showed (completion=4 three times in 45 ms,
        // the code never changing).
        // Acknowledge C_PORT_CONNECTION too. The in-kernel driver cleared BOTH change bits with the
        // comment "or the hub keeps reporting the same event forever" - and mine cleared only
        // C_PORT_RESET. An unacknowledged connection-change is a hub that keeps announcing the same
        // arrival, which is exactly the re-enumeration behaviour seen on this board.
        let _ = control(
            dma, mmio, dboff, ir0, slot, dev_idx, hoff, ev_idx, ev_cycle, 0x23, 1, 0x10, dp as u32,
            0, 0,
        ); // Clear_Feature(C_PORT_CONNECTION = 16)
        hoff += 32;
        // If the port never enabled, addressing it cannot work - say so instead of trying.
        if pstatus & 0x2 == 0 {
            ctx.log_fmt(format_args!(
                "xhci: hub port {} did not enable after reset (status {:#06x}) - skipping it",
                dp, pstatus));
            inconclusive = true;
            continue; // no slice allocated yet at this point - nothing to release
        }
        gs::task::sleep_ms(ctx, PORT_RECOVERY_MS);
        let _ = control(
            dma,
            mmio,
            dboff,
            ir0,
            slot,
            dev_idx,
            hoff,
            ev_idx,
            ev_cycle,
            0xA3,
            0,
            0,
            dp as u32,
            4,
            0,
        ); // Get_Status again (post-reset, for speed)
        hoff += 48;
        let pst = dma.data_buf.read16(0);
        // Port-status speed bits: bit 9 = low-speed, bit 10 = high-speed; neither = full-speed.
        // Map to the xHCI slot-context speed value (1=Full, 2=Low, 3=High).
        //
        // NOT ON A SUPERSPEED HUB. Its port status has no speed bits - every device on it is SuperSpeed
        // (4), as Linux's `hub_port_reset` sets it from the hub alone - and its bit 9 is PORT_POWER, set on
        // every powered port. Read as USB2 bits, every device behind a USB3 hub was "low-speed": addressed
        // at speed 2 with a transaction translator a SuperSpeed hub does not have, which the Wyse's
        // controller never answered (`docs/wifi-usb.md` 44).
        let dspeed = if ss_hub {
            4
        } else if pst & (1 << 9) != 0 {
            2
        } else if pst & (1 << 10) != 0 {
            3
        } else {
            1
        };
        // The downstream device gets its OWN slice.
        let d_idx = match sa.alloc() {
            Some(i) => i,
            None => {
                ctx.log_fmt(format_args!(
                    "xhci: out of DMA slices ({} in use) for the device on hub port {} of the hub on port {} - it and the ports after it are not enumerated, and are not taken for arrivals",
                    MAX_SLICES, dp, port));
                inconclusive = true;
                starved_ports |= ports_from(dp as u32, nports as u32);
                break;
            }
        };
        // Address Device is RETRIED, because completion 4 (Transaction Error) means the context was
        // ACCEPTED and the controller then failed to talk to the device over the wire - no response
        // or a corrupt one. That is transient by definition, unlike completion 17 (Parameter Error),
        // which means a field is illegal and will be illegal every time.
        //
        // The Pi 4's blue sockets produce exactly this: a low-speed keyboard there answers on the
        // first attempt only sometimes. A low/full-speed device behind a high-speed hub reaches the
        // controller through the hub's transaction translator, and the first transaction after a
        // port reset is the one most likely to be missed.
        //
        // Bounded at 3. Every attempt logs its own failure - deliberately noisier than reporting
        // only the last, because the interesting question for a flaky port is whether the completion
        // code CHANGES between attempts (a device that answers on attempt 2 is a different problem
        // from one that never answers). A retry that ultimately fails stays as loud as the original
        // failure either way (§26.7).
        let mut attempt = 0;
        let addressed = loop {
            attempt += 1;
            let r = address_downstream(
            ctx,
            dma,
            mmio,
            dboff,
            ir0,
            ctx_size,
            d_idx,
            dp as u32 & 0xF,
            port,
            dspeed,
            slot,
            dp as u32,
            ttt,
            ev_idx,
            ev_cycle,
            cmd_idx,
            );
            // Retry only while there is an attempt left; the callee reports the last failure.
            if r.is_some() || attempt >= 3 {
                break r;
            }
        };
        match addressed {
            Some((dslot, vid, pid, cls)) => {
                ctx.log_fmt(format_args!(
                    "xhci: hub port {} DEVICE: VID={:#06x} PID={:#06x} class={:#04x} speed={} (slot {})",
                    dp, vid, pid, cls, dspeed, dslot
                ));
                if cls == 0x09 {
                    // A hub behind a hub (tier 2). Single-tier support for now - release it loudly.
                    ctx.log("xhci: downstream device is a hub (tier 2) - not recursing");
                    sa.free(d_idx);
                    disable_slot(ctx, dma, mmio, dboff, ir0, dslot, ev_idx, ev_cycle, cmd_idx);
                    continue;
                }
                // Bind it exactly like a root-port HID, but with the route string + parent-TT so its
                // slot context keeps routing through the hub.
                let (dbound, d_disk, d_radio, _) = read_config_and_bind(
                    ctx,
                    dma,
                    mmio,
                    dboff,
                    ir0,
                    ctx_size,
                    dslot,
                    d_idx,
                    dspeed,
                    port,
                    dp as u32 & 0xF,
                    port,
                    slot,
                    dp as u32,
                    ttt,
                    vid as u32 | (pid as u32) << 16,
                    ev_idx,
                    ev_cycle,
                    cmd_idx,
                );
                // The WiFi dongle behind a hub keeps its slice and slot (U2a); a second is released.
                let d_ids = vid as u32 | (pid as u32) << 16;
                if let Some(mut r) = d_radio {
                    let kind = if radio.is_none() { godspeed_usb::devlist::FUNCTION } else { godspeed_usb::devlist::OTHER };
                    socks.found(ctx, port, dp as u32, d_ids, kind);
                    if radio.is_none() {
                        r.hub_slot = slot;
                        r.hub_port = dp as u32;
                        *radio = Some(r);
                    } else {
                        ctx.log_fmt(format_args!(
                            "xhci: a second WiFi dongle on hub port {} - one radio per host for now; releasing it", dp));
                        sa.free(d_idx);
                        disable_slot(ctx, dma, mmio, dboff, ir0, dslot, ev_idx, ev_cycle, cmd_idx);
                    }
                    continue;
                }
                if disk.is_none() {
                    // Record WHERE it is, not just that it exists: the hot-plug scan needs the hub
                    // coordinates to stop reading this disk as a newly-arrived device every pass.
                    *disk = d_disk.map(|mut dk| {
                        dk.hub_slot = slot;
                        dk.hub_port = dp as u32;
                        dk.hub_dev = dev_idx as u32;
                        dk.hub_nports = nports as u32;
                        dk.hub_off = hoff;
                        dk
                    });
                }
                match dbound {
                    Some(mut hid) => {
                        ctx.log_fmt(format_args!(
                            "xhci: hub port {} HID bound (slot {}) - back-port device now live",
                            dp, dslot
                        ));
                        // Record the parent hub so the poll loop can GET_STATUS this hub port to notice
                        // the device unplugged (no root PORTSC reflects a device leaving behind a hub).
                        socks.found(ctx, port, dp as u32, d_ids, hid.kind());
                        hid.hub_slot = slot;
                        hid.hub_dev = dev_idx as u32;
                        hid.hub_port = dp as u32;
                        hid.hub_nports = nports as u32; // for the poll loop's new-device re-scan
                        devs[*ndev] = hid; // room checked at loop top
                        *ndev += 1;
                    }
                    None if disk.as_ref().is_some_and(|d| d.slot == dslot) => {
                        socks.found(ctx, port, dp as u32, d_ids, godspeed_usb::devlist::STORAGE);
                        // It IS the disk. "Not a HID" is not "not usable", and tearing this down
                        // would disable the endpoints just configured - which is exactly what
                        // happened on the Pi 4: the stick reported 15267 MiB and then its first
                        // sector read failed, because this arm had already disabled its slot
                        // between those two lines without logging a word.
                        ctx.log_fmt(format_args!(
                            "xhci: hub port {} is the USB disk (slot {}) - keeping it bound", dp, dslot));
                    }
                    None => {
                        socks.found(ctx, port, dp as u32, d_ids, godspeed_usb::devlist::OTHER);
                        // Connected but not a boot HID or a disk (or bind failed) - release its
                        // slice + slot so neither leaks.
                        sa.free(d_idx);
                        disable_slot(ctx, dma, mmio, dboff, ir0, dslot, ev_idx, ev_cycle, cmd_idx);
                    }
                }
            }
            None => {
                ctx.log_fmt(format_args!(
                    "xhci: hub port {} connected but downstream Address Device FAILED (route/TT)",
                    dp
                ));
                // DIAGNOSTIC (2026-10-12, backlog/fixed/83): the hub's state when one of its ports cannot be
                // addressed - the port before and after its reset, the port now, and the hub's own slot
                // and EP0 as the controller holds them. Says whether the hub, the port or the controller
                // is in the wrong state after the dongle's download fault.
                let now = if hoff + 64 <= 0xF00 && control(
                    dma, mmio, dboff, ir0, slot, dev_idx, hoff, ev_idx, ev_cycle, 0xA3, 0, 0, dp as u32, 4,
                    0,
                ) {
                    hoff += 48;
                    Some(dma.data_buf.read16(0))
                } else {
                    None
                };
                let hub_ctx = device_ctx_off(dev_idx);
                struct Now(Option<u16>);
                impl core::fmt::Display for Now {
                    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
                        match self.0 { Some(s) => write!(f, "{:#06x}", s), None => f.write_str("unread") }
                    }
                }
                ctx.log_fmt(format_args!(
                    "xhci: DIAG hub port {}: status before reset {:#06x}, after {:#06x}, now {}, speed {}; hub slot {} state {} ports {} hub-flag {} ep0 state {}",
                    dp, st, pstatus, Now(now), dspeed, slot,
                    dma.slices.read32(hub_ctx + 12) >> 27,
                    dma.slices.read32(hub_ctx + 4) >> 24,
                    (dma.slices.read32(hub_ctx) >> 26) & 1,
                    dma.slices.read32(hub_ctx + ctx_size) & 0x7));
                // STOP KNOCKING ON IT. A device that three Address Devices did not reach is left disabled
                // at its port, so nothing more is sent to it this pass, and named in `unanswered` for the
                // cold start below. Its slot was released by `address_downstream`. Not on a SuperSpeed hub:
                // the USB 3 hub class has no PORT_ENABLE feature, so it would STALL the request, and a stall
                // halts the hub's EP0 for the rest of the walk.
                if !ss_hub && hoff + 32 <= 0xF00 {
                    let _ = control(
                        dma, mmio, dboff, ir0, slot, dev_idx, hoff, ev_idx, ev_cycle, 0x23, 1, 1, dp as u32, 0, 0,
                    ); // Clear_Feature(PORT_ENABLE = 1)
                    hoff += 32;
                }
                if dp < 32 {
                    unanswered |= 1u32 << dp;
                } else {
                    inconclusive = true;
                }
                sa.free(d_idx);
            }
        }
    }
    // A DEVICE THAT NO PORT RESET REVIVES (backlog/fixed/83): the RTL8188CUS after a failed firmware download
    // enables at its port and never answers SET_ADDRESS again, re-scan after re-scan, and the disk beside
    // it stopped answering too. A port reset does not reach it; losing its power is expected to, as
    // unplugging it does (not yet seen on hardware). So the next walk starts from cold - this hub's failed ports, or every port where
    // the hub switches them together, which takes the disk and the keyboard down with the device that
    // needed it. Thy service shall fail; plan for recovery: each comes back the way a restarted service
    // does - the disk re-bound and `fs` recovering through its journal, a write in flight failing loudly
    // to its writer, the dongle brought up from cold by `wifi-usb` under a new gen.
    //
    // Bounded once per wedge, per hub: a walk of a hub already cut does not ask for another, and a walk of
    // it in which every connected port was tried and answered ends the wedge. There is no cap on wedges
    // (`HubCut` says why).
    //
    // Linux power-cycles the one port half way through its PORT_INIT_TRIES (4) attempts
    // (`usb_hub_set_port_power`), with no check of how the hub switches power; on a ganged hub that clear
    // drops nothing, because a gang is off only when every port in it is (USB 2.0 11.11). Cutting every
    // port is this driver's choice, made because what drops with it has a recovery (CLAUDE.md 26.14).
    if unanswered != 0 {
        // AFTER A CUT, WHAT THE HUB SAID DECIDES THE ADVICE, as far as it can. Unplugging a device removes
        // its power and nothing else, which is what a cut does when the hub really drops it - then a device
        // that still fails failed from cold, an unplug gives it nothing more, and a second cut would be a
        // retry on a truth. A hub that read its ports still powered proved the cut was no cold start, and
        // then unplugging is the one this could not make. A hub that read them off proved only that it took
        // the request (`HubCut::cold`), so both readings are said.
        if hub_cut.spent == port {
            match hub_cut.cold {
                Some(true) => ctx.log_fmt(format_args!(
                    "xhci: hub on port {}: port mask {:#x} still does not answer after a cut the hub reported as done - if its power really dropped, the device fails from cold and unplugging will not help; if the hub only said so, unplugging is the cold start this could not make. Not cutting again",
                    port, unanswered)),
                Some(false) => ctx.log_fmt(format_args!(
                    "xhci: hub on port {}: port mask {:#x} still does not answer, and the hub did not drop its power when asked - the cut was no cold start; unplugging the device, or another port, is one",
                    port, unanswered)),
                None => ctx.log_fmt(format_args!(
                    "xhci: hub on port {}: port mask {:#x} still does not answer after the cut, and the hub's port status could not be read to say whether its power dropped; not cutting again",
                    port, unanswered)),
            }
        } else {
            hub_cut.made = hub_cut.made.saturating_add(1);
            hub_cut.wanted = port;
            hub_cut.ports = unanswered;
            hub_cut.rescan = true;
            ctx.log_fmt(format_args!(
                "xhci: hub on port {}: port mask {:#x} does not answer after a reset - cutting the power of {} for a cold start (cut {} of this instance); what is on them drops and comes back",
                port, unanswered,
                if per_port_power { "those ports" } else { "ALL its ports (the hub does not switch them one at a time)" },
                hub_cut.made));
        }
    } else if hub_cut.spent == port && !inconclusive {
        hub_cut.spent = 0;
        ctx.log_fmt(format_args!(
            "xhci: hub on port {}: every connected port answered after the power cut - recovered", port));
    }
    // "Nothing usable" has to mean nothing usable - a HID *or* a disk. Counting only HIDs released
    // the hub while the Pi 4's USB stick was hanging off it, and disabling a hub's slot tears down
    // the routing for everything behind it. The disk had already reported its geometry by then, so
    // the failure surfaced one line later as a sector read that "failed", pointing at the disk
    // rather than at the hub that had just been pulled out from under it.
    // THE HUB IS KEPT, always - even with nothing behind it.
    //
    // It used to be released whenever nothing was bound, to return its slice to the pool. On this
    // board that is always wrong: every USB socket is behind this hub, so releasing it disables the
    // one control endpoint through which an arrival could ever be noticed. Boot with no stick, and
    // the hub goes; plug something in afterwards and nothing sees it - no INFO, `drives` stale, a
    // keyboard that never rebinds. That is the entire session's report, from this one branch.
    //
    // The in-kernel driver reached the same conclusion and said so at the equivalent point: "Keep the
    // hub. Everything on this board is behind it, so a keyboard unplugged once would stay dead until
    // reboot without something still holding its control endpoint." I released it anyway.
    //
    // It also explains why `chaos max-carnage` FIXED everything: carnage restarts services, forcing a
    // fresh enumeration that re-acquires the hub. The steady state was stuck; a re-init cleared it.
    //
    // The slice cost is one, bounded and constant - a hub is infrastructure, not a device that comes
    // and goes, and the pool exists to bound growth rather than to reclaim the machine's own wiring.
    // Recorded, whatever is behind it: the poll loop watches each kept hub's empty ports (`KeptHub`).
    if *nhubs < MAX_HUBS {
        hubs[*nhubs] = KeptHub { slot, root: port, dev: dev_idx, nports: nports as u32, starved: starved_ports };
        *nhubs += 1;
    }
    if *ndev == ndev_before && disk.is_some() == disk_before {
        ctx.log_fmt(format_args!(
            "xhci: hub on port {} has nothing behind it yet - KEEPING it so an arrival can be seen",
            port
        ));
        // Seed its poll cursor exactly as the bound case below does: the probes that watch for an
        // arrival run on this hub's EP0 ring and must resume where enumeration left the controller's
        // dequeue, not where it started.
        for d in 0..*ndev {
            if devs[d].hub_slot == slot {
                devs[d].hub_off = hoff;
            }
        }
    } else {
        // A device was bound behind this hub; the hub's slice is KEPT. Seed each such device's poll
        // cursor to just past all the enumeration TRBs we wrote on the hub's EP0 ring (`hoff`), so the
        // poll loop's downstream-port GET_STATUS resumes exactly where the controller's dequeue sits.
        for d in 0..*ndev {
            if devs[d].hub_slot == slot {
                devs[d].hub_off = hoff;
            }
        }
        // The DISK's cursor too, and for the same reason - it was captured INSIDE the per-port loop
        // (at the moment the disk was bound), so it recorded `hoff` before the remaining ports had
        // been walked. Every later port-power and status transfer advanced the ring past it, leaving
        // the disk's probe cursor pointing at TRBs the controller had already consumed. A probe
        // written behind the dequeue pointer is never looked at again: it is posted, the doorbell is
        // rung, and no completion ever comes.
        //
        // That is the shape the `[probe]` diagnostic showed on hardware - `cur` climbing 0x30 per
        // probe while `ev_idx` stood still, 296 times.
        if let Some(dk) = disk.as_mut() {
            if dk.hub_slot == slot {
                dk.hub_off = hoff;
            }
        }
    }
}

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    // DECLARE THIS SERVICE'S NAME, once. Identity is not ambient - a service cannot ask what it is
    // called - so a traced service says. Without it every event reads `?` in the caller column, and
    // worse, every METRIC published lands under a BLANK owner: the metric key is (owner, name), so
    // ten unnamed services all collide into one row and their counters interleave. Observed as a
    // single `msgs.received 1920` belonging to nobody.
    gs::trace::as_name(&ctx, "xhci");
    // Which life of this host this is: the high half of every binding gen it gives (backlog/fixed/84 C2).
    ctx.log_fmt(format_args!("xhci: driver starting (instance {})", ctx.instance()));

    // Both grants through `gs::driver` (`docs/driver-library.md` step 3), the arena laid out by name in
    // `lay_out` and reached only through its parts.
    let mmio = match godspeed::driver::registers(&ctx) {
        Some(m) => m,
        None => {
            ctx.log("xhci: no controller MMIO granted - idling");
            idle(&ctx);
        }
    };
    let dma = match godspeed::driver::arena(&ctx) {
        Some(a) => match lay_out(&ctx, a) {
            Some(p) => p,
            None => idle(&ctx),
        },
        None => {
            ctx.log("xhci: no DMA arena granted - idling");
            idle(&ctx);
        }
    };

    // Capability registers.
    let cap_version = mmio.read32(CAP_CAPLEN_VERSION);
    let caplen = (cap_version & 0xFF) as usize;
    let version = (cap_version >> 16) as u16;
    let hcs1 = mmio.read32(CAP_HCSPARAMS1);
    let hcc1 = mmio.read32(CAP_HCCPARAMS1);
    let max_slots = hcs1 & 0xFF;
    let max_ports = (hcs1 >> 24) & 0xFF;
    let hcs2 = mmio.read32(CAP_HCSPARAMS2);
    // Max Scratchpad Buffers: **Hi is bits [25:21], Lo is bits [31:27]** (xHCI 1.1 Table 5-11),
    // value = (Hi << 5) | Lo.
    //
    // These two were SWAPPED here, and the Pi 4 caught it: the VL805 reported `max_scratch=992` to
    // this service while the in-kernel driver - which had the fields the right way round - refused
    // loudly above 512 and has always driven this board fine. Decoding 992 backwards (31<<5 | 0)
    // gives Hi=0, Lo=31: the controller wants **31** buffers, not 992.
    //
    // On THIS board the mistake over-provisions and is survivable. It is still a real bug, because
    // the error is not symmetric: a controller with Hi != 0 (say Hi=1, Lo=0, wanting 32) would be
    // read as wanting 1, and UNDER-providing scratchpad is a controller that DMAs into memory it
    // was never given - the failure the paragraph below is about.
    let max_scratch = (((hcs2 >> 21) & 0x1F) << 5) | ((hcs2 >> 27) & 0x1F);
    let ctx_size = if hcc1 & (1 << 2) != 0 { 64 } else { 32 }; // CSZ
    let dboff = (mmio.read32(CAP_DBOFF) & !0x3) as usize;
    let rtsoff = (mmio.read32(CAP_RTSOFF) & !0x1F) as usize;
    let op = caplen;
    let ir0 = rtsoff + 0x20;

    ctx.log_fmt(format_args!(
        "xhci: v{:#06x} slots={} ports={} ctx_size={} dboff={:#x} rtsoff={:#x} max_scratch={}",
        version, max_slots, max_ports, ctx_size, dboff, rtsoff, max_scratch
    ));

    // Fix 2 (Item 3): learn which root ports are USB3 (SuperSpeed) companions from the Supported Protocol
    // Capability, and skip them during enumeration. Boot HID (keyboard/mouse) is reached through the USB2
    // ports; the SuperSpeed companions carry nothing the boot path needs and the SS Address Device path
    // does not yet complete (Fix 1's log showed "no completion" with the HC still healthy). Skipping them
    // removes those doomed commands and the event-ring churn around them. 0 = no xECP -> enumerate all
    // ports as before (e.g. an old controller or QEMU without a USB3 protocol range).
    let usb3_ports = usb3_port_mask(&mmio, hcc1, max_ports);
    ctx.log_fmt(format_args!(
        "xhci: port power control {} (HCCPARAMS1.PPC) - a device that holds the controller is released by {}",
        if hcc1 & HCC1_PPC != 0 { "yes" } else { "no" },
        if hcc1 & HCC1_PPC != 0 { "cutting its port's power" } else { "disabling its port" }));
    ctx.log_fmt(format_args!(
        "xhci: USB3 (SuperSpeed) companion root-port mask={:#x} - USB2 ports enumerated first, then these",
        usb3_ports
    ));

    // Hot-plug state that persists across passes.
    let mut announce = false; // suppress the connect line for the boot device
    // Whether a disk was bound at the END of the previous enumeration pass, so "storage connected"
    // can be gated on an actual not-bound -> bound transition (see its use below).
    let mut disk_was_bound = false;
    // What this instance last told the supervisor about the disk (`radio::report_storage`), `None` before the first
    // pass ends: that pass reports either way, so the supervisor learns. Changed only by a send that arrived, so a
    // report the supervisor missed is sent again at the next pass.
    let mut storage_said: Option<bool> = None;
    // The radio bound at the end of the previous pass, by its ID word, for the same transition rule (U2a).
    // The outer `None` is "nothing said yet": the FIRST pass reports what it found, the dongle or nothing,
    // so the supervisor learns either way (`usbdev`).
    let mut radio_was_bound: Option<Option<u32>> = None;
    // The gen of the dongle's last bind (`usbfn::next_gen`): the report's binding generation and `OP_INFO`'s,
    // different for every pass that found it, a restarted host's included.
    let mut radio_binds: u32 = 0;
    // The device bound for a driver of its own (the WiFi dongle, U2a). Bound again every pass for the reason the disk is: the
    // controller's re-init took its slot and rings with it. Above the loop so that a pass ends what the last binding gave away.
    let mut radio: Option<radio::Radio> = None;
    // Whether a request without a device's capability was said to be refused (`grant::refuse`).
    let mut refused_said = false;
    let mut signaled = false; // signal_input_ready (boot-screen clear) exactly once
    let mut prev_sigs: [u32; MAX_HID] = [u32::MAX; MAX_HID]; // per-device position sigs bound last pass (u32::MAX = empty)
    let mut rescan_noted = false; // "periodic back-port re-scan" logged once per idle spell

    // Hot-plug loop. Each pass FULLY re-initializes the controller (stop, reset,
    // rebuild the command/event rings + DCBAA, run) so every (re)enumeration starts
    // from pristine state - no stale completion events or slots can survive an
    // unplug/replug to desync the rings. Then it (re)scans every port, binds up to
    // MAX_HID HID devices (keyboard + mouse), and polls all of them until ANY of
    // them is unplugged (root-port CCS drops); on a drop it announces and loops,
    // re-binding whatever remains. Per-pass re-init is heavy, but hot-plug is
    // infrequent and it keeps the ring bookkeeping trivially correct (§26.12).
    //
    // Ports that WEDGE the HC during enumeration (Item 3, Fix 1) are recorded here, OUTSIDE the loop so
    // the record survives the re-init: a wedged port is poisoned and skipped on every subsequent pass,
    // so one bad port (e.g. an unenumerable SuperSpeed companion) can neither halt the controller under
    // an already-bound keyboard nor livelock the re-init. One bit per root port (max_ports <= 63 on real
    // HW; a port >= 64 simply is not poison-tracked, never poison-halted).
    let mut poisoned: u64 = 0;
    // The hub cold start (backlog/fixed/83), above `'reenum` for the reason `poisoned` is.
    let mut hub_cut = HubCut { spent: 0, made: 0, wanted: 0, ports: 0, rescan: false, cold: None };
    // Attempts a root port gets to enumerate before it is poisoned, spent WITHIN one pass.
    //
    // `poisoned` above only arms when a port WEDGES the host controller. A port that merely refuses
    // to enumerate - Address Device returning no completion, which is what the Wyse's SuperSpeed
    // ports 6/10/15 do - was retried on every pass, forever. Measured on hardware: a ~1 s pass every
    // ~12 s, and the driver does not poll the keyboard during one. That is an unbounded retry (26.6),
    // felt as a keyboard that stalls about once every twelve seconds.
    //
    // Three attempts, not one: a device still settling after a plug can legitimately fail once, and a
    // port poisoned on a transient would never come up. The poison is cleared when the port goes
    // empty, so a replug always gets a clean slate.
    const PORT_FAIL_LIMIT: u8 = 3;
    // Consecutive probes reporting the disk's port absent or unreachable. ABOVE the enumeration loop
    // on purpose: it was declared inside it and therefore reset to zero on EVERY pass, so it could
    // only reach its threshold if twenty probes ran with no re-enumeration in between. Anything that
    // triggers a pass - a keyboard replug, a hub rescan - put it back to zero, so the disk was never
    // dropped, no "storage disconnected" was ever shown, and the port kept being probed forever.
    //
    // Evidence of absence must ACCUMULATE across passes, because absence is a property of the device,
    // not of the pass that happened to look. Reset only when the port answers "present" (below) or a
    // disk is bound.
    let mut disk_absent_seen: u32 = 0;
    // Consecutive "disconnected" reads of the WiFi dongle's HUB port: two are an unplug, as for the disk.
    let mut radio_absent_seen: u32 = 0;
    // Shadow model (docs/xhci-topology.md step 1). Fed from observations the driver already makes;
    // it decides nothing. Above the loop because a topology is a fact about the MACHINE, not about
    // the pass that happened to look - the same scope error that stopped the absence counter ever
    // reaching its threshold.
    let mut topo = topo::Topo::new();
    // Heartbeat state - ABOVE `'reenum` so a re-enumeration cannot reset it (see its comment below).
    let mut last_beat = wait::Since::now(&ctx);
    let mut passes: u64 = 0;
    // Interrupts actually delivered, as distinct from messages received. Reported in the heartbeat so
    // "are we using interrupts?" is answered by a number instead of by a log line that could not tell.
    let mut msi_count: u64 = 0;
    let mut msg_count: u64 = 0;
    // Block requests dropped for arriving with no reply cap. Here, with the other heartbeat counters
    // and ABOVE `'reenum`, for the same reason they are: a re-enumeration must not reset it. Owned by
    // this loop and lent to `serve_if_block`, which is what a service's state looks like when it is
    // not a `static` (Invariant 9).
    let mut no_cap_drops: u64 = 0;
    // Whether the block path has said "no disk is bound" since a disk was last served; a static
    // until 2026-10-10 (Invariant 9, backlog/fixed/80 D9). Here for `no_cap_drops`'s reason.
    let mut no_disk_said = false;
    let mut work_cycles: u64 = 0;
    let mut work_t0: u64 = 0;
    // Where the per-pass time actually goes, split three ways: serving (block requests + HID
    // re-arm), draining the event ring, and the hub/PORTSC scan. 4.7 ms per pass is far more than a
    // loop that usually finds nothing should cost, and counting passes cannot say which part owns it.
    let mut seg_serve: u64 = 0;
    let mut seg_drain: u64 = 0;
    let mut seg_hub:   u64 = 0;
    let mut seg_mark:  u64 = 0;
    let mut fast_waits: u64 = 0;
    let mut idle_waits: u64 = 0;
    // WHY the hub probes fail. Two mechanisms fit the evidence equally well so far, and they need
    // opposite fixes, so guessing between them is how this loop gets churned a fourth time:
    //
    //   (a) the answer ARRIVES but too late - the probe gave up, and the next pass's drain eats the
    //       completion. Correlation: several consumers, one event ring, nothing saying which
    //       completion belongs to whom. The same shape as docs/net-tags-design.md, one layer down.
    //   (b) the answer NEVER COMES - the TD is not executed at all (a halted EP0, a doorbell that
    //       does not land, a TD queued behind an abandoned one that never retired).
    //
    // `posted` counts probes issued, `ok` counts probes that got their own answer, and `late`
    // counts hub completions the DRAIN found - i.e. answers that arrived with no probe waiting.
    //
    //   posted ~= ok                  -> probes are fine, look elsewhere
    //   posted >> ok, late ~= deficit -> (a) correlation: the answers exist, we throw them away
    //   posted >> ok, late ~= 0       -> (b) the hub is not answering at all
    //
    // One line in the heartbeat decides it. Every previous round here counted events and could not
    // separate these two, which is exactly why it took four attempts to find the last one.
    // Ports already tried and not bound. MUST outlive a re-enumeration.
    //
    // This lived INSIDE the 'reenum loop, so the re-enumeration it triggers reset it to zero - the
    // guard erasing its own memory with the very action it fires. A port holding a device that does
    // not bind was therefore rediscovered as "new" on the next pass, forever: 110 controller resets
    // in one run, roughly every 1.7 seconds, each tearing down the keyboard and the disk to rebind
    // them. The comment at the declaration described exactly this failure and the bit was supposed
    // to be the cure.
    //
    // It was invisible until now because the cc 5 churn was re-enumerating at a similar rate anyway.
    // Fixing that (16243569) did not cause this loop; it uncovered it.
    //
    // Third instance of one class in this driver: state whose lifetime is shorter than `events` it
    // must remember (`eaten` re-zeroed per pass, the probe-failure count reset per re-enumeration, now this).
    // A latch that resets when the thing it latches happens is not a latch.
    // Consecutive CONNECTED reads per hub port, so an arrival needs CONFIRMING.
    //
    // Removal already works this way and the comment on that rule states why: "This probe is a
    // control transfer on a ring shared with the HID status checks, so a read can come back wrong
    // without the device having moved... confirming it costs one poll interval and buys immunity to a
    // single bad read." Every word of that applies to ARRIVAL and it was never applied there.
    //
    // The asymmetry had teeth. A completion carries the SLOT, not the PORT, so two probes to
    // different ports on one hub are indistinguishable to the code that reads them: a timed-out probe
    // on port 3 leaves an unretired TD whose late answer the next probe - port 2 - accepts as its
    // own. Port 2 is EMPTY, so it read "connected", which is an arrival, which re-enumerates the whole
    // controller and tears down the keyboard and the disk. Once a minute, on hardware, for as long as
    // the machine was left alone.
    //
    // Outside 'reenum deliberately: a counter reset by the re-enumeration a phantom triggers can never
    // reach two, which is the exact fault `hub_tried` had.
    let mut hub_seen: [u8; 64] = [0; 64];
    let mut hub_tried: u64 = 0;
    // Ring-state dump: ONCE per driver lifetime, and ABOVE `'reenum` for the same reason every
    // other latch here is - a latch reset by the re-enumeration it reports is not a latch.
    //
    // The dump exists to tell three causes of a "no completion" apart on a FRESH controller, and
    // one dump answers that. It was firing on every failure instead: on the Wyse, ports 6/10/15
    // report connected at SuperSpeed and never address, so each pass printed the ~200-character
    // diagnosis several times over. Measured during interactive typing, `xhci` was 61% of ALL
    // serial traffic - and the keystroke echo does a SYNCHRONOUS polled UART write, so it stalls
    // behind every one of those lines. The failure itself is still reported loudly every time;
    // only the fixed explanatory dump is said once (26.7 - visible failure, bounded output).
    let mut diag_dumped = false;
    // The two latches that were statics (Invariant 9, backlog/fixed/80 D9), here for `diag_dumped`'s reason:
    // a re-enumeration must not reset them, and a respawn - a fresh instance - does.
    let mut diag_hint_said = false;
    let mut probe_fails: u32 = 0;
    let mut hub_posted: u64 = 0;
    let mut hub_ok: u64 = 0;
    let mut hub_late: u64 = 0;
    // The vector the KERNEL programmed this controller's MSI to deliver on; an interrupt notification
    // arrives as exactly this one byte (kernel/src/ipc/message.rs), which is what makes a real IRQ
    // distinguishable from a block request on the same endpoint.
    //
    // ASKED FOR, not assumed. This was `const MSI_VECTOR: u8 = 0x28` - correct while the kernel held
    // one constant per device class, so both sides knew the number statically. The MSI pool (step D1b)
    // allocates a vector at spawn instead, and the kernel began routing 0x30 while this still tested
    // for 0x28. Nothing broke loudly: the interrupt still woke the loop, the keyboard still typed, and
    // the poll fallback covered the rest. It just reported `0 MSI, 7799 msg` on the T630 - every real
    // interrupt filed as an unknown message, by the instrument whose whole job is to say whether
    // interrupts work. The comment below `is_irq` had predicted precisely this.
    //
    // `None` means no interrupt was granted, and then NOTHING is an IRQ - which is the honest reading,
    // not a reason to guess. The loop's 10 ms poll already covers that case.
    //
    // The main loop's wait is `Irq::wait` since 2026-10-22, which makes that same test - the one-byte notice
    // of the granted vector, and nothing else - so the instrument and the wait cannot disagree. It never
    // calls `rearm`, and neither did the hand-written wait: an MSI is an edge the kernel never masks.
    let irq = Irq::granted(&ctx);
    let msi_vector: Option<u8> = irq.vector();
    ctx.log_fmt(format_args!(
        "xhci: IRQ vector granted by the kernel: {}",
        match msi_vector { Some(v) => v, None => 0 }));
    // Declared OUTSIDE both loops, deliberately. A counter declared inside the loop it measures is
    // reset by that loop and reads zero forever - a mistake this project has made three times, and
    // one that is invisible because a zero looks like a measurement.
    let mut reenums: u64 = 0;
    // OUTSIDE `'reenum`, for the reason the comment above gives: a counter declared inside the loop
    // it measures is reset by that loop and reads zero forever.
    let mut reset_failures: u32 = 0;
    let mut passes_at_report: u64 = 0;
    let mut reenums_at_report: u64 = 0;
    let mut last_pass_report = wait::Since::now(&ctx);

    // Something answered as written that a re-scan or a drop lost (`msc::note_drop`,
    // `msc::settle_before_rescan`): carried to the disk bound next, whose first FLUSH then fails (Audit 20).
    let mut disk_lost_carry = false;
    // What is in each socket, and what the operator switched off: above the loop, because `off` outlives a pass.
    let mut socks = sockets::Sockets::new(godspeed_usb::usbdev::HOST_XHCI);
    'reenum: loop {
        reenums += 1;
        radio::forget(&ctx, radio.take());
        // Act on `hardware <device> off` or `on`. From here a device that is off is one that was pulled out, whatever it
        // was in the middle of: everything that uses one already recovers from that, so nothing is asked to finish first.
        let (back, off) = socks.take();
        socks.forget();
        if let Some(d) = back { poisoned &= !(1u64 << (d.port >> 8)); }
        if let Some(s) = off {
            ctx.log_fmt(format_args!("xhci: {:04x}:{:04x} switched off (`hardware`)", s.vid, s.pid));
            notify(&ctx, "a USB device is switched off (xhci)");
        }
        // Stop + reset the controller. The Wyse `chaos max-carnage` all-core freeze lands
        // DETERMINISTICALLY in this sequence (the log dies right after the "v..." line above), so bracket
        // every step with a log: the last line printed before a freeze is then the exact MMIO that hung.
        // A controller left running by the kill (the kernel only clears bus-master, it does not halt the
        // HC) may be in a state where a register access stalls the PCI bus.
        let cmd = mmio.read32(op + OP_USBCMD);
        let sts0 = mmio.read32(op + OP_USBSTS);
        // A read of all-1s means the controller is not answering MMIO at all (master-abort / dead BAR) -
        // proceeding would only poke a dead device. Report it LOUD instead of silently spinning (§26.7).
        if cmd == 0xFFFF_FFFF || sts0 == 0xFFFF_FFFF {
            ctx.log_fmt(format_args!(
                "xhci: reset: CONTROLLER NOT RESPONDING (USBCMD={:#010x} USBSTS={:#010x}, all-1s = dead BAR)",
                cmd, sts0
            ));
        }
        ctx.log_fmt(format_args!(
            "xhci: reset: entering (USBCMD={:#010x} USBSTS={:#010x})",
            cmd, sts0
        ));
        mmio.write32(op + OP_USBCMD, cmd & !CMD_RS);
        let mut halted = spin(&ctx, "USBSTS.HCH (controller to halt)", 250, || {
            mmio.read32(op + OP_USBSTS) & STS_HCH != 0
        });
        // A CONTROLLER THAT WILL NOT HALT IS NEVER RESET. xHCI 5.4.1 leaves HCRST on a running controller
        // undefined, and Linux's `xhci_reset` refuses it ("Host controller not halted, aborting reset"). This wrote
        // HCRST anyway, and on the T630 (2026-12-16) the reset then never cleared, restart after restart,
        // until the WiFi dongle the controller was stuck on was pulled out (`backlog/fixed/131`). So the devices
        // are released first, as that unplug did, and the halt is asked for again.
        if !halted && release_root_ports(&ctx, &mmio, op, max_ports) > 0 {
            halted = spin(&ctx, "USBSTS.HCH (controller to halt) after releasing the root ports", 250, || {
                mmio.read32(op + OP_USBSTS) & STS_HCH != 0
            });
        }
        ctx.log_fmt(format_args!(
            "xhci: reset: {} (USBSTS={:#010x})",
            if halted { "halted" } else { "the controller WILL NOT HALT - not resetting a running controller" },
            mmio.read32(op + OP_USBSTS)
        ));
        if halted {
            mmio.write32(op + OP_USBCMD, CMD_HCRST);
            // xHCI 5.4.1/5.4.2: after HCRST the controller asserts CNR (Controller Not Ready) and software
            // must NOT access any Operational register - INCLUDING USBCMD - until CNR clears; only USBSTS is
            // safe to read while the HC is not ready. The old poll read USBCMD FIRST each iteration (an
            // Operational-register access mid-reset), which on the Wyse's Goldmont+ HC intermittently WEDGED
            // THE PCI BUS - freezing every core (the `chaos max-carnage` all-core hang, pinpointed to exactly
            // here: the log died between "halted" and "done"). A userspace driver must never be able to lock
            // the platform; touching a register the HC forbids mid-reset was ours to fix. So: settle briefly
            // (let CNR assert), wait for CNR to clear reading ONLY USBSTS, THEN read USBCMD to confirm HCRST
            // cleared - USBCMD is never touched while the controller is not ready.
            // A REAL duration. This was `< 2_000_000` raw cycles commented "~1-2 ms" - true only on the
            // machine it was measured on, and the sixth instance of that class found on this port.
            delay::hold(&ctx, Budget::ms(2));
            spin(&ctx, "USBSTS.CNR to clear after HCRST", 500, || {
                mmio.read32(op + OP_USBSTS) & STS_CNR == 0
            });
        }
        let reset_cleared = halted && spin(&ctx, "USBCMD.HCRST to clear", HCRST_CLEAR_MS, || {
            mmio.read32(op + OP_USBCMD) & CMD_HCRST == 0
        });
        ctx.log_fmt(format_args!(
            "xhci: reset: {} (USBCMD={:#010x} USBSTS={:#010x})",
            if halted { "done" } else { "not attempted" },
            mmio.read32(op + OP_USBCMD),
            mmio.read32(op + OP_USBSTS)
        ));
        // A RESET THAT DID NOT COMPLETE IS NOT A RESET, and carrying on is how this became hard to
        // find. `spin` reports its own expiry, but every caller here discarded the bool, so the
        // driver programmed a controller that had never reset and then described itself as healthy:
        // `1 HID, disk yes` while 400 of 412 hub probes failed and 4999 ms of 5003 ms of work went
        // into the hub path. That is §26.7's failed recovery treated as a success - the loudest
        // single line in the log became the least consequential.
        //
        // Retry the whole re-init a bounded number of times, then proceed ONCE while saying plainly
        // that USB is degraded. Proceeding is deliberate: parking instead would have the supervisor
        // respawn us into the same controller state forever, turning one broken device into a
        // restart storm. What must not happen is proceeding QUIETLY.
        if !reset_cleared {
            if reset_failures < HCRST_RETRIES {
                reset_failures += 1;
                ctx.log_fmt(format_args!(
                    "xhci: reset did NOT complete (attempt {} of {}) - re-initialising rather than programming an unreset controller",
                    reset_failures, HCRST_RETRIES));
                continue 'reenum;
            }
            ctx.log_fmt(format_args!(
                "xhci: CONTROLLER WILL NOT RESET after {} attempts - USB IS DEGRADED. Keyboard and storage on this controller are unreliable; any 'HID bound'/'disk yes' below is what we asked for, not what works.",
                HCRST_RETRIES));
        } else {
            reset_failures = 0;
        }
        // Rebuild DMA structures + run.
        dma.zero();
        // Scratchpad: build the SBA (N pointers to page-aligned buffers) and point
        // DCBAA[0] at it, so the controller has the runtime workspace it requires
        // (MaxScratchpadBufs); without it real xHCI drops devices after binding.
        // A controller that asks for more scratchpad than we can provide must be REFUSED, not
        // quietly short-changed: it will DMA into the buffers it thinks it owns, and the ones past
        // our cap are memory it was never granted. Silently capping turns "unsupported controller"
        // into "random corruption" (§26.7).
        if max_scratch as usize > MAX_SCRATCHPAD {
            ctx.log_fmt(format_args!(
                "xhci: controller wants {} scratchpad buffers, this arena holds {} - REFUSING to run it rather than short-change its DMA",
                max_scratch, MAX_SCRATCHPAD));
            idle(&ctx);
        }
        let n_scratch = max_scratch as usize;
        if n_scratch > 0 {
            for i in 0..n_scratch {
                dma.sba.write64(
                    i * 8,
                    dma.scratch.phys_at(i * 0x1000),
                );
            }
            dma.dcbaa.write64(0, dma.sba.phys());
        }
        wr64(&mmio, op + OP_DCBAAP, dma.dcbaa.phys());
        wr64(&mmio, op + OP_CRCR, dma.cmd_ring.phys() | 1);
        dma.erst.write64(0, dma.event_ring.phys());
        dma.erst.write32(8, EVENT_RING_TRBS as u32);
        mmio.write32(ir0 + 0x08, 1);
        wr64(&mmio, ir0 + 0x10, dma.erst.phys());
        wr64(&mmio, ir0 + 0x18, dma.event_ring.phys());
        mmio.write32(op + OP_CONFIG, max_slots);
        // P2 (interrupt-driven, §12): enable the interrupter so the controller raises its
        // MSI/MSI-X (kernel-programmed to the vector allocated at spawn, `msi_vector` above) when it posts an event. IMAN: IE on, write
        // 1 to IP to clear any stale pending; USBCMD.INTE gates interrupts globally. The poll
        // loop still runs and acks (clears IMAN.IP) - belt-and-suspenders until P4.
        mmio.write32(ir0 + 0x00, IMAN_IE | IMAN_IP);
        let c = mmio.read32(op + OP_USBCMD);
        mmio.write32(op + OP_USBCMD, c | CMD_RS | CMD_INTE);
        spin(&ctx, "USBSTS.HCH to clear (controller to run)", 250, || {
            mmio.read32(op + OP_USBSTS) & STS_HCH == 0
        });

        // Fresh ring bookkeeping for this pass.
        let mut ev_idx = 0usize;
        let mut ev_cycle = 1u32;
        let mut cmd_idx = 0usize;

        // --- LET THE ROOT PORTS SETTLE BEFORE BELIEVING THEM ---
        //
        // A root port does not report a connection the instant the controller starts. It leaves reset
        // in RxDetect and takes tens of milliseconds to see what is attached, so a census sampled
        // immediately after `CMD_RS` reads zero on a port that has a device soldered to it.
        //
        // **That is a real fault, not a cosmetic one, and it is asymmetric in a way that hid it.** On
        // the VisionFive 2, whose four USB-A sockets hang off a hub soldered to the board, the boot
        // census read `connected=0` on both root ports and the driver recovered six hundred
        // milliseconds later - but the census after a HOT-UNPLUG read zero in the same millisecond as
        // the reset that preceded it, concluded the machine had no USB at all, and went to "waiting
        // for a connection" with a hub physically attached that it had just decided was not there.
        // The keyboard never came back, and neither did the USB disk.
        //
        // Bounded, and it only costs anything when there is nothing to find: it returns the moment any
        // port reports a connection, so a machine with a device attached pays a few milliseconds and a
        // machine with none pays the full wait once per pass rather than mis-reporting instantly. A
        // port that is genuinely empty still reads zero at the end, and the census below still says so.
        {
            let any_connected = || {
                (1..=max_ports).any(|p| {
                    mmio.read32(op + OP_PORTSC_BASE + (p as usize - 1) * 0x10) & PORT_CCS != 0
                })
            };
            // Paced a millisecond apart. A port still empty at the end is the census's to report, so
            // the expiry is not an error here and is deliberately discarded.
            let _ = wait::until_paced(&ctx, Budget::ms(ROOT_PORT_SETTLE_MS), Budget::ms(1), any_connected);
        }

        // --- Port census (diagnostic) ---
        // Log EVERY root-hub port's PORTSC, connected or not, before binding. This
        // tells us which xHCI ports are live; a device on a port absent here hangs
        // off the EHCI controller, which this driver does not drive.
        for p in 1..=max_ports {
            let psc = mmio.read32(op + OP_PORTSC_BASE + (p as usize - 1) * 0x10);
            // An EMPTY port has nothing left to condemn. The poll loop already clears the poison when
            // it watches a device leave; doing it here as well means a port observed empty at the top
            // of any pass gets its clean slate too, without depending on which loop happened to be
            // running when the device was pulled.
            if psc & PORT_CCS == 0 && p < 64 {
                poisoned &= !(1u64 << p);
            }
            topo.note(&ctx, 0, p, Some(psc & PORT_CCS != 0));
            socks.seen(&ctx, p, 0, Some(psc & PORT_CCS != 0));
            ctx.log_fmt(format_args!(
                "xhci: port census {}/{}: PORTSC={:#010x} connected={} enabled={} speed={}",
                p,
                max_ports,
                psc,
                (psc & PORT_CCS != 0) as u8,
                (psc & (1 << 1) != 0) as u8,
                (psc >> 10) & 0xF,
            ));
        }

        // Enumerate EVERY connected port, binding up to MAX_HID boot HID devices
        // (keyboard + mouse) into per-device DMA slices from a fresh allocator. Each
        // port's device is bound directly, or - if it is a hub - its downstream ports
        // are walked and any keyboard/mouse behind it bound (the Wyse back-port path).
        // Non-HID devices (the mass-storage boot drive) and empty hubs release their
        // slice + slot, so nothing leaks across this pass.
        let mut devs = [Hid {
            slot: 0,
            dci: 0,
            port: 0,
            idx: 0,
            is_mouse: false,
            hub_slot: 0,
            hub_dev: 0,
            hub_port: 0,
            hub_off: 0,
            hub_nports: 0,
        }; MAX_HID];
        let mut ndev = 0usize;
        let mut sa = SliceAlloc::new();
        let mut saw_hub = false;
        // The hubs this pass keeps (`KeptHub`), re-made per pass for the reason the HIDs are.
        let mut hubs = [KEPT_HUB_NONE; MAX_HUBS];
        let mut nhubs = 0usize;
        // Re-declared per enumeration pass, alongside the HID array and the slice allocator, for the
        // same reason they are: a pass re-inits the controller, so every slot, ring and context from
        // the previous one is gone. Carrying a Disk across would leave it pointing at a slot the
        // controller no longer has.
        let mut disk: Option<msc::Disk> = None;
        let mut hc_wedged = false;
        let mut enum_failed = false;
        // TWO SWEEPS: every USB2 root port first, then every USB3 (SuperSpeed) one.
        //
        // USB3 ports used to be skipped outright. That was right while this driver only bound boot
        // keyboards - those are always reached through the USB2 ports, and the SuperSpeed Address
        // Device path did not complete on the Wyse, so enumerating them only issued doomed commands
        // and churned the shared event ring. Storage breaks that assumption: a USB3 stick sits on a
        // SuperSpeed port, and the Pi 4's VL805 is a USB3 controller, so "skip them" means "never
        // find the disk".
        //
        // The ORDER is what keeps the old benefit. A keyboard on a USB2 port is found and bound
        // before a single SuperSpeed command is issued, so a controller whose SS path does not
        // complete costs some log noise at the END of a pass rather than delaying input. A USB3 port
        // that fails to enumerate is handled exactly as any other failing port - `enumerate_one`
        // returns having bound nothing - so this is strictly more capable, not more fragile.
        for sweep in 0..2 {
            for p in 1..=max_ports {
                let is_usb3 = p < 64 && usb3_ports & (1u64 << p) != 0;
                if (sweep == 0) == is_usb3 {
                    continue;
                }
                // Stop only when there is nothing left to find: both HID slots full AND a disk bound.
                // The old `ndev >= MAX_HID` break ended the whole scan on a keyboard and a mouse, which
                // would have hidden a disk on any later port.
                if ndev >= MAX_HID && disk.is_some() {
                    break;
                }
                // Skip a port that WEDGED the HC on a previous pass (Item 3, Fix 1). Enumerating it again
                // would just re-halt the controller and take the keyboard down with it; the working devices
                // (e.g. the keyboard's hub on a lower port) enumerate first and stay bound. Bounded: at most
                // one re-init per poisoning port, then the pass runs to completion with them skipped.
                if p < 64 && poisoned & (1u64 << p) != 0 {
                    continue;
                }
                enumerate_one(
                    &ctx,
                    &dma,
                    &mmio,
                    dboff,
                    ir0,
                    op,
                    ctx_size,
                    p,
                    &mut sa,
                    &mut devs,
                    &mut ndev,
                    &mut saw_hub,
                    &mut disk,
                    &mut radio,
                    &mut ev_idx,
                    &mut ev_cycle,
                    &mut cmd_idx,
                    &mut hc_wedged,
                    &mut diag_dumped,
                    &mut enum_failed,
                    &mut hub_cut,
                    &mut diag_hint_said,
                    &mut hubs,
                    &mut nhubs,
                    &mut socks,
                );
                // BOUND THE RETRY, AND SPEND THE ATTEMPTS IN THIS PASS.
                //
                // A port that will not enumerate is skipped after three attempts - loudly, and once -
                // until it is unplugged and replugged, which clears the poison.
                //
                // They used to accumulate ACROSS passes, so a port that never comes up took three
                // re-enumerations to poison - and each re-enumeration is a ~1 s window in which the
                // keyboard is not polled. On the Wyse that is four stalls in the first forty seconds
                // of every boot, reported as "the keyboard stops for a split second". The port was
                // never going to work; the ARMING COST was the bug.
                //
                // Retrying here poisons it inside the first pass, so a boot pays one stall instead of
                // four. The trade is real and worth stating: a cross-pass retry gave a slow device
                // ~12 s of extra settling and these attempts are back-to-back. Acceptable because the
                // port reset and its settle delay already happened inside `enumerate_one`, and
                // because the poison CLEARS on unplug - so the worst case for a device wrongly
                // skipped is one replug, weighed against three seconds of dead keyboard every boot.
                if p < 64 && enum_failed {
                    let mut strikes = 1u8;
                    while strikes < PORT_FAIL_LIMIT && !hc_wedged {
                        enumerate_one(
                            &ctx, &dma, &mmio, dboff, ir0, op, ctx_size, p, &mut sa, &mut devs,
                            &mut ndev, &mut saw_hub, &mut disk, &mut radio, &mut ev_idx, &mut ev_cycle,
                            &mut cmd_idx, &mut hc_wedged, &mut diag_dumped, &mut enum_failed, &mut hub_cut,
                            &mut diag_hint_said, &mut hubs, &mut nhubs, &mut socks,
                        );
                        if !enum_failed { break; }
                        strikes += 1;
                    }
                    if enum_failed {
                        poisoned |= 1u64 << p;
                        ctx.log_fmt(format_args!(
                            "xhci: port {} failed to enumerate {} times in one pass - SKIPPING it until it is replugged (each retry costs a ~1 s pass in which the keyboard is not polled)",
                            p, strikes));
                    }
                }
                if hub_cut.rescan {
                    hub_cut.rescan = false;
                    ctx.log_fmt(format_args!(
                        "xhci: re-scanning so the hub on port {} starts from cold", p));
                    continue 'reenum;
                }
                if hc_wedged {
                    ctx.log_fmt(format_args!(
                    "xhci: port {} wedged the HC - poisoning it and re-initialising the controller", p
                ));
                    if p < 64 {
                        poisoned |= 1u64 << p;
                    }
                    continue 'reenum;
                }
            }
        }

        // A cut asked for and not made - its hub did not come back in this pass - is dropped, not carried.
        hub_cut.wanted = 0;
        // If this pass bound a disk, prove the bulk path end to end before anything depends on it: a
        // real READ(10) of sector 0, reported with what came back. A driver that reports a disk it
        // has never successfully read from pushes the first failure into the filesystem, where it
        // reads as corruption rather than as a driver that does not work (§26.7).
        // A newly-arrived disk announces itself, a boot disk does not - the same rule the HID
        // announce follows two blocks down, and for the same reason: `announce` is false on the boot
        // pass, so only a genuine plug reaches the screen.
        // Announce a TRANSITION, not a pass.
        //
        // `announce` only means "this is not the boot pass". It is set by ANY re-enumeration - and
        // unplugging the KEYBOARD causes one - so a disk that never moved got re-announced as
        // "storage connected" while the user was pulling a different device out. The console stated a
        // plug event that did not happen.
        //
        // Comparing against the previous pass makes the line mean what it says: it appears when the
        // disk goes from not-bound to bound, and stays silent when a re-enumeration merely rebinds
        // something that was already there.
        if announce && disk.is_some() && !disk_was_bound {
            notify(&ctx, "storage connected (xhci)");
        }
        disk_was_bound = disk.is_some();
        if let Some(d) = socks.end() {
            ctx.log_fmt(format_args!("xhci: {:04x}:{:04x} (port {}) did not answer, so it stays off", d.vid, d.pid, d.socket()));
            notify(&ctx, "the USB device did not answer, so it stays off. Unplug it and plug it back (xhci)");
        }
        socks.report(&ctx);
        // The disk's report, on a change of what was last said (`usbdev::STORAGE`). After the sector-0 read above, so
        // a disk this pass could not read from is still reported bound - as it is served - and its errors are
        // `block-driver`'s to report.
        if storage_said != Some(disk.is_some()) && radio::report_storage(&ctx, disk.is_some()) {
            storage_said = Some(disk.is_some());
        }
        // THE SUPERVISOR HEARS OF EVERY BIND, THE SAME DONGLE'S TOO: a pass resets the controller and then the dongle's port,
        // so the chip has lost its firmware and its association whatever the pass was for. Said only when the IDs changed,
        // a keyboard turned off and on (`hardware`) left `wifi-usb` "still joined" over a cold chip (the T630, 2026-12-28).
        // It ends the driver of the last bind and starts one for this, by the gen. The person is told of a change only.
        // A gen this instance's successor cannot repeat (`usbfn::next_gen`): a count from 1 started over on
        // every restart, and a fresh binding could not be told from the last.
        if let Some(r) = radio.as_mut() {
            radio_binds = godspeed_wifi::usbfn::next_gen(ctx.instance(), radio_binds);
            r.gen = radio_binds;
        }
        let radio_now = radio.as_ref().map(|r| r.ids);
        let changed = Some(radio_now) != radio_was_bound;
        if changed || radio_now.is_some() {
            radio::report_device(&ctx, radio.as_ref());
            if changed && announce && radio_was_bound.is_some() {
                // Which device, from this pass's binding or, for a removal, the last pass's: by then `radio`
                // is already `None`, so it cannot say what left.
                let dongle = radio_now.or(radio_was_bound.flatten()).is_some_and(radio::is_radio);
                notify(&ctx, match (radio_now.is_some(), dongle) {
                    (true, true) => "WiFi dongle connected (xhci)",
                    (true, false) => "USB device connected (xhci)",
                    (false, true) => "WiFi dongle removed (xhci)",
                    (false, false) => "USB device removed (xhci)",
                });
            }
        }
        radio_was_bound = Some(radio_now);
        if let Some(d) = disk.as_mut() {
            let mut eaten = EvMail::new();
            if msc::read10(
                &ctx,
                &dma,
                &mmio,
                dboff,
                ir0,
                d,
                0,
                1,
                &mut ev_idx,
                &mut ev_cycle,
                &mut eaten,
            ) {
                // 0x55AA at offset 510 is the boot signature. Its ABSENCE is not an error - a raw or
                // GSFS-formatted stick has no MBR - so it is reported as an observation, not a verdict.
                let sig = (msc::data_read8(&dma, 510) as u16)
                    | ((msc::data_read8(&dma, 511) as u16) << 8);
                ctx.log_fmt(format_args!(
                    "xhci: USB disk sector 0 read OK - first bytes {:02x} {:02x} {:02x} {:02x}, sig={:#06x}{}",
                    msc::data_read8(&dma, 0), msc::data_read8(&dma, 1),
                    msc::data_read8(&dma, 2), msc::data_read8(&dma, 3),
                    sig,
                    if sig == 0xAA55 { " (MBR)" } else { " (no MBR - raw or GSFS)" }
                ));
            } else {
                ctx.log("xhci: USB disk sector 0 read FAILED - the disk is bound but not usable");
            }
        }

        // A DISK counts as something worth staying up for, even with no HID.
        //
        // Below this point is the "nothing is attached" path, whose job is to keep re-initialising
        // the controller and re-walking the ports until something appears. That is right when the
        // driver has found nothing - and catastrophic when it has found a disk: the Pi 4 bound its
        // stick, read GSFS off sector 0, and then re-init tore the whole thing down and started
        // over, forever. The block server never got to answer a single request.
        //
        // Guarding on `ndev` alone was the same "usable means HID" assumption that cost the two
        // fixes before this one, at the third and last level it appears. With a disk bound we fall
        // through to the poll loop, which is where block requests are served.
        if ndev == 0 && disk.is_none() && radio.is_none() {
            // Nothing usable attached - a WiFi dongle counts, as a disk does: its requests are served from
            // the poll loop below. Still report input-ready once so the shell's
            // boot-screen clear fires (the keyboard may be on the other controller).
            if !signaled {
                gs::driver::input::ready(&ctx);
                signaled = true;
            }
            // Nothing is bound, so forget the previous pass's bound devices: whatever binds next is a
            // genuine new plug and must announce.
            prev_sigs = [u32::MAX; MAX_HID];
            if saw_hub {
                // A hub is present but empty. A device (re)plugged BEHIND a hub changes no root PORTSC,
                // so a root-port wait would never see it - re-walk the hub after a bounded pause so a
                // back-port keyboard connect/reconnect is caught. But still break EARLY on a fresh
                // root-port device, so a FRONT-port plug is instant (the Wyse's internal hubs are always
                // present, so this branch is where the driver idles with no keyboard). Logged once so an
                // always-present hub does not spam while idle.
                if !rescan_noted {
                    ctx.log("xhci: hub present but no HID behind it - periodic back-port re-scan");
                    rescan_noted = true;
                }
                let mut base_ports = 0u32;
                for p in 1..=max_ports {
                    if mmio.read32(op + OP_PORTSC_BASE + (p as usize - 1) * 0x10) & PORT_CCS != 0 {
                        base_ports |= 1 << p;
                    }
                }
                // Paced by `gs::driver::wait`, which sleeps `IDLE_WAIT_MS` between looks itself, so an
                // uncalibrated clock still re-walks after the looks that fit HUB_RESCAN_MS.
                let mut rescan =
                    wait::Deadline::paced(&ctx, Budget::ms(HUB_RESCAN_MS), Budget::ms(IDLE_WAIT_MS));
                loop {
                    {
                        // BOUNDED: see MSG_DRAIN_MAX. "it stops when the sender stops" is not a bound.
                        let mut drained = 0u32;
                        while let Some(m) = gs::ipc::try_recv(&ctx) {
                // A radio request is answered "no device" - nothing is enumerated here (U2a).
                let from = gs::ipc::Request::of(&ctx, m);
                if !socks.request(&ctx, &from) { radio::answer_absent(&ctx, &from); }
                            drained += 1;
                            if drained >= MSG_DRAIN_MAX {
                                ctx.log("xhci: message drain hit its bound - a sender is enqueuing as fast as we retire (storm?)");
                                break;
                            }
                        }
                    }
                    if socks.pending() { break; }
                    socks.report(&ctx);
                    let mut new_root = false;
                    for p in 1..=max_ports {
                        let c = mmio.read32(op + OP_PORTSC_BASE + (p as usize - 1) * 0x10)
                            & PORT_CCS
                            != 0;
                        if c && base_ports & (1 << p) == 0 {
                            new_root = true;
                            break;
                        }
                        if !c {
                            base_ports &= !(1 << p);
                        }
                    }
                    if new_root {
                        break;
                    } // a front/root-port device appeared - re-walk now
                    if rescan.expired() {
                        break;
                    } // periodic re-walk
                    rescan.pause();
                }
                announce = true; // whatever we bind on the re-walk is a real plug event
                continue 'reenum;
            }
            // A PASS THAT BOUND NOTHING CLEARS EVERY POISON, and this is a deadlock fix rather than
            // a tidy-up.
            //
            // `poisoned` lives OUTSIDE `'reenum` so a port that wedges the controller stays skipped
            // across re-inits - which is right. But the only place that ever CLEARED it was the poll
            // loop, and the poll loop is only reached once at least one device is bound. So a port
            // poisoned while nothing else is attached can never be un-poisoned: no device binds
            // because the port is skipped, and the port is skipped because no device binds.
            //
            // On the VisionFive 2 that is permanent, because its four sockets hang off a hub soldered
            // to the board: the hub IS root port 1, it never disconnects, and unplugging a keyboard
            // behind it changes no root port at all. Once that port was poisoned the controller was
            // dead until the next power cycle - which is exactly what the board did.
            //
            // The bound exists to stop retrying a device that will not come up while good ones work.
            // When NOTHING works, skipping every port guarantees the thing it was written to prevent,
            // so the honest response is to let them all try again. It costs a re-init per pass, once
            // per second, on a controller that is otherwise doing nothing at all.
            if poisoned != 0 {
                ctx.log("xhci: nothing bound on any port - clearing every port poison and retrying");
                poisoned = 0;
            }
            ctx.log("xhci: no HID keyboard/mouse on any port - waiting for a connection");
            wait_for_port(&ctx, &mmio, op, max_ports, &mut socks);
            announce = true; // whatever connects now is a real plug event
            continue 'reenum;
        }
        rescan_noted = false; // a device is bound; re-arm the once-only re-scan log for next time

        ctx.log_fmt(format_args!("xhci: {} HID device(s) bound", ndev));
        if !signaled {
            gs::driver::input::ready(&ctx);
            signaled = true;
        } // boot-screen clear, once
          // Announce only devices that weren't already bound on the previous pass. A
          // hot-plug re-initializes the whole controller and re-binds EVERY surviving
          // device, but a device whose port was bound last pass wasn't physically
          // touched - announcing it again ("keyboard connected" when only the mouse
          // was unplugged) would be misleading. `announce` stays false for the boot
          // pass, so the initial devices are silent regardless.
        if announce {
            for d in &devs[..ndev] {
                if !prev_sigs.contains(&dev_sig(d)) {
                    notify(
                        &ctx,
                        if d.is_mouse {
                            "mouse connected (xhci)"
                        } else {
                            "keyboard connected (xhci)"
                        },
                    );
                }
            }
        }
        // Remember which ports are bound so the next pass can tell a genuinely new
        // plug from a survivor the re-init merely re-bound.
        prev_sigs = [u32::MAX; MAX_HID];
        for (i, d) in devs[..ndev].iter().enumerate() {
            prev_sigs[i] = dev_sig(d);
        }

        // --- Poll every bound device's interrupt endpoint from one loop ---
        // The event ring is shared; transfer events are demultiplexed by slot id.
        // Each device has its own ring cursor (int_idx/int_cycle), re-arm flag, and
        // decode state (keyboard rollover buffer or mouse tracker).
        // Says the poll loop was REACHED, and with what. If block requests go unanswered and this
        // line is absent, the loop is not running and nothing inside it can be at fault.
        ctx.log_fmt(format_args!(
            "xhci: entering poll loop - {} HID(s), disk {}",
            ndev, if disk.is_some() { "BOUND" } else { "none" }));
        // Consecutive waits that ended in a TIMEOUT rather than a delivered event. It is how the
        // driver notices nothing is waking it - see the adaptive deadline below.
        // EP0 ring cursor for the DISK's hub, used only when no HID is bound (see the scan below).
        // Persistent across passes for the same reason the HID hub cursors are: the ring's producer
        // position and cycle must continue where the controller's dequeue actually sits.
        // Consecutive probes that reported the disk's port disconnected. Persists across passes -
        // a counter reset every pass could never reach two.
        // Hub ports we have already enumerated and did NOT end up binding anything from.
        //
        // "Connected" is not "newly arrived". A device we cannot bind - not a HID, not a disk, or a
        // bind that failed - leaves its port connected forever, and a scan that equates the two
        // re-enumerates on it every pass. That is the ~8-second loop on the Pi 4: hub port 4 held a
        // keyboard that did not bind, so the driver rediscovered it, re-initialised the controller,
        // failed to bind it again, and repeated - tearing down every other device each time.
        //
        // Root ports already had this concept (`poisoned`); hub ports did not. A bit is cleared when
        // its port reports DISCONNECTED, so a genuine unplug-replug is still seen as new.
        // SEED the disk-hub cursor from where enumeration actually left that hub's EP0 ring, exactly
        // as `hub_cur[d]` is seeded from `devs[d].hub_off` below.
        //
        // It started at 0. Enumeration ends with the controller's dequeue pointer at `hub_off`, so a
        // probe written at offset 0 lands BEHIND the dequeue: the controller never reaches it, the
        // probe waits for a completion that cannot come, and whatever stale TRBs sit at the dequeue
        // may be executed instead - which is a completion code 5 (TRB Error), the halt seen on
        // hardware. The value was already recorded at enumeration (`dk.hub_off = hoff`); nothing read
        // it.
        //
        // The HID path was given this seeding and the disk path was not, which is why the disk hub
        // was the one that halted. Same ring, same rule, and now the same code shape.
        // ASK THE HARDWARE WHERE ITS DEQUEUE IS, and fall back to our own note only if it will not
        // say. `hub_off` is this driver's record of where enumeration finished; the endpoint context's
        // TR Dequeue Pointer is where the CONTROLLER actually stopped, and when the two disagree it is
        // ours that is wrong. The cycle state comes with it, which matters just as much: a cursor in
        // the right place with the wrong cycle bit is a TRB the controller will not execute either.
        let (mut disk_hub_cur, mut disk_hub_pcs) = match disk.as_ref() {
            Some(d) => match ep0_hw_dequeue(&dma, d.hub_dev as usize, ctx_size, EP0_RING_BYTES) {
                Some((off, cyc)) => (off, cyc),
                None => (d.hub_off, 1u32),
            },
            None => (0usize, 1u32),
        };
        // One-shot latches so the mode is stated once each way, not on every pass.
        let mut poll_noted = false;
        let mut irq_noted = false;
        // Set only when a wait actually ended in a delivered event.
        let mut irq_seen = false;
        // PROOF that interrupts are not delivering this machine's HID input, and therefore that the
        // input latency floor has to be polled for. Set when a report is harvested on a pass that no
        // interrupt woke - i.e. we slept the full deadline and the keystroke was sitting there. That
        // is an OBSERVATION, not an inference: had the interrupt delivered it, the wait would have
        // returned early carrying the vector.
        //
        // Why it is needed at all: the deadline below dropped to `HUB_POLL_MS` (500 ms) for an idle
        // bound HID on the strength of "with interrupts genuinely arriving, a report WAKES us". On a
        // machine where they do not arrive, that assumption costs half a second per keystroke - the
        // T630 booted single-core types at 2 Hz with `0 MSI` in its own heartbeat. The file's older
        // rule was "A BOUND HID means the short deadline, full stop - interrupts or not", which is
        // correct but pays ~100 wakes/sec everywhere. This keeps the fast floor where it is EARNED
        // and the slow one where interrupts are doing the job, and decides by measurement.
        //
        // The proof is `HID_UNWOKEN` reports in a row, each found after sleeping the whole slow deadline. Until
        // 2026-12-27 it was one report found on any pass an interrupt had not begun, and a pass begun by a MESSAGE
        // can find a report whose interrupt is a moment behind it: with a USB WiFi dongle's traffic arriving, the
        // VisionFive took to polling within half a second of its interrupt working (backlog/not_required/100).
        const HID_UNWOKEN: u8 = 2;
        let mut hid_unwoken = 0u8;
        let mut hid_needs_poll = false;
        let mut hid_poll_noted = false;
        // How THIS pass began: by an interrupt, or by sleeping out the slow deadline. (Neither: a message, or
        // a short deadline.) Declared out here because the harvest is far below the wait.
        let mut irq_this_pass = false;
        let mut slept_out = false;
        let mut int_idx = [0usize; MAX_HID];
        let mut int_cycle = [1u32; MAX_HID];
        let mut need_queue = [true; MAX_HID];
        // Per-device producer cursor into its parent HUB's EP0 ring, for the throttled downstream-port
        // GET_STATUS that detects a device unplugged behind a hub. Seeded past the enumeration TRBs
        // (hub_off); pcs starts at 1 (enumeration never wrapped the ring). Unused for root devices.
        let mut hub_cur = [0usize; MAX_HID];
        let mut hub_pcs = [1u32; MAX_HID];
        for d in 0..ndev {
            // Same rule as the disk's cursor above: the controller's TR Dequeue Pointer if it will
            // give one, our recorded `hub_off` only as a fallback. This is the HID half of the same
            // bug - the probes that stopped being answered are these.
            //
            // WHAT THE BOARD SAID WHEN THIS WAS INSTRUMENTED: `recorded 0x3a0, hardware 0`. The two
            // disagree by most of a ring, every pass, and the reason is `Address Device` - it RESETS
            // the endpoint's dequeue pointer to the ring base. So after each re-enumeration the
            // controller genuinely restarts at zero while the offset carried over from the previous
            // pass points a kilobyte ahead of it, and every probe written there waits behind a pass of
            // stale TRBs whose cycle bit no longer matches. That is what "posted behind the dequeue"
            // meant, and the number was in the endpoint context the whole time.
            match ep0_hw_dequeue(&dma, devs[d].hub_dev as usize, ctx_size, EP0_RING_BYTES) {
                Some((off, cyc)) => {
                    hub_cur[d] = off;
                    hub_pcs[d] = cyc;
                }
                None => hub_cur[d] = devs[d].hub_off,
            }
        }
        // Two HIDs behind the SAME hub (a keyboard AND a mouse on one back-port hub) share that hub's
        // ONE EP0 control ring, so their downstream GET_STATUS polls MUST advance ONE monotonic cursor -
        // not a per-device cursor each. The controller has a single dequeue pointer per ring; two
        // independent cursors desync it, and the second device's polls never complete -> None (the mouse
        // "port 4 status probe -> None" spam). cursor_owner[d] = the first device on d's hub; devices on
        // the same hub share its cursor, seeded to the FURTHEST enumeration point (the last device to
        // enumerate on that shared ring advanced it most). Root devices (hub_slot == 0) own their own.
        let mut cursor_owner = [0usize; MAX_HID];
        for d in 0..ndev {
            cursor_owner[d] = d;
            for e in 0..d {
                if devs[d].hub_slot != 0 && devs[e].hub_slot == devs[d].hub_slot {
                    cursor_owner[d] = e;
                    if hub_cur[d] > hub_cur[e] {
                        hub_cur[e] = hub_cur[d];
                        hub_pcs[e] = hub_pcs[d];
                    }
                    break;
                }
            }
        }
        // MAKE THE RING COHERENT instead of hoping `hub_off` was recorded.
        //
        // Hardware named this precisely: eight cc 5 failures, every one at `cur=0x30 pcs=1`. The
        // cursor is advanced BEFORE the doorbell, so 0x30 means the TD sat at offset 0 - the ring
        // base - and it was always the FIRST probe after a re-enumeration. Never a wrap (pcs was 1
        // every time), which is what the two numbers were added to decide.
        //
        // A TD at offset 0 is behind the controller's dequeue, because enumeration leaves that
        // pointer wherever it finished. The seeding above exists for exactly this and reads
        // `devs[d].hub_off` - but that field is only written on the paths that record it, and it is
        // still 0 for a device bound another way (the port-4 keyboard here). So the seed was 0, the
        // TD landed behind the dequeue, the controller ran whatever stale TRB it was actually
        // pointing at, and called it a TRB Error. Then the recovery re-enumerated and set the same
        // trap again, every ~27 seconds.
        //
        // Rather than chase every path that should set `hub_off`, STATE the position: point the
        // controller's dequeue at the ring base and start the cursor there, so the two agree by
        // construction rather than by bookkeeping. One command per hub per session, using the same
        // state-driven repair as the recovery path (it reads EP state and stops the endpoint first,
        // because Set TR Dequeue is legal only from Stopped).
        //
        // Commandment III: one truth. The controller's dequeue pointer is the truth about where the
        // ring is; `hub_off` was a second copy of it that could silently disagree.
        for d in 0..ndev {
            if devs[d].hub_slot == 0 || cursor_owner[d] != d {
                continue;
            }
            let hd = devs[d].hub_dev as usize;
            // CLEAR the ring before re-pointing the dequeue at its base.
            //
            // Re-pointing alone made it worse, and the counter said so at once: probes fell to
            // 15/219 with 36 late answers, from 102/102. Enumeration leaves its own TRBs all over
            // this ring with the cycle bit hardcoded to 1, and the probe also produces with pcs=1 -
            // so after the controller finishes our 3-TRB TD at the base it walks straight into
            // enumeration's leftovers, which still look VALID to it, and executes them. The probe's
            // answer then arrives late or not at all, which is exactly the 36.
            //
            // A ring of zeroes has cycle 0 in every TRB, so with pcs=1 the controller stops at the
            // first TRB past our TD, which is what "the ring is empty" is supposed to mean. Writing
            // the dequeue pointer says where to start; only clearing says where to STOP.
            //
            // Once per hub per session, and bounded by the ring size (§26.6).
            for off in (0..0x1000).step_by(4) {
                dma.slices.write32(ep0_tr_off(hd) + off, 0);
            }
            if reset_endpoint(
                &ctx, &dma, &mmio, dboff, ir0, devs[d].hub_slot, 1,
                ep0_tr_off(hd), device_ctx_off(hd), ctx_size,
                &mut ev_idx, &mut ev_cycle, &mut cmd_idx,
            ) {
                hub_cur[d] = 0;
                hub_pcs[d] = 1;
            }
            // On failure the seeded `hub_off` value stands - no worse than before, and the probe
            // failure path still repairs. Never silently assume the re-point happened (§26.7).
        }
        // THE HUBS NOBODY ELSE WATCHES (`KeptHub`). A hub with a HID behind it is probed by the HID-driven
        // scan, and the disk's hub by the disk scan when no HID is bound; each keeps its own cursor on that
        // hub's one EP0 ring, so a second scanner there would desync it. The disk's hub is left out here too, which
        // leaves one case no scan covers (`backlog/78`): the disk's hub while a HID is bound elsewhere. A hub with only
        // the WiFi dongle behind it IS watched here (Wyse, 2026-12-29: it was not, so an unplug read as a dongle that
        // stopped answering, and plugging it back into that socket was not seen). Every
        // OTHER kept hub is watched below, from a ring made coherent here exactly
        // as the HID hubs' rings are above: cleared, its dequeue re-pointed at the base, its cursor at 0.
        let mut watch = [false; MAX_HUBS];
        let mut kh_cur = [0usize; MAX_HUBS];
        let mut kh_pcs = [1u32; MAX_HUBS];
        // Each watched hub's OWN confirmation state, by hub and port. The shared `hub_seen` and
        // `hub_tried` are kept by port NUMBER alone, so on the Wyse layout - the keyboard on port 1 of
        // one hub, the stick on port 1 of another - the disk scan's every unanswered probe of its port 1
        // reset the keyboard's count too, and the arrival read "connected (1/2)" for ever (QEMU,
        // 2026-10-20). These are re-made every pass, where theirs persist: a pass re-makes the hubs, so there
        // is nothing to carry.
        let mut kh_seen = [[0u8; 64]; MAX_HUBS];
        let mut kh_tried = [0u64; MAX_HUBS];
        for h in 0..nhubs {
            let hs = hubs[h].slot;
            let by_hid = devs[..ndev].iter().any(|d| d.hub_slot == hs);
            let by_disk = disk.as_ref().is_some_and(|dk| dk.hub_slot == hs);
            if hs == 0 || by_hid || by_disk { continue; }
            let hd = hubs[h].dev;
            for off in (0..0x1000).step_by(4) {
                dma.slices.write32(ep0_tr_off(hd) + off, 0);
            }
            if reset_endpoint(
                &ctx, &dma, &mmio, dboff, ir0, hs, 1,
                ep0_tr_off(hd), device_ctx_off(hd), ctx_size,
                &mut ev_idx, &mut ev_cycle, &mut cmd_idx,
            ) {
                watch[h] = true;
            } else {
                // Not watched, and said: a hub nobody asks is the bug this record exists to end.
                ctx.log_fmt(format_args!(
                    "xhci: the hub on slot {} could not be readied for watching - a device plugged in behind it will not be seen until a root port changes",
                    hs));
            }
        }
        let mut last_hub_poll = wait::Since::now(&ctx);
        // LIVENESS HEARTBEAT. The driver must be able to say "I am still running".
        //
        // On hardware this driver went completely silent for two minutes - keyboard dead, hot-plug
        // ignored - and every detector reported healthy, because they all count FAILING probes and a
        // loop that has STOPPED produces no failures to count. The wedge repair added earlier today
        // could not fire for the same reason. "The loop stopped" was undetectable by construction.
        //
        // A heartbeat is the one signal that distinguishes "nothing to report" from "no longer
        // reporting". Rate-limited to once a minute so it cannot become the log noise the per-probe
        // diagnostic became (that one was 4% of a session and sat on the same loop that polls the
        // keyboard); over an overnight soak this is a few hundred lines and worth every one.
        //
        // It carries the pass count deliberately: a heartbeat whose counter has not moved says the
        // loop is being ENTERED but not progressing, which is a different fault from silence.
        //
        // Its state is declared ABOVE `'reenum` (with `topo` and `disk_absent_seen`, hoisted for this
        // same reason): declared here it was re-initialised by every re-enumeration, so under chaos -
        // which re-enumerates far more often than once a minute - the timer never reached its
        // interval and the heartbeat NEVER FIRED. 239,794 log lines with zero beats. A liveness
        // signal that a busy system resets is not a liveness signal, and it is the sixth time this
        // session that a mechanism sat behind a condition that could not occur when it was needed.
        let mut hub_probe_logged = false; // log the first downstream-status probe per session (diagnostic)
        // A FAILED status transfer (bad completion code) reports once per session, not once per
        // probe: a halted EP0 fails every probe, and the report must not become the flood.
        let mut hub_cc_logged = false;
        let mut hub_none_logged = [false; MAX_HID]; // an inconclusive None logs at most ONCE per device (no spam)
        let mut kb_last = [[0u8; 6]; MAX_HID];
        // Auto-repeat delays calibrated to THIS machine's TSC rate (0 under QEMU -> ~2 GHz fallback),
        // so the repeat feels the same on any CPU instead of assuming ~2 GHz (the Goldmont+ Wyse ran
        // the old hardcoded delays too fast - one keypress became `qqqqq`).
        let rep_ticks = wait::ticks_per_10ms(&ctx);
        let mut kb_rep = [
            godspeed_usb::hid::KeyRepeat::new_calibrated(rep_ticks),
            godspeed_usb::hid::KeyRepeat::new_calibrated(rep_ticks),
        ];
        let mut kb_caps = [false; MAX_HID]; // Caps Lock latch per keyboard (host-tracked toggle)
        let mut mouse = [
            godspeed_usb::hid::MouseTracker::new(),
            godspeed_usb::hid::MouseTracker::new(),
        ];
        // Snapshot every connected root-hub port at poll start: the bound HID
        // devices, plus any non-HID device (e.g. a thumbdrive). A genuinely NEW
        // connection - a port NOT in this set becoming connected - triggers a
        // re-enumeration, so a keyboard added while the mouse stays plugged is
        // noticed. Without this the poll loop only ever reacts to disconnects, so a
        // second device added later would stay invisible until everything is
        // unplugged. Ports already present (including a device that failed to
        // enumerate) never re-trigger: `present` is recomputed each pass and
        // includes them. A port whose device leaves has its bit cleared below, so
        // re-plugging into the same port counts as new.
        let mut present = 0u32;
        for p in 1..=max_ports {
            if mmio.read32(op + OP_PORTSC_BASE + (p as usize - 1) * 0x10) & PORT_CCS != 0 {
                present |= 1 << p;
            }
        }
        // The mailbox for completions one consumer dequeues on another's behalf (`EvMail`). Cleared at the
        // top of every pass, EXCEPT the disk's entry: a gather write in flight (`msc`, OVERLAP) finishes
        // while nothing waits for it, and its completion is collected on a later pass. Re-made each pass,
        // as it was, it threw that completion away and the write was waited out for 30 s (QEMU, RISC-V,
        // 2026-10-21).
        let mut eaten = EvMail::new();
        'poll: loop {
            // THE PASS COUNTER, first statement of the pass and ahead of every exit from it.
            //
            // ONE counter, shared with the `alive` line below, and that is the second bug found
            // here: this was declared fresh, which SHADOWED the existing `passes` and left both its
            // increment and mine landing on the same variable - so every finished pass counted
            // twice and the first rates I read off this instrument were inflated by up to 2x. An
            // instrument that measures itself wrong is worse than none, and the compiler caught it
            // only because the shadowed original then had no readers left.
            //
            // Counted here and REPORTED on a wall clock, so the report happens whether or not any
            // given pass reaches the bottom. See `PASS_REPORT_MS` for why that is the whole design:
            // the two instruments this replaces both live below six early exits.
            passes += 1;
            let since = last_pass_report.elapsed_ticks(&ctx);
            if since > ms_ticks(&ctx, PASS_REPORT_MS) {
                last_pass_report = wait::Since::now(&ctx);
                // Rates, not raw totals, and the elapsed time is MEASURED rather than assumed to be
                // PASS_REPORT_MS: the check fires on the first pass after the interval, which on a
                // driver that blocks can be far later than the interval itself. Reporting the
                // nominal period would quietly turn a 40-second gap into a 2-second one and hide the
                // very thing this exists to find.
                // Converted ONCE, here at the report, rather than carrying a unit around: the
                // per-10ms figure is what the kernel measured at boot, so this is the same clock the
                // deadlines above use and cannot disagree with them.
                let per_10ms = wait::ticks_per_10ms(&ctx);
                let ms = if per_10ms == 0 { 0 } else { since * 10 / per_10ms }.max(1);
                ctx.log_fmt(format_args!(
                    "xhci: [pass] {} passes and {} re-enums in {} ms ({} passes/s)",
                    passes - passes_at_report,
                    reenums - reenums_at_report,
                    ms,
                    (passes - passes_at_report) * 1000 / ms,
                ));
                passes_at_report = passes;
                reenums_at_report = reenums;
            }

            // Observe every root port FIRST, before anything in this pass can break out of the loop.
            //
            // The first placement was near the end, after four `break 'poll` sites, so a pass that
            // exited early never recorded anything - and the model stayed silent. Observation belongs
            // at the top for the same reason it is not gated on binding: it must happen on every
            // pass, unconditionally, or the model is describing the passes that finished rather than
            // the machine.
            for rp in 1..=max_ports {
                let c = mmio.read32(op + OP_PORTSC_BASE + (rp as usize - 1) * 0x10) & PORT_CCS != 0;
                topo.note(&ctx, 0, rp, Some(c));
                socks.seen(&ctx, rp, 0, Some(c));
            }
            // (Re-)arm each device's interrupt ring as needed, BEFORE blocking - so a fresh
            // HID report can post a transfer event (→ MSI-X) that wakes us.
            for d in 0..ndev {
                if !need_queue[d] {
                    continue;
                }
                let dev = devs[d].idx;
                let report_phys = dma.slices.phys_at(report_off(dev));
                let link = int_tr_off(dev) + 15 * 16;
                let t = int_tr_off(dev) + int_idx[d] * 16;
                dma.slices.write32(t, report_phys as u32);
                dma.slices.write32(t + 4, (report_phys >> 32) as u32);
                dma.slices.write32(t + 8, 8);
                dma.slices.write32(t + 12, int_cycle[d] | (1 << 5) | (TRB_NORMAL << 10));
                int_idx[d] += 1;
                if int_idx[d] == 15 {
                    dma.slices.write32(link + 12, (TRB_LINK << 10) | (1 << 1) | int_cycle[d]);
                    int_idx[d] = 0;
                    int_cycle[d] ^= 1;
                }
                mmio.write32(dboff + devs[d].slot as usize * 4, devs[d].dci);
                need_queue[d] = false;
            }

            // INTERRUPT-DRIVEN (§12, docs/power.md). Block until the controller's next MSI-X (a
            // device event, e.g. a keypress) or a deadline, instead of busy-yielding, so the core
            // can `hlt` between events and drops to ~0% CPU at rest. The wake is now LOCAL: the
            // xHCI MSI goes to this driver's OWN core (the kernel aims it there at spawn), so a
            // keypress wakes this core directly out of idle rather than paging a halted AP across
            // cores - the destination/placement drift that made the earlier attempt lag
            // (docs/power.md §11). A held key emits no new USB reports, so while one is armed we
            // wake briskly (one 10 ms tick, `base`) to synthesise typematic auto-repeat below; when idle we sleep
            // ~250 ms as the hot-plug watchdog. Never 0: the kernel's recv_timeout(0) blocks FOREVER, which is
            // why `Irq::wait` never asks for it.
            // In MILLISECONDS: one 10 ms tick, which is what `rep_ticks.max(1)` (ticks per 10 ms) was
            // in counter ticks - `Irq::wait` converts it back to exactly that, and never to 0.
            let base: u64 = 10;
            // HID slots whose transfer events something else consumed this pass. BOTH the block
            // server below and the hub status checks further down can swallow a keyboard completion,
            // and either one owes the endpoint a re-arm - so the set spans them. Per pass, but the disk's
            // entry is kept (above).
            eaten.keep_only(disk.as_ref().map(|d| d.slot));
            eaten.follow_radio(radio.as_ref().filter(|r| r.in_dci != 0).map(|r| (r.slot, r.in_dci)));
            if disk_lost_carry {
                if let Some(d) = disk.as_mut() {
                    d.mark_lost();
                    disk_lost_carry = false;
                }
            }
            // Set by the hub scan when the disk's own port reports DISCONNECTED. Acted on AFTER the
            // scan rather than inside it, so the scan's borrow of `disk` and the clearing of it do
            // not overlap.
            let mut disk_gone = false;
            // How long to wait before looking at the event ring ourselves.
            //
            // Where the controller's MSI reaches us, `Irq::wait` returns EARLY on the interrupt
            // and this is only a lost-wake safety net, so 250 ms costs nothing. When this was written
            // nothing programmed the Pi 4 VL805's MSI, so this timeout WAS the polling interval - and
            // 250 ms per keystroke is a quarter-second of lag on every character typed. (Note
            // 2026-10-09: the VL805's MSI is enabled now, by `enable_msi` in arch/aarch64/pcie.rs;
            // the dead `false` stub beside it was deleted 2026-10-10, backlog/fixed/80 K20.)
            //
            // Rather than shorten it everywhere, which would burn ~100 wakeups/second on boards that
            // are already interrupt-driven and undo the power work, it ADAPTS: if several waits in a
            // row have timed out while a HID is bound, nothing is waking us and we must wake
            // ourselves. A single real wake-up restores the long interval.
            //
            // This is a workaround and is labelled as one. The fix was MSI, which the Pi 4 has since
            // gained (see the note above); the paragraphs below supersede this rule.
            // A BOUND HID means the short deadline, full stop - interrupts or not.
            //
            // This used to require `quiet_waits >= 4`, i.e. "only poll fast once we have proven
            // nothing is waking us". On the Pi 4 that produced the worst of both worlds: MSI wakes
            // arrived often enough to keep `quiet_waits` at 0, so the fallback never engaged, while
            // keyboard completions evidently did NOT each raise one - so every keystroke waited out
            // the 250 ms idle deadline. Typing was slower WITH interrupts working than without, and
            // the "quiet - polling" line never printed to say so.
            //
            // An interrupt that arrives makes `Irq::wait` return early regardless, so the short
            // deadline costs nothing where MSI is reliable and rescues latency where it is not. The
            // 250 ms deadline is now only for a controller with NO input device bound, where there is
            // nothing whose latency a human can feel.
            let polling = ndev > 0;
            // Say WHICH mode this driver is in, once each way. Otherwise "interrupts are enabled" is
            // a claim about configuration, not about behaviour - and the two differ exactly when the
            // MSI is programmed but never actually delivered, which is the failure this whole change
            // could plausibly have. The fallback works either way, so without a line here a silent
            // regression to polling is invisible.
            if polling && !poll_noted {
                // NOT necessarily a fault. With no USB activity there is nothing to interrupt
                // about, so an idle machine reaches this legitimately - the first wording called
                // that "MSI not reaching us" and made normal idle read as a broken feature.
                // What matters is whether the interrupt line ever worked, which the companion
                // message states from an observed delivery.
                ctx.log("xhci: HID bound - waking on interrupts, hub watchdog at 500ms");
                poll_noted = true;
            }
            // Announced only from an OBSERVED delivery (`irq_seen`), never from the initial state.
            // The first version tested `quiet_waits == 0`, which is true before anything has happened
            // at all - so it declared interrupt mode on the first pass of a driver that had never
            // received an interrupt, and the later fallback line read as "MSI worked then stopped".
            // It had never started. A diagnostic that reports an ASSUMPTION as an observation is
            // worse than none: it cost a whole debugging round pointed at the wrong mechanism.
            if hid_needs_poll && !hid_poll_noted {
                // Not a warning: the driver has RECOVERED the latency, and says so with the reason.
                // Without this line a machine at the fast floor and a machine at the slow one look
                // identical in the log, which is how the 500 ms floor survived being shipped.
                ctx.log("xhci: HID reports arrive with no interrupt - polling input at the 10ms tick (interrupts are not covering this controller's HID)");
                hid_poll_noted = true;
            }
            if irq_seen && !irq_noted {
                ctx.log("xhci: waking on interrupts (MSI) - not polling");
                irq_noted = true;
            }
            // ONE tick while a HID is bound. No `any_held` doubling, and no sub-tick pretence.
            //
            // Two errors were here at once, and hardware exposed both. The `any_held` branch asked for
            // `base * 2` (20 ms) and was tested FIRST - and `armed()` is true from key-down until the
            // release report - so the SLOWEST branch was selected exactly while the user was typing.
            //
            // And `base / 4` (2.5 ms) never existed: `scheduler::cycles_to_ticks` floors to whole
            // 10 ms BSP ticks and clamps to >= 1, so it was byte-identical to `base`. Commit 464d8fed
            // changed nothing, and its log line advertised a 2.5 ms floor the kernel cannot deliver.
            // A constant is only as fine-grained as the clock that implements it - tuning below the
            // quantum is tuning nothing.
            //
            // So: one tick, always, whenever a HID is bound. That halves the worst case while typing
            // and removes the held/not-held alternation, which is the IRREGULAR part and therefore the
            // part that reads as stutter rather than lag. Auto-repeat is over-served either way - its
            // interval is ~50 ms and `kb_rep.poll()` runs every pass.
            //
            // The 10 ms floor itself is the kernel's tick granularity, not a constant here; going
            // below it needs a sub-tick timed wake or a genuinely core-local interrupt (the aarch64
            // GIC currently targets every SPI at core 0 while this service is pinned to core 2).
            // Fast ONLY while a key is actually held. At rest, the hub-poll cadence.
            //
            // The 10 ms pace existed to catch HID reports that interrupts were not delivering - and
            // they were not, because the interrupter was never acked (EHB, fixed this commit's
            // parent). With interrupts genuinely arriving (218 MSI in the first 61 s on hardware),
            // a report WAKES us; nothing has to be caught by polling.
            //
            // Three things still need a timed wake, which is why this is not simply removed:
            //   - auto-repeat is SYNTHESISED locally, so a held key produces no further USB traffic
            //     and no interrupt can drive the repeat;
            //   - root-port hot-plug is read from PORTSC rather than from Port Status Change Events;
            //   - hub downstream status is polled every HUB_POLL_MS.
            // Only the first needs to be fast, and only while a key is down.
            //
            // So: `base` (one tick) while any keyboard has a repeat armed, `HUB_POLL_MS` otherwise
            // while a HID is bound, and `base * 25` (250 ms) with none. At rest with a HID that is ~2 passes/sec instead of ~85, which is where the service's ~23% CPU
            // goes. Moving the other two onto events would let the timed wake go entirely.
            let repeat_armed = (0..ndev).any(|d| !devs[d].is_mouse && kb_rep[d].armed());
            // Which branch was actually taken, counted - because the observed pace (36 passes/sec,
            // ~28 ms per wait) matches NEITHER the 10 ms repeat branch (100/sec) nor the 500 ms idle
            // branch (2/sec), and only 5.6 wakes/sec come from messages. Reading the code cannot say
            // which; counting can.
            // Counted from the deadline ACTUALLY TAKEN, not from `repeat_armed` alone. Splitting on
            // `repeat_armed` was right while it was the only fast branch; with the polling floor added
            // it charged ~92 wakes/sec to "idle", and the T630 log read `5690 idle` for a driver
            // running flat out at the tick. An instrument that reports the wrong mode is how a 500 ms
            // input floor went unnoticed in the first place - it does not get to happen twice.
            let wake_fast = repeat_armed || (polling && hid_needs_poll);
            if wake_fast { fast_waits = fast_waits.saturating_add(1); }
            else { idle_waits = idle_waits.saturating_add(1); }
            //
            // `hid_needs_poll` is the third branch, and it is the one that makes this correct on a
            // machine whose interrupts never arrive. The two above it are both right ONLY while the
            // controller is actually raising MSIs for HID completions: `repeat_armed` covers a held
            // key (which emits no new USB traffic, so no interrupt can drive the repeat), and the
            // idle branch assumes a keystroke will wake us early. Where that assumption is false the
            // idle branch IS the keystroke path, and 500 ms of it is the lag a user reports as "the
            // typing went slow after I moved the keyboard to the xHCI port".
            //
            // So it is not assumed either way. The driver watches whether reports turn up after a slow
            // deadline slept to its end, and if they do it stops relying on interrupts for input
            // from then on. Interrupt-driven boards never set it and keep the 2-wakes/sec idle that
            // the power work bought; boards where MSI is silent - or is delivered but not for HID -
            // pay two slow keystrokes, once, and are at the tick floor forever after.
            let deadline_ms = if wake_fast {
                base
            } else if polling {
                HUB_POLL_MS
            } else {
                base.saturating_mul(25)
            };
            // Held writes are written once nothing joins them for `GATHER_IDLE_MS`, so the wait is no
            // longer than that while any are held.
            let deadline_ms = if disk.as_ref().is_some_and(|d| d.gathered() > 0) {
                deadline_ms.min(msc::GATHER_IDLE_MS)
            } else {
                deadline_ms
            };
            // This is the driver's idle point, and therefore where block requests are answered.
            // Both the timed wait and the drain below used to DISCARD whatever arrived, which was
            // right when every message was an interrupt wakeup carrying no information. A block
            // request is not that: it carries a reply cap, and dropping it would hang the caller
            // forever on a disk that was working. `serve_if_block` tells them apart by that cap.
            // Close out the PREVIOUS pass's work before waiting again - this is the whole body,
            // wait excluded, which is the quantity `observe` charges us for and the one number this
            // investigation never had.
            if work_t0 != 0 {
                let now = wait::ticks(&ctx);
                work_cycles = work_cycles.wrapping_add(now.wrapping_sub(work_t0));
                // Whatever is left after the ack: the PORTSC sweep and the hub scan, which is where
                // the probe spin lives and therefore the first place to look for the 4.7 ms.
                seg_hub = seg_hub.wrapping_add(now.wrapping_sub(seg_mark));
            }
            let woke = irq.wait(&ctx, Budget::ms(deadline_ms));
            work_t0 = wait::ticks(&ctx);
            // Delivered event = something is waking us. Timeout = it is not.
            // An IRQ notification is a ONE-BYTE payload equal to the vector; a block request is not -
            // `Irq::wait` makes that test and says which (`Woke`).
            //
            // `irq_seen` used to be set by ANY message, and this service receives block requests from
            // `block-driver` on the same endpoint - so with a disk attached it was set by disk I/O and
            // the "waking on interrupts (MSI)" line proved only that something had arrived. I read
            // that line off a hardware log and told the user interrupts were working. It was never
            // evidence. Now it means what it says.
            let is_irq = matches!(woke, Woke::Interrupt);
            if is_irq { msi_count = msi_count.saturating_add(1); }
            // Assigned, not or-ed: this is a property of the pass, and it must CLEAR on a timeout.
            irq_this_pass = is_irq;
            slept_out = matches!(woke, Woke::Timeout) && deadline_ms >= HUB_POLL_MS;
            // Woken by a message that is NOT an interrupt - i.e. a block request, or anything else
            // addressed to this endpoint. Counted because the arithmetic says something is: the idle
            // deadline is HUB_POLL_MS (2 wakes/sec) and MSI runs ~5/sec, yet the loop turns ~39
            // times/sec. Roughly 32 wakes/sec are unaccounted for, and at ~3.6 ms of work each that
            // IS the service's remaining CPU. Guessing which sender it is has been the expensive move
            // this week; this makes the log say it.
            if let Woke::Request(m) = &woke {
                msg_count = msg_count.saturating_add(1);
                // Say WHAT it is, once. Either something really is sending ~32 messages/sec, or
                // `is_irq` is wrong and these ARE interrupts miscounted - the kernel's
                // notification carries the IRQ number, and if that is not `msi_vector` the test
                // above silently fails (it once was: a hard-coded 0x28 against a pool vector). One line settles which, and a wrong diagnostic that
                // ends an investigation is worse than none (see the "waking on interrupts" line
                // that cost this session a day).
                if msg_count == 1 {
                    let p = m.payload_bytes();
                    ctx.log_fmt(format_args!(
                        "xhci: [wake] first non-IRQ message: len={} first={:#04x}",
                        p.len(), p.first().copied().unwrap_or(0)));
                }
            }
            if is_irq { irq_seen = true; }
            if let Woke::Request(m) = woke {
                // The radio's requests first (U2a): they carry their own op range, and anything else is
                // the block server's to judge.
                let hc = radio::Hc { dma: &dma, mmio: &mmio, dboff, ir0, ctx_size };
                let from = gs::ipc::Request::of(&ctx, m);
                match if socks.request(&ctx, &from) { radio::Served::Done } else {
                    radio::serve(&ctx, &hc, radio.as_mut(), &from, &mut refused_said, &mut ev_idx, &mut ev_cycle, &mut cmd_idx, &mut eaten, disk.is_some())
                } {
                    radio::Served::Reenumerate => {
                        // Contained to its port, not a re-scan (`contain_radio`).
                        contain_radio(&ctx, &dma, &mmio, op, dboff, ir0, &mut radio, &mut hub_tried, &mut socks,
                                      &mut ev_idx, &mut ev_cycle, &mut cmd_idx);
                        radio_was_bound = Some(None);
                        radio_absent_seen = 0;
                    }
                    radio::Served::Done => {}
                    radio::Served::NotOurs => {
                        if !serve_if_block(&ctx, &dma, &mmio, dboff, ir0, &mut disk, &from, &mut ev_idx, &mut ev_cycle, &mut eaten, &mut no_cap_drops, &mut no_disk_said) {
                            ctx.log("xhci: the USB disk stopped answering - dropping it and re-scanning (unplugged?)");
                            notify(&ctx, "storage disconnected (xhci)");
                            disk_lost_carry |= msc::note_drop(&ctx, &disk);
                            disk = None;
                            continue 'reenum;
                        }
                    }
                }
            }
            // Drain any further queued interrupt-event IPCs (an MSI-X mid-processing must not pile up).
            // BOUNDED, for the same reason the event drain is.
            //
            // "Drain until the queue is empty" is not a bound when a peer can refill it as fast as we
            // empty it. With the stick unplugged, `fs` retries block reads continuously; each retry
            // is a message, so this loop never returned and the KEYBOARD was never polled again. On
            // the Pi 4 that presented as typing working for a while after an unplug and then dying,
            // with the driver still visibly alive and answering.
            //
            // 64 messages per pass is far more than a settled system produces and still leaves the
            // input poll below its own latency budget. Anything left over is served next pass -
            // nothing is dropped, the service just stops starving one client to feed another.
            let mut disk_alive = true;
            // FOUR per pass, not 64.
            //
            // 64 was chosen to stop a retrying `fs` starving the input poll, and it did - but it is
            // still 64 BOT commands, each three awaited transfers, before the keyboard is looked at
            // again. That is invisible while the disk is idle and very visible during file I/O,
            // which is exactly where the user found it: typing stayed responsive through unplugs and
            // replugs, then went laggy during a `read`.
            //
            // The input poll and the block server share one loop, so the queue bound IS the input
            // latency bound. Four keeps a read's worth of work moving while capping the gap between
            // keyboard polls at a few commands rather than dozens. Throughput costs a pass; latency
            // is what a human notices.
            // ONE block request per pass.
            //
            // Not another tuning step - this is the split's GUARANTEE reached by serialisation
            // instead of preemption. The input drain runs immediately after this block, so a budget
            // of one means the gap between keystroke polls is bounded by a SINGLE BOT command rather
            // than by however many `fs` had queued. The in-kernel driver got that bound from the timer
            // interrupt; here it comes from refusing to batch.
            //
            // Throughput cost is real and accepted: a multi-sector read now takes one pass per
            // sector. Latency is what a human notices, throughput is what a progress bar notices, and
            // only one of those has been complaining.
            //
            // This is the INTERIM of docs/xhci-split.md, not its conclusion. The full fix delivers
            // reports from inside the disk wait, where they are currently seen and discarded - that
            // removes the coupling rather than bounding it, and needs the poll-loop state gathered
            // into one struct first.
            let mut served = 0u32;
            while served < 1 {
                let Some(w) = irq.take(&ctx) else { break };
                served += 1;
                // An interrupt that arrived during the pass: counted, as the wait counts one. It used to
                // reach the block server as a capless message and be dropped there as one.
                let m = match w {
                    Woke::Request(m) => m,
                    _ => {
                        msi_count = msi_count.saturating_add(1);
                        irq_seen = true;
                        continue;
                    }
                };
                let hc = radio::Hc { dma: &dma, mmio: &mmio, dboff, ir0, ctx_size };
                let from = gs::ipc::Request::of(&ctx, m);
                match if socks.request(&ctx, &from) { radio::Served::Done } else {
                    radio::serve(&ctx, &hc, radio.as_mut(), &from, &mut refused_said, &mut ev_idx, &mut ev_cycle, &mut cmd_idx, &mut eaten, disk.is_some())
                } {
                    radio::Served::Reenumerate => {
                        // Contained to its port, not a re-scan (`contain_radio`).
                        contain_radio(&ctx, &dma, &mmio, op, dboff, ir0, &mut radio, &mut hub_tried, &mut socks,
                                      &mut ev_idx, &mut ev_cycle, &mut cmd_idx);
                        radio_was_bound = Some(None);
                        radio_absent_seen = 0;
                    }
                    radio::Served::Done => {}
                    radio::Served::NotOurs => {
                        disk_alive &= serve_if_block(&ctx, &dma, &mmio, dboff, ir0, &mut disk, &from, &mut ev_idx, &mut ev_cycle, &mut eaten, &mut no_cap_drops, &mut no_disk_said);
                    }
                }
            }
            // A switch asked for (`sockets`): the pass that starts now acts on it.
            if socks.pending() {
                if disk.as_ref().is_some_and(|d| socks.leaving(d.port, d.hub_port)) {
                    disk_lost_carry |= msc::note_drop(&ctx, &disk);
                    disk = None;
                }
                announce = true;
                break 'poll;
            }
            socks.report(&ctx);
            msc::flush_gather_if_idle(&ctx, &dma, &mmio, dboff, ir0, &mut disk, &mut ev_idx, &mut ev_cycle, &mut eaten);
            if !disk_alive {
                ctx.log("xhci: the USB disk stopped answering - dropping it and re-scanning (unplugged?)");
                disk_lost_carry |= msc::note_drop(&ctx, &disk);
                disk = None;
                continue 'reenum;
            }
            // Ack the interrupter (clear IP, keep IE) BEFORE draining the ring, so an event
            // arriving mid-drain re-sets IP and re-arms a fresh MSI-X (no missed events).
            mmio.write32(ir0 + 0x00, IMAN_IE | IMAN_IP);
            // On a board whose interrupt is a WIRE (the VisionFive) the kernel switched the line off when it delivered;
            // the cause is cleared above, so open it. Every pass, not only one an interrupt woke: a notice taken by a
            // disk transfer's own wait would otherwise leave it off. Nothing to do for a message-signalled one.
            irq.rearm(&ctx);

            // Drain ALL pending events. Transfer events → decode HID; other events (port
            // status change, etc.) are dequeued and ignored (hot-plug is handled by the
            // PORTSC checks below). next_event advances ERDP, which clears EHB.
            // BOUNDED. The drain exits when the ring runs dry, which is the common case - but a
            // device posting events as fast as we retire them never lets it run dry, and then this
            // loop never returns. The keyboard stops being polled, block requests stop being served,
            // and the service is alive but useless.
            //
            // Third occurrence of this class in this repo (arm A6-1 `net_rx_isr`, the aarch64 timer
            // tick, now here). Every device loop is bounded (§26.6); "it stops when the hardware
            // stops" is not a bound, because the hardware is the thing that might not stop.
            //
            // 4096 is far above any real burst - a full event ring is 256 TRBs - so reaching it means
            // a storm, not a busy moment. The next pass drains the rest; nothing is lost.
            let seg_a = wait::ticks(&ctx);          // block serving + HID re-arm, before the drain
            seg_serve = seg_serve.wrapping_add(seg_a.wrapping_sub(work_t0));
            if let Some(r) = radio.as_mut() {
                radio::filed(&ctx, r, &mut eaten);
            }
            let mut drained = 0u32;
            loop {
                drained += 1;
                if drained > 4096 {
                    ctx.log("xhci: event drain hit its bound - the controller is posting faster than we retire (storm?)");
                    break;
                }
                match next_event_at(&dma, &mmio, ir0, &mut ev_idx, &mut ev_cycle, 1) {
                    Some((TRB_TRANSFER_EVENT, cc, slot_id, ptr, ep, res)) => {
                        if let Some(r) = radio.as_mut().filter(|r| r.slot == slot_id) {
                            // The WiFi dongle's armed bulk IN completing (U2b). An EP0 completion here
                            // is a late answer to a control transfer already given up on: dropped.
                            if ep == r.in_dci && r.in_dci != 0 {
                                radio::bulk_done(&ctx, r, cc, res);
                            }
                        } else if let Some(d) = devs[..ndev].iter().position(|h| h.slot == slot_id) {
                            deliver_hid_report(&ctx, &dma, d, &devs, &mut kb_last,
                                               &mut kb_rep, &mut kb_caps, &mut mouse);
                            if irq_this_pass { hid_unwoken = 0; }
                            else if slept_out { hid_unwoken = hid_unwoken.saturating_add(1); }
                            if hid_unwoken >= HID_UNWOKEN { hid_needs_poll = true; }
                            need_queue[d] = true;
                        } else if disk.as_ref().is_some_and(|d| d.slot == slot_id) {
                            // The disk's gather write, finished while nothing was waiting for it
                            // (`msc`, OVERLAP). Filed, so `msc::try_finish` or the next wait collects it.
                            eaten.put(slot_id, ep, cc, res, ptr);
                        } else if devs[..ndev].iter().any(|h| h.hub_slot == slot_id) {
                            // A hub's completion, dequeued here with no probe waiting - it arrived
                            // after the probe that asked gave up. FILE IT rather than discard it, so
                            // the next probe for this hub can recognise it as the stale answer to
                            // the previous question and resynchronise instead of queueing a second
                            // TD behind an unretired one.
                            eaten.put(slot_id, ep, cc, res, ptr);
                            // A completion for a HUB, found by the drain - so it arrived with no
                            // probe waiting for it, i.e. AFTER the probe that asked gave up. This is
                            // the answer to a question we already abandoned, and we are about to
                            // throw it away. Count it: it is the whole difference between mechanism
                            // (a) and mechanism (b) above.
                            hub_late = hub_late.wrapping_add(1);
                        }
                    }
                    Some(_) => {} // non-transfer event (port change, command, etc.) - drained
                    None => break,
                }
            }

            let seg_b = wait::ticks(&ctx);
            seg_drain = seg_drain.wrapping_add(seg_b.wrapping_sub(seg_a));
            seg_mark = seg_b;

            // ACK THE INTERRUPTER UNCONDITIONALLY - including when the drain consumed NOTHING.
            //
            // This is why interrupts "did not reliably" fire, and why this driver polls at all.
            //
            // The xHC sets EHB (Event Handler Busy, ERDP bit 3) at the same moment it sets IP and
            // asserts the interrupt, and it will NOT assert again for this interrupter until software
            // clears EHB by writing 1 to that bit. The only ERDP write was inside `next_event`, on the
            // path where a TRB was actually consumed - so a zero-event drain left EHB set forever.
            //
            // And a zero-event drain is the NORMAL case here, not an exotic one: enumeration consumes
            // its events through `run_command`, `control`, `msc::*` and `hub_port_status`, none of
            // which ack the interrupter. The controller asserts during those ~600 ms, nobody clears
            // EHB, and the first poll pass then finds an already-drained ring. From that point the
            // interrupter is wedged until the next full HCRST - exactly "one interrupt, then never
            // again".
            //
            // Linux ends its handler with this same unconditional write, on every path, including the
            // one where it processed no events. IP is cleared BEFORE the drain (above) and EHB AFTER
            // it, which is the required order: ack the assertion, service the ring, then release the
            // handler-busy interlock.
            wr64(&mmio, ir0 + 0x18,
                 dma.event_ring.phys_at(ev_idx * TRB_SIZE) | (1 << 3));

            // Unplug detection. A device DIRECTLY on a root port is gone when its root-port CCS drops
            // (cheap MMIO read, every pass). A device BEHIND a hub changes no root PORTSC when it
            // leaves - its root port is the hub's, and the hub stays put - so it is instead detected by
            // GET_STATUSing the hub's downstream port, throttled (a control transfer, not free). Either
            // way: notify and break to fully re-initialize, re-binding whatever remains next pass.
            // The pass counter USED to be incremented here, at the bottom, and moving it to the top
            // of the loop is not tidying - it is a correction. Six early exits sit between the top
            // and this line, so what was counted here was "passes that finished", reported under a
            // name that reads as "passes". The `alive` line has therefore been under-reporting for
            // the whole investigation, on exactly the machine where passes were suspected of not
            // finishing.
            // TIME the work half of the pass, not just count passes.
            //
            // Every measurement in this investigation has counted EVENTS - wakes, MSI, messages,
            // branches - and none has measured DURATION. That gap is why the two instruments cannot
            // be reconciled: `observe` charges xhci ~15% while it sits in BlockRecv, and the
            // heartbeat says it wakes 2.85 times a second. Both are consistent only if a wake costs
            // ~50 ms, which was then exactly `PROBE_ANSWER_MS` (10 ms today) - the hub probe budget, which this driver
            // SPINS on rather than blocking. If that is where the time goes, the fix is to stop
            // busy-waiting, and no amount of adjusting wake rates would ever have found it.
            if last_beat.passed(&ctx, Budget::ms(HEARTBEAT_MS)) {
                last_beat = wait::Since::now(&ctx);
                // Carries the DEVICE's own elapsed seconds, so the beat can be checked against
                // itself rather than against host timestamps.
                //
                // I read a swing of 35.8 / 55.1 / 91.3 s between beats off the serial log and
                // concluded the time base was broken. It is not: the beat goes out through a BLOCKING
                // UART, so a host timestamp records when a line ARRIVED, not when it was produced,
                // and backpressure or host-side buffering can defer it by tens of seconds. The
                // aggregate was accurate to ~1% the whole time, which a wrong frequency could not be.
                //
                // With `t` on the line the reader never has to trust the host again: consecutive
                // beats must differ by 60 +/- 1. If they do, any swing in the timestamps is in the
                // OUTPUT path. If they do not, the counter genuinely is not tracking time, and the
                // next step is comparing CNTPCT deltas against BSP tick counts - two independent
                // clocks. Either way the log answers it without a rebuild.
                ctx.log_fmt(format_args!(
                    "xhci: alive - t={}s, {} passes ({} fast/{} idle), work {}ms (serve {} drain {} hub {}), probes {}/{} ok {} late, {} MSI, {} msg, {} HID, disk {}, {} dropped (no reply cap)",
                    gs::task::epoch_secs_monotonic(&ctx), passes, fast_waits, idle_waits,
                    work_cycles / ms_ticks(&ctx, 1),
                    seg_serve / ms_ticks(&ctx, 1),
                    seg_drain / ms_ticks(&ctx, 1),
                    seg_hub   / ms_ticks(&ctx, 1),
                    hub_ok, hub_posted, hub_late,
                    msi_count, msg_count, ndev,
                    if disk.is_some() { "yes" } else { "no" },
                    no_cap_drops));
            }
            let hub_due = last_hub_poll.passed(&ctx, Budget::ms(HUB_POLL_MS));
            // (declared above, before the block-serving calls - a DISK transfer can consume a HID
            // completion just as a hub check can, and both owe the same re-arm)
            for d in 0..ndev {
                let gone = if devs[d].hub_slot == 0 {
                    let portsc_off = op + OP_PORTSC_BASE + (devs[d].port as usize - 1) * 0x10;
                    mmio.read32(portsc_off) & PORT_CCS == 0
                } else if hub_due {
                    // Some(false) = the hub says its port is empty now; Some(true)/None = still there
                    // or an inconclusive read (do not false-notify on a transient control failure).
                    let owner = cursor_owner[d];
                    let (mut cur, mut pcs) = (hub_cur[owner], hub_pcs[owner]);
                    let mut abandoned = false;
                    let st = hub_port_status(
                        &ctx,
                        &dma,
                        &mmio,
                        dboff,
                        ir0,
                        devs[d].hub_slot,
                        devs[d].hub_dev as usize,
                        devs[d].hub_port,
                        &mut cur,
                        &mut pcs,
                        &mut ev_idx,
                        &mut ev_cycle,
                        &mut eaten,
                        &mut abandoned,
                        &mut hub_cc_logged, &mut probe_fails,
                    );
                    hub_posted = hub_posted.wrapping_add(1);
                    if st.is_some() && !abandoned {
                        hub_ok = hub_ok.wrapping_add(1);
                    }
                    topo.note(&ctx, devs[d].hub_slot, devs[d].hub_port, st);
                    hub_cur[owner] = cur;
                    hub_pcs[owner] = pcs;
                    // Log the first probe of the session, and an inconclusive None at most ONCE per device
                    // (a None would silently disable this detection, so surface it - but never spam it).
                    if !hub_probe_logged || (st.is_none() && !hub_none_logged[d]) {
                        ctx.log_fmt(format_args!(
                            "xhci: hub slot {} port {} status probe -> {:?}",
                            devs[d].hub_slot, devs[d].hub_port, st
                        ));
                        hub_probe_logged = true;
                        if st.is_none() {
                            hub_none_logged[d] = true;
                        }
                    }
                    matches!(st, Some(false))
                } else {
                    false
                };
                if gone {
                    notify(
                        &ctx,
                        if devs[d].is_mouse {
                            "mouse disconnected (xhci)"
                        } else {
                            "keyboard disconnected (xhci)"
                        },
                    );
                    announce = true;
                    break 'poll;
                }
            }
            // New device BEHIND A HUB. A device (re)plugged into a hub's downstream port changes no root
            // PORTSC, so the root-port scan below misses it - it was only picked up on the next unrelated
            // disconnect (the "keyboard came back after a while" latency). While there is room and on the
            // throttled hub-poll tick, GET_STATUS the hub's UNBOUND downstream ports; a connected one is a
            // fresh plug, so break to re-enumerate and bind it alongside the survivor(s). Same shared
            // per-hub EP0 cursor as the disconnect check; any report it consumes is re-armed just below.
            // A9-2: this scan must run to WATCH, not only to BIND.
            //
            // It was gated on `ndev < MAX_HID` because a full HID table cannot bind an arrival. But
            // the same loop carries the disk-removal watch AND the only increment of `probe_fails`,
            // which is what triggers the halted-endpoint repair. With `MAX_HID = 2`, a keyboard plus
            // a mouse satisfies neither this nor the `ndev == 0` fallback below, so BOTH went dead:
            // an unplugged stick was never noticed and a wedged endpoint was never repaired. Hardware
            // testing used a keyboard alone (`ndev == 1`), which is exactly why it looked healthy.
            //
            // Fifth instance today of a mechanism guarded by a condition that cannot be true in the
            // failing case. The rule this keeps teaching: a guard belongs on the ACTION it protects,
            // not on the observation that feeds it. So the scan runs whenever there is something to
            // watch, and the bind-an-arrival arm carries the `ndev < MAX_HID` check itself.
            // A10-7: `hub_due` ALONE. The `(ndev < MAX_HID || disk.is_some())` qualifier still left the
            // scan dead in one case - a full HID table with NO disk - and that case carries the only
            // increment of `probe_fails`, so the halted-endpoint repair could not fire there either.
            // A9-2 fixed the disk half of exactly this and I left the other half standing.
            //
            // There is nothing to gate: the scan's cost is one control transfer per hub port per
            // `HUB_POLL_MS`, and its two jobs - watch for departures, and count failures so a wedged
            // endpoint gets repaired - are wanted whenever a hub exists, regardless of what is bound
            // behind it. The bind-an-arrival arm carries its own `ndev < MAX_HID` check, which is the
            // only thing that ever needed one.
            if hub_due {
                let mut scanned_hubs = 0u32; // hub slots already scanned this tick (scan each hub once)
                for d in 0..ndev {
                    let hub_slot = devs[d].hub_slot;
                    if hub_slot == 0 || scanned_hubs & (1 << (hub_slot & 31)) != 0 {
                        continue;
                    }
                    scanned_hubs |= 1 << (hub_slot & 31);
                    let hub_dev = devs[d].hub_dev as usize;
                    let nports = devs[d].hub_nports;
                    let owner = cursor_owner[d];
                    for hp in 1..=nports {
                        if devs[..ndev]
                            .iter()
                            .any(|h| h.hub_slot == hub_slot && h.hub_port == hp)
                        {
                            continue; // already bound on this hub port
                        }
                        // The DISK is bound on one of these ports, and it is not in `devs` - that
                        // list is HIDs only. It must not be treated as a new arrival (that
                        // re-enumerated forever), but it DOES have to be watched for LEAVING.
                        //
                        // Until now an unplug was only noticed when a block request failed, so with
                        // no I/O in flight the disk could be pulled and nothing would say so - and
                        // the next `drives` then blocked on a device that was no longer there.
                        // Absence is a fact about the hardware, not a consequence of asking.
                        if disk.as_ref().is_some_and(|dk| dk.hub_slot == hub_slot && dk.hub_port == hp) {
                            // (A `[diag] probing/probed` bracket lived here while the stall was being
                            // located. It was gated on `disk_absent_seen < 4`, which is ZERO whenever
                            // the disk is healthy - so it logged on every hub poll forever, ~4 serial
                            // lines a second at roughly a millisecond each, on the same loop that
                            // polls the keyboard. It became 20% of the serial log and a permanent
                            // latency tax. Removed once it had answered its question.
                            //
                            // The lesson is the same one this driver keeps teaching: a diagnostic on
                            // a hot path is a feature with a cost, and "only while things are going
                            // wrong" has to be a condition that is actually FALSE when they are not.
                            let (mut c2, mut p2) = (hub_cur[owner], hub_pcs[owner]);
                            let mut abandoned = false;
                            let st = hub_port_status(
                                &ctx,
                                &dma, &mmio, dboff, ir0, hub_slot, hub_dev, hp,
                                &mut c2, &mut p2, &mut ev_idx, &mut ev_cycle, &mut eaten, &mut abandoned,
                                &mut hub_cc_logged, &mut probe_fails,
                            );
                            hub_posted = hub_posted.wrapping_add(1);
                            if st.is_some() && !abandoned {
                                hub_ok = hub_ok.wrapping_add(1);
                            }
                            topo.note(&ctx, hub_slot, hp, st);
                            hub_cur[owner] = c2;
                            hub_pcs[owner] = p2;
                            // Only a definite `Some(false)` counts. `None` is a FAILED probe -
                            // "unknown", not "gone" - and dropping a working disk on an unknown
                            // would unmount a filesystem over a transient.
                            // TWO consecutive disconnected reads, not one.
                            //
                            // A single `Some(false)` was enough, and it fired repeatedly on a disk
                            // that had already been dropped - each false positive forcing a full
                            // re-enumeration, which tears the KEYBOARD down and rebinds it. The
                            // symptom was not "the disk flaps", it was "the keyboard stops working",
                            // several layers from the cause.
                            //
                            // This probe is a control transfer on a ring shared with the HID status
                            // checks, so a read can come back wrong without the device having moved.
                            // A disconnect is not urgent - the port is not going to reconnect itself
                            // between two passes - so confirming it costs one poll interval and buys
                            // immunity to a single bad read.
                            // A FAILED probe counts too, once it KEEPS failing.
                            //
                            // `None` was treated as "unknown, not gone" and nothing more. Right for
                            // one bad read, wrong as a permanent rule: pulling the stick makes this
                            // transfer FAIL rather than report disconnected, so the disk was never
                            // dropped, no notification fired, and the port was probed forever. The Pi
                            // 4 log ends on exactly that line - "status probe -> None" - with the
                            // disk still bound and the keyboard dead.
                            //
                            // A port that cannot be probed REPEATEDLY is not unknown, it is
                            // unreachable. Three failures, a stronger bar than the two a clean
                            // `Some(false)` needs, because a failed transfer is weaker evidence.
                            let gone_now = match st {
                                Some(false) => {
                                    disk_absent_seen = disk_absent_seen.saturating_add(1);
                                    ctx.log_fmt(format_args!(
                                        "xhci: disk port {} reports DISCONNECTED ({}/2)", hp, disk_absent_seen));
                                    disk_absent_seen >= 2
                                }
                                // A FAILED QUESTION IS NOT AN ANSWER OF ABSENT. Ever.
                                //
                                // This counted unreachable probes and declared the disk removed at
                                // 20 of them. It was 3 before that, and raising it only moved the
                                // threshold - the hardware then logged phantom disconnect/connect
                                // pairs every 30 seconds for a stick nobody touched, each one forcing
                                // a controller reset and a re-enumeration that rebinds the KEYBOARD.
                                //
                                // The rule was wrong in kind, not in degree. `None` means WE COULD
                                // NOT ASK - the probe shares rings with HID polling and block I/O and
                                // times out when the controller is busy. That says something about
                                // our timing, nothing about the device. `topo.rs` already states this
                                // exact principle for the same reason, and this code contradicted it.
                                //
                                // A REAL removal answers: the hub is still there and reports connect
                                // = 0, which is `Some(false)` and has its own 2-strike rule. Every
                                // genuine unplug in the log took that path ("reports disconnected");
                                // every phantom took this one ("unreachable"). So refusing to
                                // conclude here loses no removal detection at all.
                                //
                                // Still LOUD, once, so a persistent inability to ask is visible
                                // rather than silently ignored (§26.7) - it just no longer invents a
                                // removal to explain itself.
                                // An abandoned probe (we returned early to deliver a keystroke) is
                                // NOT a failed one - counting it would let fast typing walk the
                                // counter toward the wedge threshold and reset a healthy endpoint.
                                // Abandoned, not failed. `eaten` alone could not express this - it is
                                // re-zeroed every pass, so a probe abandoned on one pass looked like a
                                // genuine failure on the next, and that is what walked this counter to
                                // 200 and re-initialised the controller every ~195 s.
                                None if abandoned => false,
                                None => {
                                    disk_absent_seen = disk_absent_seen.saturating_add(1);
                                    if disk_absent_seen == 20 {
                                        ctx.log_fmt(format_args!(
                                            "xhci: disk port {} unreachable 20x - NOT concluding removal (a failed probe is not an answer); check probe timing",
                                            hp));
                                    }
                                    // AT 200 THE RING IS WEDGED, NOT BUSY - recover instead of sitting dead.
                                    //
                                    // Signature from hardware: `cur` climbs 0x30 per probe while `ev_idx`
                                    // stays FROZEN - we keep posting transfers and the controller executes
                                    // none of them. That is a halted endpoint (an earlier transfer error
                                    // stalls it until a Reset Endpoint + Set TR Dequeue), not contention,
                                    // and it never clears itself: the keyboard stayed dead until reboot.
                                    //
                                    // Proper repair is Reset Endpoint + Set TR Dequeue on that endpoint.
                                    // Until that exists, a re-enumeration rebuilds the rings and gets the
                                    // machine back - the same recovery a user performs by replugging.
                                    // Nothing above the kernel may leave the machine dead, and a driver
                                    // that can see it is wedged and does nothing is exactly that.
                                    //
                                    // 200, not 20: 20 consecutive failures happen under load (172 to 832
                                    // per session were measured), and re-enumerating on those would bring
                                    // back the phantom flapping just fixed. 200 unbroken failures is a
                                    // ring that has stopped, not one that is busy.
                                    //
                                    // This does NOT claim the device is gone - the caller only announces a
                                    // disconnect when the hub actually SAID so (`Some(false)`).
                                    if disk_absent_seen >= 200 {
                                        // REPAIR THE ENDPOINT rather than re-enumerate the world.
                                        //
                                        // The previous version tore everything down and rebuilt it -
                                        // effective, but it rebinds the KEYBOARD too, which is a
                                        // visible stall for a fault that is confined to one endpoint.
                                        // Reset Endpoint + Set TR Dequeue is the operation the
                                        // hardware actually defines for this state (xHCI 4.6.8 /
                                        // 4.6.10): clear the halt, then re-point the dequeue.
                                        ctx.log_fmt(format_args!(
                                            "xhci: port {} unreachable 200x - the ring is not being consumed; repairing (the endpoint state decides how)",
                                            hp));
                                        disk_absent_seen = 0;
                                        let ok = reset_endpoint(
                                            &ctx, &dma, &mmio, dboff, ir0, hub_slot, 1,
                                            ep0_tr_off(hub_dev), device_ctx_off(hub_dev), ctx_size,
                                            &mut ev_idx, &mut ev_cycle, &mut cmd_idx,
                                        );
                                        // Our producer cursor MUST match the dequeue we just set, or
                                        // the two disagree about where the ring begins and it wedges
                                        // again on the next probe. Base, cycle 1 - a fresh ring.
                                        hub_cur[owner] = 0;
                                        hub_pcs[owner] = 1;
                                        // If the reset itself failed, fall back to the bigger hammer:
                                        // a failed recovery must not be quietly swallowed (§26.7), and
                                        // leaving the machine wedged is not an option.
                                        !ok
                                    } else {
                                        false
                                    }
                                }
                                Some(true) => {
                                    if disk_absent_seen != 0 {
                                        ctx.log_fmt(format_args!(
                                            "xhci: disk port {} present again after {} bad probe(s) - counter reset",
                                            hp, disk_absent_seen));
                                    }
                                    disk_absent_seen = 0;
                                    false
                                }
                            };
                            if gone_now {
                                ctx.log_fmt(format_args!(
                                    "xhci: the USB disk is gone (port {} {}) - dropping it",
                                    hp, if st.is_none() { "unreachable" } else { "reports disconnected" }));
                                // Announce a disconnect ONLY when the hub actually said so.
                                //
                                // The other way in here is now the wedged-ring recovery, where the hub
                                // never answered at all. Telling the user "storage disconnected" for a
                                // stick that is still plugged in is a false statement on the console -
                                // and re-announcing "connected" a second later is the phantom flapping
                                // this driver was just cured of. The recovery still happens and is still
                                // logged loudly by the branch that triggers it; it just does not claim a
                                // removal it did not observe.
                                if st.is_some() {
                                    notify(&ctx, "storage disconnected (xhci)");
                                }
                                disk_gone = true;
                                break;
                            }
                            continue;
                        }
                        let (mut cur, mut pcs) = (hub_cur[owner], hub_pcs[owner]);
                        // Only the `Some(..)` arms below act, so an abandoned probe (which yields
                        // `None`) is already ignored here.
                        let mut abandoned = false;
                        let _ = &mut abandoned;
                        let st = hub_port_status(
                            &ctx,
                            &dma,
                            &mmio,
                            dboff,
                            ir0,
                            hub_slot,
                            hub_dev,
                            hp,
                            &mut cur,
                            &mut pcs,
                            &mut ev_idx,
                            &mut ev_cycle,
                            &mut eaten,
                            &mut abandoned,
                            &mut hub_cc_logged, &mut probe_fails,
                        );
                        hub_posted = hub_posted.wrapping_add(1);
                        if st.is_some() && !abandoned {
                            hub_ok = hub_ok.wrapping_add(1);
                        }
                        topo.note(&ctx, hub_slot, hp, st);
                        let root = root_of(&hubs[..nhubs], hub_slot);
                        if !abandoned { socks.seen(&ctx, root, hp, st); }
                        hub_cur[owner] = cur;
                        hub_pcs[owner] = pcs;
                        // WEDGE DETECTION BELONGS HERE TOO - this is where the failures actually are.
                        //
                        // The first version of this counted only in the DISK's probe path, so on a
                        // machine whose wedged endpoint is the keyboard's hub the counter never moved:
                        // 508 failed probes in a session and the reset fired ZERO times. The detector
                        // was correct and looking in the wrong place, which is indistinguishable from
                        // no detector at all.
                        //
                        // Counting consecutive failures ACROSS ports of this hub, because the halt is a
                        // property of the shared EP0 endpoint, not of one port: every port's probe
                        // rides the same ring, so they all fail together and any of them is evidence.
                        // An abandoned probe is evidence of NOTHING and must not push this toward
                        // the endpoint reset - a repair that fires because the user typed fast is a
                        // bug, not a safeguard. `abandoned` says exactly that, about exactly this
                        // probe.
                        //
                        // This also used to require `eaten == 0`, an older and cruder stand-in for
                        // the same idea from before `abandoned` existed. That has to GO now that
                        // `eaten` is a mailbox: it is set whenever ANY consumer files a completion
                        // for someone else, which with disk traffic is most passes and has nothing to
                        // do with this probe. Leaving it in would hold the counter at zero and
                        // silently disable the repair - the guard suppressing the fix it guards.
                        if st.is_none() && !abandoned {
                            probe_fails = probe_fails.saturating_add(1); let n = probe_fails;
                            if n >= 200 {
                                ctx.log_fmt(format_args!(
                                    "xhci: hub slot {} unreachable {}x - the ring is not being consumed; repairing (the endpoint state decides how)",
                                    hub_slot, n));
                                probe_fails = 0;
                                let ok = reset_endpoint(
                                    &ctx, &dma, &mmio, dboff, ir0, hub_slot, 1,
                                    ep0_tr_off(hub_dev), device_ctx_off(hub_dev), ctx_size, &mut ev_idx, &mut ev_cycle, &mut cmd_idx,
                                );
                                // The producer cursor must match the dequeue just set, or the two
                                // disagree about where the ring starts and it wedges again at once.
                                hub_cur[owner] = 0;
                                hub_pcs[owner] = 1;
                                if !ok {
                                    ctx.log("xhci: not repairable in place - re-enumerating to rebuild the endpoint");
                                    announce = false;
                                    disk_lost_carry |= msc::settle_before_rescan(&ctx, &dma, &mmio, dboff, ir0, &mut disk,
                                                                                 &mut ev_idx, &mut ev_cycle, &mut eaten);
                                    continue 'reenum;
                                }
                            }
                        } else {
                            probe_fails = 0;
                        }
                        // Same rule as the disk-hub scan: connected is not newly-arrived. Without
                        // the retry mask, a port holding something we cannot bind re-enumerates the
                        // whole controller on every pass.
                        match st {
                            // The WiFi dongle's own port, still connected: not an arrival. This arm
                            // must come BEFORE the arrival arm. A dongle bound by enumeration, as at
                            // boot, never had its port marked tried, so the arrival arm took its
                            // second connected read for a new device and re-enumerated the controller
                            // under the driver's set-up (docs/wifi-usb.md 31). A dongle plugged in
                            // later was marked by its own arrival, which is why that case never met it.
                            Some(true) if radio.as_ref().is_some_and(|r| r.hub_slot == hub_slot && r.hub_port == hp as u32) => {
                                radio_absent_seen = 0;
                            }
                            // A port the walk had no room to reach (`KeptHub::starved`): connected, and not an arrival.
                            // Switched off (`hardware <device> off`): there, and not an arrival.
                            Some(true) if socks.is_off(root, hp) => {}
                            Some(true) if starved(&hubs[..nhubs], hub_slot, hp as u32) => {}
                            // The bind guard lives HERE now (see the scan gate above): only a free
                            // HID slice makes an arrival actionable. A full table still watches.
                            // CONFIRM the arrival: one connected read is a reading, two is an event.
                            Some(true) if hp < 64 && ndev < MAX_HID && hub_tried & (1u64 << hp) == 0
                                && { hub_seen[hp as usize] = hub_seen[hp as usize].saturating_add(1);
                                     hub_seen[hp as usize] >= 2 } => {
                                hub_tried |= 1u64 << hp;
                                ctx.log_fmt(format_args!(
                                    "xhci: new device on hub slot {} port {} - re-enumerating",
                                    hub_slot, hp
                                ));
                                announce = true;
                                break 'poll;
                            }
                            // The WiFi dongle's hub port reading disconnected: an unplug once it reads so
                            // twice running, then re-enumerated so the pass after reports it gone.
                            Some(false) if radio.as_ref().is_some_and(|r| r.hub_slot == hub_slot && r.hub_port == hp as u32) => {
                                radio_absent_seen += 1;
                                if radio_absent_seen >= 2 {
                                    ctx.log_fmt(format_args!(
                                        "xhci: the WiFi dongle is gone (hub slot {} port {} reports disconnected) - re-enumerating",
                                        hub_slot, hp));
                                    radio_absent_seen = 0;
                                    announce = true;
                                    break 'poll;
                                }
                            }
                            Some(false) if hp < 64 => {
                                // Empty resets the confirmation run: two connected reads must be
                                // CONSECUTIVE, or an empty port that glitches once a minute still
                                // accumulates its way to a phantom arrival, just more slowly.
                                hub_seen[hp as usize] = 0;
                                hub_tried &= !(1u64 << hp);
                                unstarve(&mut hubs[..nhubs], hub_slot, hp as u32);
                            }
                            // A FAILED probe resets the confirmation run.
                            //
                            // Not because a failure is evidence of absence - it is evidence of
                            // nothing, and this code says so everywhere else. It resets because a
                            // timed-out probe leaves an unretired TD on the shared EP0 ring, so the
                            // NEXT reading on this hub may be that TD's late answer arriving under a
                            // different port's question. Counting a reading taken while the ring is
                            // known-desynced toward "confirmed" is precisely the phantom this guard
                            // exists to stop: it would just need three glitches instead of one.
                            None if hp < 64 => hub_seen[hp as usize] = 0,
                            _ => {}
                        }
                    }
                }
            }
            // Scan the DISK's hub too, when no HID is bound to scan it for us.
            //
            // The loop above iterates bound HIDs, so with `ndev == 0` it scans nothing - and a device
            // arriving behind a hub changes no root PORTSC, so the root-port check below cannot see it
            // either. On the Pi 4 that meant unplugging the keyboard was noticed and plugging it back
            // in was invisible: the disk was the only bound device, and nothing was watching its hub.
            //
            // Deliberately only when `ndev == 0`. With a HID bound the loop above already covers this
            // hub (they share it), and scanning it twice would consume the same events twice.
            if hub_due && ndev == 0 {
                if let Some((hs, hd, hn, hoff)) = disk
                    .as_ref()
                    .filter(|dk| dk.hub_slot != 0)
                    .map(|dk| (dk.hub_slot, dk.hub_dev as usize, dk.hub_nports, dk.hub_off))
                {
                    let (mut cur, mut pcs) = (disk_hub_cur.max(hoff), disk_hub_pcs);
                    for hp in 1..=hn {
                        // THE DISK'S OWN PORT IS PROBED HERE, not skipped.
                        //
                        // It used to `continue` past it, reasoning that the disk is "present by
                        // definition". That is true right up until it is unplugged, which is the one
                        // thing this scan exists to notice - and this is the ONLY scan that runs when
                        // no HID is bound. So: unplug the keyboard, then unplug the stick, and nothing
                        // saw it go. Exactly the reported sequence, and it explains why removal worked
                        // perfectly while the keyboard was in (the HID-driven scan covers this hub)
                        // and never worked once it was out.
                        //
                        // The concern behind the skip was real but belongs to the ARRIVAL arm: a
                        // present disk would re-trigger "device arrived" every pass. So the port is
                        // probed, and only the DISCONNECT arm acts on it - handled below.
                        let is_disk_port = disk.as_ref().is_some_and(|dk| dk.hub_port == hp);
                        // Only the `Some(..)` arms below act, so an abandoned probe (which yields
                        // `None`) is already ignored here.
                        let mut abandoned = false;
                        let _ = &mut abandoned;
                        let st = hub_port_status(
                            &ctx,
                            &dma, &mmio, dboff, ir0, hs, hd, hp,
                            &mut cur, &mut pcs, &mut ev_idx, &mut ev_cycle, &mut eaten, &mut abandoned,
                            &mut hub_cc_logged, &mut probe_fails,
                        );
                        hub_posted = hub_posted.wrapping_add(1);
                        if st.is_some() && !abandoned {
                            hub_ok = hub_ok.wrapping_add(1);
                        }
                        topo.note(&ctx, hs, hp, st);
                        let root = root_of(&hubs[..nhubs], hs);
                        if !abandoned { socks.seen(&ctx, root, hp, st); }
                        match st {
                            // The disk's own port answering "disconnected" is a REMOVAL. Two
                            // consecutive reads, the same two-strike rule the HID-driven scan uses,
                            // because a single bad read on a shared control ring is not evidence.
                            Some(false) if is_disk_port => {
                                disk_absent_seen = disk_absent_seen.saturating_add(1);
                                ctx.log_fmt(format_args!(
                                    "xhci: disk port {} reports DISCONNECTED ({}/2)", hp, disk_absent_seen));
                                if disk_absent_seen >= 2 {
                                    ctx.log_fmt(format_args!(
                                        "xhci: the USB disk is gone (port {} reports disconnected) - dropping it", hp));
                                    notify(&ctx, "storage disconnected (xhci)");
                                    disk_absent_seen = 0;
                                    disk_hub_cur = cur;
                                    disk_hub_pcs = pcs;
                                    disk_gone = true;
                                    break;
                                }
                            }
                            // Still there: the count must be UNBROKEN to mean anything.
                            Some(true) if is_disk_port => {
                                disk_absent_seen = 0;
                            }
                            // The WiFi dongle's own port, still connected: ahead of the arrival arm,
                            // for the reason given in the HID-driven scan.
                            Some(true) if radio.as_ref().is_some_and(|r| r.hub_slot == hs && r.hub_port == hp as u32) => {
                                radio_absent_seen = 0;
                            }
                            // A port the walk had no room to reach (`KeptHub::starved`): connected, and not an arrival.
                            Some(true) if socks.is_off(root, hp) => {}
                            Some(true) if starved(&hubs[..nhubs], hs, hp as u32) => {}
                            // Connected AND not already tried, on two consecutive reads: a real arrival.
                            // The same confirmation the HID-driven scan has (`hub_seen`) - one connected
                            // read is a reading, two is an event. This took ONE until 2026-10-10, the
                            // phantom-arrival hole that scan's comment describes (backlog/fixed/80 D8).
                            Some(true) if hp < 64 && hub_tried & (1u64 << hp) == 0
                                && { hub_seen[hp as usize] = hub_seen[hp as usize].saturating_add(1);
                                     hub_seen[hp as usize] >= 2 } => {
                                hub_tried |= 1u64 << hp;
                                ctx.log_fmt(format_args!(
                                    "xhci: device arrived on hub slot {} port {} - re-enumerating", hs, hp));
                                announce = true;
                                disk_hub_cur = cur;
                                disk_hub_pcs = pcs;
                                break 'poll;
                            }
                            // The WiFi dongle's hub port, as in the HID-driven scan.
                            Some(false) if radio.as_ref().is_some_and(|r| r.hub_slot == hs && r.hub_port == hp as u32) => {
                                radio_absent_seen += 1;
                                if radio_absent_seen >= 2 {
                                    ctx.log_fmt(format_args!(
                                        "xhci: the WiFi dongle is gone (hub slot {} port {} reports disconnected) - re-enumerating",
                                        hs, hp));
                                    radio_absent_seen = 0;
                                    announce = true;
                                    disk_hub_cur = cur;
                                    disk_hub_pcs = pcs;
                                    break 'poll;
                                }
                            }
                            // Gone: forget that we tried, so a replug counts as new again.
                            Some(false) if hp < 64 => {
                                // Empty resets the confirmation run: two connected reads must be
                                // CONSECUTIVE, or an empty port that glitches once a minute still
                                // accumulates its way to a phantom arrival, just more slowly.
                                hub_seen[hp as usize] = 0;
                                hub_tried &= !(1u64 << hp);
                                unstarve(&mut hubs[..nhubs], hs, hp as u32);
                            }
                            // A failed probe resets the confirmation run, for the HID-driven scan's
                            // reason: the next reading on this hub may be a late answer.
                            None if hp < 64 => hub_seen[hp as usize] = 0,
                            _ => {}
                        }
                    }
                    disk_hub_cur = cur;
                    disk_hub_pcs = pcs;
                }
            }
            // EVERY OTHER KEPT HUB, on the hub tick (`watch`, above): a connected port on a hub with nothing
            // bound behind it is a device plugged in there. Two consecutive connected reads and not already
            // tried, the confirmation every arrival arm uses, kept per hub here (`kh_seen`, `kh_tried`).
            if hub_due {
                'hubs: for h in 0..nhubs {
                    if !watch[h] { continue; }
                    let (hs, hd, hn) = (hubs[h].slot, hubs[h].dev, hubs[h].nports);
                    let (mut cur, mut pcs) = (kh_cur[h], kh_pcs[h]);
                    for hp in 1..=hn {
                        let mut abandoned = false;
                        let st = hub_port_status(
                            &ctx,
                            &dma, &mmio, dboff, ir0, hs, hd, hp,
                            &mut cur, &mut pcs, &mut ev_idx, &mut ev_cycle, &mut eaten, &mut abandoned,
                            &mut hub_cc_logged, &mut probe_fails,
                        );
                        hub_posted = hub_posted.wrapping_add(1);
                        if st.is_some() && !abandoned {
                            hub_ok = hub_ok.wrapping_add(1);
                        }
                        topo.note(&ctx, hs, hp, st);
                        let root = root_of(&hubs[..nhubs], hs);
                        if !abandoned { socks.seen(&ctx, root, hp, st); }
                        // Each connected read on an untried port is said, as the disk's port says each
                        // disconnected one: an arrival that never confirms is then visible, not silent.
                        let radio_here = radio.as_ref().is_some_and(|r| r.hub_slot == hs && r.hub_port == hp as u32);
                        if st == Some(true) && !radio_here && !socks.is_off(root, hp) && hp < 64 && kh_tried[h] & (1u64 << hp) == 0 {
                            ctx.log_fmt(format_args!(
                                "xhci: hub slot {} port {} reads connected ({}/2)",
                                hs, hp, kh_seen[h][hp as usize].saturating_add(1).min(2)));
                        }
                        if st.is_none() && hp < 64 && kh_seen[h][hp as usize] > 0 {
                            ctx.log_fmt(format_args!(
                                "xhci: hub slot {} port {} gave no answer{} - its arrival count starts again",
                                hs, hp, if abandoned { " (the probe was abandoned)" } else { "" }));
                        }
                        match st {
                            // A port the walk had no room to reach (`KeptHub::starved`): connected, and not an arrival.
                            // The WiFi dongle's own port, as in the two scans above.
                            Some(true) if radio_here => radio_absent_seen = 0,
                            Some(false) if radio_here => {
                                radio_absent_seen += 1;
                                if radio_absent_seen >= 2 {
                                    ctx.log_fmt(format_args!(
                                        "xhci: the WiFi dongle is gone (hub slot {} port {} reports disconnected) - re-enumerating",
                                        hs, hp));
                                    radio_absent_seen = 0;
                                    announce = true;
                                    break 'poll;
                                }
                            }
                            Some(true) if socks.is_off(root, hp) => {}
                            Some(true) if starved(&hubs[..nhubs], hs, hp as u32) => {}
                            Some(true) if hp < 64 && kh_tried[h] & (1u64 << hp) == 0
                                && { kh_seen[h][hp as usize] = kh_seen[h][hp as usize].saturating_add(1);
                                     kh_seen[h][hp as usize] >= 2 } => {
                                kh_tried[h] |= 1u64 << hp;
                                ctx.log_fmt(format_args!(
                                    "xhci: device arrived on hub slot {} port {} (a hub nothing was bound behind) - re-enumerating",
                                    hs, hp));
                                announce = true;
                                kh_cur[h] = cur;
                                kh_pcs[h] = pcs;
                                break 'poll;
                            }
                            Some(false) if hp < 64 => {
                                kh_seen[h][hp as usize] = 0;
                                kh_tried[h] &= !(1u64 << hp);
                                unstarve(&mut hubs[..nhubs], hs, hp as u32);
                            }
                            None if hp < 64 => {
                                kh_seen[h][hp as usize] = 0;
                                if abandoned { kh_cur[h] = cur; kh_pcs[h] = pcs; continue 'hubs; }
                            }
                            _ => {}
                        }
                    }
                    kh_cur[h] = cur;
                    kh_pcs[h] = pcs;
                }
            }
            // The dongle's bulk IN: a completion another consumer dequeued and filed this pass, and a
            // `NOTE_BULK_IN` its driver's queue refused, sent again (U2b).
            if let Some(r) = radio.as_mut() {
                radio::filed(&ctx, r, &mut eaten);
                radio::service(&ctx, r);
            }
            if disk_gone {
                // Drop it and re-scan. The filesystem above sees its next request fail and
                // reacquires when the stick returns (§14.3) - the same recovery a service restart
                // already asks of it.
                disk_lost_carry |= msc::note_drop(&ctx, &disk);
                disk = None;
                announce = true;
                continue 'reenum;
            }
            if hub_due {
                last_hub_poll = wait::Since::now(&ctx);
            }
            // DELIVER the report a hub check consumed, then re-arm.
            //
            // This used to re-arm and drop it ("the report is discarded; the next keystroke lands on
            // the fresh TRB"), which is exactly the dropped keys and input lag reported on hardware.
            // The keystroke was never lost - it completed into the device's DMA buffer and simply went
            // unread, so the same read the poll loop does recovers it.
            if eaten.have != 0 {
                for k in 0..ndev {
                    if devs[k].slot < 32 && eaten.have & (1 << devs[k].slot) != 0 {
                        deliver_hid_report(&ctx, &dma, k, &devs, &mut kb_last,
                                           &mut kb_rep, &mut kb_caps, &mut mouse);
                        need_queue[k] = true;
                    }
                }
            }
            // The root-port scan. New-device detection: while we still have a free device slice, a
            // port that was NOT connected at poll start becoming connected is a fresh plug - break
            // and re-enumerate to bind it alongside the existing device(s). Tracks port leaves so a
            // re-plug into the same port counts.
            //
            // ONLY the new-device arm needs a free slice. The whole scan was gated on
            // `ndev < MAX_HID` until 2026-10-10, so with two HIDs bound a root-port dongle's unplug,
            // the port-leave tracking and the poison clearing all stopped (backlog/fixed/80 D7).
            {
                for p in 1..=max_ports {
                    let c =
                        mmio.read32(op + OP_PORTSC_BASE + (p as usize - 1) * 0x10) & PORT_CCS != 0;
                    if c && present & (1 << p) == 0 && ndev < MAX_HID {
                        ctx.log_fmt(format_args!(
                            "xhci: new device on port {} - re-enumerating",
                            p
                        ));
                        announce = true;
                        break 'poll;
                    }
                    if !c {
                        // The WiFi dongle's port reading empty while it is bound (U2a, T630, 2026-10-06:
                        // ten seconds after binding, then "new device" and a re-enumeration). Said with the
                        // whole PORTSC once per change, so the next run shows whether it was a real detach
                        // or a link-state change, rather than a guess.
                        // And then RE-ENUMERATED, so the pass that follows reports the dongle gone and the
                        // supervisor stops its driver - an unplug seen at once, as a plug is. A dongle
                        // behind a hub is not seen here, since its root port stays connected: its hub port
                        // is read by the two hub scans (`radio_absent_seen`), which run only while a
                        // keyboard or a disk is bound. With neither, its unplug is not
                        // seen until the next re-enumeration (recorded, `docs/wifi-usb.md` 27).
                        if present & (1 << p) != 0 && radio.as_ref().is_some_and(|r| r.port == p) {
                            ctx.log_fmt(format_args!(
                                "xhci: the WiFi dongle's port {} reads EMPTY while bound - PORTSC={:#010x} - re-enumerating",
                                p, mmio.read32(op + OP_PORTSC_BASE + (p as usize - 1) * 0x10)));
                            announce = true;
                            break 'poll;
                        }
                        present &= !(1 << p);
                        // The port is empty, so whatever refused to enumerate on it is gone. Clear
                        // its poison: the bound exists to stop retrying a device that will not come
                        // up, not to condemn the SOCKET. A replug must always get a clean slate, or
                        // the bound becomes a permanent dead port.
                        if p < 64 {
                            poisoned &= !(1u64 << p);
                        }
                    }
                }
            }
            // Typematic auto-repeat: a held key sends no further USB reports, so synthesise
            // repeats from the TSC cycle counter. While a key is held we woke on the timer
            // (short timeout above), so this fires the repeats at ~the repeat interval.
            let now = wait::ticks(&ctx);
            for d in 0..ndev {
                if !devs[d].is_mouse {
                    kb_rep[d].poll(now, |ch| gs::driver::input::push(&ctx, ch));
                }
            }
        }
        // Every `break 'poll` lands here, ahead of a re-scan, with the disk still bound and answering.
        disk_lost_carry |= msc::settle_before_rescan(&ctx, &dma, &mmio, dboff, ir0, &mut disk,
                                                     &mut ev_idx, &mut ev_cycle, &mut eaten);
    } // end 'reenum loop
}
