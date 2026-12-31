// SPDX-License-Identifier: Apache-2.0
//! The devices this host binds for drivers of their own (one at first, 2026-10-23; eight since 2026-12-30): what `xhci` and `dwc2` do for a USB device
//! an installed driver package names (`hw_usb`, `docs/developer-services-design.md` 13.1), done on the USB 2.0
//! controller - the T630's back sockets, behind its rate-matching hub, or a device straight on any root port, every one
//! watched (`root_ports` in `main.rs`).
//!
//! A device whose first interface is not a hub's, a keyboard's or mouse's (`bindable`) is addressed, configured,
//! its bulk and interrupt endpoints found, and reported to the supervisor
//! (`usbdev`, as host `HOST_EHCI`, or `HOST_EHCI2` on a second controller), which starts the package that names it and sends this host a capability to it
//! (`usbdev::DRIVER`). This host makes a capability for the device and gives it to that driver, and to nobody else.
//! The driver asks for the device's transfers through it, in the function protocol (`godspeed_sdk::usbfn`, through
//! `gs::driver::bus`): who it is and where, control transfers on its default endpoint, and its bulk and interrupt endpoints. The
//! kernel stamps each request with the device it is for; a request without that stamp is refused, whoever sends it
//! (`docs/usb-device-capability-design.md`).
//!
//! **What is different from `xhci`, recorded rather than hidden (26.7).** This host sends `NOTE_BULK_IN` only to a driver that
//! asked (`OP_BULK_NOTIFY`), as the WiFi dongle's does; its bulk IN is then in the schedule between requests (`Host::resume`).
//! For any other a bulk IN is asked for, and the host waits up to `IN_WAIT` for the device to answer and says
//! what came, nothing included - a driver asks again. It never sends `NOTE_RADIO`: a device bound afresh is a new capability.
//! `OP_REPLUG` is refused, as `xhci` refuses it.
//!
//! Every transfer is the controller's own async schedule, one queue head at a time, exactly as `control` in
//! `main.rs` has always run: each transfer's queue head and descriptor live in a part of the arena of their own, so one
//! never disturbs another's, or the keyboard's. An IN the device did not answer in time stays as it is until its driver asks
//! again (`Pipe`). While keyboards are polled, the schedule is pointed back at their ring
//! after each transfer (`point_async`).

use core::cell::Cell;

use godspeed as gs;
use godspeed::driver::wait::{Budget, Since};
use godspeed::driver::{delay, Registers};
use godspeed_usb::{devlist, sockets::Sockets, usbdev};
use godspeed::driver::bus::wire as usbfn;
use godspeed::{ipc::Message, ServiceContext};

use crate::hubs::{self, Hubs};
use crate::stream::{self, Stream};
use crate::{await_hw, control_data, pick_up, wait as wait_reg, Ep, Parts, CMD_ASE, CMD_IAAD, DATA_BUF, OP_ASYNCLISTADDR,
            OP_CTRLDSSEGMENT, OP_USBCMD, OP_USBSTS, QH_BYTES, QTD_ACTIVE, QTD_BYTES, QTD_DATA, QTD_HALTED, QTD_SETUP, QTD_STATUS, RECOVERY, STS_ASS, STS_IAA};

/// The devices bound at once. Another is read and listed, and not bound.
const MAX: usize = usbdev::MAX;
/// The address the first bound device is given; the others follow. Clear of the hub (1) and the keyboard and mouse (2
/// and 3, `scan_devices`), so binding never moves a device the HID path addressed.
const BOUND_ADDR: u8 = 110;
/// Where a device this host does not bind is moved: off the default address 0, which every later device is first
/// read at, and off the bound ones'. Nothing is ever sent here, so several devices parked together do not matter.
const PARK_ADDR: u8 = 101;
/// The address of the hub in place `i` of the table (`hubs::Hubs`): the first is 1, the others clear of the rest.
pub fn hub_addr(i: usize) -> u8 { if i == 0 { 1 } else { HUB_ADDR + i as u8 } }
const HUB_ADDR: u8 = 20;
const _: () = assert!(HUB_ADDR as usize + hubs::MAX < PARK_ADDR as usize);
const _: () = assert!(PARK_ADDR < BOUND_ADDR && BOUND_ADDR as usize + MAX <= 128);

/// How long an IN waits for the device before it says nothing came. A device with nothing to send NAKs; this
/// host has no notice to send when it has something, so the driver's next ask is how it learns.
const IN_WAIT: Budget = Budget::ms(20);
/// How long a bulk OUT may take: a device NAKing an OUT is busy, and the driver's request to this host is bounded at
/// 2 s (`gs::driver::bus`), which this stays well inside.
const BULK_OUT_WAIT: Budget = Budget::ms(1_000);
/// The most of a configuration descriptor this host reads to find a device's endpoints. Its driver may read all of it.
const CONFIG_MAX: usize = 0x200;

// The bulk part of the arena (`Parts::bulk`), for the one bulk OUT at a time: a queue head and a transfer descriptor, and a
// page for the data, page-aligned so a transfer up to 4 KiB needs only the descriptor's first buffer pointer.
const BULK_QH: usize = 0x000;
const PIPE_QTD: usize = 0x060;
const _: () = assert!(QH_BYTES <= PIPE_QTD && PIPE_QTD % 32 == 0);
const BULK_OUT_BUF: usize = 0x1000;
/// The bulk part's size: the structures' page and the buffer.
pub const BULK_BYTES: usize = 0x2000;
// ...and what each bound device has of its own, since its IN transfers outlive a request: in the pipes part (`Parts::pipes`) a
// queue head and descriptor for its bulk IN and for its interrupt IN, with that one's data; in the ins part (`Parts::ins`) a
// page for the bulk IN's data.
const PIPE_STRIDE: usize = 0x800;
const PIPE_BULK: usize = 0x000;
const PIPE_INT: usize = 0x100;
const PIPE_INT_BUF: usize = 0x200;
const _: () = assert!(PIPE_QTD + QTD_BYTES <= PIPE_INT && PIPE_INT_BUF + usbfn::INTERRUPT_MAX <= PIPE_STRIDE && 0x1000 % PIPE_STRIDE == 0);
pub const PIPES_BYTES: usize = MAX * PIPE_STRIDE;
pub const INS_BYTES: usize = MAX * 0x1000;
const _: () = assert!(usbfn::BULK_IN_MAX <= 0x1000 && usbfn::BULK_OUT_MAX <= 0x1000);

/// An IN endpoint of a bound device, and the transfer the controller holds for it.
///
/// A transfer the device has not answered is NOT thrown away when its wait is over: its queue head keeps the place, and the next
/// request goes on from there. A device behind the hub's translator may have handed the hub its data already, and starting
/// over would lose it.
#[derive(Clone, Copy)]
struct Pipe {
    /// The endpoint's address, 0 for none, and its packet size.
    addr: u8,
    mps: u16,
    /// The data toggle the next transfer starts with.
    toggle: u32,
    /// The length of the transfer the controller holds, while it holds one.
    armed: Option<u16>,
}

impl Pipe {
    const NONE: Pipe = Pipe { addr: 0, mps: 0, toggle: 0, armed: None };
    /// The device starts this endpoint at DATA0 again.
    fn restart(&mut self) { (self.toggle, self.armed) = (0, None); }
}

/// The polled endpoints' ring in the poll part, `slots` queue heads `POLL_STRIDE` apart, which the schedule goes back to after a transfer.
#[derive(Clone, Copy)]
pub struct Ring { pub slots: usize }

/// The hardware the requests are served on.
pub struct Hw<'a> {
    pub mmio: &'a Registers,
    pub dma: &'a Parts,
    pub op: usize,
    pub said: &'a Cell<bool>,
}

