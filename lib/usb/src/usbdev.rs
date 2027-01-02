// SPDX-License-Identifier: MIT OR Apache-2.0
//! A USB host's report to the supervisor about a device it does not drive itself, so the supervisor can
//! start that device's driver when it arrives and stop it when it leaves (`docs/usb-device-drivers.md`).
//!
//! The host reports FACTS - present or not, VID:PID, how many times it has bound one - and never names a
//! driver: which driver a device gets is the supervisor's table. Sent with `try_send` and never answered,
//! so a host never waits on the supervisor (8.9). Each report is the host's whole state, every device it has bound,
//! not a change, so a duplicate is harmless and a lost one is corrected by the next.
//!
//! Moved here from the SDK on 2026-12-08 with the HID decoding: the format is the USB hosts' and the
//! supervisor's, a domain protocol rather than the kernel's (docs/driver-library.md).

/// The report's opcode, after `supcmd::MARKER`: `[MARKER, REPORT, host, count, (gen(4 LE), vid(2 LE), pid(2 LE), class)*]`.
pub const REPORT: u8 = b'U';
/// Supervisor to host, one byte and no reply capability: send your report again. How a respawned
/// supervisor learns what is attached (6.2). In the host's request space beside `usbfn`'s ops (0x20 up),
/// clear of them and of every block and net op.
pub const ASK: u8 = 0x26;
/// The most devices one host binds for drivers of their own (`docs/usb-device-capability-design.md`, 6).
pub const MAX: usize = 8;
const HEAD: usize = 4;
const ENTRY: usize = 9;
/// The longest report.
pub const LEN_MAX: usize = HEAD + MAX * ENTRY;

/// Supervisor to host, `[DRIVER, gen (4 LE), the driver's name]` with a capability to send to the driver it started for that binding: the
/// host gives that driver the device's own capability (`docs/usb-device-capability-design.md`). Taken only from a sender the kernel says holds
/// `service_control`.
pub const DRIVER: u8 = 0x29;

/// Supervisor to host, `[UNDRIVEN, gen (4 LE)]`: nothing here drives that binding, so the host can say so on the screen.
pub const UNDRIVEN: u8 = 0x30;

/// The longest of either.
pub const DRIVER_MAX: usize = 5 + 128;

/// A [`DRIVER`] message for the driver called `name`, or an [`UNDRIVEN`] one: the bytes, and how many.
pub fn encode_driver(gen: u32, name: Option<&str>) -> ([u8; DRIVER_MAX], usize) {
    let mut m = [0u8; DRIVER_MAX];
    m[0] = if name.is_some() { DRIVER } else { UNDRIVEN };
    m[1..5].copy_from_slice(&gen.to_le_bytes());
    let name = name.unwrap_or("").as_bytes();
    let n = name.len().min(DRIVER_MAX - 5);
    m[5..5 + n].copy_from_slice(&name[..n]);
    (m, 5 + n)
}

/// The binding such a message is about and its driver's name, `None` for one nothing drives; or `None` for any other message.
pub fn decode_driver(p: &[u8]) -> Option<(u32, Option<&str>)> {
    let (&[op, a, b, c, d], name) = p.split_first_chunk::<5>()?;
    let gen = u32::from_le_bytes([a, b, c, d]);
    match op {
        DRIVER if !name.is_empty() => Some((gen, Some(core::str::from_utf8(name).ok()?))),
        UNDRIVEN if name.is_empty() => Some((gen, None)),
        _ => None,
    }
}


/// Which host a report is from: a PC has two that bind a device for a driver of its own, `xhci` and `ehci`, and
/// each reports only what IT has bound - so "nothing attached" from one says nothing of the other's.
pub const HOST_DWC2: u8 = 0;
pub const HOST_XHCI: u8 = 1;
pub const HOST_EHCI: u8 = 2;
/// The same program on a PC's second USB 2.0 controller.
pub const HOST_EHCI2: u8 = 3;
/// How many host numbers there are: a table indexed by one is this long.
pub const HOSTS: usize = 4;

