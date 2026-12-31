// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! nic-driver - the userspace NIC driver service (docs/networking.md, Phase 1).
//!
//! The link's front end, one backend per board behind one frame interface, so `net-stack` never
//! learns the difference: the Intel 82540EM ("e1000", the QEMU dev NIC) and the Realtek RTL8168 (the
//! T630) in this file, GENET (`genet.rs`, the Pi 4) and dwmac (`dwmac.rs`, the VisionFive 2), and on
//! the Pi 2 a bridge to the SMSC LAN9514 that the `dwc2` service drives (`bridge_main`). Where a
//! board has a radio, the same frame ops carry the frames to it when the cable is out (`radio.rs`).
//! An ordinary restartable userspace service (Commandment I): the kernel grants it a register window
//! and a DMA arena from the spawn request - by PCI class 0x020000 on x86, by device kind elsewhere -
//! and all device logic lives here, `unsafe`-free behind `gs::driver`'s `Registers` and arena parts (§18.1).
//!
//! The progress list below is the e1000's Phase 1 history (2026-10-09: step 5's "the reply payload IS
//! the frame that came back" no longer holds - a transmit is answered with one status byte, and frames
//! arrive only through the receive ops [4] and [9]).
//!
//! Phase 1 progress:
//!  - step 2: reset the controller + read the link state and the MAC (from EEPROM).
//!  - step 3: a TX descriptor ring in the DMA arena; transmit a raw frame.
//!  - step 4: an RX descriptor ring; receive a frame out of the arena.
//!  - step 5 (this commit): serve the **frame interface** to `net-stack`. nic-driver no longer knows
//!    ARP or any protocol (that moved up to net-stack, Commandment X - mechanism vs policy). It is a
//!    request/reply server (§8.2, like reply-server): a request payload IS a frame to transmit, and
//!    the reply payload IS the frame that came back on the wire. Mechanism only: put these bytes on
//!    the wire, hand back whatever arrived. The receive IRQ + a decoupled continuous RX loop come with
//!    Phase 2's traffic; a request/reply frame exchange is the right shape for ARP and ping.

#![no_std]
#![no_main]

use godspeed::driver::delay;
use godspeed::driver::net;
use godspeed::driver::wait::{self, Budget};
use godspeed::{ipc::Message, ServiceContext};
use godspeed::driver::{Arena, Part, Registers};
use godspeed::driver::device::soc_nic;
use godspeed_supcmd::supcmd;

/// The Pi 4's on-board GENET MAC, driven from HERE instead of from the kernel (Commandment I).
///
/// Compiled into every aarch64 image (`build.rs`, `nic_genet`) so it is type-checked by the same command
/// that builds the shipping image - a backend that only compiles under its own feature is a backend that
/// quietly rots. Whether it RUNS is the board's answer: `service_main` takes it where the kernel's boot
/// probe found a GENET (`soc_nic`, `backlog/fixed/21`). The kernel drives no ethernet at all (Commandment I).
#[cfg(nic_genet)]
mod genet;
/// The VisionFive 2's Synopsys DesignWare MAC: identification (`dwmac.rs`) and the rings that carry
/// frames (`dwmac_ring.rs`).
#[cfg(nic_dwmac)]
mod dwmac;
#[cfg(nic_dwmac)]
mod dwmac_ring;

// Intel 82540EM register offsets (byte offsets into the BAR0 MMIO window).
const REG_CTRL:   usize = 0x0000; // Device Control
const REG_STATUS: usize = 0x0008; // Device Status; bit 1 (LU) = Link Up
const REG_RCTL:   usize = 0x0100; // Receive Control
const REG_TCTL:   usize = 0x0400; // Transmit Control
const REG_TIPG:   usize = 0x0410; // Transmit Inter-Packet Gap
const REG_RDBAL:  usize = 0x2800; // RX Descriptor Base Low
const REG_RDBAH:  usize = 0x2804; // RX Descriptor Base High
const REG_RDLEN:  usize = 0x2808; // RX Descriptor ring Length (bytes)
const REG_RDH:    usize = 0x2810; // RX Descriptor Head
const REG_RDT:    usize = 0x2818; // RX Descriptor Tail
const REG_TDBAL:  usize = 0x3800; // TX Descriptor Base Low
const REG_TDBAH:  usize = 0x3804; // TX Descriptor Base High
const REG_TDLEN:  usize = 0x3808; // TX Descriptor ring Length (bytes)
const REG_TDH:    usize = 0x3810; // TX Descriptor Head
const REG_TDT:    usize = 0x3818; // TX Descriptor Tail
const REG_MTA:    usize = 0x5200; // Multicast Table Array (128 x u32)
const REG_RAL0:   usize = 0x5400; // Receive Address Low 0  (MAC bytes 0..4, EEPROM-loaded)
const REG_RAH0:   usize = 0x5404; // Receive Address High 0 (MAC bytes 4..6 in bits [15:0])

const CTRL_RST:  u32 = 1 << 26; // CTRL.RST - global device reset; the NIC self-clears it when done
const CTRL_SLU:  u32 = 1 << 6;  // CTRL.SLU - Set Link Up (else the link stays DOWN; nothing flows)
const CTRL_ASDE: u32 = 1 << 5;  // CTRL.ASDE - Auto-Speed Detection Enable

// TCTL: EN | PSP (pad short) | CT=0x0F (collision threshold) | COLD=0x40 (collision distance, FD).
// TIPG: IPGT=10, IPGR1=8, IPGR2=6 (82540EM copper).
const TCTL_VALUE: u32 = (1 << 1) | (1 << 3) | (0x0F << 4) | (0x40 << 12);
const TIPG_VALUE: u32 = 10 | (8 << 10) | (6 << 20);

// RCTL: EN | UPE (unicast promisc) | MPE (multicast promisc) | BAM (broadcast) | SECRC (strip CRC);
// buffer size 2048. Promiscuous so we receive a reply whatever MAC net-stack advertised as sender.
const RCTL_VALUE: u32 = (1 << 1) | (1 << 3) | (1 << 4) | (1 << 15) | (1 << 26);

// Legacy TX descriptor (16 B): addr@0, length(u16)@8, cmd(u8)@11, status(u8)@12.
const TXD_CMD_EOP:  u8 = 1 << 0; // end of packet
const TXD_CMD_IFCS: u8 = 1 << 1; // insert FCS (the NIC appends the CRC)
const TXD_CMD_RS:   u8 = 1 << 3; // report status -> the NIC sets DD when the frame is sent
const TXD_STA_DD:   u8 = 1 << 0; // (TX) descriptor done
// RX descriptor (16 B): addr@0, length(u16)@8, status(u8)@12, errors(u8)@13.
const RXD_STA_DD:   u8 = 1 << 0; // (RX) descriptor done - a frame landed in this buffer

// DMA-arena layout (132 pages, `Parts` below): the TX ring at 0x0, one TX frame buffer at 0x1000, the RX ring at
// 0x2000, 256 x 2 KiB RX buffers from 0x3000, then the tally at 0x83000.
const TX_RING_COUNT: usize = 8;
const TX_RING_BYTES: u32   = (TX_RING_COUNT * 16) as u32;
// EIGHT, BECAUSE THE DEVICE REQUIRES IT - not because eight buffers felt better than four.
//
// The e1000 wants a descriptor ring whose LENGTH IN BYTES is a multiple of 128. At four descriptors
// RDLEN was 64, which is not, and the hardware simply never used the ring: measured with RCTL
// 0x0400801a (receiver enabled, promiscuous, broadcast accepted), STATUS 0x80080783 (link up, full
// duplex), RDT=3 so descriptors were available - and RDH frozen at 0 across every drain. Not one
// descriptor written, while the wire carried thirty frames.
//
// The asymmetry is what named it: TX_RING_COUNT is 8, so TDLEN was 128 and legal, and transmit
// always worked. Receive never did. Four theories about the consuming side (a MAC filter, too few
// buffers, a stale DD bit, a desync) were all downstream of a ring the device had rejected outright.
//
// This is the silicon's requirement, borrowed as such (§26.14) - nothing about our design wanted
// four. Eight descriptors is 128 bytes exactly, the smallest legal ring.
//
// TWENTY-FOUR NOW (384 bytes, three times the multiple), because eight was the DOWNLOAD's limit
// (2026-10-18). A sender puts a window's worth on the wire at once, and the ring is all that holds a
// burst until net-stack takes it: past eight frames the rest were dropped, the sender saw loss, and a
// download in QEMU never had more than 12.7 KiB in flight against a 64 KiB window, with three to five
// retransmissions a second (read off the capture). The GENET and dwmac rings are 24 too, and still are.
//
// TWO HUNDRED AND FIFTY-SIX (2026-10-20), because twenty-four was the CABLE's limit as eight had been QEMU's.
// The receive window is 256 KiB, and a sender puts that on the wire at line rate - about 180 full frames in
// under 2 ms on a gigabit link - while the ring was all that held them until net-stack drained it. The RTL8168
// on the T630 stopped and was restarted 412 times in six 10 MB downloads, each stop a burst lost, and the
// downloads spent most of their time with nothing yet to read (`backlog/93` items 1 and 12). 256 holds a whole
// window with room over; 4096 bytes of ring is a multiple of 128 for the e1000, and under the RTL8168's 1024.
// The arena is sized for it in the supervisor (`dma_pages`, 132 pages: 0x3000 + 256 x 2 KiB, then the tally).
const RX_RING_COUNT: usize = 256;
const RX_RING_BYTES: u32   = (RX_RING_COUNT * 16) as u32;
const RX_BUF_SIZE:   usize = 2048;
// After the RX buffers (256 x 2 KiB, so they end at 0x83000), the tally: a 64-byte, 64-byte-aligned buffer the
// NIC DMAs its hardware tally counters into (DTCCR dump). Layer-1 ground truth - the chip's OWN RX/TX/error
// counts, read straight off silicon and INDEPENDENT of net-stack.

/// The e1000's and the RTL8168's arena, in the five parts both drivers use, taken by name through
/// `gs::driver::arena` (`docs/driver-library.md` step 3). Page-aligned, so they land at the offsets above
/// as they always have - the tally on its 64-byte boundary after the receive buffers - and the layout's
/// refusal replaces the assert that checked they fit. An access past a part ends the driver naming it.
struct Parts {
    tx_ring: Part,
    tx_buf: Part,
    rx_ring: Part,
    rx_bufs: Part,
    tally: Part,
}

impl Parts {
    fn zero(&self) {
        for p in [&self.tx_ring, &self.tx_buf, &self.rx_ring, &self.rx_bufs, &self.tally] { p.zero(); }
    }
}

/// Lay the arena out, said once; `None`, said with the part that did not fit, serves as no arena at all.
fn lay_out(ctx: &ServiceContext, a: Arena) -> Option<Parts> {
    let mut l = a.layout();
    let laid = (|| Ok::<_, godspeed::driver::arena::NoRoom>(Parts {
        tx_ring: l.take("tx ring", TX_RING_COUNT * 16, 4096)?,
        tx_buf: l.take("tx buffer", RX_BUF_SIZE, 4096)?,
        rx_ring: l.take("rx ring", RX_RING_COUNT * 16, 4096)?,
        rx_bufs: l.take("rx buffers", RX_RING_COUNT * RX_BUF_SIZE, 4096)?,
        tally: l.take("tally", 64, 64)?,
    }))();
    match laid {
        Ok(p) => {
            ctx.log_fmt(format_args!(
                "nic-driver: arena laid out - tx ring at {:#x}, tx buffer at {:#x}, rx ring at {:#x}, rx buffers at {:#x}, tally at {:#x} ({} of {} bytes)",
                p.tx_ring.offset(), p.tx_buf.offset(), p.rx_ring.offset(), p.rx_bufs.offset(), p.tally.offset(), l.used(), l.len()));
            Some(p)
        }
        Err(e) => {
            ctx.log_fmt(format_args!("nic-driver: {} - serving as with no arena", e));
            None
        }
    }
}

// Bounded hardware/protocol-timing polls (the exempt category, like AHCI/USB spins - NOT the
// correctness-by-time Commandment VIII forbids): wait on the TRUTH of a bit, give up LOUDLY.
// `RESET_WAIT` and `TX_CONFIRM_MS` are clocks (`gs::driver::wait`). Receiving does not wait at all: a
// read returns what the ring holds, and an empty ring is an ordinary empty reply (RECEIVING RETURNS WHAT IS
// THERE, below).
//
// How long a controller reset may take to self-clear, for both chips. It was a COUNT - 1,000,000
// yields here and 300,000 in the RTL8168 path - and a count of yields is no time at all: on the T630
// 50,000 of them took over two seconds, so the RTL bound was over twelve seconds and the e1000's over
// forty. Linux's r8169 polls the same bit 100 times 100 us apart, 10 ms; this allows ten times that
// (`gs::driver::wait`).
const RESET_WAIT: Budget = Budget::ms(100);
/// How long to wait for the NIC to confirm a transmit, IN MILLISECONDS.
///
/// It used to be a count - 30,000 yields - and a count is not a duration: the same loop is a
/// different wall-clock wait on every machine, and under QEMU it outlasted the caller's one-second
/// budget entirely. The frame WAS on the wire; this driver was still spinning for the done bit when
/// `net-stack` gave up, so a sent frame was reported as "never left the host - the driver refused
/// them". The wire showed 7 DHCP REQUESTs and 7 ACKs while the log said all six were refused.
///
/// A real transmit completes in microseconds. 20 ms is far beyond that and far inside any caller's
/// budget, so the answer arrives while it is still wanted. Commandment VIII: wait on the truth (the
/// descriptor's done bit), bounded by a CLOCK.
const TX_CONFIRM_MS:  u64 = 20;
// RECEIVING RETURNS WHAT IS THERE (2026-10-16). The RTL8168's [4] and [9] used to wait on an empty ring
// for RX_POLL_MAX = 8,000 yields - a count, and a count is not a duration. On the T630 50,000 took over
// 2 s, so 8,000 was about a third of a second on a quiet core and past net-stack's whole 1 s deadline on a
// busy one: `op 9 to nic-driver timed out on the first attempt - reacquired, and the retry was answered`,
// 21 times in five `tcp` runs on `main`, each costing a second, and the late first answer arriving as a
// message with no reply cap. The e1000, GENET and dwmac drains never waited - "a driver that blocks until a
// frame arrives holds a core on someone else's schedule; the caller paces its own polling" - and net-stack
// does pace an empty poll. The RTL8168 now does what they do.

const FRAME_MAX: usize = 1600; // one Ethernet frame (<= 1518) with headroom

// [9] BATCH RX DRAIN (the frame interface, net-stack <-> nic-driver): pull up to BATCH_MAX frames off the
// RX ring in ONE bounded poll and return them length-prefixed - [count:u8] then [len:u16 LE, bytes] per
// frame. net-stack scans the batch for its reply (its ICMP echo / DNS answer) PAST any stray broadcasts,
// in a SINGLE round-trip. This replaces the old "one [4] request per look-ahead frame" approach, whose N
// slow round-trips (each polling the full RX budget when the ring was momentarily empty) pushed net-stack
// past the shell's deadline. Mechanism only: the driver hands back RAW frames, it never learns what a
// "reply" is (Commandment X). Bounded by BATCH_MAX, BATCH_MSG_MAX (< the 4 KiB IPC cap), and the ring emptying.
const BATCH_MAX:     usize = 8;
const BATCH_MSG_MAX: usize = 3072;

