// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every device on a USB host's sockets, as the host tells the supervisor: `hardware usb` shows it
//! (`backlog/fixed/168`). Apart from [`usbdev`](crate::usbdev)'s two reports, which start and stop drivers: this one
//! changes nothing, and is only what is there.
//!
//! The whole list each time, never a change, so a lost one is put right by the next. Sent with `try_send` and
//! never answered. Free of dependencies, so its tests run on the host (`scripts/host_test_check.py`).

/// `supcmd::MARKER`, which every message to the supervisor begins with; `lib.rs` checks that the two agree.
pub const MARKER: u8 = 0x01;
/// The opcode: `[MARKER, LIST, host, count, (port LE, kind, state, vid LE, pid LE)*]`. Clear of every `supcmd` command.
pub const LIST: u8 = b'V';
/// The most devices one host lists: what a laptop has inside it, and a dock's hub with what is plugged into that.
pub const MAX: usize = 16;
const HEAD: usize = 4;
const ENTRY: usize = 8;
/// The longest list message.
pub const LEN_MAX: usize = HEAD + MAX * ENTRY;

/// What the host uses the device as.
pub const KEYBOARD: u8 = 1;
pub const STORAGE: u8 = 2;
pub const NETWORK: u8 = 3;
/// Bound for a driver of its own, which the supervisor starts (a WiFi dongle, a package's device).
pub const FUNCTION: u8 = 4;
/// Answered, and nothing here drives it.
pub const OTHER: u8 = 5;

/// The network chip soldered to the board. It has no socket to pull it out of, so it is not switched.
pub const SOLDERED: u8 = 6;

/// A mouse.
pub const MOUSE: u8 = 7;

/// A hub whose own sockets the host watches too.
pub const HUB: u8 = 8;

/// Its socket is on and the device is in use.
pub const ON: u8 = 0;
/// Its socket is switched off.
pub const OFF: u8 = 1;

/// One device, by the socket it is in: a hub's port, 1 to 15, on a host with the one hub. On a host with root ports of
/// its own, the root port in the high byte, and in the low one the port of the hub behind it, or 0, in the low half and the
/// port of a second hub behind that, or 0, in the high half.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Dev {
    pub port: u16,
    pub kind: u8,
    pub state: u8,
    pub vid: u16,
    pub pid: u16,
}

/// A socket's number as it is shown: `4`; `1.4` for port 4 of the hub on root port 1; `1.4.2` for port 2 of a hub in that one.
pub struct Socket(u16);

impl core::fmt::Display for Socket {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut dot = "";
        for p in [self.0 >> 8, self.0 & 15, self.0 >> 4 & 15].into_iter().filter(|&p| p != 0) {
            write!(f, "{}{}", dot, p)?;
            dot = ".";
        }
        Ok(())
    }
}

impl Dev {
    pub fn socket(&self) -> Socket { Socket(self.port) }
}

/// One host's devices, at most one to a port.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct List {
    dev: [Option<Dev>; MAX],
}

impl List {
    pub const fn new() -> Self {
        List { dev: [None; MAX] }
    }

    /// The device in `d.port`, in place of what was there. False when there is no room for another.
    pub fn set(&mut self, d: Dev) -> bool {
        let at = self.dev.iter().position(|e| e.is_some_and(|e| e.port == d.port))
            .or_else(|| self.dev.iter().position(|e| e.is_none()));
        match at {
            Some(i) => { self.dev[i] = Some(d); true }
            None => false,
        }
    }

    /// Whatever was in `port` has been pulled out.
    pub fn remove(&mut self, port: u16) {
        for e in self.dev.iter_mut() {
            if e.is_some_and(|d| d.port == port) { *e = None; }
        }
    }

    /// The socket of the device in `port` is now `state`.
    pub fn set_state(&mut self, port: u16, state: u8) {
        for d in self.dev.iter_mut().flatten() {
            if d.port == port { d.state = state; }
        }
    }

