// SPDX-License-Identifier: Apache-2.0
//! The hubs this host watches: the one behind a root port, and those plugged into that one, such as a dock's
//! (`backlog/195`). A hub behind two others is read, said, and not looked behind.
//!
//! A socket is one byte everywhere in this service: the port of the first hub in the low half and, behind a second hub,
//! that hub's port in the high half. `godspeed_usb::sockets::number` puts the root port beside it.
//!
//! Free of dependencies, so its tests run on the PC (`scripts/host_test_check.py`).

/// The first hub, and three behind it.
pub const MAX: usize = 4;
/// The most ports of one hub that are watched: what half a byte can number.
pub const PORTS_MAX: u8 = 15;

/// One hub, addressed and configured.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hub {
    pub addr: u8,
    pub mps0: u32,
    pub nports: u8,
    /// The first hub's port this one is in, or 0 for the first hub itself.
    pub under: u8,
    /// Its status-change endpoint: the number (0 for none), the packet size, and the data toggle, which lasts as long as the
    /// hub's configuration does.
    pub ep: u8,
    pub mps: u16,
    pub toggle: u32,
}

impl Hub {
    /// The socket its port `port` is.
    pub fn socket(&self, port: u8) -> u8 {
        if self.under == 0 { port } else { port << 4 | self.under }
    }
}

/// Is `socket` the one at `of`, or behind a hub in it?
pub fn within(socket: u8, of: u8) -> bool {
    socket == of || (of <= PORTS_MAX && socket & 0x0F == of)
}

/// The table. The first hub is in place 0.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hubs([Option<Hub>; MAX]);

impl Hubs {
    pub const NONE: Hubs = Hubs([None; MAX]);

    pub fn get(&self, i: usize) -> Option<Hub> { self.0.get(i).copied().flatten() }

    pub fn get_mut(&mut self, i: usize) -> Option<&mut Hub> { self.0.get_mut(i)?.as_mut() }

    /// Put `hub` in place `i`.
    pub fn set(&mut self, i: usize, hub: Hub) {
        if let Some(h) = self.0.get_mut(i) { *h = Some(hub); }
    }

    /// A place for one more hub behind the first.
    pub fn free(&self) -> Option<usize> { (1..MAX).find(|&i| self.0[i].is_none()) }

    /// The place of the hub in the first hub's port `socket`.
    pub fn at(&self, socket: u8) -> Option<usize> {
        (1..MAX).find(|&i| self.0[i].is_some_and(|h| h.under == socket))
    }

    /// The hub in `socket` left. Returns it.
    pub fn leave(&mut self, socket: u8) -> Option<Hub> {
        let i = self.at(socket)?;
        self.0[i].take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub(under: u8) -> Hub { Hub { addr: 1, mps0: 64, nports: 4, under, ep: 1, mps: 1, toggle: 0 } }

    #[test]
    fn a_socket_names_both_ports() {
        assert_eq!(hub(0).socket(5), 5);
        assert_eq!(hub(5).socket(2), 0x25);
        assert_eq!(hub(15).socket(15), 0xFF);
    }

    #[test]
    fn no_two_sockets_are_the_same_number() {
        let mut seen = [false; 256];
        for under in 0..=PORTS_MAX {
            for port in 1..=PORTS_MAX {
                let s = hub(under).socket(port) as usize;
                assert!(!seen[s] && s != 0);
                seen[s] = true;
            }
        }
    }

    #[test]
    fn what_is_behind_a_hub_leaves_with_it() {
        assert!(within(5, 5) && within(0x25, 5) && within(0x25, 0x25));
        assert!(!within(0x26, 5) && !within(6, 5) && !within(5, 0x25) && !within(0x35, 0x25));
    }

    #[test]
    fn a_hub_is_found_by_its_socket_and_forgotten() {
        let mut t = Hubs::NONE;
        t.set(0, hub(0));
        assert_eq!((t.at(0), t.at(5), t.free()), (None, None, Some(1)));
        t.set(1, hub(5));
        t.set(2, hub(6));
        assert_eq!((t.at(5), t.at(6), t.free()), (Some(1), Some(2), Some(3)));
        assert_eq!(t.leave(5), Some(hub(5)));
        assert_eq!((t.at(5), t.at(6), t.free(), t.leave(5)), (None, Some(2), Some(1), None));
        t.set(1, hub(1));
        t.set(3, hub(3));
        assert_eq!(t.free(), None);
        assert!(t.get(0).is_some_and(|h| h.under == 0));
    }
}