/// A bound device: who it is, how it is reached, and its endpoints.
#[derive(Clone, Copy)]
pub struct Bound {
    pub vid: u16,
    pub pid: u16,
    pub gen: u32,
    /// Its first interface's class.
    class: u8,
    /// Whether the screen says it is here, or need not.
    shown: bool,
    /// Its default endpoint at its own address, with its speed and, below a hub, the hub's translator.
    ep0: Ep,
    /// The root port it is on, from 1, and the socket behind it (`hubs::Hub::socket`; 0 when it is on the root port itself).
    pub root: u8,
    pub hub_port: u8,
    /// Its first interface's first bulk IN and first interrupt IN, and its bulk OUTs in descriptor order.
    bulk_in: Pipe,
    int_in: Pipe,
    outs: [u8; 4],
    out_mps: [u16; 4],
    n_out: u8,
    out_toggle: [u32; 4],
    /// The resource its driver's capability is to, once a driver was given one. A new driver gets a new one, and the
    /// last one's capability is revoked; so is the driver's when the device leaves.
    res: Option<u64>,
    /// That driver's endpoint, to tell it of a transfer that came (`usbfn::NOTE_BULK_IN`), and whether it asked to be told
    /// (`usbfn::OP_BULK_NOTIFY`). Its bulk IN is then armed all the time, in the schedule beside the polled endpoints.
    driver: Option<gs::cap::Cap>,
    notify: bool,
    /// The bytes that came and were not collected yet; whether the endpoint halted instead; and whether that is still to be told.
    came: Option<u16>,
    halted: bool,
    untold: bool,
    /// Times the armed bulk IN was picked up where it stopped (`pick_up`), since the last that ended well.
    picked_up: u32,
    /// Its driver's control transfers that failed, said at each power of two.
    failed: u32,
}

/// How long a device already plugged in may take to turn up. A hub gives its sockets power when it is set up, and a memory stick in the
/// ThinkPad's dock then took 4 s to appear.
const SETTLED_MS: u64 = 8_000;

/// What the screen calls it.
impl core::fmt::Display for Bound {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self.class {
            0x08 => f.write_str("storage"),
            0x0E => f.write_str("a camera"),
            _ => write!(f, "device {:04x}:{:04x}", self.vid, self.pid),
        }
    }
}

/// What this host has bound, and what it last told the supervisor.
pub struct Host {
    /// Which host this is (`usbdev::HOST_*`).
    me: u8,
    dev: [Option<Bound>; MAX],
    /// The last report that got through, `None` before the first.
    last: Option<usbdev::Report>,
    /// Bindings made, and which life of this host this is (`ctx.instance()`), so a restarted host's
    /// gens differ from the dead one's whatever the clock does (backlog/fixed/84 C2).
    binds: u32,
    instance: u32,
    report_said: bool,
    /// A request without the device's capability was refused, and said once.
    refused_said: bool,
    /// The one stream this host carries, and whose it is (`stream.rs`).
    stream: Option<Stream>,
    /// Since this host started: what turns up at first ([`SETTLED_MS`]) was there before it, and is not news.
    began: Since,
    /// What is in each socket, and what the operator switched off (`hardware <device> off`).
    pub socks: Sockets,
    /// The root port the hub is on, from 1, while `enumerate_hub` runs.
    pub hub_root: u8,
    /// That hub, and those behind it.
    pub hubs: Hubs,
}

impl Host {
    pub fn new(ctx: &ServiceContext) -> Host {
        Host { me: crate::host(ctx), dev: [None; MAX], last: None, binds: 0, instance: ctx.instance(), report_said: false, refused_said: false, stream: None, began: Since::now(ctx),
               socks: Sockets::new(crate::host(ctx)), hub_root: 0, hubs: Hubs::NONE }
    }

    /// The next binding's number (`usbdev::Report::gen`).
    fn next_gen(&mut self) -> u32 {
        // The instance in the high 16 bits, this instance's bind count in the low 16, never 0 - the shape
        // `godspeed_wifi::usbfn::next_gen` gives `xhci` and `dwc2`, which this host does not depend on.
        self.binds = self.binds.wrapping_add(1);
        ((self.instance & 0xFFFF) << 16) | (self.binds & 0xFFFF).max(1)
    }

    /// Is anything bound at `hub_port` (0 for none) of root port `root`?
    pub fn bound_at(&self, root: u8, hub_port: u8) -> bool {
        self.dev.iter().flatten().any(|b| (b.root, b.hub_port) == (root, hub_port))
    }

    /// Read the high-speed device at address 0, or any this host may bind, and bind it if it can be and there is
    /// room. Listed either way when it said who it is, and not bound it is moved off address 0 (`try_bind`).
    pub fn bind(&mut self, ctx: &ServiceContext, hw: &Hw, ep0: Ep, root: u8, hub_port: u8) -> bool {
        let gen = self.next_gen();
        let mut ids = None;
        let free = self.dev.iter().position(|d| d.is_none());
        let got = try_bind(ctx, hw, ep0, root, hub_port, gen, free, &mut ids);
        let bound = got.is_some();
        if let Some(i) = free { self.dev[i] = got.map(|b| Bound { shown: !self.began.passed(ctx, Budget::ms(SETTLED_MS)), ..b }); }
        if let Some(ids) = ids {
            self.socks.found(ctx, root as u32, hub_port as u32, ids, if bound { devlist::FUNCTION } else { devlist::OTHER });
        }
        bound
    }

    /// Act on `hardware <device> off` or `on`, if one waits. From here a device that is off is one that was pulled out:
    /// the scan that follows leaves its port disabled. Returns the root port of a device to be brought back.
    pub fn act(&mut self, ctx: &ServiceContext) -> Option<u8> {
        let (back, off) = self.socks.take();
        if let Some(s) = off {
            say!(ctx, "{:04x}:{:04x} switched off (`hardware`)", s.vid, s.pid);
            crate::notify(ctx, "a USB device is switched off");
        }
        back.map(|d| (d.port >> 8) as u8)
    }

    /// The scan is over: say whether a device asked back answered, and tell the supervisor what there is.
    pub fn settle(&mut self, ctx: &ServiceContext) {
        if let Some(d) = self.socks.end() {
            say!(ctx, "{:04x}:{:04x} (port {}) did not answer, so it stays off", d.vid, d.pid, d.socket());
            crate::notify(ctx, "the USB device did not answer, so it stays off. Unplug it and plug it back");
        }
        self.report_if_changed(ctx);
    }

    /// The device bound at `hub_port` of root port `root`, if any, left: forgotten, its driver's capability revoked, and said.
    pub fn unbind_at(&mut self, ctx: &ServiceContext, root: u8, hub_port: u8) {
        self.unbind(ctx, |b| (b.root, b.hub_port) == (root, hub_port));
    }

    /// Whatever was in `socket` of the hub in use left: the device there, and when that was a hub, every device behind it.
    pub fn vacated(&mut self, ctx: &ServiceContext, socket: u8) {
        let root = self.hub_root;
        self.unbind_at(ctx, root, socket);
        let Some(hub) = self.hubs.leave(socket) else { return };
        say!(ctx, "the hub on hub port {} is gone, and whatever was plugged into it", socket);
        for port in 1..=hub.nports {
            let behind = hub.socket(port);
            self.unbind_at(ctx, root, behind);
            self.socks.pulled(ctx, root as u32, behind as u32);
        }
    }

    /// Everything on root port `root` left, behind its hub or not. Was anything bound?
    pub fn unbind_root(&mut self, ctx: &ServiceContext, root: u8) -> bool {
        self.unbind(ctx, |b| b.root == root)
    }