    /// The device in `port`, if that is the one with these IDs.
    pub fn get(&self, port: u16, vid: u16, pid: u16) -> Option<&Dev> {
        self.iter().find(|d| d.port == port && d.vid == vid && d.pid == pid)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Dev> {
        self.dev.iter().flatten()
    }

    /// Whether something is in a socket here that was not in `before`. A hub is not something: what is behind it is. A device switched off is
    /// still in its socket, and the network chip on the board was never out of one.
    pub fn gained(&self, before: &List) -> bool {
        self.iter().any(|d| d.kind != HUB && d.kind != SOLDERED && before.get(d.port, d.vid, d.pid).is_none())
    }

    /// The message for `host` (`usbdev::HOST_*`) in `out`, and its length.
    pub fn encode(&self, host: u8, out: &mut [u8; LEN_MAX]) -> usize {
        out[..HEAD].copy_from_slice(&[MARKER, LIST, host, 0]);
        let mut n = HEAD;
        for d in self.iter() {
            let (at, v, p) = (d.port.to_le_bytes(), d.vid.to_le_bytes(), d.pid.to_le_bytes());
            out[n..n + ENTRY].copy_from_slice(&[at[0], at[1], d.kind, d.state, v[0], v[1], p[0], p[1]]);
            out[3] += 1;
            n += ENTRY;
        }
        n
    }
}

impl Default for List {
    fn default() -> Self { Self::new() }
}

/// `(host, list)`, or `None` for anything that is not exactly a list.
pub fn decode(p: &[u8]) -> Option<(u8, List)> {
    if p.len() < HEAD || p[0] != MARKER || p[1] != LIST { return None; }
    let count = p[3] as usize;
    if count > MAX || p.len() != HEAD + count * ENTRY { return None; }
    let mut list = List::new();
    for e in p[HEAD..].chunks_exact(ENTRY) {
        let d = Dev { port: u16::from_le_bytes([e[0], e[1]]), kind: e[2], state: e[3],
                      vid: u16::from_le_bytes([e[4], e[5]]), pid: u16::from_le_bytes([e[6], e[7]]) };
        if !(KEYBOARD..=HUB).contains(&d.kind) || d.state > OFF { return None; }
        if list.iter().any(|x| x.port == d.port) { return None; }
        let _ = list.set(d);
    }
    Some((p[2], list))
}

/// Supervisor to host, `hardware <device> off` and `on`: `[SWITCH, on, port LE, vid LE, pid LE]`, no reply capability. The
/// host says what came of it in its next [`List`]. It obeys only a sender the kernel says held `service_control`. In
/// the host's request space beside `usbdev::ASK` (0x26), clear of `usbfn`'s ops and of the interrupt's 0x29.
pub const SWITCH: u8 = 0x28;
pub const SWITCH_LEN: usize = 8;

/// One device to switch, named by its port and by the IDs it had there, so a device swapped for another in between is
/// not switched in its place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Switch {
    pub on: bool,
    pub port: u16,
    pub vid: u16,
    pub pid: u16,
}

pub fn encode_switch(s: &Switch) -> [u8; SWITCH_LEN] {
    let (at, v, p) = (s.port.to_le_bytes(), s.vid.to_le_bytes(), s.pid.to_le_bytes());
    [SWITCH, s.on as u8, at[0], at[1], v[0], v[1], p[0], p[1]]
}