// --- Realtek RTL8168 C+ mode: register offsets into the MMIO BAR + 16-byte descriptor bits (Phase 4,
// Stage B). The RTL8168 has no e1000-style head/tail registers - the NIC walks the ring by the OWN bit.
const RTL_TNPDS:     usize = 0x20; // TX Normal Priority Descriptor Start Address (64-bit phys, 256B aligned)
const RTL_CR:        usize = 0x37; // Command: RST=0x10, RE=0x08, TE=0x04
const RTL_TPPOLL:    usize = 0x38; // TX Poll (write-only): NPQ=0x40 kicks the normal-priority TX queue
const RTL_TCR:       usize = 0x40; // Transmit Config
const RTL_RCR:       usize = 0x44; // Receive Config
const RTL_9346CR:    usize = 0x50; // EEPROM cmd: 0xC0 = config write ENABLE (unlock), 0x00 = lock
const RTL_IMR:       usize = 0x3C; // Interrupt Mask Register (16-bit)
const RTL_ISR:       usize = 0x3E; // Interrupt Status Register (16-bit)
const RTL_PHYSTATUS: usize = 0x6C; // PHY status: LinkSts = 0x02
const RTL_RMS:       usize = 0xDA; // RX Max packet Size (16-bit)
const RTL_RDSAR:     usize = 0xE4; // RX Descriptor Start Address (64-bit phys, 256B aligned)
/// C+ Command Register (16-bit). Programmed EXPLICITLY rather than inherited.
///
/// This driver never wrote it, relying on the soft reset to leave a usable default. That is a
/// dependency on what a reset does to a chip whose previous owner was killed mid-DMA, which is
/// exactly the assumption that failed here. r8169 sets it on every start.
const RTL_CPCR:      usize = 0xE0;
/// Max Transmit Packet Size, in 128-byte units. Also never written; r8169 programs it on every start.
const RTL_MTPS:      usize = 0xEC;
const RTL_DTCCR:     usize = 0x10; // Dump Tally Counter Command Register (64-bit): buf phys | bit3 (Dump)
// The DTCCR counter dump is a DIAGNOSTIC (the chip's cumulative RxOk/TxOk tallies for `net stats`), and
// it is DMA-driven: on a healthy NIC it completes in ~us (the first few poll iterations). But it must
// NEVER delay the [3] status reply, because net-stack's `link_is_up` waits only ~1s (LINK_SECS) for that
// reply and reads the LINK byte from it - the essential truth. A NIC whose DMA is wedged (e.g. after a
// `chaos max-carnage nic-driver` reset-storm) would never finish the dump; at the old 100_000-yield bound
// (~1s of scheduler round-trips) that timed out net-stack's [3] request, so a plugged cable read as "no
// link" and `ping` froze. So the bound is TIGHT: the link byte is read from PHYSTATUS BEFORE the dump, so
// a dump that does not complete just yields ZERO counters (a degraded stat, not a slow link), reported
// loudly once (VIII - wait on truth incl. failure; X - the diagnostic must not block the essential fact).
const TALLY_POLL_MAX: u32  = 2_000;

const RTL_CR_RE:  u8 = 0x08;
const RTL_CR_TE:  u8 = 0x04;
const RTL_TPPOLL_NPQ: u8 = 0x40;

const RTL_ISR_RDU:  u16 = 1 << 4;  // Rx Descriptor Unavailable - the ring filled; RX HALTS until recovered
const RTL_ISR_FOVW: u16 = 1 << 6;  // Rx FIFO Overflow - also halts RX until the ring is re-armed

/// Empty RX drains before this driver reports the chip's own counters, once. TWO triggers, because
/// "never received anything" and "stopped receiving" need very different thresholds.
///
/// `NEVER`: this instance has reaped ZERO frames and been asked this many times. That is exactly the
/// observed failure - a NIC that comes back from a chaos restart with link UP and TX working and
/// never receives again - and it cannot fire on a link that has ever worked, so it can be LOW.
///
/// Low matters: the drain loops are PACED (see net-stack's poll-pacing comment), so empty drains
/// accrue in the hundreds over a 20 s DHCP window, not the thousands. A threshold in the tens of
/// thousands would sit silent through the very failure this exists to catch - an instrument that
/// cannot reach its own trigger.
const RX_SILENCE_NEVER: u32 = 256;

/// `STALLED`: frames DID arrive at some point and then stopped. A quiet-but-healthy link reaches this
/// legitimately, so it is high - and the report is one line per driver lifetime either way.
const RX_SILENCE_STALLED: u32 = 20_000;

// C+ 16-byte descriptor word 0 (opts1): flags in the high bits, length/size in the low 14 bits.
const RTL_DESC_OWN: u32 = 1 << 31; // owned by the NIC (set = NIC's; it clears the bit when done)
const RTL_DESC_EOR: u32 = 1 << 30; // end of ring (the last descriptor - the NIC wraps here)
const RTL_DESC_FS:  u32 = 1 << 29; // first segment (TX)
const RTL_DESC_LS:  u32 = 1 << 28; // last segment (TX); on RX, with FS, a frame whole in one buffer
/// RX: the chip's error summary - a CRC error, a runt, a frame too long - beside the length (r8169 `RxRES`).
const RTL_RX_RES:   u32 = 1 << 21;

// RCR: AB (broadcast) | AM (multicast) | APM (physical match) | AAP (all = promiscuous), MXDMA=7
// (unlimited burst), RXFTH=7 (no FIFO threshold - DMA on whole-frame). Promiscuous so a reply lands
// whatever sender MAC net-stack advertised.
const RTL_RCR_VALUE: u32 = 0x0F | (7 << 8) | (7 << 13);
/// The same for the RTL8168G and every later one, from Linux's r8169 driver: bit 15 (128-byte bursts), bit 14
/// (which it calls multiple descriptors), and bit 11, early receive off. The Wyse's 8168H is one of them, and was run
/// with an older chip's value until 2026-12-28 (`backlog/fixed/173`).
const RTL_RCR_VALUE_G: u32 = 0x0F | (7 << 8) | (1 << 11) | (1 << 14) | (1 << 15);
const RTL_TCR_VALUE: u32 = 7 << 8;      // MXDMA unlimited
const RTL_RMS_VALUE: u16 = RX_BUF_SIZE as u16; // accept up to one buffer (2 KiB >> a 1518-byte frame)
/// Which receive settings the chip takes, by the version it keeps in its transmit configuration register: the ones
/// r8169 numbers 40 to 53 take the G's, any other the ones it always had here.
fn rtl_rcr_for(tcr: u32) -> u32 {
    if rtl_is_g(tcr) { RTL_RCR_VALUE_G } else { RTL_RCR_VALUE }
}
/// Whether the chip is an RTL8168G or later.
fn rtl_is_g(tcr: u32) -> bool {
    matches!((tcr >> 20) & 0x7cf, 0x4c0 | 0x4c1 | 0x500..=0x502 | 0x509 | 0x540 | 0x541 | 0x54a | 0x54b | 0x5c8)
}
/// C+ mode with no offloads: no RX VLAN stripping, no RX checksum, no PCI dual-address cycle. A
/// known value beats whatever the last instance left behind.
const RTL_CPCR_VALUE: u16 = 0x0000;
/// 0x3B * 128 = 7552 bytes, comfortably above our 1518-byte frames. The r8169 value for this family.
const RTL_MTPS_VALUE: u8 = 0x3B;
/// How long to let the chip settle after Rx/Tx are switched off, before asking it to reset. Gives an
/// in-flight DMA burst time to retire instead of being reset underneath itself.
const RTL_QUIESCE_MS: u64 = 10;
/// The same pause for a receiver restart (`rtl_restart_rx`), which runs during a download, so it is short:
/// a full frame lands in about 12 us at 1 Gbit/s, so a millisecond retires any write in flight many times over.
const RTL_RX_QUIESCE_MS: u64 = 1;
/// How long the cable gives nothing before the chip is asked whether it is still receiving (`rtl_tally`). Silence
/// alone is no reason to restart it: until 2026-12-28 it was, and on the T630's quiet cable six restarts in nine
/// threw away a frame that had just arrived (`backlog/fixed/171`).
const RTL_RX_ASK_MS: u64 = 1000;

/// Wait, up to `TX_CONFIRM_MS`, for the NIC to say a transmit is done, yielding between looks: a send
/// that has not landed at the first look is usually microseconds away, and the core is better given
/// back than spun. Both chips call it; the caller reads the descriptor again for the answer.
///
/// `gs::driver::wait`'s deadline. The loops it replaced compared `read_tsc() < end`, which a counter
/// wrapping mid-wait ends at once. On an uncalibrated machine the bound is the library's look count,
/// and with a yield between looks that is not a time either.
fn await_tx(ctx: &ServiceContext, mut done: impl FnMut() -> bool) {
    let mut deadline = wait::Deadline::start(ctx, Budget::ms(TX_CONFIRM_MS));
    while !done() && !deadline.expired() {
        godspeed::task::yield_now(ctx);
    }
}

/// Send one frame on the e1000 and wait for the NIC to say it has gone (`TX_CONFIRM_MS`), in the descriptor after the last.
fn e1000_transmit(ctx: &ServiceContext, m: &Registers, a: &Parts, frame: &[u8], tx_idx: &mut usize) -> bool {
    let flen = frame.len().min(FRAME_MAX);
    // TRANSMIT TOUCHES NOTHING ON THE RECEIVE SIDE. This used to wipe every RX descriptor's
    // status, reset RDH/RDT and cycle RCTL around each send - so every frame sent DESTROYED
    // the receive ring. Send a DISCOVER, the ring is wiped; the OFFER lands; the next send
    // erases it. That is why 16 replies sat on the wire while `net-stack` scanned zero frames
    // and then blamed the driver for transmits that had in fact gone out.
    //
    // Nothing in the e1000 requires it: TX and RX are separate rings with separate head/tail
    // registers, and the receiver runs continuously. Cycling RCTL to send was never the
    // silicon's requirement, only this driver's habit (26.14).

    // --- Transmit: copy the frame into the TX buffer, point descriptor tx_idx at it, hand it
    // to the NIC (advance TDT), wait on the DD bit (Commandment VIII, bounded + loud).
    a.tx_buf.write_from(0, &frame[..flen]);
    let td = *tx_idx * 16;
    a.tx_ring.write64(td, a.tx_buf.phys());
    a.tx_ring.write16(td + 8, flen as u16);
    a.tx_ring.write8(td + 11, TXD_CMD_EOP | TXD_CMD_IFCS | TXD_CMD_RS);
    a.tx_ring.write8(td + 12, 0); // clear DD
    *tx_idx = (*tx_idx + 1) % TX_RING_COUNT;
    m.write32(REG_TDT, *tx_idx as u32);
    await_tx(ctx, || a.tx_ring.read8(td + 12) & TXD_STA_DD != 0);
    a.tx_ring.read8(td + 12) & TXD_STA_DD != 0
}

/// Realtek RTL8168 (the T630's NIC). Networking Phase 4, STAGE A: reset the controller, read the MAC
/// (IDR0-5) and link (PHYSTATUS), and log them - proving the MMIO BAR + register access work on real
/// hardware. TX/RX descriptor rings are Stage B; until then it serves the frame interface with EMPTY
/// replies so net-stack degrades rather than hanging (§26.7). Never returns.
fn realtek_main(ctx: ServiceContext) -> ! {
    const R_CR:        usize = 0x37; // Command: RST=0x10, RE=0x08, TE=0x04
    const R_PHYSTATUS: usize = 0x6C; // PHY status: LinkSts = 0x02
    const CR_RST:      u8    = 0x10;

    let mmio = match godspeed::driver::registers(&ctx) {
        Some(m) => m,
        None => { ctx.log("nic-driver: RTL8168 found but no MMIO mapped - serving empty replies"); serve_status(&ctx, &[0u8; 8]); }
    };
    // STOP THE CHIP BEFORE RESETTING IT, and say why, because this driver did not and it cost a
    // network that never came back from a chaos storm (backlog/fixed/19).
    //
    // A respawned driver does NOT meet an idle controller. The kernel's kill path clears PCI
    // Bus-Master-Enable, which stops NEW DMA but leaves the chip with Rx/Tx still enabled in CR and
    // whatever descriptor state it had mid-flight. Writing CR.RST into that is asking the chip to
    // reset itself underneath its own in-flight work. It reported `reset OK link UP` afterwards and
    // then timed out every transmit with the descriptor still OWNed, while receive missed 1029
    // frames - the reset completed and the chip still did not run.
    //
    // So: mask interrupts, clear RE|TE, let an in-flight burst retire, THEN reset. This is the same
    // sequence `xhci` already performs for the same reason (clear R/S, wait for HCH, then HCRST) -
    // that path was correct and this one was not, on the same machine, for the same cause.
    mmio.write16(RTL_IMR, 0x0000);              // no interrupts while we take the chip down
    mmio.write8(R_CR, 0x00);                    // Rx and Tx OFF - stop the engine before resetting it
    // A hold, not a wait: nothing reports the burst has retired (`gs::driver::delay`). It was a yield
    // loop against `read_tsc() < end`, which a counter wrapping mid-wait ends at once.
    delay::hold(&ctx, Budget::ms(RTL_QUIESCE_MS));
    mmio.write16(RTL_ISR, 0xFFFF);              // drop anything latched by the work we just stopped

    // Reset: set CR.RST, wait on the bit self-clearing (bounded SMALL + loud). If MMIO is not reaching
    // the chip (D3 / no memory-space) every read is 0xff, so RST never clears - we TIME OUT, not spin.
    mmio.write8(R_CR, CR_RST);
    let reset_ok = wait::until(&ctx, RESET_WAIT, || mmio.read8(R_CR) & CR_RST == 0).is_ok();
    // MAC = IDR0-5 (two 32-bit reads); link = PHYSTATUS bit 1.
    let lo = mmio.read32(0x00);
    let hi = mmio.read32(0x04);
    let mac = [lo as u8, (lo >> 8) as u8, (lo >> 16) as u8, (lo >> 24) as u8, hi as u8, (hi >> 8) as u8];
    let link_up = mmio.read8(R_PHYSTATUS) & 0x02 != 0;
    ctx.log_fmt(format_args!(
        "nic-driver: RTL8168 reset {}  link {}  MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        if reset_ok { "OK" } else { "TIMEOUT" }, if link_up { "UP" } else { "down" },
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]));
    // Stage B: set up the C+ TX/RX rings and serve REAL frames. Without a DMA arena, degrade to the
    // status-only server (net-stack still degrades cleanly rather than hanging, §26.7).
    match godspeed::driver::arena(&ctx).and_then(|a| lay_out(&ctx, a)) {
        Some(arena) => realtek_serve(&ctx, &mmio, &arena, reset_ok, &mac),
        None => {
            ctx.log("nic-driver: RTL8168 has no DMA arena - serving empty replies");
            // Eight bytes, with the LINK the PHY reported above - see the e1000 STATUS reply for
            // why seven is unreadable rather than "down". Degraded on frames, still honest on link.
            let mut sreply = [0u8; 8];
            sreply[0] = reset_ok as u8;
            sreply[1..7].copy_from_slice(&mac);
            sreply[7] = link_up as u8;
            serve_status(&ctx, &sreply);
        }
    }
}

/// Note a reply that could not be delivered, instead of discarding the outcome.
///
/// Every reply here is `try_send` and not `send`, which is right: this is a server, and §8.9 requires
/// the reply direction to be non-blocking or one slow caller wedges the driver for everyone. But
/// `let _ =` on the result made a reply that never arrived indistinguishable from one that did.
///
/// The caller does recover - it is blocked on this reply and its deadline fires - so this is not a
/// wedge. It is still a failure, and §26.7 says a failure is reported and never swallowed: without
/// this, a caller timing out looks like a slow device rather than a reply the queue had no room for.
///
/// Rate-limited on the same pattern as `radio_tx_fail` in the serve loops: the first, then every 64th. A reply fails when
/// the caller's queue is full, which under a chaos storm is a burst rather than a one-off, and an
/// unbounded log there would bury the thing it is reporting.
fn note_reply<E>(r: Result<(), E>, ctx: &ServiceContext, fails: &mut u32) {
    if r.is_err() {
        *fails = fails.saturating_add(1);
        if *fails == 1 || *fails % 64 == 0 {
            ctx.log_fmt(format_args!(
                "nic-driver: reply send FAILED x{} (caller is gone, or its queue is full - it will time out)", fails));
        }
    }
}