    fn unbind(&mut self, ctx: &ServiceContext, gone: impl Fn(&Bound) -> bool) -> bool {
        let mut any = false;
        for d in self.dev.iter_mut() {
            let Some(b) = d.filter(&gone) else { continue };
            *d = None;
            any = true;
            if let Some(s) = self.stream.as_mut().filter(|s| s.gen == b.gen) { s.abandoned = true; }
            revoke(ctx, b.res);
            if let Some(c) = b.driver { gs::cap::remove(ctx, c); }
            say!(ctx, "the USB device {:04x}:{:04x} bound for a driver of its own is gone", b.vid, b.pid);
            // One switched off was said to be (`act`), and is still in its socket.
            if b.shown && !self.socks.is_off(b.root as u32, b.hub_port as u32) { crate::notify(ctx, format_args!("{} removed", b)); }
        }
        any
    }

    /// Everything bound, for the supervisor.
    fn state(&self) -> usbdev::Report {
        let mut r = usbdev::Report::new(self.me);
        for b in self.dev.iter().flatten() {
            r.push(usbdev::Bound { gen: b.gen, vid: b.vid, pid: b.pid }); // as many places as this table
        }
        r
    }

    /// Tell the supervisor what is bound and what is in each socket, when that differs from what it was last told.
    pub fn report_if_changed(&mut self, ctx: &ServiceContext) {
        if self.last != Some(self.state()) {
            self.report(ctx);
        }
        self.socks.report(ctx);
    }

    /// This host's report, the whole state rather than a change, so `usbdev::ASK` is answered by sending it again.
    /// `try_send`, reacquired by name once - the supervisor is restartable (6.2) - and never waited on (8.9).
    pub fn report(&mut self, ctx: &ServiceContext) {
        let now = self.state();
        let (b, n) = usbdev::encode(&now);
        let msg = Message::from_bytes(&b[..n]);
        let sent = gs::ipc::try_send(ctx, SUPERVISOR, &msg).is_ok()
            || (gs::cap::reacquire(ctx, SUPERVISOR) && gs::ipc::try_send(ctx, SUPERVISOR, &msg).is_ok());
        if sent {
            self.last = Some(now);
        } else if !self.report_said {
            // Once: a board whose supervisor starts no driver for a USB device gives this host no peer to report to.
            self.report_said = true;
            say!(ctx, "could not report the devices bound for drivers of their own to the supervisor - no driver will be started for them until a report gets through");
        }
    }

    /// Give a bound device to the driver the supervisor started for binding `gen`: a capability made for it, sent to
    /// `driver`. The last driver's capability is revoked first, so a device has one driver. True when `driver` is kept.
    fn give(&mut self, ctx: &ServiceContext, driver: gs::cap::Cap, gen: u32, name: &str) -> bool {
        let Some(b) = self.dev.iter_mut().flatten().find(|b| b.gen == gen) else {
            // Replugged since: the supervisor hears of the new binding from this host's next report.
            say!(ctx, "a driver was started for a device that has left since - it is given nothing");
            return false;
        };
        revoke(ctx, b.res.take());
        if let Some(s) = self.stream.as_mut().filter(|s| s.gen == gen) { s.abandoned = true; }
        if let Some(c) = b.driver.take() { gs::cap::remove(ctx, c); }
        // What the last driver asked for and did not collect is not this one's.
        if b.came.take().is_some() || b.halted { b.bulk_in.armed = None; }
        (b.notify, b.halted, b.untold) = (false, false, false);
        let me = crate::name(ctx).as_bytes();
        let mut note = [0u8; 16];
        note[0] = usbfn::NOTE_DEVICE;
        note[1..1 + me.len()].copy_from_slice(me);
        let note = Message::from_bytes(&note[..1 + me.len()]);
        // Sending a capability waits for room in the receiver's queue, and a driver that never receives must not hold
        // this host. So the note goes once without waiting first, and carries nothing.
        if gs::ipc::try_send_to(ctx, driver, &note).is_err() {
            say!(ctx, "the driver of {:04x}:{:04x} could not be given its device - its queue is full, or it is gone", b.vid, b.pid);
            return false;
        }
        let (id, cap) = match gs::resource::mint(ctx, gs::cap::WRITE | gs::cap::GRANT) {
            Ok(x) => x,
            Err(e) => {
                say!(ctx, "no capability could be made for {:04x}:{:04x} ({:?}) - its driver has no device", b.vid, b.pid, e);
                return false;
            }
        };
        if let Err(e) = gs::ipc::send_granting(ctx, driver, cap, &note) {
            gs::cap::remove(ctx, cap);
            revoke(ctx, Some(id));
            say!(ctx, "the driver of {:04x}:{:04x} could not be given its device ({:?})", b.vid, b.pid, e);
            return false;
        }
        b.res = Some(id);
        b.driver = Some(driver);
        say!(ctx, "{:04x}:{:04x} given to its driver, and to nobody else", b.vid, b.pid);
        if !core::mem::replace(&mut b.shown, true) { crate::notify(ctx, format_args!("{} connected, driven by {}", b, name)); }
        true
    }

    /// End a stream whose driver stopped collecting, or that has no driver or device any more. Then the schedule needs `resume`: true.
    pub fn end_unread(&mut self, ctx: &ServiceContext, hw: &Hw) -> bool {
        if !self.stream.as_ref().is_some_and(|s| s.unread(ctx)) { return false; }
        say!(ctx, "nobody collects the stream any more - stopped");
        self.end_stream(ctx, hw);
        true
    }

    /// Stop the stream, and its device sending. False when the device did not take that.
    fn end_stream(&mut self, ctx: &ServiceContext, hw: &Hw) -> bool {
        let Some(s) = self.stream.take() else { return true };
        stream::stop(ctx, hw);
        // A device that has left sends nothing.
        let Some(b) = self.dev.iter_mut().flatten().find(|b| b.gen == s.gen) else { return true };
        let ok = setting(ctx, hw, b, s.interface, 0);
        if !ok { say!(ctx, "{:04x}:{:04x} did not take the setting in which it sends nothing", b.vid, b.pid); }
        ok
    }

    /// `usbfn::OP_STREAM_START` for the device bound as `gen`: the status.
    fn start_stream(&mut self, ctx: &ServiceContext, hw: &Hw, gen: u32, p: &[u8]) -> u8 {
        let Some(b) = self.dev.iter().flatten().find(|b| b.gen == gen) else { return usbfn::ST_NO_DEVICE };
        let Some((interface, sending, ep, packet)) = stream::asked(p).filter(|_| b.ep0.speed == 2) else { return usbfn::ST_BAD_REQUEST };
        let Some(mut s) = Stream::new(ctx, gen, interface, b.ep0.addr, ep, packet) else { return usbfn::ST_BAD_REQUEST };
        if self.stream.as_ref().is_some_and(|s| s.gen != gen && !s.unread(ctx)) { return usbfn::ST_FAILED; } // another device's
        self.end_stream(ctx, hw);
        let Some(b) = self.dev.iter_mut().flatten().find(|b| b.gen == gen) else { return usbfn::ST_NO_DEVICE };
        let ok = setting(ctx, hw, b, interface, sending);
        // What the last stream left is wiped: it may have been another device's.
        hw.dma.stream.zero();
        // After the setting, since a camera can take longer over it than the ring lasts.
        s.start(ctx, hw);
        self.stream = Some(s);
        if ok { return usbfn::ST_OK; }
        self.end_stream(ctx, hw); // and out of the setting again, which it may have taken without saying so
        usbfn::ST_FAILED
    }

    /// Is a driver waiting to be told of its device's transfers?
    pub fn telling(&self) -> bool { self.dev.iter().flatten().any(|b| b.notify) }

