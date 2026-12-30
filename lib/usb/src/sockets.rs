// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which device is in which socket, and which of them the operator has switched off (`hardware <device> off`,
//! `backlog/fixed/168`).
//!
//! What `xhci` and `ehci` share: the list of what is in each socket, the switch the supervisor asks for, and telling the
//! supervisor. How a device is kept out of use is each host's own.
//!
//! A device comes back by `on`, by leaving its socket, or when its host starts again.

use crate::devlist::{self, Dev, List, Switch};
use crate::usbdev;
use gs::ipc::Message;
use gs::ServiceContext;

/// Where the list goes.
const SUPERVISOR: &str = "supervisor";

/// How many times running a port must read empty before a device that is off counts as pulled out: one read can be
/// wrong, as it can for the disk.
const GONE_AFTER: u8 = 2;

pub struct Sockets {
    /// Which host this is (`usbdev::HOST_*`), and its service's name.
    host: u8,
    name: &'static str,
    list: List,
    /// The list as last sent; `None` when it is owed.
    sent: Option<List>,
    /// A switch to act on at the next pass. Already checked against `list`.
    switch: Option<Switch>,
    /// The device this pass was asked to bring back, until the pass has shown whether it answered.
    asked: Option<Dev>,
    /// Reads in a row that found the socket of a switched-off device empty, by the socket's number.
    empty: [(u16, u8); devlist::MAX],
}

/// The number a socket goes by (`devlist::Dev::port`, and `socket` shows it): the root port in the high byte, and `hub_port`
/// in the low. That is the port of the hub behind it, and in its high half the port of a second hub behind that. `None` for a
/// root port or a hub's too high to be numbered so.
pub fn number(root: u32, hub_port: u32) -> Option<u16> {
    ((1..=15).contains(&root) && hub_port <= 0xFF).then_some((root << 8 | hub_port) as u16)
}

impl Sockets {
    pub fn new(host: u8) -> Self {
        Sockets { host, name: usbdev::host_name(host).unwrap_or("usb"), list: List::new(), sent: None, switch: None, asked: None, empty: [(0, 0); devlist::MAX] }
    }

    /// The supervisor's two messages that carry no request to answer. True when `msg` was one and is dealt with.
    /// `usbdev::ASK` also owes the list again, and still goes on to be answered with the other two reports.
    pub fn message(&mut self, ctx: &ServiceContext, msg: &Message) -> bool {
        let p = msg.payload_bytes();
        if p == [usbdev::ASK] { self.sent = None; }
        let Some(s) = devlist::decode_switch(p) else { return false };
        self.switch_asked(ctx, s, &gs::ipc::Request::of(ctx, Message::from_bytes(p)));
        true
    }

    /// `message`, for a host that has read what came with it already.
    pub fn request(&mut self, ctx: &ServiceContext, from: &gs::ipc::Request) -> bool {
        let p = from.msg.payload_bytes();
        if p == [usbdev::ASK] { self.sent = None; }
        let Some(s) = devlist::decode_switch(p) else { return false };
        self.switch_asked(ctx, s, from);
        true
    }

    fn switch_asked(&mut self, ctx: &ServiceContext, s: Switch, from: &gs::ipc::Request) {
        // The supervisor sends none; one that came all the same is given back, or each would keep a slot of this
        // task's table.
        if let Some(c) = from.reply { gs::cap::remove(ctx, c); }
        if !from.controls {
            ctx.log_fmt(format_args!("{}: refused to switch a device - the sender does not hold service_control", self.name));
        } else if self.list.get(s.port, s.vid, s.pid).is_some_and(
            |d| d.state == (if s.on { devlist::OFF } else { devlist::ON }) && d.kind != devlist::SOLDERED) {
            self.switch = Some(s);
        }
    }

    /// Whether a switch waits for the next pass.
    pub fn pending(&self) -> bool { self.switch.is_some() }

    /// Whether the switch that waits takes the device at this socket away.
    pub fn leaving(&self, root: u32, hub_port: u32) -> bool {
        self.switch.is_some_and(|s| !s.on && Some(s.port) == number(root, hub_port))
    }

