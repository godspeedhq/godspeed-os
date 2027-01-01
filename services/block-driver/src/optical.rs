// SPDX-License-Identifier: Apache-2.0
//! The CD or DVD drive beside the disk, on another port of the same AHCI controller (backlog/fixed/272). Read only.
//!
//! A disc can take many seconds to be ready and `fs` must not wait for it, so NOTHING HERE WAITS FOR THE DRIVE: a request looks at how far the last
//! command got, starts the next one if the drive is free, and is answered at once. `STATUS_BUSY` means ask again. The port has memory of its own, so a
//! command left running there does not touch the disk's.
//!
//! The commands are the MMC ones an operating system reads a disc with, sent in a PACKET command (ACS) through the port (AHCI 1.3.1, 5.3.7): none of
//! them writes, and none moves the tray.

use core::cell::Cell;

use godspeed::driver::wait::{self, Budget, Since};
use godspeed::driver::{Part, Registers};
use godspeed::ServiceContext;

use super::ahci::{CMD_CR, CMD_FR, CMD_FRE, CMD_ST, ENGINE_STOP_WAIT, PORT_BASE, PORT_STRIDE, PRDT_AT, PX_CI, PX_CLB, PX_CLBU, PX_CMD, PX_FB,
                  PX_FBU, PX_IS, PX_SCTL, PX_SERR, PX_SIG, PX_SSTS, PX_TFD, TFD_BSY, TFD_DRQ};

/// What a port with a packet device says it is.
const SIG_PACKET: u32 = 0xEB14_0101;
/// PxCMD: the device takes packets.
const CMD_PACKET_DEVICE: u32 = 1 << 24;
/// PxIS: the command ended in an error, or the link or the controller failed.
const IS_FAILED: u32 = 1 << 30 | 1 << 29 | 1 << 28 | 1 << 27;
/// In a command's header: it is a packet, and may be fetched ahead.
const HEADER_PACKET: u32 = 1 << 5 | 1 << 7;
/// Where the packet is in the command table.
const PACKET_AT: usize = 0x40;
const ATA_PACKET: u32 = 0xA0;

const INQUIRY: u8 = 0x12;
const TEST_READY: u8 = 0x00;
const REQUEST_SENSE: u8 = 0x03;
const READ_CAPACITY: u8 = 0x25;
const READ_10: u8 = 0x28;
const GET_CONFIGURATION: u8 = 0x46;

/// The size of a block of a data disc.
pub const BLOCK: usize = 2048;
/// The blocks read at a time.
const PIECE: u32 = 8;
pub const DATA_LEN: usize = PIECE as usize * BLOCK;

/// How long one command may run before the port is reset: a drive spins up and retries a scratched place inside one.
const COMMAND_MS: u64 = 20_000;
/// How long a drive may take to come back from a reset.
const RESET_MS: u64 = 10_000;
/// How long what the drive said of its disc is taken as so.
const FRESH_MS: u64 = 1_000;

/// What the drive said of its disc.
#[derive(Clone, Copy, PartialEq)]
pub enum Disc {
    /// It has not been asked, or is getting the disc ready.
    Busy,
    None,
    /// Blocks, and the bytes in one.
    Ready(u32, u32),
    /// The drive's own reason: its sense key and the two codes under it.
    Failed(u8, u8, u8),
}

#[derive(Clone, Copy, PartialEq)]
enum Doing { Nothing, Resetting, Name, Ready, Size, Kind, Read(u32), Why }

pub struct Optical<'a> {
    hba: &'a Registers,
    port: u32,
    cmd_list: Part,
    rx_fis: Part,
    cmd_tbl: Part,
    data: Part,
    armed: Cell<bool>,
    doing: Cell<Doing>,
    since: Cell<Since>,
    /// What was being done when the drive was asked why it failed.
    asked: Cell<Doing>,
    name: Cell<Option<[u8; 24]>>,
    disc: Cell<Disc>,
    /// Blocks and block size, until the drive has also said what kind of disc it is.
    size: Cell<(u32, u32)>,
    /// That kind, by the number MMC gives it (its "profile"); 0 when the drive does not say.
    kind: Cell<u16>,
    at: Cell<Since>,
    /// The first block of the piece in `data`.
    held: Cell<Option<u32>>,
    /// A piece that could not be read, until somebody has been told.
    bad: Cell<Option<u32>>,
    /// Goes up when the drive says its disc may be another one, so that a reader is never given the rest of its file from a different disc.
    which: Cell<u32>,
}