    /// Look at each transfer the controller holds for a driver that is told: one that ended is kept until its driver collects it
    /// (`OP_BULK_IN`), and the driver told, again on the next look when its queue was full.
    pub fn look(&mut self, ctx: &ServiceContext, hw: &Hw) {
        for (i, d) in self.dev.iter_mut().enumerate() {
            let Some(b) = d.as_mut().filter(|b| b.notify) else { continue };
            if let (Some(len), None) = (b.bulk_in.armed, b.came) {
                let qh = i * PIPE_STRIDE + PIPE_BULK;
                let tok = hw.dma.pipes.read32(qh + PIPE_QTD + 0x08);
                if tok & QTD_ACTIVE == 0 && !pick_up(&hw.dma.pipes, qh, qh + PIPE_QTD, &mut b.picked_up) {
                    b.picked_up = 0;
                    b.bulk_in.armed = None;
                    if tok & QTD_HALTED != 0 {
                        (b.halted, b.untold) = (true, true);
                    } else {
                        b.bulk_in.toggle = tok >> 31;
                        match (len as usize).saturating_sub(left(tok)) {
                            0 => again(hw, i, b), // an empty packet: nothing to tell
                            n => (b.came, b.untold) = (Some(n as u16), true),
                        }
                    }
                }
            }
            if let (true, Some(c)) = (b.untold, b.driver) {
                b.untold = gs::ipc::try_send_to(ctx, c, &Message::from_bytes(&[usbfn::NOTE_BULK_IN])).is_err();
            }
        }
    }

    /// Run the schedule as it is between requests: the polled endpoints' `ring`, and after it the bulk IN of every driver that is
    /// told, armed or not: one waiting to be collected is armed again where it is (`again`), and out of the list would hear nothing
    /// more. Stopped where there is neither.
    pub fn resume(&self, ctx: &ServiceContext, hw: &Hw, ring: Option<Ring>) {
        stop_async(ctx, hw.mmio, hw.op);
        let (poll, pipes) = (&hw.dma.poll, &hw.dma.pipes);
        let place = |i: usize| i * PIPE_STRIDE + PIPE_BULK;
        let link = |at: u32| (at & !0x1F) | (1 << 1);
        let mut told = self.dev.iter().enumerate().filter(|(_, d)| d.is_some_and(|b| b.notify)).map(|(i, _)| place(i)).peekable();
        let ring = ring.filter(|r| r.slots > 0);
        let first_told = told.peek().map(|&qh| pipes.phys_at(qh) as u32);
        let Some(first) = ring.map(|_| poll.phys() as u32).or(first_told) else { return };
        if let Some(r) = ring { poll.write32((r.slots - 1) * crate::POLL_STRIDE, link(first_told.unwrap_or(first))); }
        while let Some(qh) = told.next() {
            // One head of the list, the first in it.
            let head = if ring.is_none() && Some(pipes.phys_at(qh) as u32) == first_told { HEAD } else { 0 };
            pipes.write32(qh + 0x04, pipes.read32(qh + 0x04) & !HEAD | head);
            pipes.write32(qh, link(told.peek().map_or(first, |&next| pipes.phys_at(next) as u32)));
        }
        point_async(ctx, hw.mmio, hw.op, first);
    }

    /// Serve one message: the supervisor's `usbdev::ASK` or `usbdev::DRIVER`, or the driver's `usbfn` request through
    /// the device's capability, answered on its reply capability, which this reclaims. Anything else is not this host's to answer and is dropped, as it always was.
    /// `hw` is `None` where this host has no arena (every request is then `ST_NO_DEVICE`); `ring` is the polled
    /// endpoints' while there are any, to go back to after a transfer (`resume`).
    pub fn serve(&mut self, ctx: &ServiceContext, hw: Option<&Hw>, ring: Option<Ring>, msg: &Message) {
        // What the kernel says of this message, read before anything else is received, and before anything looks inside:
        // a request through a device's capability starts with a number of its driver's choosing.
        let from = gs::ipc::Request::of(ctx, Message::from_bytes(msg.payload_bytes()));
        let (p, sent, controls, badge) = (from.msg.payload_bytes(), from.reply, from.controls, from.badge);
        if let Some((id, right)) = badge {
            if let Some(reply) = sent { self.transfer(ctx, hw, ring, id, right, p, reply); }
            return;
        }
        if self.socks.request(ctx, &from) { return; }
        // Sent without the device's capability, so it is not its driver's.
        if let Some((gen, name)) = usbdev::decode_driver(p) {
            match (sent, name) {
                (Some(driver), Some(name)) => {
                    if !controls { say!(ctx, "refused to give a device away - the sender does not hold service_control"); }
                    if !controls || !self.give(ctx, driver, gen, name) { gs::cap::remove(ctx, driver); }
                }
                (Some(c), None) => gs::cap::remove(ctx, c),
                (None, None) if controls => {
                    if let Some(b) = self.dev.iter_mut().flatten().find(|b| b.gen == gen && !b.shown) {
                        b.shown = true;
                        crate::notify(ctx, format_args!("{} connected, and nothing here drives it", b));
                    }
                }
                // With a name and no capability it is the supervisor asking whether there is room.
                _ => {}
            }
            return;
        }
        if p == [usbdev::ASK] {
            if let Some(c) = sent { gs::cap::remove(ctx, c); }
            self.report(ctx);
            self.socks.report(ctx);
            return;
        }
        let Some(reply) = sent else { return };
        let op = p.first().copied().unwrap_or(0);
        // The function protocol's range, `OP_INFO` to `OP_REPLUG` less the supervisor's ask: what
        // `godspeed_wifi::usbfn::is_request` says, written out because this host does not link `lib/wifi`.
        if !(usbfn::OP_INFO..=usbfn::OP_REPLUG).contains(&op) || op == usbdev::ASK || op == usbfn::OP_SYNC {
            // `usbfn::OP_SYNC` is never answered, and this host sends no notice that one could name.
            gs::cap::remove(ctx, reply);
            return;
        }
        if !self.refused_said {
            self.refused_said = true;
            say!(ctx, "refused a USB request from a program that was given no device (said once)");
        }
        let _ = gs::ipc::reply(ctx, reply, &Message::from_bytes(&[op, usbfn::ST_NO_DEVICE]));
    }

