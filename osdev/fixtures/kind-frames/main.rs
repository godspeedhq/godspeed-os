// SPDX-License-Identifier: Apache-2.0
//! kind-frames: QEMU's network card (Intel 82540EM, 8086:100e), driven by a package and answering for the machine's network.

#![deny(unsafe_code)]
#![no_std]
#![no_main]

use godspeed::driver::net::{self, FRAME_MAX};
use godspeed::driver::{wait, Part, Registers};
use godspeed::{self as gs, ServiceContext};

// Registers, by the names Intel's manual gives them (8254x software developer's manual, 13.4).
const CTRL: usize = 0x0000;
const STATUS: usize = 0x0008;
const RCTL: usize = 0x0100;
const TCTL: usize = 0x0400;
const TIPG: usize = 0x0410;
const RDBAL: usize = 0x2800;
const TDBAL: usize = 0x3800;
// Past each ring's base: its high half, its length, its head and its tail.
const HIGH: usize = 0x04;
const LEN: usize = 0x08;
const HEAD: usize = 0x10;
const TAIL: usize = 0x18;
const MTA: usize = 0x5200;
const RAL0: usize = 0x5400;
const RAH0: usize = 0x5404;

const RX: usize = 224;
const TX: usize = 16;
const BUF: usize = 2048;
const DONE: u8 = 1;

struct E1000 {
    regs: Registers,
    rx_ring: Part,
    rx: Part,
    tx_ring: Part,
    tx: Part,
    /// The next descriptor of each ring that is this driver's to look at.
    rx_at: usize,
    tx_at: usize,
}

impl E1000 {
    /// Reset it and hand it its rings, or say why not.
    fn start(ctx: &ServiceContext) -> Result<E1000, &'static str> {
        let regs = gs::driver::registers(ctx).ok_or("no device was granted")?;
        let mut room = gs::driver::arena(ctx).ok_or("no DMA memory was granted")?.layout();
        let mut take = |name, len| room.take(name, len, 4096).map_err(|_| "its DMA memory is too small");
        let c = E1000 {
            rx_ring: take("rx ring", RX * 16)?,
            tx_ring: take("tx ring", TX * 16)?,
            rx: take("rx buffers", RX * BUF)?,
            tx: take("tx buffers", TX * BUF)?,
            regs,
            rx_at: 0,
            tx_at: 0,
        };
        let r = &c.regs;
        r.write32(CTRL, r.read32(CTRL) | 1 << 26);
        wait::until(ctx, wait::Budget::ms(100), || r.read32(CTRL) & 1 << 26 == 0).map_err(|_| "it did not come out of reset")?;
        r.write32(CTRL, r.read32(CTRL) | 1 << 6 | 1 << 5); // set link up, find the speed
        for i in 0..128 { r.write32(MTA + i * 4, 0); }
        c.rx_ring.zero();
        c.tx_ring.zero();
        for i in 0..RX { c.rx_ring.write64(i * 16, c.rx.phys_at(i * BUF)); }
        // Every send descriptor starts as one the card has finished with.
        for i in 0..TX { c.tx_ring.write64(i * 16, c.tx.phys_at(i * BUF)); c.tx_ring.write8(i * 16 + 12, DONE); }
        for (base, ring, n, tail) in [(RDBAL, &c.rx_ring, RX, RX - 1), (TDBAL, &c.tx_ring, TX, 0)] {
            r.write32(base, ring.phys() as u32);
            r.write32(base + HIGH, (ring.phys() >> 32) as u32);
            r.write32(base + LEN, (n * 16) as u32);
            r.write32(base + HEAD, 0);
            r.write32(base + TAIL, tail as u32);
        }
        r.write32(TIPG, 10 | 8 << 10 | 6 << 20);
        r.write32(TCTL, 1 << 1 | 1 << 3 | 0x0F << 4 | 0x40 << 12); // on, pad short frames
        r.write32(RCTL, 1 << 1 | 1 << 15 | 1 << 26); // on, broadcasts, without the checksum
        Ok(c)
    }
}

impl net::Card for E1000 {
    fn address(&mut self) -> [u8; 6] {
        let (l, h) = (self.regs.read32(RAL0).to_le_bytes(), self.regs.read32(RAH0).to_le_bytes());
        [l[0], l[1], l[2], l[3], h[0], h[1]]
    }

    fn link(&mut self) -> bool { self.regs.read32(STATUS) & 1 << 1 != 0 }

    fn send(&mut self, frame: &[u8]) -> bool {
        let d = self.tx_at * 16;
        // Still the card's: every buffer is waiting to go out.
        if self.tx_ring.read8(d + 12) & DONE == 0 { return false; }
        self.tx.write_from(self.tx_at * BUF, frame);
        self.tx_ring.write8(d + 12, 0);
        self.tx_ring.write16(d + 8, frame.len() as u16);
        self.tx_ring.write8(d + 11, 1 | 1 << 1 | 1 << 3); // the whole frame, add the checksum, say when done
        self.tx_at = (self.tx_at + 1) % TX;
        self.regs.write32(TDBAL + TAIL, self.tx_at as u32);
        true
    }

    fn receive(&mut self, into: &mut [u8]) -> usize {
        let d = self.rx_at * 16;
        if self.rx_ring.read8(d + 12) & DONE == 0 { return 0; }
        let n = (self.rx_ring.read16(d + 8) as usize).min(FRAME_MAX);
        self.rx.read_into(self.rx_at * BUF, &mut into[..n]);
        // Handed back to the card, which may write up to the tail.
        self.rx_ring.write8(d + 12, 0);
        self.regs.write32(RDBAL + TAIL, self.rx_at as u32);
        self.rx_at = (self.rx_at + 1) % RX;
        n
    }
}

// `#[no_mangle]` is what lets the loader find the entry point, and counts as unsafe code; nothing else here may be.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    match E1000::start(&ctx) {
        Ok(mut card) => {
            ctx.log("kind-frames: drives 8086:100e and answers for the network");
            net::serve(&ctx, &mut card)
        }
        Err(why) => {
            ctx.log_fmt(format_args!("kind-frames: nothing to drive - {why}"));
            gs::ipc::park(&ctx)
        }
    }
}