    /// Act on the switch that waits. Returns the device to be brought back, and the one switched off; `end` says
    /// whether the first was found.
    pub fn take(&mut self) -> (Option<Dev>, Option<Switch>) {
        let Some(s) = self.switch.take() else { return (None, None) };
        if !s.on {
            self.set_off(s.port);
            return (None, Some(s));
        }
        self.asked = self.list.get(s.port, s.vid, s.pid).copied();
        self.list.remove(s.port);
        (self.asked, None)
    }

    /// Forget every device but those that are off: for a host whose every pass finds the rest again.
    pub fn forget(&mut self) {
        let mut kept = List::new();
        for d in self.list.iter().filter(|d| d.state == devlist::OFF) { let _ = kept.set(*d); }
        self.list = kept;
    }

    /// The device in this socket is gone, or is to be read again. One that is off is left as it is.
    pub fn left(&mut self, root: u32, hub_port: u32) {
        if self.is_off(root, hub_port) { return; }
        if let Some(n) = number(root, hub_port) { self.list.remove(n); }
    }

    /// Whether a device in use is known in this socket.
    pub fn is_on(&self, root: u32, hub_port: u32) -> bool {
        number(root, hub_port).is_some_and(|n| self.list.iter().any(|d| d.port == n && d.state == devlist::ON))
    }

    fn set_off(&mut self, port: u16) {
        self.list.set_state(port, devlist::OFF);
        self.found_empty(port, false);
    }

    /// Socket `n`, a switched-off device's, read as empty or not. How many times running it was: a place is kept only
    /// while one is counted, and there are as many as there can be devices.
    fn found_empty(&mut self, n: u16, empty: bool) -> u8 {
        let at = self.empty.iter().position(|e| e.0 == n);
        if !empty {
            if let Some(i) = at { self.empty[i] = (0, 0); }
            return 0;
        }
        let Some(e) = at.or_else(|| self.empty.iter().position(|e| e.0 == 0)).map(|i| &mut self.empty[i]) else { return 0 };
        *e = (n, e.1.saturating_add(1));
        e.1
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
        if self.found_empty(n, !c) >= GONE_AFTER { self.pulled(ctx, root, hub_port); }
    }

    /// The device in this socket was certainly pulled out: the hub says that its connection changed. One that is off is
    /// forgotten at once, and whatever is there now is new.
    pub fn pulled(&mut self, ctx: &ServiceContext, root: u32, hub_port: u32) {
        let Some(n) = number(root, hub_port) else { return };
        let off = self.is_off(root, hub_port);
        self.found_empty(n, false);
        self.list.remove(n);
        if off {
            ctx.log_fmt(format_args!("{}: the switched-off device on root port {} hub port {} was pulled out", self.name, root, hub_port));
        }
    }

    /// A device this pass read the descriptors of.
    pub fn found(&mut self, ctx: &ServiceContext, root: u32, hub_port: u32, ids: u32, kind: u8) {
        let room = number(root, hub_port).is_some_and(|port| self.list.set(
            Dev { port, vid: ids as u16, pid: (ids >> 16) as u16, state: devlist::ON, kind }));
        if !room {
            ctx.log_fmt(format_args!(
                "{}: {:04x}:{:04x} on root port {} hub port {} is not listed by `hardware usb` - there is no room for it",
                self.name, ids & 0xFFFF, ids >> 16, root, hub_port));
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
        let mut b = [0u8; devlist::LEN_MAX];
        let n = self.list.encode(self.host, &mut b);
        let msg = Message::from_bytes(&b[..n]);
        let sent = gs::ipc::try_send(ctx, SUPERVISOR, &msg).is_ok()
            || (gs::cap::reacquire(ctx, SUPERVISOR) && gs::ipc::try_send(ctx, SUPERVISOR, &msg).is_ok());
        if !sent {
            ctx.log_fmt(format_args!(
                "{}: could not send the supervisor the list of USB devices - `hardware usb` shows the last one until the next",
                self.name));
        }
    }
}
