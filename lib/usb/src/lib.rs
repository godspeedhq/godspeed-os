// SPDX-License-Identifier: MIT OR Apache-2.0
//! The USB domain library: what `xhci`, `ehci` and `dwc2` share that is USB's rather than Godspeed's.
//!
//! - [`hid`]: the boot-protocol keyboard and mouse - decoding, key repeat, the chords a keyboard signals.
//! - [`usbdev`]: a host's report to the supervisor about a device it binds for a driver of its own, and
//!   about the disk it serves.
//! - [`devlist`]: every device on a host's sockets, for `hardware usb`.
//! - [`sockets`]: a host's record of them, and of which are switched off.
//! - [`grant`]: the capability a host gives a device's driver, made and ended.
//!
//! The function protocol a host serves an installed driver is `gs::driver::bus::wire`, already in the
//! standard library because a contributor's driver speaks it. All of it is pure but [`sockets`], which tells the supervisor, and [`grant`].
#![deny(unsafe_code)]
#![no_std]

// `gs` everywhere in this crate: the standard library, the one way a Godspeed program is written.
extern crate godspeed as gs;

pub mod devlist;
pub mod grant;
pub mod hid;
pub mod sockets;
pub mod usbdev;

const _: () = assert!(devlist::MARKER == godspeed_supcmd::supcmd::MARKER, "a device list begins as every supervisor message does");