    /// One request through a device's capability: `[tag, op, ...]`, answered `[tag, op, status, ...]`. `id` and `right`
    /// are the kernel's word for which device it is for and what the sender may do.
    #[allow(clippy::too_many_arguments)]
    fn transfer(&mut self, ctx: &ServiceContext, hw: Option<&Hw>, ring: Option<Ring>, id: u64, right: u8, p: &[u8], reply: gs::cap::Cap) {
        let (tag, op, p) = match p { [tag, op, ..] => (*tag, *op, &p[1..]), _ => { gs::cap::remove(ctx, reply); return; } };
        let mut all = [0u8; 3 + usbfn::BULK_IN_MAX];
        all[0] = tag;
        let out = &mut all[1..];
        out[0] = op;
        let mut moved = false;
        // The stream is the host's, not one device's: asked for here, by the device the capability names.
        let gen = self.dev.iter().flatten().find(|b| b.res == Some(id)).filter(|_| right & gs::cap::WRITE != 0).map(|b| b.gen);
        if let (usbfn::OP_STREAM_START..=usbfn::OP_STREAM_STOP, Some(gen), Some(hw)) = (op, gen, hw) {
            let mut n = 2;
            out[1] = match (op, self.stream.as_mut().filter(|s| s.gen == gen)) {
                (usbfn::OP_STREAM_START, _) => self.start_stream(ctx, hw, gen, p),
                (_, None) => usbfn::ST_FAILED, // no stream of its own
                (usbfn::OP_STREAM_IN, Some(s)) => match s.collect(ctx, hw, reply) {
                    Ok((lost, bad)) => {
                        out[2..6].copy_from_slice(&lost.to_le_bytes());
                        out[6..10].copy_from_slice(&bad.to_le_bytes());
                        n = 10;
                        usbfn::ST_OK
                    }
                    // Asked without an attachment, or its call is over.
                    Err(_) => usbfn::ST_BAD_REQUEST,
                },
                _ => if self.end_stream(ctx, hw) { usbfn::ST_OK } else { usbfn::ST_FAILED },
            };
            if op != usbfn::OP_STREAM_IN { self.resume(ctx, hw, ring); }
            let _ = gs::ipc::reply(ctx, reply, &Message::from_bytes(&all[..1 + n]));
            return;
        }
        // Which device, by the kernel's word for which capability this came through. One to a device that has left names none.
        let dev = self.dev.iter_mut().enumerate().find_map(|(i, d)| d.as_mut().filter(|b| b.res == Some(id)).map(|b| (i, b)))
            .filter(|_| right & gs::cap::WRITE != 0);
        let n = match (op, dev, hw) {
            (_, None, _) | (_, _, None) => {
                out[1] = usbfn::ST_NO_DEVICE;
                2
            }
            (usbfn::OP_INFO, Some((_, b)), _) => info(b, out),
            (usbfn::OP_CONTROL | usbfn::OP_CONTROL_ONCE, Some((_, b)), Some(hw)) => {
                moved = true;
                control_req(ctx, hw, b, p, if op == usbfn::OP_CONTROL { CONTROL_TRIES } else { 1 }, out)
            }
            (usbfn::OP_BULK_OUT, Some((_, b)), Some(hw)) => {
                moved = true;
                out[1] = bulk_out_req(ctx, hw, b, p);
                2
            }
            (usbfn::OP_BULK_NOTIFY, Some((i, b)), Some(hw)) => {
                out[1] = if b.bulk_in.addr == 0 || b.driver.is_none() { usbfn::ST_FAILED } else {
                    if !b.notify {
                        moved = true;
                        stop_async(ctx, hw.mmio, hw.op);
                        b.notify = true;
                        if b.bulk_in.armed.is_none() { arm_in(hw, i, b); }
                    }
                    usbfn::ST_OK
                };
                2
            }
            (usbfn::OP_BULK_IN, Some((i, b)), Some(hw)) if b.notify => {
                moved = b.halted;
                collect(ctx, hw, i, b, out)
            }
            (usbfn::OP_BULK_IN | usbfn::OP_INTERRUPT_IN, Some((i, b)), Some(hw)) => {
                moved = true;
                in_req(ctx, hw, i, b, op == usbfn::OP_INTERRUPT_IN, out)
            }
            // `OP_REPLUG`, and anything else: this host resets no port for a driver (as `xhci`).
            _ => {
                out[1] = usbfn::ST_BAD_REQUEST;
                2
            }
        };
        if let (true, Some(hw)) = (moved, hw) { self.resume(ctx, hw, ring); }
        let _ = gs::ipc::reply(ctx, reply, &Message::from_bytes(&all[..1 + n]));
    }
}

/// Put `interface` of `b` in `setting`: SET_INTERFACE. False when the device did not take it.
fn setting(ctx: &ServiceContext, hw: &Hw, b: &mut Bound, interface: u8, setting: u8) -> bool {
    let setup = [0x01, 0x0B, setting, 0, interface, 0, 0, 0];
    let ok = (0..CONTROL_TRIES).any(|_| control_data(ctx, hw.mmio, hw.dma, hw.op, hw.said, &b.ep0, &setup, 0, false, &[]).is_some());
    if ok { restarted(b, &setup); }
    ok
}

/// End every use of a device's capability, if one was given.
fn revoke(ctx: &ServiceContext, res: Option<u64>) {
    if let Some(id) = res {
        if !gs::resource::revoke(ctx, id) { say!(ctx, "a device's capability could not be revoked"); }
    }
}

/// Where the reports go: the supervisor decides which driver a device gets.
const SUPERVISOR: &str = "supervisor";

/// Control transfers tried before the host says FAILED, for `OP_CONTROL`. A split transaction through this hub's
/// translator is intermittently flaky (`control_retry` in `main.rs`); `OP_CONTROL_ONCE` gets one.
const CONTROL_TRIES: u32 = 3;

/// Would this host bind a device whose first interface is class `class` for a driver of its own? Any but a hub and a HID
/// device: the boot keyboard and mouse are this host's, and it reads no other. A disk is bound like the rest: `xhci` and `dwc2`
/// serve one to `block-driver` themselves (`usbdev::STORAGE`), this host does not, and a package may drive it (`backlog/195`).
pub fn bindable(class: u8) -> bool {
    !matches!(class, 0x03 | 0x09)
}

/// Read the device at address 0 on `ep0` (its speed and packet size known), and if its first interface is one this
/// host binds, address it, configure it, and find its endpoints. `None`, said, when it is not
/// bindable or a step fails - and then the device is moved to `PARK_ADDR`.
///
/// **Why a device not bound is moved (found on the T630 card, 2026-10-25).** It used to be left where it was, which
/// for one turned away at its descriptor is address 0. A high-speed device sees every high-speed transaction on the
/// bus, so the boot stick on one back socket - mass storage, never bound - answered for every high-speed device
/// plugged in after it: the WiFi dongle on another socket was read as `1f75:0902`, the stick, and never bound. A
/// low-speed keyboard did not show it, because its transactions go through the hub's translator, which the stick
/// does not see.
///
/// `free` is its place in the table, `None` when that is full: this one is then only read and moved. `ids` is who it is, once read.
#[allow(clippy::too_many_arguments)]
fn try_bind(ctx: &ServiceContext, hw: &Hw, ep0: Ep, root: u8, hub_port: u8, gen: u32, free: Option<usize>, ids: &mut Option<u32>) -> Option<Bound> {
    match bind(ctx, hw, ep0, root, hub_port, gen, free, ids) {
        Ok(b) => Some(b),
        Err(at) => {
            park(ctx, hw, Ep { addr: at, ..ep0 }, Where(root, hub_port));
            None
        }
    }
}

/// Move a device not bound from `ep0`'s address to `PARK_ADDR`. Best effort, and said when it fails: a device that
/// did not answer its descriptor will not answer this either, and then nothing else is answering at address 0.
fn park(ctx: &ServiceContext, hw: &Hw, ep0: Ep, at: Where) {
    let setup = [0x00, 0x05, PARK_ADDR, 0, 0, 0, 0, 0]; // Set_Address(PARK_ADDR)
    for _ in 0..3 {
        if control_data(ctx, hw.mmio, hw.dma, hw.op, hw.said, &ep0, &setup, 0, false, &[]).is_some() {
            delay::hold_parked(ctx, RECOVERY); // SetAddress recovery (>= 2 ms)
            say!(ctx, "the device not bound on {} moved to address {}, off the default address", at, PARK_ADDR);
            return;
        }
        delay::hold_parked(ctx, RECOVERY);
    }
    say!(ctx, "the device not bound on {} did not take Set_Address({}) - it may still answer at address {}", at, PARK_ADDR, ep0.addr);
}

