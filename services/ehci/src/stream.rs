// SPDX-License-Identifier: Apache-2.0
//! A stream from a bound device: the packets of an isochronous IN endpoint, as a camera sends its pictures (`backlog/fixed/203`).
//!
//! Such an endpoint has a place in every microframe, 8000 a second, and nothing is sent twice. So the controller works through a ring of
//! places by itself (its PERIODIC schedule, which nothing else here uses), and the driver collects what came, up to 64 KiB at a time
//! beside one message (CLAUDE.md 8.5). What it does not collect in time is lost, and counted.
//!
//! **The device sends only while it is read.** This host puts the device's interface in its sending setting when a stream starts and takes it
//! out when it stops, and it stops one by itself when nobody has collected for `UNREAD`: a camera whose driver died is off again.
//!
//! One stream at a time. High speed only: a slower device behind a hub needs split transactions of another kind.

use godspeed as gs;
use godspeed::driver::bus::wire as usbfn;
use godspeed::driver::wait::{Budget, Since};
use godspeed::ServiceContext;

use crate::bound::Hw;
use crate::{wait as wait_reg, OP_CTRLDSSEGMENT, OP_USBCMD, OP_USBSTS};

const OP_FRINDEX: usize = 0x0C;
const OP_PERIODICLISTBASE: usize = 0x14;
const CMD_PSE: u32 = 1 << 4; // Periodic Schedule Enable
const STS_PSS: u32 = 1 << 14; // Periodic Schedule Status

/// The controller's own list has a place for each of 1024 frames; ours are used over and over in it.
const LIST: usize = 1024;
const LIST_BYTES: usize = LIST * 4;
/// Places in the ring, a frame of 8 microframes each: fewer when the packets are large.
const FRAMES: usize = 128;
/// Fewer than this is less time than a driver may take to come back.
const FRAMES_MIN: usize = 32;
/// A place's descriptor (EHCI 1.0 3.3, with the upper addresses of appendix B): 92 bytes, and it may not cross a page.
const ITD: usize = 128;
const DATA_BYTES: usize = 512 * 1024;
const DATA: usize = LIST_BYTES + FRAMES * ITD;
/// The stream's part of the arena.
pub const BYTES: usize = DATA + DATA_BYTES;

const ACTIVE: u32 = 1 << 31;
const ERRORS: u32 = 7 << 28;
/// How long a stream nobody collects from goes on.
const UNREAD: Budget = Budget::ms(2_000);

pub struct Stream {
    /// Whose it is (`bound::Bound::gen`), and the interface that is sending.
    pub gen: u32,
    pub interface: u8,
    addr: u8,
    ep: u8,
    /// The endpoint's packet size, how many of them a microframe carries, and both together.
    mps: u32,
    mult: u32,
    per: usize,
    /// Places in use, a power of two, and the next one to collect.
    frames: usize,
    next: usize,
    /// Whether a place has been used yet: those the controller had passed before it began are not packets lost.
    begun: bool,
    read: Since,
    /// Its driver is another now, or gone.
    pub abandoned: bool,
}

impl Stream {
    /// `packet` is the endpoint's `wMaxPacketSize` as its descriptor writes it, with the packets a microframe carries in bits 12:11.
    /// `None`: more than the ring holds for long enough, or not an IN endpoint.
    pub fn new(ctx: &ServiceContext, gen: u32, interface: u8, addr: u8, ep: u8, packet: u16) -> Option<Stream> {
        let (mps, mult) = (packet as u32 & 0x7FF, (packet as u32 >> 11 & 3) + 1);
        let per = (mps * mult) as usize;
        if ep & 0x80 == 0 || ep & 0x0F == 0 || !(1..=1024).contains(&mps) || mult > 3 { return None; }
        let fit = (DATA_BYTES / (8 * per)).min(FRAMES);
        let frames = 1 << (usize::BITS - 1 - fit.leading_zeros());
        (frames >= FRAMES_MIN).then(|| Stream { gen, interface, addr, ep: ep & 0x0F, mps, mult, per, frames, next: 0, begun: false, read: Since::now(ctx), abandoned: false })
    }

    pub fn unread(&self, ctx: &ServiceContext) -> bool { self.abandoned || self.read.passed(ctx, UNREAD) }

    /// Lay the ring out and run it.
    pub fn start(&mut self, ctx: &ServiceContext, hw: &Hw) {
        stop(ctx, hw);
        for i in 0..self.frames { self.fill(hw, i); }
        for i in 0..LIST {
            // Type 0 is an isochronous descriptor, and bit 0 clear says there is one.
            hw.dma.stream.write32(i * 4, hw.dma.stream.phys_at(LIST_BYTES + i % self.frames * ITD) as u32 & !0x1F);
        }
        let (mmio, op) = (hw.mmio, hw.op);
        mmio.write32(op + OP_CTRLDSSEGMENT, 0);
        mmio.write32(op + OP_PERIODICLISTBASE, hw.dma.stream.phys() as u32);
        (self.next, self.begun) = (frame(hw) % self.frames, false);
        mmio.write32(op + OP_USBCMD, mmio.read32(op + OP_USBCMD) | CMD_PSE);
        wait_reg(ctx, mmio, op + OP_USBSTS, STS_PSS, true);
        self.read = Since::now(ctx);
    }