/// Let another program on this core run, once a batch is answered.
///
/// While the network is busy the next ask is often queued before this driver has gone to sleep, so it carries straight on
/// and never leaves the core. A program sharing it, the one the data is for among them, then ran only when the tick
/// interrupted: an upload from there moved 10 Mbit/s where one from any other core moved 200 (ThinkPad X201, 2026-12-30,
/// backlog/fixed/217). With nobody waiting it returns at once.
fn give_way(ctx: &ServiceContext) {
    godspeed::task::yield_now(ctx);
}

/// Arm RX descriptor `i`: point it at its 2 KiB buffer and hand ownership to the NIC (OWN set), with
/// EOR on the last descriptor so the NIC wraps the ring. Written OWN-last (the addr is valid first).
fn rtl_arm_rx(arena: &Parts, i: usize) {
    let d = i * 16;
    let buf = arena.rx_bufs.phys_at(i * RX_BUF_SIZE);
    arena.rx_ring.write32(d + 8, (buf & 0xffff_ffff) as u32);
    arena.rx_ring.write32(d + 12, (buf >> 32) as u32);
    arena.rx_ring.write32(d + 4, 0);
    let mut o1 = RTL_DESC_OWN | (RX_BUF_SIZE as u32 & 0x3FFF);
    if i == RX_RING_COUNT - 1 { o1 |= RTL_DESC_EOR; }
    arena.rx_ring.write32(d, o1);
}

/// Whether a received descriptor the chip handed back holds a whole, sound frame: no error summary
/// (`RTL_RX_RES`), and first AND last segment, so the frame is all in this one buffer. What r8169 checks before
/// it takes a frame, and this driver did not until 2026-10-20: `net-stack` was dropping segments whose bytes past
/// the first 128 were another frame's, each within 25 ms of a receiver restart or a TX recovery (`backlog/93`
/// item 11). A descriptor that fails is given back and counted, never handed up.
fn rtl_rx_sound(o1: u32) -> bool {
    o1 & RTL_RX_RES == 0 && o1 & (RTL_DESC_FS | RTL_DESC_LS) == (RTL_DESC_FS | RTL_DESC_LS)
}

/// Restart the RTL8168's receiver on an empty ring: RX off, a pause for a frame the chip is still
/// writing, every descriptor armed, the ring base re-pointed (which puts the chip back at descriptor 0),
/// RX on. Whatever the ring held is gone, so this runs only for a receiver the chip stopped, and only once
/// its frames are taken.
///
/// **The pause was the first suspect for damaged segments** (`backlog/93` item 11): a frame in flight when RX
/// went off could finish landing after its descriptor had been armed again, and be taken as a frame whose first
/// 128 bytes (one DMA write) were right and the rest another's. Every one of seven such segments on the T630
/// came within 0 to 76 ms of a restart. The pause did not end them, and neither did `rtl_rx_sound`; a ring of
/// 256 (`RX_RING_COUNT`) did: with it no restart has come during a download, only while the link is idle. The
/// pause stays, as the bring-up's does (`RTL_QUIESCE_MS`).
fn rtl_restart_rx(ctx: &ServiceContext, mmio: &Registers, arena: &Parts) {
    mmio.write8(RTL_CR, RTL_CR_TE);
    delay::hold(ctx, Budget::ms(RTL_RX_QUIESCE_MS));
    for i in 0..RX_RING_COUNT { rtl_arm_rx(arena, i); }
    let rx_ring = arena.rx_ring.phys();
    mmio.write32(RTL_RDSAR, (rx_ring & 0xffff_ffff) as u32);
    mmio.write32(RTL_RDSAR + 4, (rx_ring >> 32) as u32);
    mmio.write8(RTL_CR, RTL_CR_RE | RTL_CR_TE);
}

/// Ask the chip for its own counters, which it writes into the tally buffer. `false` when it did not in time, and
/// the buffer then reads zero.
fn rtl_tally(ctx: &ServiceContext, mmio: &Registers, arena: &Parts) -> bool {
    let buf = arena.tally.phys();
    for i in 0..64 { arena.tally.write8(i, 0); }
    mmio.write32(RTL_DTCCR + 4, (buf >> 32) as u32);
    mmio.write32(RTL_DTCCR, ((buf as u32) & !0x3F) | 0x08);   // 64B-aligned addr | Dump
    let mut looks = 0u32;
    while mmio.read32(RTL_DTCCR) & 0x08 != 0 {
        if looks >= TALLY_POLL_MAX { return false; }
        godspeed::task::yield_now(ctx);
        looks += 1;
    }
    true
}

/// Frames the chip has seen on the wire, from the tally: the ones it received (RxOk) and the ones it had no
/// descriptor for (MissedPkt, 16 bits wide).
fn rtl_seen(arena: &Parts) -> (u32, u16) {
    (arena.tally.read32(0x08), (arena.tally.read32(0x1C) & 0xFFFF) as u16)
}

/// Say an unsound descriptor: its status word, where it was, and how many restarts there had been, at the
/// first eight and every 64th.
fn note_unsound(ctx: &ServiceContext, n: u32, o1: u32, idx: usize, restarts: u32) {
    if n <= 8 || n % 64 == 0 {
        ctx.log_fmt(format_args!(
            "nic-driver: RTL8168 receive descriptor {} handed back unsound (#{}) - status {:#010x}: {}{}, length {}; given back unread ({} restarts so far)",
            idx, n, o1, if o1 & RTL_RX_RES != 0 { "error summary set" } else { "no error" },
            if o1 & (RTL_DESC_FS | RTL_DESC_LS) != (RTL_DESC_FS | RTL_DESC_LS) { ", not whole in one buffer" } else { "" },
            o1 & 0x3FFF, restarts));
    }
}

/// Answer a request on `reply_cap` and give the capability back - both halves, every time, so a reply
/// slot cannot leak (CLAUDE.md 8.5); `gs::ipc::reply` is the two as one call. The outcome is counted,
/// never discarded (`note_reply`).
/// WHERE A BATCH ASK'S TIME GOES (backlog/133). On the T630 a download asked this driver for frames 9,130
/// times in 3.6 s, about 300 us an ask for 1.9 frames, and a 4 KiB message holds two full frames, so a
/// larger batch is not the answer. This splits each `[9]` ask's cost in two: INSIDE this driver, from the
/// request's arrival to its answer sent (the ring walk, the copy out of DMA memory, the reply), and BETWEEN
/// asks, from an answer to the next request (net-stack's own work and the messaging both ways).
///
/// Only a busy stretch is counted: a gap over [`AskClock::IDLE_US`] is an idle poll, not a download, and is
/// left out of both. A line every [`AskClock::WINDOW`] busy asks, then the counts start again, so each line
/// is one window, never a total since boot. Each timestamp is a syscall (`read_tsc`); what one costs is
/// measured at start and said in the line, so the instrument's own share can be taken off.
struct AskClock { epoch: wait::Since, last_end: u64, asks: u32, frames: u32, inside_us: u64, between_us: u64, tsc_us: u64 }

impl AskClock {
    const WINDOW: u32 = 4096;
    const IDLE_US: u64 = 10_000;

    fn new(ctx: &ServiceContext) -> AskClock {
        let epoch = wait::Since::now(ctx);
        // What one counter read costs: 64 back to back, timed by the reads around them.
        let a = epoch.elapsed_us(ctx);
        for _ in 0..64 { let _ = wait::ticks(ctx); }
        let tsc_us = (epoch.elapsed_us(ctx) - a) / 64;
        AskClock { epoch, last_end: 0, asks: 0, frames: 0, inside_us: 0, between_us: 0, tsc_us }
    }

    /// Now, in microseconds since the clock started.
    fn now(&self, ctx: &ServiceContext) -> u64 { self.epoch.elapsed_us(ctx) }

    /// One `[9]` ask answered: it arrived at `got`, and brought `frames`.
    fn answered(&mut self, ctx: &ServiceContext, got: u64, frames: u8, nic: &str) {
        let end = self.now(ctx);
        let gap = got.saturating_sub(self.last_end);
        self.last_end = end;
        if gap > Self::IDLE_US { return; }
        self.asks += 1;
        self.frames += frames as u32;
        self.inside_us += end.saturating_sub(got);
        self.between_us += gap;
        if self.asks < Self::WINDOW { return; }
        let n = self.asks as u64;
        ctx.log_fmt(format_args!(
            "nic-driver: {} batch asks in a busy stretch ({}): {} frames, {}.{} an ask; {} us an ask inside this driver (ring, copy, reply), {} us between asks (net-stack and the messaging); a counter read costs {} us, two an ask",
            n, nic, self.frames, self.frames as u64 / n, (self.frames as u64 * 10 / n) % 10,
            self.inside_us / n, self.between_us / n, self.tsc_us));
        self.asks = 0; self.frames = 0; self.inside_us = 0; self.between_us = 0;
    }
}

/// The frame in a message NOBODY WAITS FOR AN ANSWER TO: `[net::SEND, frame]`, sent without a reply capability
/// (net-stack's `nic_push`), so that a run of frames costs one exchange and not one each. `None` for any other message
/// without one, which a radio's late answer is: its answer to a send has the same first byte, and is two bytes long.
pub(crate) fn unanswered(msg: &Message) -> Option<&[u8]> {
    let (op, frame) = msg.payload_bytes().split_first()?;
    (*op == net::SEND && frame.len() >= net::FRAME_MIN).then_some(frame)
}

fn answer(ctx: &ServiceContext, reply_cap: godspeed::cap::Cap, body: &[u8], fails: &mut u32) {
    note_reply(godspeed::ipc::reply(ctx, reply_cap, &Message::from_bytes(body)), ctx, fails);
}

/// Counter ticks in `ms` milliseconds, for the deadlines this driver keeps in ticks: at least one, and
/// one on a machine whose counter the kernel could not calibrate. The conversion the SDK's
/// `duration_cycles` made, kept exactly, because a deadline here is compared with one counter read.
pub(crate) fn cycles(ctx: &ServiceContext, ms: u64) -> u64 {
    let per_10ms = godspeed::driver::wait::ticks_per_10ms(ctx);
    if per_10ms == 0 { 1 } else { (per_10ms.saturating_mul(ms) / 10).max(1) }
}

/// Give the RTL8168 one frame: THE SINGLE TX descriptor (slot 0) is taken back from the chip, the frame copied in, and TPPoll
/// kicked (Commandment VIII, bounded + loud).
///
/// **The wait is for the frame BEFORE, not for this one** (2026-12-30): a frame spends 12 us on a gigabit wire, and waiting for
/// it here held up everything behind it. So a send that never left is found, said and recovered by the send after it.
///
/// A SINGLE descriptor (EOR always set, so the NIC's TX ring is one entry that wraps 0->0) is used deliberately. An 8-deep ring
/// let the NIC's internal TX head DESYNC from the driver's index. That desync is the CONFIRMED cause of the RTL8168 TX timeout
/// on the Wyse: the diagnostic showed `desc=0xb000004a isr=0x0091` - the descriptor still OWN-set + FS/LS (untouched by the NIC)
/// while ISR latched TDU (Tx Descriptor Unavailable), i.e. the NIC's head was NOT at the descriptor we wrote, so it saw "no
/// work" and skipped ours. With exactly one descriptor the head cannot drift from it.
fn rtl_transmit(ctx: &ServiceContext, mmio: &Registers, arena: &Parts, frame: &[u8], tx_fail_logged: &mut u32) {
    // Clock-bounded as the e1000 path is - see TX_CONFIRM_MS for why a yield COUNT was wrong.
    await_tx(ctx, || arena.tx_ring.read32(0) & RTL_DESC_OWN == 0);
    let before = arena.tx_ring.read32(0);
    if before & RTL_DESC_OWN != 0 {
        // With a single descriptor a ring desync is impossible, so a timeout here is a genuine NIC hiccup, not a cascade. Fail
        // FAST (the tight bound above), DIAGNOSE (every one, below), and RECOVER the engine: TE off/on to reset it, clear
        // latched status, drop the stuck OWN. RE stays on, so RX is undisturbed (VIII bounded+loud, IX recover).
        let isr = mmio.read16(RTL_ISR);
        let cr  = mmio.read8(RTL_CR);
        // Every one, numbered, for the same timing question as the receiver restarts (its recovery clears the receive status
        // bits too); it was the first six only.
        *tx_fail_logged = tx_fail_logged.saturating_add(1);
        ctx.log_fmt(format_args!(
            "nic-driver: RTL8168 TX timeout (#{}) - desc={:#010x} isr={:#06x} cr={:#04x} len={} - recovering",
            *tx_fail_logged, before, isr, cr, before & 0x3FFF));
        mmio.write8(RTL_CR, RTL_CR_RE);             // TE off: reset the TX engine (RX stays up)
        mmio.write16(RTL_ISR, 0xFFFF);             // clear any latched TX error/status
        arena.tx_ring.write32(0, 0);                       // drop the stuck descriptor's OWN
        let tx_ring = arena.tx_ring.phys();
        mmio.write32(RTL_TNPDS, (tx_ring & 0xffff_ffff) as u32);
        mmio.write32(RTL_TNPDS + 4, (tx_ring >> 32) as u32);
        mmio.write8(RTL_CR, RTL_CR_RE | RTL_CR_TE);  // TE back on - re-reads TNPDS
    }
    let flen = frame.len().min(RX_BUF_SIZE);
    arena.tx_buf.write_from(0, &frame[..flen]);
    let tx_buf = arena.tx_buf.phys();
    arena.tx_ring.write32(8, (tx_buf & 0xffff_ffff) as u32);
    arena.tx_ring.write32(12, (tx_buf >> 32) as u32);
    arena.tx_ring.write32(4, 0);
    // OWN + EOR (single-entry ring) + FS + LS + length. OWN set LAST (the NIC may read at once).
    arena.tx_ring.write32(0, RTL_DESC_OWN | RTL_DESC_EOR | RTL_DESC_FS | RTL_DESC_LS | (flen as u32 & 0x3FFF));
    mmio.write8(RTL_TPPOLL, RTL_TPPOLL_NPQ);
}