/// The port with a packet device on it, among those the controller has. Read from what the firmware brought up: a port with nothing on it takes 0.6 s
/// to be sure of, and `fs` does not wait for that.
pub fn find(hba: &Registers, ports: u32) -> Option<u32> {
    (0..32).filter(|p| ports >> p & 1 == 1).find(|&p| {
        let base = PORT_BASE + p as usize * PORT_STRIDE;
        hba.read32(base + PX_SSTS) & 0xF == 3 && hba.read32(base + PX_SIG) == SIG_PACKET
    })
}

impl<'a> Optical<'a> {
    pub fn new(ctx: &ServiceContext, hba: &'a Registers, port: u32, [cmd_list, rx_fis, cmd_tbl, data]: [Part; 4]) -> Optical<'a> {
        let now = Since::now(ctx);
        Optical { hba, port, cmd_list, rx_fis, cmd_tbl, data, armed: Cell::new(false), doing: Cell::new(Doing::Nothing), since: Cell::new(now),
                  asked: Cell::new(Doing::Nothing), name: Cell::new(None), disc: Cell::new(Disc::Busy), size: Cell::new((0, 0)), kind: Cell::new(0), at: Cell::new(now), held: Cell::new(None),
                  bad: Cell::new(None), which: Cell::new(1) }
    }

    fn read(&self, off: usize) -> u32 { self.hba.read32(PORT_BASE + self.port as usize * PORT_STRIDE + off) }
    fn write(&self, off: usize, v: u32) { self.hba.write32(PORT_BASE + self.port as usize * PORT_STRIDE + off, v) }

    /// The drive's maker and model in its own words, once it has said them.
    pub fn name(&self) -> Option<[u8; 24]> { self.name.get() }

    /// Which disc this is, for `block`.
    pub fn which(&self) -> u32 { self.which.get() }

    /// What is in the drive.
    pub fn disc(&self, ctx: &ServiceContext) -> Disc {
        self.step(ctx);
        let fresh = self.disc.get() != Disc::Busy && self.at.get().elapsed_ms(ctx) < FRESH_MS;
        if self.doing.get() == Doing::Nothing && !fresh {
            self.disc.set(Disc::Busy);
            if self.name.get().is_none() { self.start(ctx, Doing::Name) } else { self.start(ctx, Doing::Ready) }
        }
        self.disc.get()
    }

    /// Block `lba` of disc `which` into `out`: done, still being read (`None`), or it cannot be.
    pub fn block(&self, ctx: &ServiceContext, which: u32, lba: u32, out: &mut [u8; BLOCK]) -> Option<Result<(), ()>> {
        self.step(ctx);
        if which != self.which.get() { return Some(Err(())); }
        let first = lba - lba % PIECE;
        if self.held.get() == Some(first) {
            self.data.read_into((lba - first) as usize * BLOCK, out);
            return Some(Ok(()));
        }
        if self.bad.get() == Some(first) { self.bad.set(None); return Some(Err(())); }
        if self.doing.get() == Doing::Nothing {
            match self.disc.get() {
                Disc::Ready(blocks, size) if lba < blocks && size as usize == BLOCK => self.start(ctx, Doing::Read(first)),
                Disc::Busy => { self.disc(ctx); }
                _ => return Some(Err(())),
            }
        }
        None
    }

    /// Point the port at this driver's own memory. The engine stops in microseconds; what the drive does is not waited for.
    fn arm(&self, ctx: &ServiceContext) {
        self.write(PX_CMD, self.read(PX_CMD) & !(CMD_ST | CMD_FRE));
        let _ = wait::until(ctx, ENGINE_STOP_WAIT, || self.read(PX_CMD) & (CMD_CR | CMD_FR) == 0);
        let (list, fis) = (self.cmd_list.phys(), self.rx_fis.phys());
        self.write(PX_CLB, list as u32);
        self.write(PX_CLBU, (list >> 32) as u32);
        self.write(PX_FB, fis as u32);
        self.write(PX_FBU, (fis >> 32) as u32);
        self.write(PX_SERR, !0);
        self.write(PX_IS, !0);
        self.write(PX_CMD, self.read(PX_CMD) | CMD_FRE | CMD_PACKET_DEVICE);
        self.armed.set(true);
    }

    /// Reset the link, and leave the drive to come back.
    fn reset(&self, ctx: &ServiceContext) {
        self.write(PX_CMD, self.read(PX_CMD) & !CMD_ST);
        let _ = wait::until(ctx, ENGINE_STOP_WAIT, || self.read(PX_CMD) & CMD_CR == 0);
        self.write(PX_SCTL, self.read(PX_SCTL) & !0xF | 1);
        godspeed::driver::delay::hold(ctx, Budget::ms(2));
        self.write(PX_SCTL, self.read(PX_SCTL) & !0xF);
        self.held.set(None);
        self.now(ctx, Doing::Resetting);
    }

    fn now(&self, ctx: &ServiceContext, doing: Doing) { self.doing.set(doing); self.since.set(Since::now(ctx)); }

    /// Send the packet for `doing`.
    fn start(&self, ctx: &ServiceContext, doing: Doing) {
        if !self.armed.get() { self.arm(ctx); }
        if self.read(PX_TFD) & (TFD_BSY | TFD_DRQ) != 0 || self.read(PX_CI) != 0 { self.reset(ctx); return; }
        let mut packet = [0u8; 12];
        let bytes: u32 = match doing {
            Doing::Name => { packet[0] = INQUIRY; packet[4] = 36; 36 }
            Doing::Ready => { packet[0] = TEST_READY; 0 }
            Doing::Size => { packet[0] = READ_CAPACITY; 8 }
            Doing::Kind => { packet[0] = GET_CONFIGURATION; packet[8] = 8; 8 }
            Doing::Why => { packet[0] = REQUEST_SENSE; packet[4] = 18; 18 }
            Doing::Read(first) => {
                let n = match self.disc.get() { Disc::Ready(blocks, _) => blocks.saturating_sub(first).min(PIECE), _ => 0 };
                if n == 0 { self.bad.set(Some(first)); return; }
                packet[0] = READ_10;
                packet[2..6].copy_from_slice(&first.to_be_bytes());
                packet[7..9].copy_from_slice(&(n as u16).to_be_bytes());
                n * BLOCK as u32
            }
            Doing::Nothing | Doing::Resetting => return,
        };
        // The one buffer is about to be written over.
        if bytes > 0 { self.held.set(None); }
        let table = self.cmd_tbl.phys();
        self.cmd_list.write32(0, 5 | HEADER_PACKET | ((bytes > 0) as u32) << 16);
        self.cmd_list.write32(4, 0);
        self.cmd_list.write32(8, table as u32);
        self.cmd_list.write32(12, (table >> 32) as u32);
        for i in 0..(PRDT_AT / 4) { self.cmd_tbl.write32(i * 4, 0); }
        // The command, with its "by DMA" feature when there is data, and the byte count some controllers look at.
        self.cmd_tbl.write32(0, 0x27 | 0x80 << 8 | ATA_PACKET << 16 | ((bytes > 0) as u32) << 24);
        self.cmd_tbl.write32(4, (bytes & 0xFF) << 8 | (bytes >> 8 & 0xFF) << 16);
        for (i, b) in packet.iter().enumerate() { self.cmd_tbl.write8(PACKET_AT + i, *b); }
        if bytes > 0 {
            let to = self.data.phys();
            self.cmd_tbl.write32(PRDT_AT, to as u32);
            self.cmd_tbl.write32(PRDT_AT + 4, (to >> 32) as u32);
            self.cmd_tbl.write32(PRDT_AT + 8, 0);
            self.cmd_tbl.write32(PRDT_AT + 12, bytes - 1);
        }
        self.write(PX_IS, !0);
        self.write(PX_CMD, self.read(PX_CMD) | CMD_ST);
        self.write(PX_CI, 1);
        self.now(ctx, doing);
    }

    fn ready(&self, ctx: &ServiceContext) { let (blocks, size) = self.size.get(); self.say(ctx, Disc::Ready(blocks, size)); }

    fn say(&self, ctx: &ServiceContext, disc: Disc) { self.disc.set(disc); self.at.set(Since::now(ctx)); self.doing.set(Doing::Nothing); }

    /// Take in what the drive has done since it was last looked at.
    fn step(&self, ctx: &ServiceContext) {
        let doing = self.doing.get();
        match doing {
            Doing::Nothing => return,
            Doing::Resetting => {
                if self.read(PX_SSTS) & 0xF == 3 && self.read(PX_TFD) & (TFD_BSY | TFD_DRQ) == 0 {
                    self.write(PX_SERR, !0);
                    self.disc.set(Disc::Busy);
                    self.doing.set(Doing::Nothing);
                } else if self.since.get().elapsed_ms(ctx) > RESET_MS {
                    self.say(ctx, Disc::Failed(0xFF, 0, 0));
                }
                return;
            }
            _ => {}
        }
        let failed = self.read(PX_IS) & IS_FAILED != 0;
        if !failed && self.read(PX_CI) & 1 != 0 {
            if self.since.get().elapsed_ms(ctx) > COMMAND_MS {
                ctx.log_fmt(format_args!("block-driver: the disc drive on port {} did not finish a command in {} s; resetting it", self.port, COMMAND_MS / 1000));
                if let Doing::Read(first) = doing { self.bad.set(Some(first)); }
                self.reset(ctx);
            }
            return;
        }
        if failed || self.read(PX_TFD) & 1 != 0 {
            // The engine stopped on the error: stop it properly, clear what it latched, and ask why.
            self.write(PX_CMD, self.read(PX_CMD) & !CMD_ST);
            let _ = wait::until(ctx, ENGINE_STOP_WAIT, || self.read(PX_CMD) & CMD_CR == 0);
            self.write(PX_SERR, !0);
            self.write(PX_IS, !0);
            self.doing.set(Doing::Nothing);
            if doing == Doing::Why { self.say(ctx, Disc::Failed(0xFF, 0, 0)); return; }
            self.asked.set(doing);
            self.start(ctx, Doing::Why);
            return;
        }
        match doing {
            Doing::Name => {
                let mut name = [0u8; 24];
                self.data.read_into(8, &mut name);
                for b in name.iter_mut() { if !(0x20..0x7F).contains(b) { *b = b' '; } }
                self.name.set(Some(name));
                self.start(ctx, Doing::Ready);
            }
            Doing::Ready => self.start(ctx, Doing::Size),
            Doing::Size => {
                let word = |at| self.data.read32(at).swap_bytes();
                self.size.set((word(0).saturating_add(1), word(4)));
                self.start(ctx, Doing::Kind);
            }
            Doing::Kind => {
                self.kind.set((self.data.read8(6) as u16) << 8 | self.data.read8(7) as u16);
                self.ready(ctx);
            }
            Doing::Read(first) => { self.held.set(Some(first)); self.doing.set(Doing::Nothing); }
            Doing::Why => {
                let (key, code, more) = (self.data.read8(2) & 0xF, self.data.read8(12), self.data.read8(13));
                let asked = self.asked.get();
                if key == 6 { self.which.set(self.which.get().wrapping_add(1)); }
                else if let Doing::Read(first) = asked { self.bad.set(Some(first)); }
                match (key, code) {
                    // No disc in it.
                    (2, 0x3A) => self.say(ctx, Disc::None),
                    // It is getting ready, or the disc was changed: ask again.
                    (2, 0x04) | (6, _) => { self.disc.set(Disc::Busy); self.doing.set(Doing::Nothing); }
                    // An old drive that does not know that question; its disc is read all the same.
                    _ if asked == Doing::Kind => { self.kind.set(0); self.ready(ctx); }
                    _ if matches!(asked, Doing::Read(_)) => self.doing.set(Doing::Nothing),
                    _ => self.say(ctx, Disc::Failed(key, code, more)),
                }
            }
            Doing::Nothing | Doing::Resetting => {}
        }
    }
}

/// Answer one question about the disc, at once.
pub fn serve(ctx: &ServiceContext, drive: Option<&Optical>, p: &[u8], reply: crate::Reply) {
    use crate::{OP_DISC, STATUS_BUSY, STATUS_ERR, STATUS_OK};
    if p[0] == OP_DISC {
        let mut out = [0u8; 43];
        out[0] = STATUS_OK;
        if let Some(d) = drive {
            let (state, blocks, size, why) = match d.disc(ctx) {
                Disc::None => (1, 0, 0, [0; 3]),
                Disc::Ready(blocks, size) => (2, blocks, size, [0; 3]),
                Disc::Failed(key, code, more) => (3, 0, 0, [key, code, more]),
                Disc::Busy => (4, 0, 0, [0; 3]),
            };
            out[1] = state;
            out[2..6].copy_from_slice(&d.which().to_le_bytes());
            out[6..10].copy_from_slice(&blocks.to_le_bytes());
            out[10..14].copy_from_slice(&size.to_le_bytes());
            out[14..17].copy_from_slice(&why);
            out[17..41].copy_from_slice(&d.name().unwrap_or([b' '; 24]));
            if state == 2 { out[41..43].copy_from_slice(&d.kind.get().to_le_bytes()); }
        }
        reply.send(ctx, &out);
        return;
    }
    let (Some(d), Some(at)) = (drive, p.get(1..9)) else { reply.send(ctx, &[STATUS_ERR]); return; };
    let word = |i: usize| u32::from_le_bytes([at[i], at[i + 1], at[i + 2], at[i + 3]]);
    let mut block = [0u8; BLOCK];
    match d.block(ctx, word(0), word(4), &mut block) {
        Some(Ok(())) => {
            let mut out = [STATUS_OK; 1 + BLOCK];
            out[1..].copy_from_slice(&block);
            reply.send(ctx, &out);
        }
        Some(Err(())) => { reply.send(ctx, &[STATUS_ERR]); }
        None => { reply.send(ctx, &[STATUS_BUSY]); }
    }
}