/// `try_bind`'s steps. `Err` carries the address the device is at when it is not bound: 0, or its own when it
/// took its address and then refused its configuration.
#[allow(clippy::too_many_arguments)]
fn bind(ctx: &ServiceContext, hw: &Hw, ep0: Ep, root: u8, hub_port: u8, gen: u32, free: Option<usize>, ids: &mut Option<u32>) -> Result<Bound, u8> {
    let (mmio, dma, op, said) = (hw.mmio, hw.dma, hw.op, hw.said);
    let ctl = |ep: &Ep, setup: [u8; 8], len: usize, in_dir: bool, tries: u32| -> Option<usize> {
        for _ in 0..tries {
            if let Some(n) = control_data(ctx, mmio, dma, op, said, ep, &setup, len, in_dir, &[]) {
                return Some(n);
            }
            delay::hold_parked(ctx, RECOVERY);
        }
        None
    };
    let at = Where(root, hub_port);
    ctl(&ep0, [0x80, 0x06, 0x00, 0x01, 0, 0, 18, 0], 18, true, 5).ok_or(0)?;
    let vid = dma.ctl.read16(DATA_BUF + 8);
    let pid = dma.ctl.read16(DATA_BUF + 10);
    *ids = Some(vid as u32 | (pid as u32) << 16);
    let Some(place) = free else {
        say!(ctx, "USB device {:04x}:{:04x} on {} - {} devices are bound already, which is all this host binds", vid, pid, at, MAX);
        return Err(0);
    };
    let addr = BOUND_ADDR + place as u8;
    // The configuration descriptor: nine bytes for its length, then all of it that fits.
    ctl(&ep0, [0x80, 0x06, 0x00, 0x02, 0, 0, 9, 0], 9, true, 5).ok_or(0)?;
    let total = (dma.ctl.read16(DATA_BUF + 2) as usize).clamp(9, CONFIG_MAX);
    let [tlo, thi] = (total as u16).to_le_bytes();
    let got = ctl(&ep0, [0x80, 0x06, 0x00, 0x02, 0, 0, tlo, thi], total, true, 5).ok_or(0)?;
    let cfg = dma.ctl.read8(DATA_BUF + 5);
    let mut b = Bound {
        vid, pid, gen, class: 0, shown: false, ep0: Ep { addr, ..ep0 }, root, hub_port,
        bulk_in: Pipe::NONE, int_in: Pipe::NONE, outs: [0; 4], out_mps: [0; 4], n_out: 0, out_toggle: [0; 4], res: None,
        driver: None, notify: false, came: None, halted: false, untold: false, failed: 0, picked_up: 0,
    };
    // The first interface (alternate setting 0), and the bulk and interrupt endpoints that follow it until the next interface.
    let (mut class, mut seen_iface, mut o) = (None, false, 0usize);
    while o + 2 <= got {
        let len = dma.ctl.read8(DATA_BUF + o) as usize;
        if len < 2 {
            break;
        }
        match dma.ctl.read8(DATA_BUF + o + 1) {
            0x04 if o + 9 <= got => {
                if seen_iface {
                    break;
                }
                if dma.ctl.read8(DATA_BUF + o + 3) == 0 {
                    seen_iface = true;
                    class = Some(dma.ctl.read8(DATA_BUF + o + 5));
                }
            }
            0x05 if seen_iface && o + 7 <= got && dma.ctl.read8(DATA_BUF + o + 3) & 0x02 != 0 => {
                let interrupt = dma.ctl.read8(DATA_BUF + o + 3) & 0x01 != 0;
                let addr = dma.ctl.read8(DATA_BUF + o + 2);
                let mps = dma.ctl.read16(DATA_BUF + o + 4) & 0x7FF;
                if addr & 0x80 != 0 {
                    let pipe = if interrupt { &mut b.int_in } else { &mut b.bulk_in };
                    if pipe.addr == 0 { *pipe = Pipe { addr, mps, ..Pipe::NONE }; }
                } else if !interrupt && (b.n_out as usize) < b.outs.len() {
                    b.outs[b.n_out as usize] = addr;
                    b.out_mps[b.n_out as usize] = mps;
                    b.n_out += 1;
                }
            }
            _ => {}
        }
        o += len;
    }
    let class = class.unwrap_or(0);
    b.class = class;
    if !bindable(class) {
        say!(ctx,
            "USB device {:04x}:{:04x} on {} - interface class {:#04x}, not one this host binds for a driver of its own",
            vid, pid, at, class);
        return Err(0);
    }
    if ctl(&ep0, [0x00, 0x05, addr, 0, 0, 0, 0, 0], 0, false, 5).is_none() {
        say!(ctx, "USB device {:04x}:{:04x} on {} did not take Set_Address - not bound", vid, pid, at);
        return Err(0);
    }
    delay::hold_parked(ctx, RECOVERY); // SetAddress recovery (>= 2 ms)
    if ctl(&b.ep0, [0x00, 0x09, cfg, 0, 0, 0, 0, 0], 0, false, 5).is_none() {
        say!(ctx, "USB device {:04x}:{:04x} on {} did not take Set_Configuration - not bound", vid, pid, at);
        return Err(addr);
    }
    say!(ctx,
        "USB device {:04x}:{:04x} on {} bound for a driver of its own - {} speed, address {}, interface class {:#04x}, bulk IN {:#04x}, {} bulk OUT, interrupt IN {:#04x}",
        vid, pid, at, match ep0.speed { 2 => "high", 1 => "low", _ => "full" }, addr, class, b.bulk_in.addr, b.n_out, b.int_in.addr);
    Ok(b)
}

/// Where a device is, for a log line: `root port 1`, `root port 1 > hub port 3`, or `root port 1 > hub port 5 > hub port 2`.
struct Where(u8, u8);

impl core::fmt::Display for Where {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        write!(f, "root port {}", self.0)?;
        for p in [self.1 & 0x0F, self.1 >> 4].into_iter().filter(|&p| p != 0) { write!(f, " > hub port {}", p)?; }
        Ok(())
    }
}

/// `OP_INFO`: who, which binding, and where (`usbfn::INFO_WHERE_AT`), as `xhci` answers it.
fn info(b: &Bound, out: &mut [u8]) -> usize {
    out[1] = usbfn::ST_OK;
    out[2..4].copy_from_slice(&b.vid.to_le_bytes());
    out[4..6].copy_from_slice(&b.pid.to_le_bytes());
    out[usbfn::INFO_GEN_AT..usbfn::INFO_GEN_AT + 4].copy_from_slice(&b.gen.to_le_bytes());
    let w = usbfn::INFO_WHERE_AT;
    out[w] = b.root;
    out[w + 1] = b.hub_port;
    out[w + 2] = b.ep0.addr;
    out[w + 3] = b.bulk_in.addr;
    out[w + 4..w + 6].copy_from_slice(&b.bulk_in.mps.to_le_bytes());
    out[w + 6] = b.n_out;
    out[w + 7..w + 7 + b.n_out as usize].copy_from_slice(&b.outs[..b.n_out as usize]);
    w + 7 + b.n_out as usize
}

/// `OP_CONTROL` / `OP_CONTROL_ONCE`: `p` is `[op, setup(8), data out...]`. Fills `out[1..]`; returns its length.
fn control_req(ctx: &ServiceContext, hw: &Hw, b: &mut Bound, p: &[u8], tries: u32, out: &mut [u8]) -> usize {
    if p.len() < 9 {
        out[1] = usbfn::ST_BAD_REQUEST;
        return 2;
    }
    let mut setup = [0u8; 8];
    setup.copy_from_slice(&p[1..9]);
    let in_dir = setup[0] & 0x80 != 0;
    let len = u16::from_le_bytes([setup[6], setup[7]]) as usize;
    let data = &p[9..];
    if usbfn::is_hosts_own(&setup) || len > (if in_dir { usbfn::CONTROL_IN_MAX } else { usbfn::CONTROL_MAX }) || (!in_dir && data.len() != len) {
        out[1] = usbfn::ST_BAD_REQUEST;
        return 2;
    }
    for _ in 0..tries {
        if let Some(n) = control_data(ctx, hw.mmio, hw.dma, hw.op, hw.said, &b.ep0, &setup, len, in_dir, data) {
            out[1] = usbfn::ST_OK;
            if !in_dir {
                restarted(b, &setup);
                return 2;
            }
            let n = n.min(len);
            for (i, o) in out[2..2 + n].iter_mut().enumerate() {
                *o = hw.dma.ctl.read8(DATA_BUF + i);
            }
            return 2 + n;
        }
        delay::hold_parked(ctx, RECOVERY);
    }
    b.failed = b.failed.saturating_add(1);
    if b.failed.is_power_of_two() {
        let stage = |at: usize| hw.dma.ctl.read32(at + 0x08);
        say!(ctx, "{:04x}:{:04x} did not take its driver's request {:02x}{:02x} of {} bytes ({} so far) - setup {:#010x}, data {:#010x}, status {:#010x}",
            b.vid, b.pid, setup[0], setup[1], len, b.failed, stage(QTD_SETUP), stage(QTD_DATA), stage(QTD_STATUS));
    }
    out[1] = usbfn::ST_FAILED;
    2
}

