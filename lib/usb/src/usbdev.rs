// SPDX-License-Identifier: MIT OR Apache-2.0
//! A USB host's report to the supervisor about a device it does not drive itself, so the supervisor can
//! start that device's driver when it arrives and stop it when it leaves (`docs/usb-device-drivers.md`).
//!
//! The host reports FACTS - present or not, VID:PID, how many times it has bound one - and never names a
//! driver: which driver a device gets is the supervisor's table. Sent with `try_send` and never answered,
//! so a host never waits on the supervisor (8.9). Each report is the host's whole state for that device,
//! not a change, so a duplicate is harmless and a lost one is corrected by the next.
//!
//! Moved here from the SDK on 2026-12-08 with the HID decoding: the format is the USB hosts' and the
//! supervisor's, a domain protocol rather than the kernel's (docs/driver-library.md).

/// The report's opcode, after `supcmd::MARKER`: `[MARKER, REPORT, present, gen(4 LE), vid(2 LE), pid(2 LE), host]`.
pub const REPORT: u8 = b'U';
/// Supervisor to host, one byte and no reply capability: send your report again. How a respawned
/// supervisor learns what is attached (6.2). In the host's request space beside `usbfn`'s ops (0x20 up),
/// clear of them and of every block and net op.
pub const ASK: u8 = 0x26;
pub const LEN: usize = 12;

/// Supervisor to host, `[DRIVER, gen (4 LE)]` with a capability to send to the driver it started for that binding: the host gives that
/// driver the device's own capability (`docs/usb-device-capability-design.md`). Taken only from a sender the kernel says holds
/// `service_control`.
pub const DRIVER: u8 = 0x29;

pub fn encode_driver(gen: u32) -> [u8; 5] {
    let g = gen.to_le_bytes();
    [DRIVER, g[0], g[1], g[2], g[3]]
}

/// The binding a [`DRIVER`] message is about, or `None` for anything that is not exactly one.
pub fn decode_driver(p: &[u8]) -> Option<u32> {
    match p { [DRIVER, a, b, c, d] => Some(u32::from_le_bytes([*a, *b, *c, *d])), _ => None }
}

/// Whether this host gives each driver a capability to its own device and answers nobody else. `xhci` and `dwc2` do not yet, and are
/// their drivers' peers (`backlog/191`).
pub fn by_capability(host: u8) -> bool { host == HOST_EHCI }

/// Which host a report is from: a PC has two that bind a device for a driver of its own, `xhci` and `ehci`, and
/// each reports only what IT has bound - so "nothing attached" from one says nothing of the other's.
pub const HOST_DWC2: u8 = 0;
pub const HOST_XHCI: u8 = 1;
pub const HOST_EHCI: u8 = 2;
/// How many host numbers there are: a table indexed by one is this long.
pub const HOSTS: usize = 3;

/// The service a host number names, or `None` for a number that is not one.
pub fn host_name(host: u8) -> Option<&'static str> {
    match host {
        HOST_DWC2 => Some("dwc2"),
        HOST_XHCI => Some("xhci"),
        HOST_EHCI => Some("ehci"),
        _ => None,
    }
}

/// One report. `gen` counts every bind on that host, so the same dongle bound again - a replug, or the
/// host re-enumerating it - reads differently from the same dongle still bound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Report {
    pub present: bool,
    pub gen: u32,
    pub vid: u16,
    pub pid: u16,
    /// The host it is from (`HOST_*`).
    pub host: u8,
}

pub fn encode(r: &Report) -> [u8; LEN] {
    let mut b = [0u8; LEN];
    b[0] = godspeed_supcmd::supcmd::MARKER;
    b[1] = REPORT;
    b[2] = r.present as u8;
    b[3..7].copy_from_slice(&r.gen.to_le_bytes());
    b[7..9].copy_from_slice(&r.vid.to_le_bytes());
    b[9..11].copy_from_slice(&r.pid.to_le_bytes());
    b[11] = r.host;
    b
}

/// A host's report on the USB DISK it serves: `[MARKER, STORAGE, present, host]`. Separate from [`Report`],
/// which is the one vendor-specific device a host binds for a driver of its own: a disk is bound INSIDE its
/// host, which serves its blocks over IPC, and nothing is started for it. What the supervisor does with it is
/// grant the system's storage driver that host as a peer, and only while the host has a disk bound
/// (`docs/driver-library.md`, "`block-driver`'s USB host from the device report", decided 2026-12-06). Its
/// whole state, never a change, so [`ASK`] is answered by sending it again, as for [`Report`]. `B` for block:
/// clear of every `supcmd` command byte it shares the marker with (`S` is `SPAWN`).
pub const STORAGE: u8 = b'B';
pub const STORAGE_LEN: usize = 4;

/// A storage report: whether `host` (`HOST_*`) has a disk bound.
pub fn encode_storage(present: bool, host: u8) -> [u8; STORAGE_LEN] {
    [godspeed_supcmd::supcmd::MARKER, STORAGE, present as u8, host]
}

/// `(present, host)`, or `None` for anything that is not exactly a storage report.
pub fn decode_storage(p: &[u8]) -> Option<(bool, u8)> {
    if p.len() != STORAGE_LEN || p[0] != godspeed_supcmd::supcmd::MARKER || p[1] != STORAGE || p[2] > 1 || host_name(p[3]).is_none() {
        return None;
    }
    Some((p[2] == 1, p[3]))
}

/// `None` for anything that is not exactly a report.
pub fn decode(p: &[u8]) -> Option<Report> {
    if p.len() != LEN || p[0] != godspeed_supcmd::supcmd::MARKER || p[1] != REPORT || p[2] > 1 || host_name(p[11]).is_none() {
        return None;
    }
    Some(Report {
        present: p[2] == 1,
        gen: u32::from_le_bytes([p[3], p[4], p[5], p[6]]),
        vid: u16::from_le_bytes([p[7], p[8]]),
        pid: u16::from_le_bytes([p[9], p[10]]),
        host: p[11],
    })
}
