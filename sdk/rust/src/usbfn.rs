// SPDX-License-Identifier: MIT OR Apache-2.0
//! The USB FUNCTION PROTOCOL's numbers: what a USB host service (`xhci`, `dwc2`, `ehci`) answers for a device it
//! binds for a driver of its own, and what that driver asks. A driver package speaks it through
//! `gs::driver::bus`; the WiFi dongle's driver through `godspeed_wifi::usbfn`, which re-exports these and says
//! what each one means in full (`lib/wifi/src/usbfn.rs`). Every request starts with its op, and every reply with
//! `[op, status]`.

/// `[op]` -> `[op, status, vid (2 LE), pid (2 LE), gen (4 LE), ...]`: which device is bound, and which binding of it.
pub const OP_INFO: u8 = 0x20;
/// Where an `OP_INFO` answer's binding generation starts.
pub const INFO_GEN_AT: usize = 6;
/// Where the optional part of an `OP_INFO` answer starts (where the device is, from a host that says).
pub const INFO_WHERE_AT: usize = 10;
/// `[op, setup (8), data out...]` -> `[op, status, data in...]`: one control transfer on the default endpoint.
pub const OP_CONTROL: u8 = 0x21;
/// `OP_CONTROL`, attempted exactly once: the host does not retry it.
pub const OP_CONTROL_ONCE: u8 = 0x22;

/// Whether `setup` is a request only the host itself makes: SET_ADDRESS. A device told to take the address of another would be sent
/// what is meant for that one, a keyboard or another driver's device, so every host refuses it with `ST_BAD_REQUEST`.
pub fn is_hosts_own(setup: &[u8; 8]) -> bool {
    setup[0] & 0x60 == 0 && setup[1] == 5
}
/// `[op]` -> `[op, status, transfer...]`: the bulk IN transfer the host holds, if any; the IN armed again (`ehci`
/// holds none: it waits briefly for the device and answers what came).
pub const OP_BULK_IN: u8 = 0x23;
/// `[op, out, transfer...]` -> `[op, status]`: one bulk OUT transfer to the device's `out`th bulk OUT endpoint.
pub const OP_BULK_OUT: u8 = 0x24;
/// `[op]` -> `[op, status, transfer...]`: what the device's interrupt IN endpoint has to say, if anything, as [`OP_BULK_IN`] (`ehci`
/// takes it; `xhci` and `dwc2` answer `ST_BAD_REQUEST`).
pub const OP_INTERRUPT_IN: u8 = 0x2A;
/// `[op]` -> `[op, status]`: from now on keep a bulk IN armed and send `NOTE_BULK_IN` when a transfer came, and answer `OP_BULK_IN` at
/// once (`ehci`; `xhci` and `dwc2` always do; `xhci` says so with `ST_OK`, and `dwc2` answers `ST_BAD_REQUEST`). It lasts as long as the driver has the device.
pub const OP_BULK_NOTIFY: u8 = 0x2B;
/// `[op, interface, setting, endpoint, packet size (2 LE)]` -> `[op, status]`: put the interface in the setting in which it sends on that
/// isochronous IN endpoint, and collect what it sends. The packet size is the endpoint's `wMaxPacketSize` as its descriptor writes it, and
/// the endpoint one that sends in every microframe. One stream at a time for a host. `ehci` takes it, for a high-speed device; `xhci`
/// and `dwc2` answer `ST_BAD_REQUEST`.
pub const OP_STREAM_START: u8 = 0x31;
/// `[op]`, sent as a request with an attachment -> `[op, status, packets lost (4 LE), packets damaged (4 LE)]`, and beside it the packets that came,
/// each as its length (2 LE) and its bytes. The host stops a stream nobody has collected from for 2 seconds.
pub const OP_STREAM_IN: u8 = 0x32;
/// `[op]` -> `[op, status]`: stop the stream and put the interface back in its first setting, in which it sends nothing.
pub const OP_STREAM_STOP: u8 = 0x33;
/// The most one interrupt transfer carries: a high-speed endpoint's largest packet.
pub const INTERRUPT_MAX: usize = 1024;
/// `[op, notice]`, never answered: names a notice that arrived in place of an answer.
pub const OP_SYNC: u8 = 0x25;
/// Sent by the host, unanswered: a bulk IN transfer is held - ask `OP_BULK_IN`.
pub const NOTE_BULK_IN: u8 = 0x2E;
/// `[op]` -> `[op, status]`: reset the device's port and bind it afresh (`dwc2` takes it; `xhci` and `ehci` answer `ST_BAD_REQUEST`).
pub const OP_REPLUG: u8 = 0x27;
/// Sent by the host, unanswered: the binding changed - ask `OP_INFO`.
pub const NOTE_RADIO: u8 = 0x2F;
/// `[NOTE_DEVICE, the host's name]` with a capability: the host gives a driver its device (`docs/usb-device-capability-design.md`).
/// With no capability it is the host asking whether the driver's queue has room, and is ignored. A request through the capability is
/// `[tag, op, ...]`, and its answer `[tag, op, status, ...]`: the tag tells the answer from one to a request given up on.
pub const NOTE_DEVICE: u8 = 0x2C;
/// The transfer was done (or, for `OP_INFO`, a device is bound).
pub const ST_OK: u8 = 0;
/// No device is bound on this host.
pub const ST_NO_DEVICE: u8 = 1;
/// The host tried, and the device or the bus did not complete it.
pub const ST_FAILED: u8 = 2;
/// The request was malformed.
pub const ST_BAD_REQUEST: u8 = 3;
/// The most data one control transfer carries, either way, on every host.
pub const CONTROL_MAX: usize = 256;
/// The most a control transfer IN carries on `ehci`: a camera's configuration descriptor is longer than [`CONTROL_MAX`], and a device
/// sends one from its start or not at all. `xhci` and `dwc2` answer `ST_BAD_REQUEST` past [`CONTROL_MAX`].
pub const CONTROL_IN_MAX: usize = 3584;
/// The most one bulk IN transfer carries: seven 512-byte high-speed packets, beside the reply's two bytes.
pub const BULK_IN_MAX: usize = 3584;
/// The most one bulk OUT transfer carries: the rest of a message after the tag, the op and the endpoint byte.
pub const BULK_OUT_MAX: usize = crate::ipc::MAX_PAYLOAD - 3;
const _: () = assert!(BULK_IN_MAX + 3 <= crate::ipc::MAX_PAYLOAD);
const _: () = assert!(BULK_IN_MAX % 512 == 0);