/// Realtek RTL8168 C+ TX/RX (Phase 4, STAGE B): set up the C+ descriptor rings in the DMA arena, enable
/// the receiver + transmitter, and serve the frame interface FOR REAL - transmit each request frame and
/// hand back whatever arrives on the wire (§8.2, mirroring the e1000 serve loop with RTL8168 registers
/// and 16-byte C+ descriptors). A 1-byte `[3]` STATUS query returns the 32-byte hardware status with
/// the cable in, and the nine-byte `radio::status` answer with it out. The receiver stays on; each
/// transmit re-arms the receive ring first (see "RESET THE RECEIVER per frame request" below).
/// Never returns.
fn realtek_serve(ctx: &ServiceContext, mmio: &Registers, arena: &Parts, reset_ok: bool, mac: &[u8; 6]) -> ! {
    arena.zero();
    mmio.write8(RTL_9346CR, 0xC0);              // unlock the config registers
    mmio.write16(RTL_RMS, RTL_RMS_VALUE);       // max RX packet size

    // TX ring base (descriptors are written per frame).
    let tx_ring = arena.tx_ring.phys();
    mmio.write32(RTL_TNPDS, (tx_ring & 0xffff_ffff) as u32);
    mmio.write32(RTL_TNPDS + 4, (tx_ring >> 32) as u32);
    // RX ring: arm every descriptor to the NIC, then program its base.
    for i in 0..RX_RING_COUNT { rtl_arm_rx(arena, i); }
    let rx_ring = arena.rx_ring.phys();
    mmio.write32(RTL_RDSAR, (rx_ring & 0xffff_ffff) as u32);
    mmio.write32(RTL_RDSAR + 4, (rx_ring >> 32) as u32);

    // C+ mode and max transmit size, EXPLICITLY. Neither was ever written here; the driver inherited
    // whatever the reset left, which is a bet on what a reset does to a chip whose previous owner was
    // killed mid-DMA. r8169 programs both on every start.
    mmio.write16(RTL_CPCR, RTL_CPCR_VALUE);
    mmio.write8(RTL_MTPS, RTL_MTPS_VALUE);

    mmio.write8(RTL_9346CR, 0x00);              // lock the config registers before starting the engine

    // ORDER, AND IT IS NOT ARBITRARY. The receive configuration goes in BEFORE the receiver is switched on: it says how
    // the chip fetches its descriptors, several at a time. Switched on first, the chip took a batch under the settings its
    // reset left; it then handed every descriptor back with the right length, but wrote only the first frame of each batch
    // where the descriptor said. On the Wyse 3 of the first 48 frames after a boot reached their buffers, and the receiver
    // stopped after one lap (`backlog/fixed/173`). A restart (`rtl_restart_rx`) never showed it: the settings are there by then.
    // r8169's `rtl_hw_start` switches the receiver on first, as this did; why that does not hurt it is not known.
    // The transmit configuration goes in after, as there.
    let tcr = mmio.read32(RTL_TCR);
    mmio.write32(RTL_RCR, rtl_rcr_for(tcr));
    mmio.write8(RTL_CR, RTL_CR_RE | RTL_CR_TE); // enable receiver + transmitter
    mmio.write32(RTL_TCR, RTL_TCR_VALUE);
    mmio.write16(RTL_ISR, 0xFFFF);              // clear any latched interrupt status (RDU/FOVW would halt RX)

    let link_up = mmio.read8(RTL_PHYSTATUS) & 0x02 != 0;
    ctx.log_fmt(format_args!(
        "nic-driver: RTL8168 C+ TX/RX rings up (link {}, chip version {:03x}, early receive {}) - serving real frames",
        if link_up { "UP" } else { "down (no cable?)" }, (tcr >> 20) & 0x7cf,
        if rtl_rcr_for(tcr) == RTL_RCR_VALUE_G { "off" } else { "as the chip has it" }));

    let mut rxbuf = [0u8; FRAME_MAX];
    let mut rx_idx = 0usize;   // the single TX descriptor (slot 0) is used directly, no tx index needed
    // Live stats surfaced through the [3] status query so `net` shows link/TX/RX on the TV (no serial).
    let mut last_rx_len  = 0u16;
    let mut tx_count     = 0u16;
    let mut rx_count     = 0u16;
    // chaos link-flap: an operator-forced link state that OVERRIDES the live PHYSTATUS read, so
    // `chaos link-flap` can simulate a cable unplug/replug with no physical access - net-stack reads the
    // same [3] link byte and self-configures on the up edge. None = report the real PHY (default); Some(b)
    // = report the forced state. Cleared ([8]) after a flap so a REAL later unplug is never masked.
    let mut force_link: Option<bool> = None;
    let mut tally_wedged_logged = false;   // one-shot loud note if the DMA counter dump ever times out
    let mut tx_fail_logged = 0u32;         // TX timeouts recovered, each said (see the recovery below)
    // Counts replies that could not be delivered; see `note_reply`.
    let mut reply_fails = 0u32;
    // RX GROUND TRUTH. Added after a T630 chaos run left this NIC with link UP and TX working
    // (net-stack reported "6 sent 0 SEND-FAILED") and ZERO frames received, permanently. The log
    // could not say whether the chip stopped receiving, the driver stopped reaping, or delivery to
    // net-stack failed - because none of those three numbers was ever LOGGED, only served on request.
    // All three look identical from outside, and they are three different bugs.
    let mut empty_drains = 0u32;
    let mut rx_silence_logged = false;
    // The chip said its receiver stopped (RDU or FOVW latched), and it has not been restarted since.
    let mut rx_stopped = false;
    // When a frame was last collected or the chip last asked for its counters (`RTL_RX_ASK_MS`); and what it had
    // counted then, if nothing has come off the ring since.
    let mut asked_at = wait::Since::now(ctx);
    let mut seen_then: Option<(u32, u16)> = None;
    // For the restart's line: how many there have been, and the ISR bits latched since the last.
    let mut rx_restarts = 0u32;
    // Descriptors handed back with an error summary or not whole in one buffer (`rtl_rx_sound`), given back
    // unread. Said at the first eight and every 64th (`note_unsound`).
    let mut rx_unsound = 0u32;
    let mut isr_seen = 0u16;

    // THE RADIO AS THE LINK'S SECOND BACKEND (`docs/wifi-usb.md` 39): the USB WiFi dongle's service,
    // `wifi-usb`, reached over the same frame ops as on the Pi 2, Pi 4 and VisionFive, with the same rule
    // - the cable always wins. Included by path, as those three include it. A PC has no radio of its own; a
    // package may drive a card in it (`Radio::of`).
    #[path = "radio.rs"]
    mod radio;
    use radio::{Carrier, Radio};
    let mut radio = Radio::of(ctx, None);
    let mut carrier = Carrier::None;
    let mut radio_tx_fail: u32 = 0;
    let mut clock = AskClock::new(ctx);
    loop {
        // A REQUEST THE RADIO WAIT KEPT IS SERVED FIRST - it arrived before anything the recv below could
        // return (`Radio::held`).
        let (req, reply_cap) = match radio.take_held() {
            Some(h) => h,
            None => {
                let req = godspeed::ipc::recv(ctx);
                match godspeed::ipc::take_sent_cap(ctx) {
                    Some(c) => (req, c),
                    None => {
                        // The receiver is looked after below, by the request that ends every run of these.
                        if let Some(frame) = unanswered(&req) {
                            let cable_in = force_link.unwrap_or(mmio.read8(RTL_PHYSTATUS) & 0x02 != 0);
                            if radio.carries_cable(ctx, cable_in) {
                                rtl_transmit(ctx, mmio, arena, frame, &mut tx_fail_logged);
                                tx_count = tx_count.saturating_add(1);
                            } else {
                                radio.tx(ctx, frame);
                            }
                        }
                        continue;
                    }
                }
            }
        };
        let got = clock.now(ctx);
        // THE CABLE, read live on every request: PHYSTATUS is one register read, not the MDIO
        // transactions GENET pays, so nothing is gained by remembering it. A `chaos link-flap` override
        // counts as the cable, so a forced DOWN hands the frames to the radio as an unplug would.
        let cable_in = force_link.unwrap_or(mmio.read8(RTL_PHYSTATUS) & 0x02 != 0);
        // WHICH LINK, asked or chosen (`net use`, `Radio::choose`).
        if { let p = req.payload_bytes(); p.len() <= 2 && p.first() == Some(&11) } {
            let out = radio.choose(ctx, req.payload_bytes(), cable_in);
            answer(ctx, reply_cap, &out, &mut reply_fails);
            continue;
        }
        let cable = radio.carries_cable(ctx, cable_in);
        // ACK any latched RX/TX interrupt status before servicing. We POLL (IMR=0), and an UNCLEARED RDU
        // (Rx Descriptor Unavailable) or FOVW (Rx FIFO Overflow) HALTS the RTL8168 receiver - `net stats`
        // showed ISR=0x95 (RDU+TDU latched). But acking ALONE does not un-halt it once the ring actually
        // FILLED: while net-stack sits idle between operations, background broadcasts pile the ring full and
        // the receiver stops (works first session, dead the next). So the receiver is RESTARTED on an empty
        // ring (`rtl_restart_rx`) - but not at once, because the ring is not always stale.
        //
        // **A download fills it too** (2026-10-19). With a 256 KiB window the sender puts more than 24
        // frames on the wire at once, the ring fills, and RDU latches mid-transfer. Emptying it then threw
        // away frames net-stack was about to take - and this driver used to empty it before EVERY send as
        // well, so each ACK cost up to 24 frames of data. The Wyse's fetches connected and then went
        // silent until the timeout. So the frames are kept: the ring is emptied only when net-stack has
        // taken everything in it (the descriptor at `rx_idx` is the chip's again).
        //
        // **And a receiver that stops WITHOUT saying so** (2026-10-19, the Wyse, with a ring of 24): the chip
        // took exactly one ring's worth and then nothing, and this RDU test never fired. So after a second of
        // silence the chip is asked for its counters, and again a second later: if they rose while nothing came
        // off the ring, frames arrived and never landed, and it is restarted. If not, the cable is quiet and
        // nothing is touched. (A full ring is not that: MissedPkt rises, but its frames are then taken, and
        // the T630's chip went on by itself once it had descriptors again.)
        let isr = mmio.read16(RTL_ISR);
        mmio.write16(RTL_ISR, 0xFFFF);
        isr_seen |= isr;
        if isr & (RTL_ISR_RDU | RTL_ISR_FOVW) != 0 {
            rx_stopped = true;
        }
        // A receiver nobody collects from is not restarted: the radio carries the frames, and one restart when
        // the cable takes them back empties the ring.
        let mut why = None;
        if cable && !rx_stopped && asked_at.passed(ctx, Budget::ms(RTL_RX_ASK_MS)) {
            asked_at = wait::Since::now(ctx);
            // The counters first and the ring after: a frame counted is in the ring by then, or never will be.
            let counted = rtl_tally(ctx, mmio, arena).then(|| rtl_seen(arena));
            if let Some(now) = counted.filter(|_| arena.rx_ring.read32(rx_idx * 16) & RTL_DESC_OWN != 0) {
                if seen_then.is_some_and(|then| then != now) {
                    why = Some("its counters say frames arrived that never reached the ring");
                }
                seen_then = Some(now);
            }
        }
        if cable && rx_stopped && arena.rx_ring.read32(rx_idx * 16) & RTL_DESC_OWN != 0 {
            why = Some("the chip stopped it and every frame was taken");
        }
        if let Some(why) = why {
            rtl_restart_rx(ctx, mmio, arena);
            rx_restarts = rx_restarts.saturating_add(1);
            // EVERY restart is said, not the first eight and every 64th, while `backlog/93` item 11 is
            // open: `net-stack` dropped segments whose bytes past the first 128 belonged to another frame,
            // and these lines are what showed each followed a restart (`6cda1d65`, 2026-10-20).
            ctx.log_fmt(format_args!(
                "nic-driver: RTL8168 receiver restarted (#{}) - {}; ISR since the last 0x{:04x}, rx_idx was {}, {} frames taken",
                rx_restarts, why, isr_seen, rx_idx, rx_count));
            rx_idx = 0;
            rx_stopped = false;
            isr_seen = 0;
            asked_at = wait::Since::now(ctx);
            seen_then = None;
        }
        // [3] STATUS query (the `net` nic-mac diagnostic) - answer the MAC, do NOT treat it as a frame.
        if { let p = req.payload_bytes(); p.len() == 1 && p[0] == 3 } {
            // THE CABLE OUT: the nine-byte answer every radio backend gives (`radio::status`) - the
            // radio's address and link while it is joined, and its last byte naming the carrier, which is
            // how `net-stack` and `net` tell the radio carries the frames. The chip's tally below is the
            // cable's, so it is not sent while the cable carries nothing.
            let rs = radio::status(&ctx, &mut radio, cable, *mac, &mut carrier);
            if !cable {
                answer(ctx, reply_cap, &rs, &mut reply_fails);
                continue;
            }
            // The link is read LIVE (it negotiates over a few seconds after reset).
            // 32-byte NIC hardware status (Layer-1 ground truth). [0] reset_ok, [1..7] mac, [7] link,
            // [8] last-TX-done, [9..11] last-RX len, [11..13] TX req count, [13..15] RX req count,
            // [15] speed|duplex, then the CHIP's OWN cumulative tally counters (DTCCR dump, independent
            // of net-stack): [16..20] RxOk, [20..24] TxOk, [24..28] RxBroadcast, [28..30] RxErr,
            // [30..32] MissedPkt.
            let phy = mmio.read8(RTL_PHYSTATUS);
            // Report the operator-forced link state if a `chaos link-flap` set one; else the live PHY.
            let link_up = force_link.unwrap_or(phy & 0x02 != 0);
            // PHYSTATUS speed bits: 0x10=1000M, 0x08=100M, 0x04=10M; 0x01=FullDuplex.
            let speed = if phy & 0x10 != 0 { 3u8 } else if phy & 0x08 != 0 { 2 }
                        else if phy & 0x04 != 0 { 1 } else { 0 };
            if !rtl_tally(ctx, mmio, arena) && !tally_wedged_logged {
                // The counter dump did not complete - the NIC's DMA is slow/wedged. Report it ONCE (not
                // per query - that would spam) and carry on: the counters read zero (a degraded `net stats`),
                // but the link byte below is truthful and the reply is fast, so `net`/`ping` keep working.
                ctx.log("nic-driver: RTL8168 counter dump timed out (DMA slow/wedged) - stats degraded, link still served");
                tally_wedged_logged = true;
            }
            let rx_ok  = arena.tally.read32(0x08);
            let tx_ok  = arena.tally.read32(0x00);
            let rx_brd = arena.tally.read32(0x30);
            let rx_er  = (arena.tally.read32(0x18) & 0xFFFF) as u16;
            let miss   = (arena.tally.read32(0x1C) & 0xFFFF) as u16;

            let mut s = [0u8; 32];
            s[0] = reset_ok as u8;
            s[1..7].copy_from_slice(mac);
            s[7]  = link_up as u8;
            s[8]  = (tx_count > 0 && arena.tx_ring.read32(0) & RTL_DESC_OWN == 0) as u8;
            s[9..11].copy_from_slice(&last_rx_len.to_le_bytes());
            s[11..13].copy_from_slice(&tx_count.to_le_bytes());
            s[13..15].copy_from_slice(&rx_count.to_le_bytes());
            s[15] = speed | ((phy & 0x01) << 2);          // bits 0-1 = speed, bit 2 = full duplex
            s[16..20].copy_from_slice(&rx_ok.to_le_bytes());
            s[20..24].copy_from_slice(&tx_ok.to_le_bytes());
            s[24..28].copy_from_slice(&rx_brd.to_le_bytes());
            s[28..30].copy_from_slice(&rx_er.to_le_bytes());
            s[30..32].copy_from_slice(&miss.to_le_bytes());
            answer(ctx, reply_cap, &s, &mut reply_fails);
            continue;
        }

        // [10] WHICH ACCESS POINT carries the radio's link - asked only after STATUS has said the radio
        // does. Before the bridge this backend took the one byte for a frame and sent it.
        if { let p = req.payload_bytes(); p.len() == 1 && p[0] == 10 } {
            let out = radio::peer(&ctx, &mut radio, cable);
            answer(ctx, reply_cap, &out, &mut reply_fails);
            continue;
        }

        // [4] RX-ONLY: poll the RX ring for ONE frame and return it (or empty) - NO drain, NO TX. Lets
        // net-stack collect frames AFTER a single query TX, so a reply arriving behind stray broadcasts
        // (mDNS etc. on a busy LAN) is caught WITHOUT re-transmitting - a re-TX drains+discards the reply.
        // With the cable out, the frame is the radio's.
        if { let p = req.payload_bytes(); p.len() == 1 && p[0] == 4 } {
            if !cable {
                let n = radio.rx(&ctx, &mut rxbuf);
                answer(ctx, reply_cap, &rxbuf[..n], &mut reply_fails);
                continue;
            }
            // One frame if the NIC has finished one, else an empty reply at once (RECEIVING RETURNS WHAT IS THERE, above).
            let mut n = 0usize;
            let rd = rx_idx * 16;
            let o1 = arena.rx_ring.read32(rd);
            if o1 & RTL_DESC_OWN == 0 && !rtl_rx_sound(o1) {
                rx_unsound = rx_unsound.saturating_add(1);
                note_unsound(ctx, rx_unsound, o1, rx_idx, rx_restarts);
                rtl_arm_rx(arena, rx_idx);
                rx_idx = (rx_idx + 1) % RX_RING_COUNT; seen_then = None;
            } else if o1 & RTL_DESC_OWN == 0 {
                n = ((o1 & 0x3FFF) as usize).min(FRAME_MAX);
                arena.rx_bufs.read_into(rx_idx * RX_BUF_SIZE, &mut rxbuf[..n]);
                rtl_arm_rx(arena, rx_idx);
                rx_idx = (rx_idx + 1) % RX_RING_COUNT; seen_then = None;
            }
            if n > 0 { last_rx_len = n as u16; rx_count = rx_count.saturating_add(1); asked_at = wait::Since::now(ctx); }
            answer(ctx, reply_cap, &rxbuf[..n], &mut reply_fails);
            continue;
        }

        // [9] BATCH RX DRAIN (see BATCH_MAX doc): up to BATCH_MAX frames off the ring, length-prefixed, so
        // net-stack scans past stray broadcasts for its reply in a single round-trip. Ready descriptors
        // are drained back-to-back, and the drain stops at the first the NIC still owns: it returns what
        // is there and never waits for more (RECEIVING RETURNS WHAT IS THERE, above).
        if { let p = req.payload_bytes(); p.len() == 1 && p[0] == 9 && !cable } {
            // THE RADIO CARRIES THE FRAMES: the same batch, built by the radio, in one exchange. A whole message, as
            // the radio fills one: a smaller buffer would lose the frames past it.
            let mut out = [0u8; godspeed::ipc::MAX_BYTES];
            let (nfr, opos) = radio.rx_batch(&ctx, &mut out);
            answer(ctx, reply_cap, &out[..opos], &mut reply_fails);
            clock.answered(ctx, got, nfr, "the radio");
            give_way(ctx);
            continue;
        }
        if { let p = req.payload_bytes(); p.len() == 1 && p[0] == 9 } {
            let mut out = [0u8; BATCH_MSG_MAX];
            let mut opos = 1usize;   // out[0] = frame count, filled at the end
            let mut nfr = 0u8;
            while (nfr as usize) < BATCH_MAX {
                let rd = rx_idx * 16;
                let o1 = arena.rx_ring.read32(rd);
                if o1 & RTL_DESC_OWN == 0 && !rtl_rx_sound(o1) {
                    rx_unsound = rx_unsound.saturating_add(1);
                    note_unsound(ctx, rx_unsound, o1, rx_idx, rx_restarts);
                    rtl_arm_rx(arena, rx_idx);
                    rx_idx = (rx_idx + 1) % RX_RING_COUNT; seen_then = None;
                } else if o1 & RTL_DESC_OWN == 0 {
                    let flen = ((o1 & 0x3FFF) as usize).min(FRAME_MAX);
                    if opos + 2 + flen > out.len() { break; }   // reply full - stop cleanly
                    out[opos..opos + 2].copy_from_slice(&(flen as u16).to_le_bytes());
                    opos += 2;
                    arena.rx_bufs.read_into(rx_idx * RX_BUF_SIZE, &mut out[opos..opos + flen]);
                    opos += flen;
                    nfr += 1;
                    last_rx_len = flen as u16;
                    rtl_arm_rx(arena, rx_idx);                  // give the descriptor back to the NIC
                    rx_idx = (rx_idx + 1) % RX_RING_COUNT; seen_then = None;
                } else {
                    break;                                      // the NIC still owns it: nothing more yet
                }
            }
            out[0] = nfr;
            if nfr > 0 {
                rx_count = rx_count.saturating_add(nfr as u16);
                asked_at = wait::Since::now(ctx);
                empty_drains = 0;
            } else {
                empty_drains = empty_drains.saturating_add(1);
                // Asked for frames this many times running with none to give. A quiet link does that
                // legitimately, so the threshold is high enough that only a STUCK receive path trips
                // it - and it reports ONCE per driver lifetime, never per drain (§26.4: loud, not
                // noise). A restart re-arms it, which is right: each instance gets to say so once.
                // Never received anything -> report early. Received then stopped -> report late.
                let trip = (rx_count == 0 && empty_drains >= RX_SILENCE_NEVER)
                    || empty_drains >= RX_SILENCE_STALLED;
                if trip && !rx_silence_logged {
                    rx_silence_logged = true;
                    // The CHIP's own tally counters, read as `net stats` reads them - layer-1 ground
                    // truth, independent of anything this driver believes:
                    //
                    //   RxOk > 0, reaped == 0     -> chip received; the DRIVER is not reaping
                    //                                (ring not re-armed, OWN bit, rx_idx desynced)
                    //   RxOk == 0, Missed > 0     -> chip received and DROPPED it (no buffers armed)
                    //   RxOk == 0, Missed == 0    -> nothing reached the chip (wire / PHY / filter)
                    //   reaped > 0, reply_fails>0 -> reaped fine; DELIVERY to net-stack is broken
                    //
                    // Four outcomes, one line, four different bugs.
                    let dumped = rtl_tally(ctx, mmio, arena);
                    let phy = mmio.read8(RTL_PHYSTATUS);
                    ctx.log_fmt(format_args!(
                        "nic-driver: RX SILENT {} drains - chip RxOk={} RxErr={} Missed={} TxOk={} (dump {}), reaped={} reply_fails={} link={} rx_idx={}",
                        empty_drains,
                        arena.tally.read32(0x08),
                        arena.tally.read32(0x18) & 0xFFFF,
                        arena.tally.read32(0x1C) & 0xFFFF,
                        arena.tally.read32(0x00),
                        if dumped { "ok" } else { "TIMED OUT" },
                        rx_count, reply_fails,
                        if phy & 0x02 != 0 { "up" } else { "DOWN" }, rx_idx));
                }
            }
            answer(ctx, reply_cap, &out[..opos], &mut reply_fails);
            clock.answered(ctx, got, out[0], "RTL8168");
            give_way(ctx);
            continue;
        }

        // [5] REGISTER DUMP: the raw RTL8168 chip state for `net stats` - CR (RE/TE), config regs, ring
        // bases, and each RX descriptor's OWN/len (are frames waiting, or is the ring armed?). Chip-tagged
        // (byte 0 = 0 realtek). No TX, no RX poll - just reads.
        if { let p = req.payload_bytes(); p.len() == 1 && p[0] == 5 } {
            // SIZED FROM THE RING, not hard-coded. This was `[0u8; 43]` - exactly 27 + 4*4, matching
            // the OLD four-descriptor ring - and the loop below writes four bytes per descriptor. When
            // RX_RING_COUNT went to 8 (to make RDLEN a legal length) this ran off the end and PANICKED
            // the driver on `net stats`: "range end index 47 out of range for slice of length 43".
            // A coupled constant I changed one half of.
            //
            // The supervisor restarted the driver and the machine carried on, which is the system
            // behaving correctly - but `net stats` was dead until now. Deriving the size means the two
            // cannot disagree again.
            const STAT_FIXED: usize = 27;                       // header fields, before the ring dump
            let mut s = [0u8; STAT_FIXED + RX_RING_COUNT * 4];
            s[0] = 0;                                     // chip: realtek
            s[1] = mmio.read8(RTL_CR);
            s[2] = mmio.read8(RTL_9346CR);
            s[3] = mmio.read8(RTL_PHYSTATUS);
            s[4] = rx_idx as u8;
            s[5..7].copy_from_slice(&mmio.read16(RTL_IMR).to_le_bytes());
            s[7..9].copy_from_slice(&mmio.read16(RTL_ISR).to_le_bytes());
            s[9..11].copy_from_slice(&mmio.read16(RTL_RMS).to_le_bytes());
            s[11..15].copy_from_slice(&mmio.read32(RTL_RCR).to_le_bytes());
            s[15..19].copy_from_slice(&mmio.read32(RTL_TCR).to_le_bytes());
            s[19..23].copy_from_slice(&mmio.read32(RTL_TNPDS).to_le_bytes());
            s[23..27].copy_from_slice(&mmio.read32(RTL_RDSAR).to_le_bytes());
            for i in 0..RX_RING_COUNT {
                let opts1 = arena.rx_ring.read32(i * 16);
                let o = STAT_FIXED + i * 4;
                s[o..o + 4].copy_from_slice(&opts1.to_le_bytes());
            }
            answer(ctx, reply_cap, &s, &mut reply_fails);
            continue;
        }

        // [6]/[7]/[8] FORCE-LINK (chaos link-flap): override the REPORTED link so an operator can simulate
        // a cable unplug/replug with no physical access. [6] = force DOWN, [7] = force UP, [8] = CLEAR (back
        // to the live PHY, so a real later unplug is not masked). A 1-byte ack. net-stack reads the [3] link
        // byte and reacts (down = ping stalls; up edge = self-configure). This is a report override only - it
        // does NOT touch the hardware (no SLU/reset), so the real link is unaffected.
        if { let p = req.payload_bytes(); p.len() == 1 && (p[0] == 6 || p[0] == 7 || p[0] == 8) } {
            force_link = match req.payload_bytes()[0] { 6 => Some(false), 7 => Some(true), _ => None };
            ctx.log_fmt(format_args!("nic-driver: force-link {} (chaos link-flap)",
                match force_link { Some(false) => "DOWN", Some(true) => "UP", None => "CLEAR (live)" }));
            answer(ctx, reply_cap, &[1], &mut reply_fails);
            continue;
        }

        // THE CABLE OUT: the frame is the radio's (`Carrier`), sent to `wifi-usb` as op 0x11, and none of
        // the cable's receive-ring or transmit work below is done. A refusal is counted and said
        // sparingly - a dongle that is not joined refuses every frame, correctly. One byte back, for the
        // reason given at the end of the cable's path.
        if !cable {
            if !radio.tx(&ctx, req.payload_bytes()) {
                radio_tx_fail = radio_tx_fail.saturating_add(1);
                if radio_tx_fail == 1 || radio_tx_fail % 64 == 0 {
                    ctx.log_fmt(format_args!(
                        "nic-driver: the radio did not send a {} byte frame (x{}) - not joined, or no answer",
                        req.payload_bytes().len(), radio_tx_fail));
                }
            }
            answer(ctx, reply_cap, &[0u8], &mut reply_fails);
            continue;
        }

        // TRANSMIT TOUCHES NOTHING ON THE RECEIVE SIDE, as on the e1000. This used to restart the
        // receiver on an emptied ring before every send, for a real stall: between requests the idle ring
        // filled with broadcasts, the chip stopped (RDU), and DNS long after boot saw "0 frames". That
        // stall is handled where the chip reports it, at the top of this loop, and only once the ring's
        // frames are taken or stale. Emptying it per send threw away frames that had arrived and not yet
        // been collected - harmless while one request had one reply, and every ACK's worth of a download
        // once the window let a sender run ahead (2026-10-19).

        rtl_transmit(ctx, mmio, arena, req.payload_bytes(), &mut tx_fail_logged);

        // TRANSMIT ONLY - no coupled receive. This used to poll an RX descriptor here and return the
        // frame it found as the answer to the SEND, which is a frame sink attached to an operation that
        // has nothing to do with receiving: any caller that ignored the reply to its own transmit
        // destroyed a frame. On the ARM port that destroyed essentially every ARP reply, because a
        // gateway answers within a millisecond and lands inside exactly that poll.
        //
        // Frames now arrive only through the ops whose job is receiving ([4] and [9]). Nothing is
        // stranded: the descriptor is simply left owned by us for the next drain, which reads and
        // re-arms it identically, and every caller that transmits already drains afterwards.
        tx_count = tx_count.saturating_add(1);

        // ONE BYTE, NOT EMPTY. Until `e3fcf7ed` the kernel refused a zero-length send on three ports
        // (`validate_user_ptr` failed on `len == 0`), and the caller waited out its full deadline for
        // a reply that never left. Same fix as the transmit reply further down, and kept: no caller of
        // a transmit reads its payload, and a byte says the frame was taken.
        answer(ctx, reply_cap, &[0u8], &mut reply_fails);
    }
}