/// The service a host number names, or `None` for a number that is not one.
pub fn host_name(host: u8) -> Option<&'static str> {
    match host {
        HOST_DWC2 => Some("dwc2"),
        HOST_XHCI => Some("xhci"),
        HOST_EHCI => Some("ehci"),
        HOST_EHCI2 => Some("ehci2"),
        _ => None,
    }
}

/// One device a host has bound. `gen` counts every bind on that host, so the same dongle bound again - a replug, or the
/// host re-enumerating it - reads differently from the same dongle still bound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Bound {
    pub gen: u32,
    pub vid: u16,
    pub pid: u16,
    /// Its first interface's class: [`DISK`] for a stick.
    pub class: u8,
}

impl Bound {
    /// Is it the device `id` names, by maker and part or by its class ([`any_of`])? A device says its own maker and
    /// part, so one that claims the maker number 0 is never found by them: it would answer for a whole class.
    pub fn is(&self, id: (u16, u16)) -> bool {
        if id.0 == 0 { any_of(self.class) == id } else { (self.vid, self.pid) == id }
    }
}

/// The class of a USB disk, which a stick is.
pub const DISK: u8 = 0x08;

/// Any device of a class, where a device is named by maker and part: no maker has the number 0.
pub const fn any_of(class: u8) -> (u16, u16) { (0, class as u16) }

/// One report: every device the host has bound, in the order it bound them in its table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Report {
    /// The host it is from (`HOST_*`).
    pub host: u8,
    dev: [Option<Bound>; MAX],
}

impl Report {
    pub const fn new(host: u8) -> Self { Report { host, dev: [None; MAX] } }

    /// A host that binds one device at most.
    pub fn one(host: u8, dev: Option<Bound>) -> Self {
        let mut r = Report::new(host);
        r.dev[0] = dev;
        r
    }

    /// Add a device; `false` when there is no room.
    pub fn push(&mut self, b: Bound) -> bool {
        match self.dev.iter_mut().find(|d| d.is_none()) {
            Some(d) => { *d = Some(b); true }
            None => false,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Bound> { self.dev.iter().flatten() }

    /// The binding of the first `(vid, pid)` this host has, or of the first of a class ([`any_of`]), if any.
    pub fn of(&self, id: (u16, u16)) -> Option<&Bound> { self.iter().find(|b| b.is(id)) }

    /// Is binding `gen` in it?
    pub fn has(&self, gen: u32) -> bool { self.iter().any(|b| b.gen == gen) }
}

/// The message, and its length.
pub fn encode(r: &Report) -> ([u8; LEN_MAX], usize) {
    let mut b = [0u8; LEN_MAX];
    b[0] = godspeed_supcmd::supcmd::MARKER;
    b[1] = REPORT;
    b[2] = r.host;
    let mut at = HEAD;
    for d in r.iter() {
        b[at..at + 4].copy_from_slice(&d.gen.to_le_bytes());
        b[at + 4..at + 6].copy_from_slice(&d.vid.to_le_bytes());
        b[at + 6..at + 8].copy_from_slice(&d.pid.to_le_bytes());
        b[at + 8] = d.class;
        at += ENTRY;
        b[3] += 1;
    }
    (b, at)
}

/// A host's report on the USB DISK it serves: `[MARKER, STORAGE, present, host]`. Separate from [`Report`],
/// which is the devices a host binds for drivers of their own: a disk is bound INSIDE its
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
    let (&[marker, op, host, count], rest) = p.split_first_chunk::<HEAD>()?;
    if marker != godspeed_supcmd::supcmd::MARKER || op != REPORT || host_name(host).is_none()
        || count as usize > MAX || rest.len() != count as usize * ENTRY {
        return None;
    }
    let mut r = Report::new(host);
    for (d, e) in r.dev.iter_mut().zip(rest.chunks_exact(ENTRY)) {
        *d = Some(Bound {
            gen: u32::from_le_bytes([e[0], e[1], e[2], e[3]]),
            vid: u16::from_le_bytes([e[4], e[5]]),
            pid: u16::from_le_bytes([e[6], e[7]]),
            class: e[8],
        });
    }
    Some(r)
}