/// A request of the driver's that makes the device start an endpoint's data toggle at DATA0 again (USB 2.0 9.1.1.5, 9.4.5), so
/// this host's record starts there too, or the next transfer is ignored: `CLEAR_FEATURE(ENDPOINT_HALT)` one endpoint,
/// `SET_CONFIGURATION` and `SET_INTERFACE` all of them.
fn restarted(b: &mut Bound, setup: &[u8; 8]) {
    let all = matches!(setup[..2], [0x00, 0x09] | [0x01, 0x0B]);
    if !all && (setup[..4] != [0x02, 0x01, 0, 0] || setup[4] == 0) {
        return;
    }
    for p in [&mut b.bulk_in, &mut b.int_in] {
        if p.addr != 0 && (all || p.addr == setup[4]) { p.restart(); }
    }
    for i in 0..b.n_out as usize {
        if all || b.outs[i] == setup[4] {
            b.out_toggle[i] = 0;
        }
    }
}

/// `OP_BULK_OUT`: `p` is `[op, out, transfer...]`. The status.
fn bulk_out_req(ctx: &ServiceContext, hw: &Hw, b: &mut Bound, p: &[u8]) -> u8 {
    let (Some(&idx), Some(data)) = (p.get(1), p.get(2..)) else { return usbfn::ST_BAD_REQUEST };
    let i = idx as usize;
    if i >= b.n_out as usize || data.is_empty() || data.len() > usbfn::BULK_OUT_MAX {
        return usbfn::ST_BAD_REQUEST;
    }
    for (k, &v) in data.iter().enumerate() {
        hw.dma.bulk.write8(BULK_OUT_BUF + k, v);
    }
    match bulk_out(ctx, hw, b, i, data.len()) {
        Ok((n, t)) if n == data.len() => {
            b.out_toggle[i] = t;
            usbfn::ST_OK
        }
        Ok((_, t)) => {
            b.out_toggle[i] = t;
            usbfn::ST_FAILED
        }
        Err(()) => usbfn::ST_FAILED,
    }
}

/// `OP_BULK_IN` or `OP_INTERRUPT_IN`: what the device at place `i` sends within `IN_WAIT`, nothing included. Fills `out[1..]`.
fn in_req(ctx: &ServiceContext, hw: &Hw, i: usize, b: &mut Bound, interrupt: bool, out: &mut [u8]) -> usize {
    let ep0 = b.ep0;
    let base = i * PIPE_STRIDE;
    let (pipe, qh, part, buf, max) = if interrupt {
        (&mut b.int_in, base + PIPE_INT, &hw.dma.pipes, base + PIPE_INT_BUF, usbfn::INTERRUPT_MAX)
    } else {
        (&mut b.bulk_in, base + PIPE_BULK, &hw.dma.ins, i * 0x1000, usbfn::BULK_IN_MAX)
    };
    let got = if pipe.addr == 0 { Err(()) } else { take_in(ctx, hw, &ep0, pipe, qh, part.phys_at(buf) as u32, max) };
    let Ok(n) = got else {
        out[1] = usbfn::ST_FAILED;
        return 2;
    };
    out[1] = usbfn::ST_OK;
    for (k, o) in out[2..2 + n].iter_mut().enumerate() {
        *o = part.read8(buf + k);
    }
    2 + n
}

/// Arm the bulk IN of the device in place `i`, for as much as one transfer carries. Its queue head must not be in the running schedule.
fn arm_in(hw: &Hw, i: usize, b: &mut Bound) {
    let n = in_len(&b.ep0, &b.bulk_in, usbfn::BULK_IN_MAX);
    arm(&hw.dma.pipes, i * PIPE_STRIDE + PIPE_BULK, &b.ep0, b.bulk_in.addr, b.bulk_in.mps, b.bulk_in.toggle, n, hw.dma.ins.phys_at(i * 0x1000) as u32);
    b.bulk_in.armed = Some(n as u16);
}

/// Arm it again where the last transfer ended, with the schedule running: the controller has let go of a queue head whose transfer
/// is over, so only the descriptor and what points at it are written, that last (`arm_int` in `main.rs` does the same).
fn again(hw: &Hw, i: usize, b: &mut Bound) {
    let part = &hw.dma.pipes;
    let (qh, qtd) = (i * PIPE_STRIDE + PIPE_BULK, i * PIPE_STRIDE + PIPE_BULK + PIPE_QTD);
    let n = in_len(&b.ep0, &b.bulk_in, usbfn::BULK_IN_MAX);
    part.write32(qtd + 0x0C, hw.dma.ins.phys_at(i * 0x1000) as u32);
    part.write32(qtd + 0x08, in_token(n, b.bulk_in.toggle));
    part.write32(qh + 0x14, 1);
    part.write32(qh + 0x10, part.phys_at(qtd) as u32 & !0x1F);
    part.write32(qh + 0x18, 0);
    b.bulk_in.armed = Some(n as u16);
}

/// `OP_BULK_IN` from a driver that is told: what came, if anything did, and the IN armed again. Fills `out[1..]`. An endpoint that
/// halted is cleared first, once for each ask.
fn collect(ctx: &ServiceContext, hw: &Hw, i: usize, b: &mut Bound, out: &mut [u8]) -> usize {
    out[1] = usbfn::ST_OK;
    b.untold = false;
    if b.halted {
        let clear = [0x02, 0x01, 0, 0, b.bulk_in.addr, 0, 0, 0]; // CLEAR_FEATURE(ENDPOINT_HALT)
        let ok = control_data(ctx, hw.mmio, hw.dma, hw.op, hw.said, &b.ep0, &clear, 0, false, &[]).is_some();
        say!(ctx, "the bulk IN of {:04x}:{:04x} halted - {}", b.vid, b.pid, if ok { "cleared, and receiving again" } else { "and could not be cleared" });
        if !ok {
            out[1] = usbfn::ST_FAILED;
            return 2;
        }
        b.halted = false;
        b.bulk_in.restart();
        arm_in(hw, i, b);
        return 2;
    }
    let Some(n) = b.came.take() else { return 2 };
    let n = (n as usize).min(usbfn::BULK_IN_MAX);
    for (k, o) in out[2..2 + n].iter_mut().enumerate() { *o = hw.dma.ins.read8(i * 0x1000 + k); }
    again(hw, i, b);
    2 + n
}

/// How much one IN transfer of the device at `ep0` asks for. Below a hub's translator, one packet.
fn in_len(ep0: &Ep, p: &Pipe, max: usize) -> usize { if ep0.speed == 2 { max } else { max.min(p.mps as usize) } }

/// The token of an IN transfer of `len` bytes.
fn in_token(len: usize, toggle: u32) -> u32 {
    QTD_ACTIVE | (1 << 8) | (3 << 10) | (1 << 15) | ((len as u32) << 16) | ((toggle & 1) << 31)
}

/// The queue head the reclamation list starts at (EHCI 1.0 3.6.2, bit 15).
const HEAD: u32 = 1 << 15;