    /// Write place `i`'s descriptor: its eight packets one after another in the ring's data.
    fn fill(&self, hw: &Hw, i: usize) {
        let (part, itd) = (&hw.dma.stream, LIST_BYTES + i * ITD);
        let first = part.phys_at(DATA + i * 8 * self.per) as u32;
        part.write32(itd, 1); // nothing after it in this frame
        for p in 0..7u32 {
            // The endpoint, its direction and its size ride in the low bits of the first three page addresses.
            let low = match p { 0 => (self.ep as u32) << 8 | self.addr as u32, 1 => 1 << 11 | self.mps, 2 => self.mult, _ => 0 };
            part.write32(itd + 0x24 + p as usize * 4, ((first & !0xFFF) + p * 0x1000) | low);
            part.write32(itd + 0x40 + p as usize * 4, 0);
        }
        self.arm(hw, i);
    }

    /// Give place `i` back to the controller.
    fn arm(&self, hw: &Hw, i: usize) {
        let part = &hw.dma.stream;
        let first = part.phys_at(DATA + i * 8 * self.per) as usize & 0xFFF;
        for u in 0..8 {
            let at = first + u * self.per;
            part.write32(LIST_BYTES + i * ITD + 4 + u * 4, ACTIVE | (self.per as u32) << 16 | (at as u32 >> 12) << 12 | at as u32 & 0xFFF);
        }
    }

    /// Hand what came since the last time to the one who holds `reply`, beside it: each packet as its length (2 bytes, LE) and its bytes. Returns how
    /// many packets were lost, which is at least one each time the ring ran full, and how many came damaged.
    pub fn collect(&mut self, ctx: &ServiceContext, hw: &Hw, reply: gs::cap::Cap) -> Result<(u32, u32), gs::Error> {
        let room = gs::attach::room(ctx, reply)?;
        self.read = Since::now(ctx);
        let part = &hw.dma.stream;
        let token = |i: usize, u: usize| part.read32(LIST_BYTES + i * ITD + 4 + u * 4);
        let now = frame(hw);
        // A place the controller comes to next that it has used already: it has been round, and which is oldest is not known.
        if (0..8).all(|u| token((now + 2) % self.frames, u) & ACTIVE == 0) {
            let lost = self.frames as u32 * 8;
            self.start(ctx, hw);
            return Ok((lost, 0));
        }
        let (mut lost, mut bad) = (0, 0);
        let (mut buf, mut n, mut sent) = ([0u8; 4096], 0, 0);
        // The frame being worked on, and the one before it, whose last word may still be on its way to memory, are left for the next time.
        let end = (now + self.frames - 1) % self.frames;
        while self.next != end && sent + n + 8 * (2 + self.per) <= room {
            for u in 0..8 {
                let t = token(self.next, u);
                if t & ACTIVE != 0 { lost += self.begun as u32; continue; }
                self.begun = true;
                // A damaged packet's length is not to be trusted, nor its bytes: counted, and not handed over.
                if t & ERRORS != 0 { bad += 1; continue; }
                let len = ((t >> 16) as usize & 0xFFF).min(self.per);
                if len == 0 { continue; }
                if n + 2 + len > buf.len() {
                    gs::attach::write(ctx, reply, sent, &buf[..n])?;
                    (sent, n) = (sent + n, 0);
                }
                buf[n..n + 2].copy_from_slice(&(len as u16).to_le_bytes());
                part.read_into(DATA + (self.next * 8 + u) * self.per, &mut buf[n + 2..n + 2 + len]);
                n += 2 + len;
            }
            self.arm(hw, self.next);
            self.next = (self.next + 1) % self.frames;
        }
        gs::attach::write(ctx, reply, sent, &buf[..n])?;
        Ok((lost, bad))
    }
}

/// The bytes of the request that starts a stream (`usbfn::OP_STREAM_START`): interface, its sending setting, endpoint, packet size.
pub fn asked(p: &[u8]) -> Option<(u8, u8, u8, u16)> {
    match *p { [usbfn::OP_STREAM_START, interface, setting, ep, lo, hi] if setting != 0 => Some((interface, setting, ep, u16::from_le_bytes([lo, hi]))), _ => None }
}

/// The frame the controller is in.
fn frame(hw: &Hw) -> usize { (hw.mmio.read32(hw.op + OP_FRINDEX) >> 3) as usize % LIST }

/// Stop the periodic schedule, and wait until the controller says it has.
pub fn stop(ctx: &ServiceContext, hw: &Hw) {
    let (mmio, op) = (hw.mmio, hw.op);
    mmio.write32(op + OP_USBCMD, mmio.read32(op + OP_USBCMD) & !CMD_PSE);
    wait_reg(ctx, mmio, op + OP_USBSTS, STS_PSS, false);
}