pub fn decode_switch(p: &[u8]) -> Option<Switch> {
    if p.len() != SWITCH_LEN || p[0] != SWITCH || p[1] > 1 { return None; }
    Some(Switch { on: p[1] == 1, port: u16::from_le_bytes([p[2], p[3]]), vid: u16::from_le_bytes([p[4], p[5]]), pid: u16::from_le_bytes([p[6], p[7]]) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(port: u16, kind: u8) -> Dev {
        Dev { port, kind, state: ON, vid: 0x0bda, pid: 0x8176 }
    }

    #[test]
    fn a_device_is_gained_once_and_a_hub_or_a_switch_is_not_one() {
        let at = |port, kind, state| Dev { port, kind, state, vid: 1, pid: 2 };
        let (none, mut one) = (List::new(), List::new());
        let _ = one.set(at(3, STORAGE, ON));
        assert!(one.gained(&none) && !none.gained(&one) && !one.gained(&one));
        let mut off = one;
        off.set_state(3, OFF);
        assert!(!off.gained(&one) && !one.gained(&off));
        let mut hub = one;
        let _ = hub.set(at(1, HUB, ON));
        let _ = hub.set(at(2, SOLDERED, ON));
        assert!(!hub.gained(&one));
    }

    #[test]
    fn a_list_survives_the_trip() {
        let mut l = List::new();
        for p in 1..=MAX as u16 { assert!(l.set(dev(p << 8 | p, STORAGE))); }
        l.set_state(0x303, OFF);
        let mut b = [0u8; LEN_MAX];
        let n = l.encode(2, &mut b);
        assert_eq!(n, LEN_MAX);
        assert_eq!(decode(&b[..n]), Some((2, l)));
    }

    #[test]
    fn a_socket_is_shown_by_its_ports() {
        extern crate std;
        use std::string::ToString;
        for (n, s) in [(4, "4"), (0x100, "1"), (0x104, "1.4"), (0xF00, "15"), (0xF0F, "15.15"), (0x125, "1.5.2")] {
            assert_eq!(dev(n, OTHER).socket().to_string(), s);
        }
    }

    #[test]
    fn an_empty_list_is_a_list() {
        let mut b = [0u8; LEN_MAX];
        let n = List::new().encode(0, &mut b);
        assert_eq!(decode(&b[..n]), Some((0, List::new())));
    }

    #[test]
    fn a_port_holds_one_device() {
        let mut l = List::new();
        assert!(l.set(dev(4, KEYBOARD)) && l.set(dev(4, FUNCTION)));
        assert_eq!(l.iter().count(), 1);
        assert_eq!(l.iter().next().map(|d| d.kind), Some(FUNCTION));
        l.remove(4);
        assert_eq!(l, List::new());
    }

    #[test]
    fn a_full_list_refuses_another_port() {
        let mut l = List::new();
        for p in 1..=MAX as u16 { assert!(l.set(dev(p, OTHER))); }
        assert!(!l.set(dev(MAX as u16 + 1, OTHER)));
        assert!(l.set(dev(1, KEYBOARD)));
    }

    #[test]
    fn a_switch_survives_the_trip() {
        for on in [true, false] {
            let s = Switch { on, port: 0x125, vid: 0x0bda, pid: 0x8176 };
            let b = encode_switch(&s);
            assert_eq!(decode_switch(&b), Some(s));
            assert_eq!(decode_switch(&b[..SWITCH_LEN - 1]), None);
        }
        assert_eq!(decode_switch(&[SWITCH, 2, 4, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn a_device_is_found_by_port_and_ids() {
        let mut l = List::new();
        l.set(dev(4, FUNCTION));
        assert!(l.get(4, 0x0bda, 0x8176).is_some());
        assert!(l.get(3, 0x0bda, 0x8176).is_none() && l.get(4, 0x0bda, 0x8177).is_none());
    }

    #[test]
    fn a_bad_message_is_refused() {
        let mut l = List::new();
        l.set(dev(1, KEYBOARD));
        l.set(dev(2, STORAGE));
        let mut b = [0u8; LEN_MAX];
        let n = l.encode(0, &mut b);
        assert!(decode(&b[..n]).is_some());
        for cut in 0..n { assert_eq!(decode(&b[..cut]), None); }
        assert_eq!(decode(&b[..n + 1]), None);
        for (at, v) in [(0, 0), (1, b'U'), (3, 1), (3, 200), (6, 0), (6, 9), (7, 2), (12, 1)] {
            let mut c = b;
            c[at] = v;
            assert_eq!(decode(&c[..n]), None, "byte {} as {}", at, v);
        }
    }
}