/// Serve the frame interface. A 1-byte `[3]` STATUS query gets `sreply` ([ok, mac(6), link]) back - the
/// `net` nic-mac diagnostic. Every other request (a frame from net-stack) gets a one-byte `[1]`, so
/// net-stack degrades rather than hangs (§26.7). Never returns.
/// The one e1000 this driver knows, by vendor and device: the
/// Intel 82540EM, QEMU's `e1000`.
const E1000_82540EM: (u16, u16) = (0x8086, 0x100E);

/// The granted register window, if the controller behind it is the e1000 this driver knows - and,
/// when it is not, a line naming what it is instead (backlog/fixed/80 D2). It asks the DEVICE, so it needs
/// no ISA test: a board with a SoC MAC, an RTL8168 or the Pi 2's USB ethernet has diverged before it.
fn known_e1000(ctx: &ServiceContext, mmio: Option<Registers>) -> Option<Registers> {
    let id = godspeed::driver::device::pci_id(&ctx);
    if mmio.is_some() && id != Some(E1000_82540EM) {
        let (v, d) = id.unwrap_or_default();
        ctx.log_fmt(format_args!(
            "nic-driver: the network controller is {:04x}:{:04x}, which this driver does not know (it drives the Intel 82540EM, 8086:100e, and the Realtek RTL8168, 10ec:8168) - not driving it",
            v, d));
        return None;
    }
    mmio
}

fn serve_status(ctx: &ServiceContext, sreply: &[u8]) -> ! {
    // Counts replies that could not be delivered; see `note_reply`.
    let mut reply_fails = 0u32;
    loop {
        let req = godspeed::ipc::recv(ctx);
        let reply_cap = match godspeed::ipc::take_sent_cap(ctx) { Some(c) => c, None => continue };
        let p = req.payload_bytes();
        if p.len() == 1 && p[0] == 3 {
            note_reply(godspeed::ipc::try_send_to(ctx, reply_cap, &Message::from_bytes(sreply)), &ctx, &mut reply_fails);
        } else {
            // Unrecognised op: still ANSWER. An empty reply was undeliverable on three ports until
            // `e3fcf7ed`, so this used to leave the caller waiting out its deadline for a request the
            // driver had already decided it would not serve. One byte says so.
            note_reply(godspeed::ipc::try_send_to(ctx, reply_cap, &Message::from_bytes(&[1u8])), &ctx, &mut reply_fails);
        }
        godspeed::cap::remove(ctx, reply_cap);
    }
}