/// Fill the queue head at `qh` of `part`, its overlay empty and pointing at the descriptor `PIPE_QTD` after it, and that descriptor for
/// one transfer of `len` bytes at physical `buf` on endpoint `ep_addr` (its direction in bit 7). The controller must not be walking it.
#[allow(clippy::too_many_arguments)]
fn arm(part: &godspeed::driver::Part, qh: usize, ep: &Ep, ep_addr: u8, mps: u16, toggle: u32, len: usize, buf: u32) {
    for off in (0..PIPE_QTD + QTD_BYTES).step_by(4) {
        part.write32(qh + off, 0);
    }
    let qtd = qh + PIPE_QTD;
    let (qh_phys, qtd_phys) = (part.phys_at(qh) as u32, part.phys_at(qtd) as u32);
    // Endpoint characteristics: address, endpoint number, speed, DTC (toggle from the descriptor), head of the
    // reclamation list, packet size. C stays 0 - it is for a control endpoint - and NakCnt reload 0 keeps a NAKing
    // endpoint retried until the deadline. Capabilities: Mult 1, and below a hub its translator, as `control` sets it.
    part.write32(qh, (qh_phys & !0x1F) | (1 << 1));
    part.write32(qh + 0x04, (ep.addr as u32 & 0x7F) | ((ep_addr as u32 & 0x0F) << 8) | (ep.speed << 12)
        | (1 << 14) | HEAD | ((mps as u32 & 0x7FF) << 16));
    part.write32(qh + 0x08, (1 << 30) | ((ep.hub_addr as u32 & 0x7F) << 16) | ((ep.port as u32 & 0x7F) << 23));
    part.write32(qh + 0x10, qtd_phys & !0x1F);
    part.write32(qh + 0x14, 1);
    let pid = (ep_addr >> 7) as u32;
    part.write32(qtd, 1);
    part.write32(qtd + 0x04, 1);
    part.write32(qtd + 0x08,
        QTD_ACTIVE | (pid << 8) | (3 << 10) | (1 << 15) | ((len as u32) << 16) | ((toggle & 1) << 31));
    // One buffer pointer: every transfer fits in its page, so the other four stay 0, never pointing past this part.
    part.write32(qtd + 0x0C, buf);
}

/// Run the armed queue head at `qh` of `part` until its transfer ends or `budget` is spent. The descriptor's token when it ended; `None`
/// leaves the schedule stopped and the queue head holding the transfer.
fn run(ctx: &ServiceContext, hw: &Hw, part: &godspeed::driver::Part, qh: usize, budget: Budget) -> Option<u32> {
    let (mmio, op) = (hw.mmio, hw.op);
    let tok = qh + PIPE_QTD + 0x08;
    point_async(ctx, mmio, op, part.phys_at(qh) as u32);
    mmio.write32(op + OP_USBCMD, mmio.read32(op + OP_USBCMD) | CMD_IAAD);
    wait_reg(ctx, mmio, op + OP_USBSTS, STS_IAA, true);
    mmio.write32(op + OP_USBSTS, STS_IAA);
    let mut resumed = 0;
    if !await_hw(ctx, budget, || part.read32(tok) & QTD_ACTIVE == 0 && !pick_up(part, qh, qh + PIPE_QTD, &mut resumed)) {
        stop_async(ctx, mmio, op); // and it may have ended on the way
    }
    Some(part.read32(tok)).filter(|t| t & QTD_ACTIVE == 0)
}

/// Bytes a token says are left.
fn left(tok: u32) -> usize { ((tok >> 16) & 0x7FFF) as usize }

/// What endpoint `p` of the device at `ep0` sends within `IN_WAIT`, into the page at physical `buf`: how many bytes, 0 for nothing yet.
/// `Err` when the endpoint halted or the bus failed it.
///
/// The toggle is this driver's, read back from the descriptor the controller retired. Below the hub's translator a transfer is ONE
/// packet, so that one part way holds nothing yet; straight on the bus it is as much as fits, and what came before the device stopped
/// is taken from the queue head's overlay, where the controller keeps a transfer in progress.
#[allow(clippy::too_many_arguments)]
fn take_in(ctx: &ServiceContext, hw: &Hw, ep0: &Ep, p: &mut Pipe, qh: usize, buf: u32, max: usize) -> Result<usize, ()> {
    let part = &hw.dma.pipes;
    // Not while the controller may be walking the last one, as in `control_data`.
    stop_async(ctx, hw.mmio, hw.op);
    let len = match p.armed {
        Some(n) => {
            // Alone in the schedule, wherever it was linked while its last driver was told (`Host::resume`).
            part.write32(qh, (part.phys_at(qh) as u32 & !0x1F) | (1 << 1));
            part.write32(qh + 0x04, part.read32(qh + 0x04) | HEAD);
            n as usize
        }
        None => {
            let n = in_len(ep0, p, max);
            arm(part, qh, ep0, p.addr, p.mps, p.toggle, n, buf);
            p.armed = Some(n as u16);
            n
        }
    };
    let done = run(ctx, hw, part, qh, IN_WAIT);
    let tok = match done {
        Some(t) => t,
        None => {
            // The overlay is the transfer's only once the controller has taken it up.
            let over = part.read32(qh + 0x18);
            let taken = part.read32(qh + 0x0C) & !0x1F == part.phys_at(qh + PIPE_QTD) as u32 & !0x1F;
            if !taken || (over & QTD_HALTED == 0 && left(over) == len) {
                return Ok(0);
            }
            over
        }
    };
    p.armed = None;
    // Halted is the failure. An error bit beside a finished transfer is one the controller tried again and got over.
    if tok & QTD_HALTED != 0 {
        return Err(());
    }
    p.toggle = tok >> 31;
    Ok(len.saturating_sub(left(tok)))
}

/// One bulk transfer of the `len` bytes in the bulk part's buffer to the device's `i`th bulk OUT. `Ok((bytes moved, next toggle))`;
/// one the device has not finished in time is stopped, and what moved is counted. `Err` when the endpoint halted or the bus failed it.
fn bulk_out(ctx: &ServiceContext, hw: &Hw, b: &Bound, i: usize, len: usize) -> Result<(usize, u32), ()> {
    let part = &hw.dma.bulk;
    // Not while the controller may be walking the last one, as in `control_data`.
    stop_async(ctx, hw.mmio, hw.op);
    arm(part, BULK_QH, &b.ep0, b.outs[i], b.out_mps[i], b.out_toggle[i], len, part.phys_at(BULK_OUT_BUF) as u32);
    let tok = match run(ctx, hw, part, BULK_QH, BULK_OUT_WAIT) {
        Some(t) => t,
        None => {
            let over = part.read32(BULK_QH + 0x18);
            if part.read32(BULK_QH + 0x0C) & !0x1F != part.phys_at(BULK_QH + PIPE_QTD) as u32 & !0x1F || over & QTD_ACTIVE == 0 {
                return Ok((0, b.out_toggle[i]));
            }
            over
        }
    };
    if tok & QTD_HALTED != 0 {
        return Err(());
    }
    Ok((len.saturating_sub(left(tok)), tok >> 31))
}

/// Stop the async schedule and wait until the controller says it has.
pub fn stop_async(ctx: &ServiceContext, mmio: &Registers, op: usize) {
    if mmio.read32(op + OP_USBSTS) & STS_ASS != 0 {
        mmio.write32(op + OP_USBCMD, mmio.read32(op + OP_USBCMD) & !CMD_ASE);
        wait_reg(ctx, mmio, op + OP_USBSTS, STS_ASS, false);
    }
}

/// Point the async schedule at the queue head at physical `qh` and run it. `ASYNCLISTADDR` may change only while the
/// schedule is stopped, so it is stopped first - the same steps `control` and `poll_devices` take.
pub fn point_async(ctx: &ServiceContext, mmio: &Registers, op: usize, qh: u32) {
    stop_async(ctx, mmio, op);
    mmio.write32(op + OP_CTRLDSSEGMENT, 0);
    mmio.write32(op + OP_ASYNCLISTADDR, qh & !0x1F);
    mmio.write32(op + OP_USBCMD, mmio.read32(op + OP_USBCMD) | CMD_ASE);
    wait_reg(ctx, mmio, op + OP_USBSTS, STS_ASS, true);
}

/// A dead end with nothing to bind on - no arena, no controller, nothing on a port: answer the supervisor's ask and
/// every request (`ST_NO_DEVICE`) for good, polled rather than blocked, as `idle_draining` drained (`main.rs`).
pub fn idle(ctx: &ServiceContext, host: &mut Host) -> ! {
    host.report_if_changed(ctx);
    loop {
        while let Some(m) = gs::ipc::try_recv(ctx) {
            host.serve(ctx, None, None, &m);
        }
        gs::task::sleep_quantum(ctx);
    }
}
