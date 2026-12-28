// SPDX-License-Identifier: Apache-2.0
//! Which device is in which socket, and which of them the operator has switched off (`hardware <device> off`,
//! `backlog/168`).
//!
//! This host builds everything again on each change, so a device that is off is one every pass steps over: it gets no
//! slot, no endpoint and no transfer, and nothing it does is listened to. Its port is not reset either, which on a USB 2
//! port leaves it disabled. A SuperSpeed port trains itself, and its link is left up: shut, the device would come back as
//! a USB 2 one on the port beside it. Power stays on in both cases.
//!
//! It comes back by `on`, by leaving its socket, or when this host starts again.

use crate::radio;
use godspeed as gs;
use godspeed_usb::devlist::{self, Dev, List, Switch};
use godspeed_usb::usbdev;
use gs::ipc::Message;
use gs::ServiceContext;

/// How many times running a port must read empty before a device that is off counts as pulled out: one read can be
/// wrong, as it can for the disk.
const GONE_AFTER: u8 = 2;

pub struct Sockets {
    list: List,
    /// The list as last sent; `None` when it is owed.
    sent: Option<List>,
    /// A switch to act on at the next pass. Already checked against `list`.
    switch: Option<Switch>,
    /// The device this pass was asked to bring back, until the pass has shown whether it answered.
    asked: Option<Dev>,
    /// Reads in a row that found the socket of a switched-off device empty, by the socket's number.
    empty: [u8; 256],
}

/// The number a socket goes by (`devlist::Dev::socket` shows it): the root port in the high half, the port of the hub
/// behind it in the low. `None` for a root port too high to be numbered so.
fn number(root: u32, hub_port: u32) -> Option<u8> {
    ((1..=15).contains(&root) && hub_port <= 15).then_some((root << 4 | hub_port) as u8)
}

impl Sockets {
    pub const fn new() -> Self {
        Sockets { list: List::new(), sent: None, switch: None, asked: None, empty: [0; 256] }
    }

    /// The supervisor's two messages that carry no request to answer. True when `msg` was one and is dealt with.
    /// `usbdev::ASK` also owes the list again, and still goes on to be answered with the other two reports.
    pub fn message(&mut self, ctx: &ServiceContext, msg: &Message) -> bool {
        let p = msg.payload_bytes();
        if p == [usbdev::ASK] { self.sent = None; }
        let Some(s) = devlist::decode_switch(p) else { return false };
        let from = gs::ipc::Request::of(ctx, Message::from_bytes(p));
        // The supervisor sends none; one that came all the same is given back, or each would keep a slot of this
        // task's table.
        if let Some(c) = from.reply { gs::cap::remove(ctx, c); }
        if !from.controls {
            ctx.log("xhci: refused to switch a device - the sender does not hold service_control");
        } else if self.list.get(s.port, s.vid, s.pid).is_some_and(
            |d| d.state == (if s.on { devlist::OFF } else { devlist::ON }) && d.kind != devlist::SOLDERED) {
            self.switch = Some(s);
        }
        true
    }

    /// Whether a switch waits for the next pass.
    pub fn pending(&self) -> bool { self.switch.is_some() }

    /// Whether the switch that waits takes the device at this socket away.
    pub fn leaving(&self, root: u32, hub_port: u32) -> bool {
        self.switch.is_some_and(|s| !s.on && Some(s.port) == number(root, hub_port))
    }

    /// A pass begins: act on the switch, and forget every device but those that are off, since the pass finds the rest
    /// again. Returns the root port of a device to be brought back, and what to say of one switched off.
    pub fn begin(&mut self) -> (Option<u32>, Option<Switch>) {
        let s = self.switch.take();
        let mut back = None;
        if let Some(s) = s {
            if s.on {
                self.asked = self.list.get(s.port, s.vid, s.pid).copied();
                self.list.remove(s.port);
                back = Some(u32::from(s.port >> 4));
            } else {
                self.set_off(s.port);
            }
        }
        let mut kept = List::new();
        for d in self.list.iter().filter(|d| d.state == devlist::OFF) { let _ = kept.set(*d); }
        self.list = kept;
        (back, s.filter(|s| !s.on))
    }

    fn set_off(&mut self, port: u8) {
        self.list.set_state(port, devlist::OFF);
        self.empty[port as usize] = 0;
    }

    /// A device given up on by this host is off from then on, as if it had been switched off.
    pub fn give_up(&mut self, root: u32, hub_port: u32) {
        if let Some(n) = number(root, hub_port) { self.set_off(n); }
    }

    /// Whether the device in this socket is switched off.
    pub fn is_off(&self, root: u32, hub_port: u32) -> bool {
        number(root, hub_port).is_some_and(|n| self.list.iter().any(|d| d.port == n && d.state == devlist::OFF))
    }

    /// What a port read as, `None` for a read that failed. A switched-off device that has left its socket is forgotten,
    /// so whatever is plugged in next is new.
    pub fn seen(&mut self, ctx: &ServiceContext, root: u32, hub_port: u32, connected: Option<bool>) {
        let (Some(c), Some(n)) = (connected, number(root, hub_port)) else { return };
        if !self.is_off(root, hub_port) { return; }
        if c {
            self.empty[n as usize] = 0;
            return;
        }
        self.empty[n as usize] += 1;
        if self.empty[n as usize] >= GONE_AFTER {
            self.empty[n as usize] = 0;
            self.list.remove(n);
            ctx.log_fmt(format_args!("xhci: the switched-off device on root port {} hub port {} was pulled out", root, hub_port));
        }
    }

    /// A device this pass read the descriptors of.
    pub fn found(&mut self, ctx: &ServiceContext, root: u32, hub_port: u32, ids: u32, kind: u8) {
        let room = number(root, hub_port).is_some_and(|port| self.list.set(
            Dev { port, vid: ids as u16, pid: (ids >> 16) as u16, state: devlist::ON, kind }));
        if !room {
            ctx.log_fmt(format_args!(
                "xhci: {:04x}:{:04x} on root port {} hub port {} is not listed by `hardware usb` - there is no room for it",
                ids & 0xFFFF, ids >> 16, root, hub_port));
        }
    }

    /// The pass is over: a device asked back and not found goes back off, and is returned.
    pub fn end(&mut self) -> Option<Dev> {
        let d = self.asked.take()?;
        if self.list.iter().any(|x| x.port == d.port) { return None; }
        let _ = self.list.set(d);
        self.set_off(d.port);
        Some(d)
    }

    /// The list to the supervisor, when it has changed or was asked for.
    pub fn report(&mut self, ctx: &ServiceContext) {
        if self.sent == Some(self.list) { return; }
        self.sent = Some(self.list);
        radio::report_list(ctx, &self.list);
    }
}