/// A CARD ANOTHER PROGRAM DRIVES, `card` by name: bridge the frame IPC (the request/reply contract net-stack speaks) to it.
/// It is an installed package's, which took the card this service had (`docs/network-card-package.md`), or on the Pi 2 the USB
/// ethernet the `dwc2` service drives, which this was written for. Pure mechanism, mirroring the e1000/rtl serve loops - the frame IS
/// the message; net-stack owns all protocol. A request payload of exactly 1 byte 3/4/5/6/7/8/9/10 is an
/// opcode; any other payload is a raw ethernet frame to transmit.
///
/// Both answer the same four questions, `gs::driver::net`'s. The Pi 2's device is the board's SMSC LAN9514 (smsc95xx).
///
/// It used to compile on aarch64 too, and carried a SECOND body - `ctx.net_info` / net_frame_tx /
/// net_frame_rx, the NET_DEVICE syscalls - selected by `#[cfg(not(target_arch = "arm"))]` for the
/// Pi 4's in-kernel GENET. **That body has had no caller since GENET moved into this service**
/// (CLAUDE.md 6.4, amendment 2026-08-09): `service_main` sends the Pi 4 to `genet::genet_main`, so the
/// syscall body was compiled into every Pi 4 image and never once executed. Thirteen `#[cfg]` sites
/// in this function existed to choose between a live path and a dead one.
///
/// It is deleted rather than kept for symmetry, for the reason this driver's own contract gives about
/// the kernel's leftover GENET code: a second path that is not exercised does not stay working, and
/// keeping it makes the file read as "one backend, two ARM ports" when it is one backend, one board.
/// That left the NET_DEVICE syscalls (42-44) with no caller anywhere in userspace, and on 2026-10-28
/// the capability and its syscalls were removed (`backlog/fixed/21`).
fn bridge_main(ctx: ServiceContext, card: &'static str) -> ! {
    // How many bulk-IN polls to try when a request wants a received frame (net-stack also re-polls
    // via ops 4/9 under its own deadline, so this is a bounded best-effort, not a spin). ONE.
    //
    // The device lives behind IPC here, and eight round trips is eight times the latency of the answer
    // net-stack is BLOCKED waiting for - which is why the shell kept reporting "net-stack not
    // responding" while ping ran. A service blocking its own caller past their patience is the failure
    // this system exists to avoid, and the poll loop was mine.
    //
    // It is also pointless work: the bulk-IN is armed CONTINUOUSLY in the background, so asking eight
    // times in one request cannot make a frame arrive sooner. It either has one or it does not, and
    // net-stack polls again immediately. (This was 1 on arm and 8 on the `not(arm)` path the header
    // describes. The 8 never ran.)
    const RX_TRIES: usize = 1;
    const FRAME_MAX: usize = 1600;
    const BATCH_MAX: u8 = 8;
    // Failed transmits, so the report is rate-limited rather than per-frame. Serve-loop-local (this
    // service's own state, threaded through the loop) - not a file-scope static.
    let mut tx_fail: u32 = 0;

    // On arm32 the USB stack is a SERVICE now, so the NET_DEVICE syscalls are replaced by IPC to
    // `dwc2` - the same move `block-driver` made in slice 3c, and the same reason: the driver left the
    // kernel, so the syscalls that existed only to reach it have nothing behind them.
    //
    // Opcodes start at 0x10 because `dwc2` serves the BLOCK protocol on the same endpoint and block
    // uses 1..5. One endpoint, two protocols, one opcode space - a collision here would route a frame
    // to the disk.
    // ONE request to `dwc2`, with a single reacquire-and-retry. `find_send_slot` does NOT resolve a
    // name - it reads the spawn-time wiring and a cache - so a peer spawned AFTER us is unreachable
    // forever unless we reacquire. `dwc2` is exactly that peer whenever it restarts after us (the
    // supervisor spawns it at boot; chaos restarts it in any order), and the failure is silent from here: the send fails INSTANTLY (`Err(Unreachable)`), which reads as a dead
    // cable rather than a missing cap. block-driver learned this in slice 3c; this is the same edge.
    // WHICH KIND of RPC failure, because `None` below means two opposite things. dwc2 reports 9 real
    // transmit failures out of 364 while this layer reported 320, so the frames ARE going out and
    // something here calls them failed. A TIMEOUT means dwc2 never answered. An OP MISMATCH means it
    // answered somebody ELSE's question - what a plain recv does when two clients (block-driver and
    // this one) share dwc2's single endpoint, which is the hazard CLAUDE.md §8.2 records and the
    // reason `Call` carries a reply cap.
    //
    // Cells, not statics: this is the service's own state (Invariant 9), captured by the closure.
    let rpc_timeouts = core::cell::Cell::new(0u32);
    let rpc_mismatch = core::cell::Cell::new(0u32);
    // Sends that never left (dwc2 absent even after a reacquire) and stale caps recovered by one.
    // Separate from `rpc_timeouts` because they are opposite diagnoses: a timeout means dwc2 heard
    // us and did not answer, a send failure means it never heard us at all.
    let rpc_sendfail = core::cell::Cell::new(0u32);
    let rpc_restale = core::cell::Cell::new(0u32);
    // How long one question may take. `dwc2` serves a disk on the same endpoint and is given longer. A package answers from its
    // card's memory: net-stack waits a second for this service, and is not to be held by a package that stopped.
    let card_secs: i64 = if card == "dwc2" { 10 } else { 1 };
    let ask_card = |ctx: &ServiceContext, msg: &Message| -> Option<Message> {
        // No wired card at all: there is nobody to ask.
        if card.is_empty() { return None; }
        // Bounded on the lean await: a dwc2 that is alive but silent hung this driver, net-stack
        // behind it, and the shell behind that.
        // The op we asked about. Every reply is tagged with it (see `net_dispatch` in dwc2), which is
        // what lets a stale answer be recognised instead of believed.
        let want = msg.payload_bytes().first().copied().unwrap_or(0);
        // NEVER RE-SEND AFTER A TIMEOUT. THIS APPLIES TO EVERY OP, INCLUDING READ-ONLY ONES.
        //
        // Read this before deciding an op is harmless to retry, because that reasoning has already
        // been tried here and it broke the machine. A timeout does not mean the request was lost: it
        // means the reply has not arrived YET. Re-send, and the late reply to request N arrives while
        // request N+1 is outstanding - and since the only thing distinguishing replies is the OP TAG,
        // which both share, the caller accepts the stale one as the answer to the new question. From
        // then on every reply is off by one and the whole stream is desynchronised. This is the same
        // hazard CLAUDE.md 8.2 records for `Call`/`CallDeadline`, at a different layer.
        //
        // What that looks like from the outside, measured on a Pi 2 when a "safe" retry was added to
        // the read-only INFO op: the link value went stale, so unplugging the cable was never
        // noticed; and the desynchronised stream stopped delivering frames, so DHCP got no offer and
        // every ping timed out. Nothing about the INFO op is destructive - the DESYNC is the damage,
        // and it does not care what the op does.
        //
        // The RX op makes it worst but is not the only case: dwc2 POPS a frame to build each reply,
        // so re-asking after a timeout pops a SECOND frame while the first reply is still queued
        // unread. That is a second, independent reason - not the reason.
        //
        // The one legitimate retry is a SEND failure, which is distinguishable from a timeout:
        // `find_send_slot` reads spawn-time wiring, so a peer spawned after us is unreachable until
        // reacquired. A send that never left is safe to repeat; a request that may already be in
        // flight is not.
        //
        // CALL, not send-then-plain-recv. A plain recv takes whatever is next on this endpoint, and
        // this service SERVES clients on the very endpoint it was awaiting dwc2's reply on - so it
        // was dequeuing net-stack's requests and dropping them. The log named them outright:
        // "dwc2 answered op 0x03 while we asked 0x10", "op 0x09 while we asked 0x12" - 0x03 and 0x09
        // are net-stack's status and batch-drain requests, not dwc2 replies at all.
        //
        // Two faults from one mistake. Transmits were reported failed 320 times while dwc2 counted 9
        // real failures, and - the costly half - every swallowed request was a client's question
        // lost outright, which is why DHCP stalled for ~30 s and then completed the moment the
        // traffic thinned.
        //
        // `Call` carries a one-shot reply cap and dequeues only the reply matched to it, leaving
        // client requests queued where they belong. CLAUDE.md §8.2 records this exact hazard as the
        // reason the primitive exists; this path predates it.
        // THE ONE LEGITIMATE RETRY, and the reason this asks for the error instead of an Option.
        //
        // `Err(OutcomeUnknown)` is the DEADLINE passing: dwc2 is alive and may still answer, so
        // re-sending is the desync described at length above and must not happen. Every other `Err`
        // is safe to repeat against a reacquired dwc2: a send that never left (our wiring names a dwc2
        // that no longer exists, so nothing is in flight), or `PeerDied`, a dwc2 that took the request
        // and died - the dead instance cannot answer late, though the frame may already have gone out,
        // and a repeated frame is something the network above already survives. That is why this is
        // `gs::call::request_once` rather than `request_within`: the retry is this code's own.
        //
        // It matters because it is the ordinary case, not an edge one. `find_send_slot` reads
        // spawn-time wiring, so a dwc2 respawned AFTER us is unreachable forever unless we reacquire
        // (§14.3). After `chaos max-carnage` the supervisor restarts everything and the order is
        // arbitrary: on the run that found this, nic-driver came up at 21:23:08.9 and dwc2 at
        // 21:23:11.3, so every request failed instantly, `dev_info` reported no device, net-stack
        // stayed unconfigured, and `ping` said "link not confirmed" while the cable was fine. dwc2
        // itself showed the other half - 0 register reads even ATTEMPTED, because nothing ever asked.
        //
        // ONE retry, not a loop: a dwc2 that is genuinely gone must surface as a failure rather than
        // as a request that never returns.
        let got = match godspeed::call::request_once(ctx, card, msg, card_secs) {
            Ok(r) => r,
            Err(godspeed::Error::OutcomeUnknown) => {
                rpc_timeouts.set(rpc_timeouts.get().saturating_add(1));
                return None;
            }
            Err(_) => {
                if !godspeed::cap::reacquire(ctx, card) {
                    rpc_sendfail.set(rpc_sendfail.get().saturating_add(1));
                    return None;
                }
                match godspeed::call::request_once(ctx, card, msg, card_secs) {
                    Ok(r) => {
                        // Loud ONCE (§26.7): a silent recovery here is how the stale cap went
                        // unnoticed in the first place. Bounded so a genuinely absent dwc2 cannot
                        // turn this into a log flood on a service that runs per frame.
                        let n = rpc_restale.get().saturating_add(1);
                        rpc_restale.set(n);
                        if n == 1 || n % 128 == 0 {
                            ctx.log_fmt(format_args!(
                                "nic-driver: {} cap was stale - reacquired by name and the request went through ({} so far)", card, n));
                        }
                        r
                    }
                    Err(godspeed::Error::OutcomeUnknown) => {
                        rpc_timeouts.set(rpc_timeouts.get().saturating_add(1));
                        return None;
                    }
                    Err(_) => {
                        rpc_sendfail.set(rpc_sendfail.get().saturating_add(1));
                        return None;
                    }
                }
            }
        };
        // RE-SYNC ON THE TAG, BY DROPPING THE STALE ANSWER AND NOT ASKING AGAIN.
        //
        // A reply that answers a different op is a previous request's answer arriving after we stopped
        // waiting for it. Believing it is what destroyed frames: an RX reply read as an INFO reply is a
        // frame consumed as a status word, and every reply afterwards is one behind, permanently.
        //
        // The repair is to CONSUME it and report failure - not to re-ask. Re-asking is the destructive
        // move this function was just fixed to stop doing: each RX request pops a frame off the device
        // to build its reply, so a resend costs a frame every time round. Consuming the stale one has
        // already shortened the queue by one, so the alignment improves with each occurrence and repairs
        // itself. The caller sees "nothing this time" - `dev_rx` returns 0, the batch loop stops, and
        // net-stack polls again a few milliseconds later - which is a normal quiet-network answer and
        // costs only the frame that was already late.
        if got.payload_bytes().first().copied() != Some(want) {
            let n = rpc_mismatch.get().saturating_add(1);
            rpc_mismatch.set(n);
            if n <= 3 || n % 128 == 0 {
                ctx.log_fmt(format_args!(
                    "nic-driver: {} answered op {:#04x} while we asked {:#04x} - not our reply ({} mismatched, {} timed out, {} never sent, {} stale caps recovered)",
                    card, got.payload_bytes().first().copied().unwrap_or(0), want, n,
                    rpc_timeouts.get(), rpc_sendfail.get(), rpc_restale.get()));
            }
            return None;
        }
        Some(got)
    };
    // Whether the card's driver takes a frame nobody waits for (`net::UNANSWERED`), as INFO last said.
    let card_unanswered = core::cell::Cell::new(false);
    let dev_info = |ctx: &ServiceContext, out: &mut [u8; 7]| -> bool {
        // Replies are [op, body...]; `ask_card` has already checked the op, so the body starts at 1.
        match ask_card(ctx, &Message::from_bytes(&[net::INFO])) {
            Some(r) => {
                let p = r.payload_bytes();
                if p.len() < 9 || p[1] == 0 { return false; }
                card_unanswered.set(p[1] >= net::UNANSWERED);
                out[0..6].copy_from_slice(&p[2..8]);
                out[6] = p[8];
                true
            }
            None => false,
        }
    };
    let dev_tx = |ctx: &ServiceContext, frame: &[u8]| -> bool {
        // C3-1: these were bare 1514 literals - a SEVENTH copy of the frame size, and the one the
        // compiler could not even see disagreeing. Use the module's FRAME_MAX so there is one fewer.
        let mut req = [0u8; 1 + FRAME_MAX];
        let n = frame.len().min(FRAME_MAX);
        req[0] = net::SEND;
        req[1..1 + n].copy_from_slice(&frame[..n]);
        match ask_card(ctx, &Message::from_bytes(&req[..1 + n])) {
            Some(r) => { let p = r.payload_bytes(); p.len() > 1 && p[1] != 0 }
            None => false,
        }
    };
    let dev_rx = |ctx: &ServiceContext, buf: &mut [u8]| -> usize {
        match ask_card(ctx, &Message::from_bytes(&[net::RECEIVE])) {
            Some(r) => {
                let p = r.payload_bytes();
                if p.len() < 3 { return 0; }
                let n = (p[1] as usize) | ((p[2] as usize) << 8);
                // A length the reply cannot back is a malformed answer, not a short frame - taking it
                // would hand the stack whatever followed in the message buffer.
                if n == 0 || p.len() < 3 + n || n > buf.len() { return 0; }
                buf[..n].copy_from_slice(&p[3..3 + n]);
                n
            }
            None => 0,
        }
    };
    // `dwc2`'s batch (`OP_NET_RX_BATCH`, 0x13): its answer is `[0x13, count, (len, frame) x count]`, this
    // driver's own batch format after the tag, so it is checked frame by frame and copied whole into `out`
    // (`out[0]` the count). Returns the bytes of `out` used; a malformed frame ends the batch there.
    let dev_rx_batch = |ctx: &ServiceContext, out: &mut [u8]| -> usize {
        let Some(r) = ask_card(ctx, &Message::from_bytes(&[net::BATCH])) else { out[0] = 0; return 1 };
        let p = r.payload_bytes();
        let want = p.get(1).copied().unwrap_or(0) as usize;
        let (mut at, mut count) = (2usize, 0usize);
        while count < want && count < BATCH_MAX as usize {
            if at + 2 > p.len() { break; }
            let n = (p[at] as usize) | ((p[at + 1] as usize) << 8);
            if n == 0 || n > FRAME_MAX || at + 2 + n > p.len() || at - 1 + 2 + n > out.len() { break; }
            out[at - 1..at - 1 + 2 + n].copy_from_slice(&p[at..at + 2 + n]);
            at += 2 + n;
            count += 1;
        }
        out[0] = count as u8;
        at - 1
    };
    let mut info = [0u8; 7];
    if dev_info(&ctx, &mut info) {
        ctx.log_fmt(format_args!(
            // Says who drives it: "kernel NIC up" once sent a reader looking for a backend this service does not have.
            "nic-driver: NIC up, driven by {}  MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}  link {}",
            card, info[0], info[1], info[2], info[3], info[4], info[5], if info[6] != 0 { "UP" } else { "down" }));
    } else if !card.is_empty() {
        ctx.log_fmt(format_args!("nic-driver: {} has no card to give YET - serving empty replies and asking again on every request", card));
    }
    ctx.log("nic-driver: serving frame interface");

    // THE RADIO AS THE LINK'S SECOND BACKEND (R6, `docs/wifi-usb.md` 14): the USB WiFi dongle's service,
    // `wifi-usb`, reached over the same frame ops as GENET's and dwmac's `wifi-driver`, with the same rule -
    // the cable always wins. Included by path from inside this function, the backend it serves, as those
    // two include it from theirs: no board fact is added to say which board has it.
    #[path = "radio.rs"]
    mod radio;
    use radio::{Carrier, Radio, CABLE_RECHECK_MS};
    // A board with a radio of its own follows whichever of the two is in use, as that board's own backend does.
    #[cfg(any(nic_genet, nic_dwmac))]
    let mut radio = Radio::of(&ctx, Some("wifi-driver"));
    #[cfg(not(any(nic_genet, nic_dwmac)))]
    let mut radio = Radio::of(&ctx, None);
    let mut carrier = Carrier::None;
    let mut radio_tx_fail: u32 = 0;
    // The cable: the USB ethernet's own link bit (`dev_info`), re-read at most every `CABLE_RECHECK_MS`
    // on whatever request arrives, and on every STATUS. With no USB ethernet at all there is no cable.
    let mut cable_in = { let mut ni = [0u8; 7]; dev_info(&ctx, &mut ni) && ni[6] != 0 };
    // ...and whether the frames go over it, which is the same thing unless the radio was chosen (`carries_cable`).
    let mut cable = cable_in;
    let mut cable_read_at = wait::Since::now(&ctx);

    // Poll the bulk IN endpoint up to RX_TRIES times for one received frame; returns its length (0 = none).
    let rx_one = |ctx: &ServiceContext, buf: &mut [u8]| -> usize {
        for _ in 0..RX_TRIES {
            let n = dev_rx(ctx, buf);
            if n > 0 { return n; }
            godspeed::task::yield_now(ctx);                       // give the device / QEMU a moment to queue a frame
        }
        0
    };

    // Counts replies that could not be delivered; see `note_reply`.
    let mut reply_fails = 0u32;
    loop {
        // A REQUEST THE RADIO WAIT KEPT IS SERVED FIRST - it arrived before anything the recv below could
        // return (`Radio::held`, as in GENET's loop).
        let (_req, reply_cap) = match radio.take_held() {
            Some(h) => h,
            None => {
                let r = godspeed::ipc::recv(&ctx);
                match godspeed::ipc::take_sent_cap(&ctx) {
                    Some(c) => (r, c),
                    None => {
                        // Handed on as it came, unanswered as well where the card's driver takes that; a queue with
                        // no room there is waited for, by asking.
                        if let Some(frame) = unanswered(&r) {
                            if !cable {
                                radio.tx(&ctx, frame);
                            } else if !(card_unanswered.get() && godspeed::ipc::try_send(&ctx, card, &r).is_ok()) {
                                dev_tx(&ctx, frame);
                            }
                        }
                        continue;
                    }
                }
            }
        };
        let p = _req.payload_bytes();

        // THE CABLE, re-read at most every CABLE_RECHECK_MS (`Carrier`).
        if cable_read_at.passed(&ctx, Budget::ms(CABLE_RECHECK_MS)) {
            cable_read_at = wait::Since::now(&ctx);
            let mut ni = [0u8; 7];
            cable_in = dev_info(&ctx, &mut ni) && ni[6] != 0;
            cable = radio.carries_cable(&ctx, cable_in);
        }

        if p.len() == 1 && p[0] == 3 {
            // STATUS: [ok, mac(6), link, carrier] (`radio::status`) - the cable's own address and link
            // while it has one, the radio's when it does not and the dongle is joined. Read fresh.
            let mut ni = [0u8; 7];
            let have = dev_info(&ctx, &mut ni);
            cable_in = have && ni[6] != 0;
            cable = radio.carries_cable(&ctx, cable_in);
            cable_read_at = wait::Since::now(&ctx);
            let mut mac = [0u8; 6];
            if have {
                mac.copy_from_slice(&ni[0..6]);
            }
            let out = radio::status(&ctx, &mut radio, cable, mac, &mut carrier);
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&out)), &ctx, &mut reply_fails);
        } else if p.len() == 1 && p[0] == 10 {
            // WHICH ACCESS POINT carries the radio's link - asked only after STATUS has said the radio does.
            let out = radio::peer(&ctx, &mut radio, cable);
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&out)), &ctx, &mut reply_fails);
        } else if p.len() <= 2 && p.first() == Some(&11) {
            // WHICH LINK, asked or chosen (`net use`, `Radio::choose`).
            let out = radio.choose(&ctx, p, cable_in);
            cable = radio.carries_cable(&ctx, cable_in);
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&out)), &ctx, &mut reply_fails);
        } else if p.len() == 1 && p[0] == 4 {
            // RX-only: one frame, no TX.
            let mut rx = [0u8; FRAME_MAX];
            let n = if cable { rx_one(&ctx, &mut rx) } else { radio.rx(&ctx, &mut rx) };
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&rx[..n])), &ctx, &mut reply_fails);
        } else if p.len() == 1 && p[0] == 9 {
            // BATCH RX drain: [count:u8] then per frame [len:u16 LE][bytes]. A whole message, as the radio
            // fills one: a smaller buffer would lose the frames past it.
            let mut out = [0u8; godspeed::ipc::MAX_BYTES];
            // Built by whichever carries the frames, `dwc2` for the cable or the radio, each in one exchange.
            let opos = if cable { dev_rx_batch(&ctx, &mut out) } else { radio.rx_batch(&ctx, &mut out).1 };
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&out[..opos])), &ctx, &mut reply_fails);
            give_way(&ctx);
        } else if p.len() == 1 && matches!(p[0], 5 | 6 | 7 | 8) {
            // UNSUPPORTED on this backend - answered `[0]`, not `[1]`.
            //
            // Ops 6/7/8 are the chaos force-link override. Acking them with `1` (success) meant
            // `chaos link-flap` printed "forcing link DOWN ... net-stack should self-configure ... done"
            // while nothing had been overridden: a chaos trial reporting it had exercised link recovery
            // having exercised nothing. A test that cannot fail is not a test (Commandment II), and this
            // one was worse than absent because it read as passing.
            //
            // Op 5 is a register dump; answering 1 byte to a caller expecting 25 is the same lie in
            // miniature. The original comment was right that a caller must not hang and wrong that an
            // ack was the remedy: the caller needs an ANSWER, and "not supported here" is one.
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&[0u8])), &ctx, &mut reply_fails);
        } else {
            // TX FRAME (any multi-byte payload). TRANSMIT ONLY - the reply carries NO received frame.
            //
            // It used to: "transmit, then hand back one received frame". That coupling put a frame sink
            // on an operation that has nothing to do with receiving, and it cost days. A caller that did
            // not care about the reply to its send - which is most of them, reasonably - destroyed
            // whatever frame the coupled poll had just pulled off the device.
            //
            // It was not a rare loss either. A gateway answers an ARP request in about a millisecond,
            // squarely inside that poll, so the coupled receive caught the ARP reply essentially every
            // time and `arp_resolve` dropped it. ARP never resolved on this board while DHCP worked
            // perfectly, because a DHCP offer takes tens of milliseconds and lands after the poll gives
            // up, arriving through the drain where somebody is looking.
            //
            // Scanning the send's reply fixed the symptom; this removes the shape that caused it. Now a
            // frame can only arrive through an operation whose job is receiving ([4] and [9]), so no
            // caller can lose one by ignoring an answer it never asked for.
            //
            // Nothing is stranded by the change: not fetching the frame leaves it queued for the next
            // drain, and every caller that transmits already drains afterwards. What is lost is at most
            // one poll interval of latency on the first frame after a send.
            if !cable {
                // The radio's turn (`Carrier`): the frame goes to `wifi-usb` as op 0x11, and a refusal is
                // counted and said sparingly - a dongle that is not joined refuses every frame, correctly.
                if !radio.tx(&ctx, p) {
                    radio_tx_fail = radio_tx_fail.saturating_add(1);
                    if radio_tx_fail == 1 || radio_tx_fail % 64 == 0 {
                        ctx.log_fmt(format_args!(
                            "nic-driver: the radio did not send a {} byte frame (x{}) - not joined, or no answer",
                            p.len(), radio_tx_fail));
                    }
                }
            } else if !dev_tx(&ctx, p) {
                tx_fail = tx_fail.saturating_add(1);
                if tx_fail == 1 || tx_fail % 64 == 0 {
                    ctx.log_fmt(format_args!("nic-driver: {} did not send a frame (x{})", card, tx_fail));
                }
            }
            // A ONE-BYTE ANSWER, BECAUSE AN EMPTY MESSAGE COULD NOT BE DELIVERED WHEN THIS WAS FOUND.
            //
            // The kernel rejected a zero-length send outright - `validate_user_ptr` returned false for
            // `len == 0`, so `build_message` failed and the reply never left (it accepts one on every
            // port since `e3fcf7ed`, `backlog/fixed/66`). The caller then waited out its whole deadline for
            // an answer that was never on the wire. Measured on hardware:
            // every ping cost `nic-driver gave NO ANSWER after 2012 ms (budget 1 s) for op 0 [why -1]`
            // - two attempts timing out - while the ICMP round trip itself took 66 ms. The ping was
            // not slow; this acknowledgement was undeliverable.
            //
            // The comment that used to be here argued an empty reply was SAFER, because a caller
            // might miscount a status byte as a received frame. That was true of the OLD coupled
            // behaviour, where this reply carried a frame. It does not carry one any more (see the
            // TRANSMIT ONLY note above), and every transmit call site now tests only `is_none()` /
            // `is_some()` - none reads the payload. The comment outlived the code it described.
            //
            // 0 = sent. `fs` reached the same conclusion for its own protocol and wrote it down
            // there: an empty reply is not an answer.
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&[0u8])), &ctx, &mut reply_fails);
        }
        godspeed::cap::remove(&ctx, reply_cap);
    }
}

/// The installed package that is `what` to this service ([`supcmd::LINK_CARD`], [`supcmd::LINK_RADIO`]), by name. Only a package's name
/// has a `/` in it, only the supervisor names this service's peers, and only it says, by the mode it starts this service in, which of
/// them is which: the card's comes first.
fn package(ctx: &ServiceContext, what: u32) -> Option<&'static str> {
    let given = godspeed::program::mode(ctx);
    if given & what == 0 { return None; }
    let before = usize::from(what == supcmd::LINK_RADIO && given & supcmd::LINK_CARD != 0);
    (0..).map_while(|i| godspeed::ipc::peer_name_at(ctx, i)).filter(|p| p.contains('/')).nth(before)
}

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    // DECLARE THIS SERVICE'S NAME, once. Identity is not ambient - a service cannot ask what it is
    // called - so a traced service says. Without it every event reads `?` in the caller column, and
    // worse, every METRIC published lands under a BLANK owner: the metric key is (owner, name), so
    // ten unnamed services all collide into one row and their counters interleave. Observed as a
    // single `msgs.received 1920` belonging to nobody.
    godspeed::trace::as_name(&ctx, "nic-driver");
    ctx.log("nic-driver: starting");

    // ---- A PACKAGE DRIVES THE CARD. The supervisor then starts this service without one, and with that package as a peer.
    if let Some(card) = package(&ctx, supcmd::LINK_CARD) {
        bridge_main(ctx, card);
    }

    // ---- WHICH MAC IS ON THIS BOARD, asked of the board and never of the instruction set.
    //
    // Every backend below takes `ServiceContext` and diverges, so this is a dispatch and nothing more;
    // no backend is reachable from another and none of them returns.
    //
    // A MAC SOLDERED TO THE SOC has no enumerable identity - no bus, no vendor/device pair - so the
    // kernel says which one its boot probe found (`soc_nic`, InspectKernel query 29). That probe is what
    // decided to grant this service a window at all, so the answer and the grant cannot disagree. Until
    // 2026-10-28 this asked `target_arch` instead, which names the CPU and not the board: a second
    // aarch64 board with a different MAC would have taken the GENET arm and driven the wrong silicon
    // (`backlog/fixed/21`). Which backends an image CARRIES is still decided per instruction set, once, in
    // `build.rs`, for size alone; a board whose MAC this image does not carry says so and is not driven.
    match godspeed::driver::device::soc_nic(&ctx) {
        // Pi 4: the GENET MAC is ours, reached through the register window and DMA arena the kernel
        // granted by device kind (`hwclass::NIC`). The kernel drives no ethernet at all (Commandment I).
        #[cfg(nic_genet)]
        soc_nic::GENET => genet::genet_main(ctx),
        // VisionFive 2: the on-SoC DesignWare MAC, the same posture as GENET. QEMU `virt` has an e1000
        // on PCI, and there the kernel answers NONE and the PCI identity below decides.
        #[cfg(nic_dwmac)]
        soc_nic::DWMAC => dwmac::dwmac_main(ctx),
        soc_nic::NONE => {}
        other => ctx.log_fmt(format_args!(
            "nic-driver: the kernel found SoC ethernet controller {} and this image carries no backend for it - not driven",
            other)),
    }

    // A NIC ON A BUS: ask the device. A Realtek RTL8168 (the T630, the Wyse) takes its own path; an
    // Intel e1000 (QEMU) the one below, which drives only the part it was written against.
    let id = godspeed::driver::device::pci_id(&ctx);
    if id == Some((0x10EC, 0x8168)) {
        realtek_main(ctx); // RTL8168 - a separate path that never returns
    }

    // No controller on the SoC or on a bus: the Pi 2's ethernet is the SMSC LAN9514 on its USB hub,
    // driven by the `dwc2` SERVICE. This backend bridges the frame IPC net-stack speaks to dwc2's own
    // ops - same request/reply contract, different transport.
    #[cfg(nic_usb_bridge)]
    if id.is_none() {
        bridge_main(ctx, "dwc2");
    }

    // Only a WiFi card is driven here, and no card with a cable: the radio's frames are all there is to carry.
    if id != Some(E1000_82540EM) && package(&ctx, supcmd::LINK_RADIO).is_some() {
        let (v, d) = id.unwrap_or_default();
        ctx.log_fmt(format_args!("nic-driver: no driver here for a wired card ({:04x}:{:04x}) - the network is the WiFi card's alone", v, d));
        bridge_main(ctx, "");
    }

    // --- Intel e1000 path. The kernel maps the BAR + DMA arena of whatever ethernet controller
    // (PCI class 0x020000) it found, and this path drives it ONLY if it is the part this code was
    // written and tested against: the 82540EM, `8086:100E`, QEMU's `e1000`. Until 2026-10-10 anything
    // that was not the RTL8168 above was driven as an e1000 unchecked (backlog/fixed/80 D2) - an e1000e or a
    // NIC of another maker would have been programmed with registers it does not have. Anything else
    // is now NOT driven, and said so with its identity. With no window, no arena or an unknown part we
    // still SERVE the frame interface - with empty replies, link down - so net-stack degrades instead of
    // hanging on a reply (§26.7).
    let window = godspeed::driver::registers(&ctx);
    let card = window.is_some();
    let mmio = known_e1000(&ctx, window);
    // The status answer's first byte. 2: there is a card, and this driver is not one for it. It answered 1 with the link down, and
    // `net` told the operator there was no cable, with one in.
    let state: u8 = if card && mmio.is_none() { 2 } else { 1 };
    let arena = godspeed::driver::arena(&ctx).and_then(|a| lay_out(&ctx, a));

    // NOTE: there is deliberately no `active` boolean here any more. It was a second copy of a fact
    // the two Options already hold (Commandment III), and every site that consulted it then re-asserted
    // that fact with `unwrap()` - a service declaring that its own failure should halt the machine
    // (Commandment V, and the Rule Above The Rules). `if let` binds and proves in the same step, so the
    // fact is checked exactly where it is used and there is no second truth to keep in sync.
    let mut e1000_mac = [0u8; 6];

    if let (Some(m), Some(a)) = (mmio.as_ref(), arena.as_ref()) {

        // Reset to a known state (bring-up on EVERY spawn - Commandments V + IX), wait on the bit.
        m.write32(REG_CTRL, m.read32(REG_CTRL) | CTRL_RST);
        if wait::until(&ctx, RESET_WAIT, || m.read32(REG_CTRL) & CTRL_RST == 0).is_err() {
            ctx.log_fmt(format_args!(
                "nic-driver: e1000 reset did not self-clear in {} ms - continuing from whatever state it is in",
                RESET_WAIT.as_us() / 1000));
        }
        // Bring the link UP (else nothing flows back on the wire).
        m.write32(REG_CTRL, m.read32(REG_CTRL) | CTRL_SLU | CTRL_ASDE);

        let status  = m.read32(REG_STATUS);
        let link_up = (status >> 1) & 1 == 1;
        let ral = m.read32(REG_RAL0);
        let rah = m.read32(REG_RAH0);
        e1000_mac = [
            (ral & 0xff) as u8, ((ral >> 8) & 0xff) as u8, ((ral >> 16) & 0xff) as u8,
            ((ral >> 24) & 0xff) as u8, (rah & 0xff) as u8, ((rah >> 8) & 0xff) as u8,
        ];
        ctx.log_fmt(format_args!(
            "nic-driver: e1000 up  link {}  MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            if link_up { "UP" } else { "down" },
            e1000_mac[0], e1000_mac[1], e1000_mac[2], e1000_mac[3], e1000_mac[4], e1000_mac[5]));

        a.zero();
        // TX ring registers (set up once; descriptors are written per request).
        let tx_ring_phys = a.tx_ring.phys();
        m.write32(REG_TDBAL, (tx_ring_phys & 0xffff_ffff) as u32);
        m.write32(REG_TDBAH, (tx_ring_phys >> 32) as u32);
        m.write32(REG_TDLEN, TX_RING_BYTES);
        m.write32(REG_TDH, 0);
        m.write32(REG_TDT, 0);
        m.write32(REG_TIPG, TIPG_VALUE);
        m.write32(REG_TCTL, TCTL_VALUE);
        // RX ring: descriptors point at the buffers; receiver stays OFF (RCTL=0) until a request
        // needs it, so an idle nic-driver is not burning QEMU-TCG cycles on background traffic.
        for i in 0..RX_RING_COUNT {
            a.rx_ring.write64(i * 16, a.rx_bufs.phys_at(i * RX_BUF_SIZE));
        }
        // HAND THE NIC DESCRIPTORS IT OWNS: buffer address set, and status CLEAR.
        //
        // A descriptor with DD still set reads as "a frame landed here" the moment the receiver is
        // armed. The arena is not guaranteed zeroed, so the very first drain could consume a phantom,
        // advance next-to-clean past a descriptor the NIC had not written, and desync from RDH - after
        // which the ring never recovers. Measured exactly that: ONE frame handed out per driver
        // lifetime, then nothing, while the wire carried thirty.
        //
        // This step was previously done by the per-request ring reset, which also destroyed every
        // frame that had arrived meanwhile - so removing that reset (the right fix) exposed an init
        // that had never done its own job. Doing it here is where it always belonged: arming a ring is
        // an init concern, not something to redo on every request.
        for i in 0..RX_RING_COUNT {
            a.rx_ring.write8(i * 16 + 12, 0);   // status: not done
            a.rx_ring.write8(i * 16 + 13, 0);   // errors
        }
        for i in 0..128usize { m.write32(REG_MTA + i * 4, 0); }
        let rx_ring_phys = a.rx_ring.phys();
        m.write32(REG_RDBAL, (rx_ring_phys & 0xffff_ffff) as u32);
        m.write32(REG_RDBAH, (rx_ring_phys >> 32) as u32);
        m.write32(REG_RDLEN, RX_RING_BYTES);
        m.write32(REG_RDH, 0);
        m.write32(REG_RDT, (RX_RING_COUNT - 1) as u32);

        // ENABLE THE RECEIVER ONCE, AND LEAVE IT ON.
        //
        // It used to be switched on at the top of every drain request and off again at the bottom, so
        // the NIC was deaf except during the microseconds a client happened to be asking - and each
        // drain first wiped every descriptor's status byte, destroying whatever HAD arrived meanwhile.
        // The wire capture is unambiguous about the cost: 12 DHCP replies and 12 ARP frames came back
        // from the server and `net-stack` scanned ZERO frames, so DHCP reported "no offer" and blamed
        // the driver for refusing transmits that had in fact gone out.
        //
        // A NIC is not a device you switch on to ask it a question. The receiver runs, frames land in
        // the ring, and software consumes them at its own pace - that is what the ring is FOR, and it
        // is the silicon's design rather than a policy choice of ours (26.14). The Realtek path in
        // this same file already did exactly this; only e1000 was left as the step-4 stub the module
        // header's Phase 1 list records.
        m.write32(REG_RCTL, RCTL_VALUE);
        ctx.log("nic-driver: serving the frame interface");
    } else {
        // No dwmac arm here. `dwmac::dwmac_main` diverges, so nothing below the backend selector
        // is reachable on a board whose MAC is the DWMAC: the riscv64 message this used to carry could
        // never print there, while reading as a description of the state of a port. A message nobody can observe is worse than
        // no message, because it is evidence of a path that is not taken.
        ctx.log("nic-driver: no Intel e1000 mapped (absent, or a different NIC) - serving empty replies");
    }

    // The frame interface: a request/reply server (§8.2, like examples/reply-server). A one-byte request
    // is an op ([3] status, [4] one frame, [9] batch drain, [5] register dump); any other payload is a
    // frame to transmit, answered with one status byte (see the end of the loop).
    let mut rxbuf = [0u8; FRAME_MAX];
    let mut tx_idx = 0usize;
    // Next RX descriptor to clean. Persists across requests because the RING does - see the drain.
    let mut rx_idx = 0usize;
    // Counts replies that could not be delivered; see `note_reply`.
    let mut reply_fails = 0u32;
    let mut clock = AskClock::new(&ctx);
    loop {
        let req = godspeed::ipc::recv(&ctx);
        let got = clock.now(&ctx);
        // The reply cap is the ONLY authority to answer net-stack (Commandment VII, §8.5).
        let reply_cap = match godspeed::ipc::take_sent_cap(&ctx) {
            Some(c) => c,
            None => {
                match (unanswered(&req), mmio.as_ref(), arena.as_ref()) {
                    (Some(frame), Some(m), Some(a)) => { e1000_transmit(&ctx, m, a, frame, &mut tx_idx); }
                    (Some(_), _, _) => {}
                    (None, _, _) => ctx.log("nic-driver: frame request had no reply cap - dropping"),
                }
                continue;
            }
        };

        // A 1-byte `[3]` STATUS query (the `net` nic-mac diagnostic) is answered with [ok, mac], NOT
        // treated as a frame to transmit (which would stall the caller on the RX poll).
        if { let p = req.payload_bytes(); p.len() == 1 && p[0] == 3 } {
            // EIGHT bytes: [ok, mac(6), LINK]. This replied with seven and no link byte, and the
            // consumer reads `p[7]` after requiring `p.len() >= 8` (`read_link` in the shell,
            // `link_is_up` in net-stack). A seven-byte answer is therefore not "link down" - it is
            // UNREADABLE, and both callers correctly report it as "link state unknown". So on an
            // e1000 the selfcheck's `net lease` gate could never pass: not because the cable was
            // out, but because the driver answered in a shape nothing could parse.
            //
            // The link is read LIVE from the device, as the RTL8168 path already does - STATUS bit 1
            // (LU), the constant this file has always carried for it. A cached or assumed value
            // would re-create the same class of bug one layer up: an answer that is not a
            // measurement.
            let mut sreply = [0u8; 8];
            sreply[0] = state;
            sreply[1..7].copy_from_slice(&e1000_mac);
            sreply[7] = mmio.as_ref()
                .map_or(0, |m| ((m.read32(REG_STATUS) >> 1) & 1) as u8);
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&sreply)), &ctx, &mut reply_fails);
            godspeed::cap::remove(&ctx, reply_cap);
            continue;
        }

        // [11] WHICH LINK (`net list`, `net use`): the cable, the only one this backend has. The radio is refused,
        // as `Radio::choose` refuses one that is not joined.
        if { let p = req.payload_bytes(); p.len() <= 2 && p.first() == Some(&11) } {
            let up = mmio.as_ref().map_or(0, |m| ((m.read32(REG_STATUS) >> 1) & 1) as u8);
            let refused = (req.payload_bytes().get(1) == Some(&1)) as u8;
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&[11, 0, up, up, refused])), &ctx, &mut reply_fails);
            godspeed::cap::remove(&ctx, reply_cap);
            continue;
        }

        // [4] RX-ONLY: take ONE frame if the next descriptor holds one - NO TX, no wait. Mirrors the
        // realtek RX-only so net-stack's collect-frames-after-one-TX DNS path works on both NICs. The
        // receiver is already on (it is enabled once at init and left on).
        if { let p = req.payload_bytes(); p.len() == 1 && p[0] == 4 } {
            let mut n = 0usize;
            if let (Some(m), Some(a)) = (mmio.as_ref(), arena.as_ref()) {
                // Same ring discipline as the batch drain: take the next descriptor the NIC has
                // finished with, hand it straight back, and leave the receiver alone.
                let d = rx_idx * 16;
                if a.rx_ring.read8(d + 12) & RXD_STA_DD != 0 {
                    n = (a.rx_ring.read16(d + 8) as usize).min(FRAME_MAX);
                    a.rx_bufs.read_into(rx_idx * RX_BUF_SIZE, &mut rxbuf[..n]);
                    a.rx_ring.write8(d + 12, 0);
                    a.rx_ring.write64(d, a.rx_bufs.phys_at(rx_idx * RX_BUF_SIZE));
                    m.write32(REG_RDT, rx_idx as u32);
                    rx_idx = (rx_idx + 1) % RX_RING_COUNT;
                }
            }
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&rxbuf[..n])), &ctx, &mut reply_fails);
            godspeed::cap::remove(&ctx, reply_cap);
            continue;
        }

        // [9] BATCH RX DRAIN (e1000): every frame the ring holds, up to BATCH_MAX, formatted as the batch
        // [count:u8][len:u16 LE, bytes]. Unlike the RTL8168 drain it does not poll for more to arrive.
        if { let p = req.payload_bytes(); p.len() == 1 && p[0] == 9 } {
            let mut out = [0u8; BATCH_MSG_MAX];
            let mut opos = 1usize;   // out[0] = frame count
            let mut nfr = 0u8;
            if let (Some(m), Some(a)) = (mmio.as_ref(), arena.as_ref()) {
                // Consume every descriptor the NIC has finished with, from where the last drain left
                // off, and hand each buffer straight back. The ring is shared state between the NIC
                // and this driver; resetting it (as this used to) discards frames already landed.
                //
                // RETURNS WHAT IS THERE, IMMEDIATELY - it does not wait for the network. A driver that
                // blocks until a frame arrives holds a core on someone else's schedule; the caller
                // paces its own polling and carries its own budget.
                while (nfr as usize) < BATCH_MAX {
                    let d = rx_idx * 16;
                    if a.rx_ring.read8(d + 12) & RXD_STA_DD == 0 { break; }   // NIC still owns it
                    let len = (a.rx_ring.read16(d + 8) as usize).min(FRAME_MAX);
                    if opos + 2 + len > out.len() { break; }          // reply full - stop cleanly
                    out[opos..opos + 2].copy_from_slice(&(len as u16).to_le_bytes());
                    opos += 2;
                    a.rx_bufs.read_into(rx_idx * RX_BUF_SIZE, &mut out[opos..opos + len]);
                    opos += len;
                    nfr += 1;
                    // Return the descriptor: clear status, restore its buffer address, then move the
                    // tail onto it. RDT is the last descriptor the NIC may write, so advancing it to
                    // the one just freed is what re-arms the ring.
                    a.rx_ring.write8(d + 12, 0);
                    a.rx_ring.write64(d, a.rx_bufs.phys_at(rx_idx * RX_BUF_SIZE));
                    m.write32(REG_RDT, rx_idx as u32);
                    rx_idx = (rx_idx + 1) % RX_RING_COUNT;
                }

            }
            out[0] = nfr;
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&out[..opos])), &ctx, &mut reply_fails);
            give_way(&ctx);
            godspeed::cap::remove(&ctx, reply_cap);
            clock.answered(&ctx, got, nfr, "e1000");
            continue;
        }

        // [5] REGISTER DUMP (e1000): CTRL/STATUS/RCTL/TCTL/RDH/RDT - chip-tagged (byte 0 = 1 e1000).
        if { let p = req.payload_bytes(); p.len() == 1 && p[0] == 5 } {
            let mut s = [0u8; 25];
            s[0] = 1;                                     // chip: e1000
            if let Some(m) = mmio.as_ref() {
                s[1..5].copy_from_slice(&m.read32(REG_CTRL).to_le_bytes());
                s[5..9].copy_from_slice(&m.read32(REG_STATUS).to_le_bytes());
                s[9..13].copy_from_slice(&m.read32(REG_RCTL).to_le_bytes());
                s[13..17].copy_from_slice(&m.read32(REG_TCTL).to_le_bytes());
                s[17..21].copy_from_slice(&m.read32(REG_RDH).to_le_bytes());
                s[21..25].copy_from_slice(&m.read32(REG_RDT).to_le_bytes());
            }
            note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&s)), &ctx, &mut reply_fails);
            godspeed::cap::remove(&ctx, reply_cap);
            continue;
        }

        // Whether the NIC confirmed the send within TX_CONFIRM_MS - reported in the reply below.
        let mut tx_confirmed = false;
        if let (Some(m), Some(a)) = (mmio.as_ref(), arena.as_ref()) {
            tx_confirmed = e1000_transmit(&ctx, m, a, req.payload_bytes(), &mut tx_idx);

            // TRANSMIT ONLY - no coupled receive. There used to be a bounded wait here for a frame to
            // land in descriptor 0, returned as the answer to the SEND. That is a frame sink attached
            // to an operation with nothing to do with receiving, and any caller that ignored the reply
            // to its own transmit destroyed whatever had just been picked up. Receiving is [4] and [9];
            // the receiver stays armed and the frame waits for one of them.
            // (no RCTL quiesce: the receiver stays on - see the note above)
        }

        // Reply NON-BLOCKING (§8.9): a slow/dead net-stack can never wedge us. Then reclaim the cap
        // slot so a long-running server stays bounded (§26.6).
        //
        // A ONE-BYTE ANSWER, NEVER AN EMPTY ONE.
        //
        // This replied with a zero-length payload, and transmit was the ONLY op in this driver that
        // did - every other one answers with at least a status or a count. Transmit was also the only
        // op whose caller reported no answer: measured at 2241 ms against a 1 s budget, which is the
        // deadline expiring twice (the call, then the reacquire-and-retry). Meanwhile the wire showed
        // those frames going out and the server answering them, so `net-stack` reported "never left
        // the host - the driver refused them" about frames it had sent perfectly well.
        //
        // `fs` reached the same conclusion in its own serve loop and wrote it down there: an empty
        // reply is not an answer in this protocol. Say something.
        //
        // 0 = handed to the NIC and confirmed done; 1 = handed over but not confirmed within
        // TX_CONFIRM_MS. No caller needs the distinction today, but a driver that knows and says
        // nothing is the silent degradation §26.7 forbids.
        let tx_status: u8 = if tx_confirmed { 0 } else { 1 };
        note_reply(godspeed::ipc::try_send_to(&ctx, reply_cap, &Message::from_bytes(&[tx_status])), &ctx, &mut reply_fails);
        godspeed::cap::remove(&ctx, reply_cap);
    }
}
