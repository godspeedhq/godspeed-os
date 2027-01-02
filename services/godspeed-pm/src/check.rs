// SPDX-License-Identifier: MIT OR Apache-2.0
//! A fetched package, checked from the disk alone.
//!
//! The signature over its manifest, the signing key's standing in this machine's trust record, the contract
//! and the binary against what the manifest names, and what the contract requests. `godspeed verify` and
//! `godspeed install` run it in `godspeed-pm`; the supervisor runs it AGAIN, by `#[path]`, before it starts the
//! image, and starts the very bytes this read and hashed rather than reading the file a second time. One
//! module, so the two can never disagree about what "intact" means.
//!
//! **What it does not do: reach the registry.** The trust record it reads (`namespaces.toml`, beside the
//! root) was verified against the registry's signed chain when `godspeed` wrote it. Here it is taken as
//! written, so it is exactly as protected as `/system` is - recorded in `docs/developer-services-design.md` 12.

use godspeed as gs;
use godspeed_package::trust::{KeyStatus, Namespaces};
use godspeed_package::{ArtifactVerifier, Kind, ManifestSignature, Sha256Digest};
use gs::ServiceContext;

use crate::meta::{self, Artifacts};
use crate::toml_lines::{lines, strings, Line, Val};

/// Where fetched packages are kept: `<DIR><publisher>/<name>/<version>/`.
pub const DIR: &str = "/system/packages/";
/// Where each registry's trust record is kept: `<TRUST><registry>/`.
pub const TRUST: &str = "/system/services/godspeed/trust/";
/// The keys this machine's OPERATOR trusts directly, for an unpublished package file: `<publisher> <key>` a line.
/// Apart from every registry's record, so neither can stand in for the other (`docs/developer-services-design.md`
/// 15.6). Outside `TRUST`, whose names are registries'.
pub const OPERATOR_KEYS: &str = "/system/services/godspeed/keys";
/// The largest that file is read.
pub const OPERATOR_KEYS_MAX: usize = 4 * 1024;
/// The name an operator-trusted copy is listed as coming from: not a name a registry can have.
pub const OPERATOR: &str = "(operator)";

/// Does this machine's operator trust `key` (as `ed25519:<hex>`) for `publisher`? Only a line naming both does.
pub fn operator_trusts(fs: &mut gs::fs::Fs<'_>, publisher: &str, key: &str) -> Result<bool, gs::Error> {
    let mut buf = [0u8; OPERATOR_KEYS_MAX];
    let n = match fs.read_into(OPERATOR_KEYS, &mut buf) {
        Ok(n) => n,
        Err(gs::Error::NotFound) => return Ok(false),
        Err(e) => return Err(e),
    };
    let text = core::str::from_utf8(&buf[..n]).unwrap_or("");
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).any(|l| {
        let mut w = l.split_whitespace();
        w.next() == Some(publisher) && w.next() == Some(key) && w.next().is_none()
    }))
}

pub const MANIFEST_MAX: usize = 4 * 1024;
pub const MSIG_MAX: usize = 1024;
pub const CONTRACT_MAX: usize = 4 * 1024;
/// The same for a built-in's own contract, whose comments make it longer: `nic-driver`'s is over 6 KiB, so at
/// [`CONTRACT_MAX`] it, `xhci` and `wifi-driver` could not be replaced. `osdev service-file` holds this figure too.
#[cfg(development)]
pub const BUILT_IN_CONTRACT_MAX: usize = 8 * 1024;
pub const ORIGIN_MAX: usize = 1024;
pub const NAMESPACES_MAX: usize = 8 * 1024;
/// The most send peers a contract may request and still be installed.
pub const MAX_PEERS: usize = 8;
/// The longest peer name kept: a whole package name, `publisher/name`, since a package may send to a package it
/// requires (`docs/developer-services-design.md` 16.2) - a built-in's name is far shorter.
pub const PEER_MAX: usize = godspeed_package::FULL_MAX;

/// The built-in services that take a frame to send and give one that arrived to any caller: the wired card's driver, the Pi 2's USB
/// ethernet, and the two WiFi drivers.
pub const FRAME_SERVICES: [&str; 4] = ["nic-driver", "dwc2", "wifi-driver", "wifi-usb"];

/// A sentence, bounded, for a row or a log line.
#[derive(Clone, Copy)]
pub struct Text { b: [u8; 160], n: usize }
impl Text {
    pub const fn new() -> Text { Text { b: [0; 160], n: 0 } }
    pub fn as_str(&self) -> &str { core::str::from_utf8(&self.b[..self.n]).unwrap_or("") }
}
impl core::fmt::Write for Text {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let take = s.len().min(self.b.len() - self.n);
        self.b[self.n..self.n + take].copy_from_slice(&s.as_bytes()[..take]);
        self.n += take;
        Ok(())
    }
}
fn text(args: core::fmt::Arguments<'_>) -> Text {
    let mut t = Text { b: [0; 160], n: 0 };
    let _ = core::fmt::Write::write_fmt(&mut t, args);
    t
}

/// The most devices one contract names. They are looked for one at a time as the driver starts, and are one line of the contract.
pub const IDS_MAX: usize = 16;

/// The devices a contract names, by maker and part (`hw_pci_id`, `hw_usb`): one, or a list of them that one driver drives
/// alike. The driver is given ONE: the first of them, in the contract's order, that the machine has.
#[derive(Clone, Copy)]
pub struct Ids { id: [(u16, u16); IDS_MAX], n: usize }

impl Ids {
    pub const NONE: Ids = Ids { id: [(0, 0); IDS_MAX], n: 0 };
    /// Any device of a class, as `usbdev::any_of` has it: no maker has the number 0.
    fn any_of(class: u8) -> Ids { let mut a = Ids::NONE; a.id[0] = (0, class as u16); a.n = 1; a }
    pub fn is_empty(&self) -> bool { self.n == 0 }
    pub fn iter(&self) -> impl Iterator<Item = (u16, u16)> + '_ { self.id[..self.n].iter().copied() }
    pub fn has(&self, id: (u16, u16)) -> bool { self.iter().any(|x| x == id) }
    pub fn first(&self) -> Option<(u16, u16)> { self.iter().next() }

    /// The value of `key`, on line `n`: one ID, or a list of them.
    fn read(n: usize, key: &str, value: Val<'_>) -> Result<Ids, Text> {
        Self::of(value).ok_or_else(|| text(format_args!(
            "contract.toml line {}: {} is the maker and the part, four hex digits each (\"10ec:8139\"), or a list of up to {} different ones", n, key, IDS_MAX)))
    }

    /// `None` for one that is not an ID, an empty list, the same ID twice, or more than fit.
    fn of(value: Val<'_>) -> Option<Ids> {
        let mut out = Ids::NONE;
        let mut add = |s: &str| -> Option<()> {
            let (v, d) = s.split_once(':')?;
            if v.len() != 4 || d.len() != 4 { return None; }
            let id = (u16::from_str_radix(v, 16).ok()?, u16::from_str_radix(d, 16).ok()?);
            // Vendor 0 is no vendor, and 0000:0000 is how `hw-enumerator` is asked for any device of the class.
            if id.0 == 0 || out.has(id) { return None; }
            *out.id.get_mut(out.n)? = id;
            out.n += 1;
            Some(())
        };
        match value {
            Val::Str(s) => add(s)?,
            Val::Strings(inner) => strings(inner).try_for_each(add)?,
            _ => return None,
        }
        (!out.is_empty()).then_some(out)
    }
}

/// `10ec:8139`, `10ec:8139 or 10ec:8138`: every one, since this is what the operator is asked to agree to. At most 204 bytes.
impl core::fmt::Display for Ids {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (i, (v, d)) in self.iter().enumerate() {
            let or = if i > 0 { " or " } else { "" };
            if v == 0 { write!(f, "{}any USB stick or disk", or)?; } else { write!(f, "{}{:04x}:{:04x}", or, v, d)?; }
        }
        Ok(())
    }
}

/// What a contract requests that installing it needs to know.
pub struct Contract {
    peers: [[u8; PEER_MAX]; MAX_PEERS],
    lens: [u8; MAX_PEERS],
    np: usize,
    /// It has `ipc_receive`: it gets an endpoint of its own.
    pub receives: bool,
    /// `[resources.memory] limit`, in bytes; 0 when the contract names none.
    pub memory_limit: u64,
    /// `hw_pci_class`: the device a driver drives, as the 24-bit PCI class code; `None` for anything else.
    pub pci_class: Option<u32>,
    /// `hw_pci_id`: WHICH device of that class, by vendor and device ID, or a list; none for the first of the class. It narrows
    /// `hw_pci_class` and never stands alone (backlog/fixed/127).
    pub pci_id: Ids,
    /// `hw_pci_bar`: which BAR holds its registers - an index, or 7 for "the first memory BAR" (`auto`).
    pub pci_bar: u32,
    /// `hw_pci_irq`: it asks for an interrupt.
    pub pci_irq: bool,
    /// `hw_dma`: the DMA arena it asks for, in bytes - memory its device reads and writes itself; 0 for none.
    pub dma_bytes: u64,
    /// `hw_device`: a FIXED device a driver drives, by KIND - a block on the board that no bus enumerates (the Pis'
    /// audio jack, the SDIO radio, a SoC's USB host or ethernet, the framebuffer). The kernel's own number for the
    /// kind and its name. The kernel resolves the window from what it knows of the board, exactly as it resolves a
    /// PCI class from its bus scan; a contract never names an address (operator, 2026-12-04: open to contributors).
    pub device_kind: Option<(u32, &'static str)>,
    /// `hw_clock_hz`: the clock rate the kernel starts with a fixed kind's grant (the audio PWM); 0 for none.
    pub clock_hz: u32,
    /// `hw_usb`: the USB device a driver drives, as (vendor, product), or a list; none for anything else.
    pub usb: Ids,
    /// `handover`: it can hand its state to a newer version of itself and end (`gs::handover`).
    pub handover: bool,
    /// `machine_facts`: it answers what it knows of the machine (`gs::driver::machine`), so `hardware status` asks it.
    pub machine_facts: bool,
    /// `settings`: it keeps settings of its own, in one file that it is given (`gs::settings`).
    pub settings: bool,
    /// `net_frames`: it answers for a network card (`gs::driver::net`), so the system's `nic-driver` stands in front of it.
    pub net_frames: bool,
    /// `pci_cfg`: it asks to read ANY PCI device's configuration space. SYSTEM-ONLY (operator, 2026-12-04): that is
    /// bus discovery, the system's job, and a driver is told where its own device is. A fetched package that asks for
    /// it is refused (`package`); a built-in is given it only where the supervisor's `SYSTEM_ONLY` names it.
    pub pci_cfg: bool,
    /// `resource_mint`: it asks to make capabilities for things it owns (CLAUDE.md 7.10). SYSTEM-ONLY, as `pci_cfg` is.
    pub resource_mint: bool,
    /// `console_push`: it asks to push bytes into the console INPUT ring the shell reads as typed commands - a
    /// keyboard's authority, and so the authority to type commands (CLAUDE.md 6.4, SEC-2). A built-in is given it only
    /// where the supervisor's `SYSTEM_ONLY` names it. A package may ask for it only as the driver of the keyboard
    /// controller, and the operator answers for it by a question of its own (operator, 2026-12-29); any other package is
    /// refused (`package`), since a USB keyboard is decoded by its host.
    pub console_push: bool,
    /// `hw_usb_class`: a USB DISK, by its interface class - `08`, mass storage, the one class the USB hosts report
    /// (`usbdev::STORAGE`). The supervisor grants a USB host named in `ipc_send` while that host reports a disk bound,
    /// and none where this machine has the PCI device the contract also names. A driver PACKAGE that names it is for any
    /// stick or disk a host has bound for a driver of its own (2027-01-02), which the one the system keeps its files on never is.
    pub usb_class: Option<u8>,
    /// `hw_confine`: whether its PCI device is to be confined by the IOMMU where one can (CLAUDE.md 6.4). True unless
    /// the contract says `false`, which is SYSTEM-ONLY (operator, 2026-12-04): honoured only for a built-in the
    /// supervisor's `UNCONFINED` names with its reason, and refused for a package.
    pub confine: bool,
    /// `[placement]`: the core it runs on, and whether that is a requirement or a preference (CLAUDE.md 9.2). `None`
    /// when the contract names neither, and the supervisor places it round-robin.
    pub placement: Option<Placement>,
}

/// Where a contract asks to run, in the contract's own words: no reading of intent (invariant 7).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placement {
    /// `core = N`: REQUIRED. Started on core N or not at all - `PlacementInvalid` when that core is not up.
    Core(u32),
    /// `prefer_core = N`: a PREFERENCE. Core N when it is up, otherwise round-robin, and the kernel says so.
    Prefer(u32),
}

impl Placement {
    /// The core named.
    pub fn core(self) -> u32 { match self { Placement::Core(c) | Placement::Prefer(c) => c } }
    /// Is it a requirement?
    pub fn strict(self) -> bool { matches!(self, Placement::Core(_)) }
}

impl Contract {
    /// The send peers it requests, in the contract's order.
    /// Could it see what the machine sends and receives? A driver of a PCI device of the network class (0x02) or of a network
    /// device kind, one that says it answers for a card, and ANY package that may send to one of [`FRAME_SERVICES`], which hand
    /// frames to whoever asks. The operator is asked about it by a question of its own.
    pub fn sees_network(&self) -> bool {
        use godspeed_supcmd::hwclass;
        self.net_frames || self.pci_class.is_some_and(|c| c >> 16 == 0x02)
            || self.device_kind.is_some_and(|(k, _)| k == hwclass::NIC || k == hwclass::WIFI_SDIO || k == hwclass::DWC2)
            || self.peers().any(|p| FRAME_SERVICES.contains(&p))
    }
    pub fn peers(&self) -> impl Iterator<Item = &str> {
        (0..self.np).map(move |i| core::str::from_utf8(&self.peers[i][..self.lens[i] as usize]).unwrap_or(""))
    }
}

/// A fetched package that checked out.
pub struct Checked {
    /// The architecture of the binary that was checked.
    pub arch: &'static str,
    /// Its size in bytes.
    pub size: u64,
    /// What its contract requests.
    pub contract: Contract,
    /// What kind of program it is: a service, kept running, or a utility, run for one command line.
    pub kind: Kind,
    /// The packages it requires installed (`[[requires]]`), the first `nreq` of them.
    pub reqs: [godspeed_package::Requirement; godspeed_package::MAX_REQUIRES],
    pub nreq: usize,
}

impl Checked {
    /// What it requires installed and running, in the manifest's order.
    pub fn requires(&self) -> &[godspeed_package::Requirement] {
        &self.reqs[..self.nreq]
    }
}

/// The device kinds a contract may name, as the schema spells them (`hw_device`), each the kernel's number for it
/// (`hwclass::`). `ahci` and `test-irq` stay in the schema and are no device a driver is given: nothing grants the
/// first any more, and the second is a test's software vector.
fn device_kind(name: &str) -> Option<(u32, &'static str)> {
    use godspeed_supcmd::hwclass;
    const KINDS: &[(&str, u32)] = &[
        ("nic", hwclass::NIC), ("xhci", hwclass::XHCI), ("ehci", hwclass::EHCI), ("dwc2", hwclass::DWC2),
        ("framebuffer", hwclass::FRAMEBUFFER), ("audio_pwm", hwclass::AUDIO_PWM), ("wifi_sdio", hwclass::WIFI_SDIO),
        ("keyboard_controller", hwclass::KEYBOARD_CONTROLLER), ("embedded_controller", hwclass::EMBEDDED_CONTROLLER),
        ("security_chip", hwclass::SECURITY_CHIP), ("key_memory", hwclass::KEY_MEMORY),
        ("processor_temperature", hwclass::PROCESSOR_TEMPERATURE), ("memory_sticks", hwclass::MEMORY_STICKS),
    ];
    KINDS.iter().find(|(n, _)| *n == name).map(|&(n, k)| (k, n))
}

/// The schema's name for the kernel's device kind `k` ([`device_kind`] backwards), for a line a person reads.
pub fn device_kind_name(k: u32) -> Option<&'static str> {
    ["nic", "xhci", "ehci", "dwc2", "framebuffer", "audio_pwm", "wifi_sdio", "keyboard_controller", "embedded_controller", "security_chip", "key_memory",
     "processor_temperature", "memory_sticks"].into_iter()
        .find(|n| device_kind(n).is_some_and(|(kk, _)| kk == k))
}

/// `32MiB`, `512KiB`, `1GiB` or a plain number of bytes.
fn size_of(s: &str) -> Option<u64> {
    let (num, mul) = if let Some(n) = s.strip_suffix("GiB") { (n, 1u64 << 30) }
        else if let Some(n) = s.strip_suffix("MiB") { (n, 1 << 20) }
        else if let Some(n) = s.strip_suffix("KiB") { (n, 1 << 10) }
        else { (s, 1) };
    num.trim().parse::<u64>().ok()?.checked_mul(mul)
}

/// `[placement] core` (`strict`) or `prefer_core`, on line `n`. One or the other: a core is required or preferred,
/// and a contract that said both would leave the supervisor to decide which it meant.
fn place(out: &mut Contract, n: usize, c: u64, strict: bool) -> Result<(), Text> {
    let key = if strict { "core" } else { "prefer_core" };
    let c = u32::try_from(c).map_err(|_| text(format_args!("contract.toml line {}: placement.{} is a core number", n, key)))?;
    if out.placement.is_some() {
        return Err(text(format_args!("contract.toml line {}: placement names a core twice - `core` (required) or `prefer_core` (preferred), not both", n)));
    }
    out.placement = Some(if strict { Placement::Core(c) } else { Placement::Prefer(c) });
    Ok(())
}

/// The contract's name, version, and what it requests (`Contract`).
///
/// ONE reader for every contract the supervisor acts on: a fetched package's, and since 2026-12-04 a built-in
/// driver's, embedded in the supervisor beside its image (`docs/driver-library.md`, "The contributor's door").
/// A key this does not read grants nothing, whoever wrote the contract.
pub fn contract(c: &str) -> Result<(&str, &str, Contract), Text> {
    let mut out = Contract { peers: [[0; PEER_MAX]; MAX_PEERS], lens: [0; MAX_PEERS], np: 0, receives: false, memory_limit: 0,
                             pci_class: None, pci_id: Ids::NONE, pci_bar: 7, pci_irq: false, dma_bytes: 0, usb: Ids::NONE, handover: false, machine_facts: false, settings: false, net_frames: false, pci_cfg: false, resource_mint: false, console_push: false, usb_class: None, confine: true,
                             placement: None, device_kind: None, clock_hz: 0 };
    let (mut name, mut version) = (None, None);
    let mut table = "";
    for (n, l) in lines(c) {
        let l = l.map_err(|why| text(format_args!("contract.toml line {}: {}", n, why)))?;
        match l {
            Line::Table(t) | Line::ArrayTable(t) => table = t,
            Line::Pair("name", Val::Str(s)) if table.is_empty() => name = Some(s),
            Line::Pair("version", Val::Str(s)) if table.is_empty() => version = Some(s),
            Line::Pair("ipc_send", Val::Strings(inner)) if table == "capabilities" => {
                for p in strings(inner) {
                    if out.np == MAX_PEERS { return Err(text(format_args!("its contract requests more than {} send peers", MAX_PEERS))); }
                    if p.is_empty() || p.len() > PEER_MAX { return Err(text(format_args!("its contract names a peer this cannot hold: `{}`", p))); }
                    out.peers[out.np][..p.len()].copy_from_slice(p.as_bytes());
                    out.lens[out.np] = p.len() as u8;
                    out.np += 1;
                }
            }
            Line::Pair("ipc_receive", Val::Strings(inner)) if table == "capabilities" => out.receives = strings(inner).next().is_some(),
            Line::Pair("hw_pci_class", Val::Str(s)) if table == "capabilities" => {
                if s.len() != 6 { return Err(text(format_args!("contract.toml line {}: hw_pci_class is six hex digits", n))); }
                out.pci_class = Some(u32::from_str_radix(s, 16)
                    .map_err(|_| text(format_args!("contract.toml line {}: hw_pci_class is six hex digits", n)))?);
            }
            Line::Pair("hw_pci_id", v) if table == "capabilities" => out.pci_id = Ids::read(n, "hw_pci_id", v)?,
            Line::Pair("hw_usb", v) if table == "capabilities" => out.usb = Ids::read(n, "hw_usb", v)?,
            Line::Pair("hw_pci_bar", Val::Int(b)) if table == "capabilities" && b <= 5 => out.pci_bar = b as u32,
            Line::Pair("hw_pci_bar", Val::Str("auto")) if table == "capabilities" => out.pci_bar = 7,
            Line::Pair("hw_pci_irq", Val::Bool(b)) if table == "capabilities" => out.pci_irq = b,
            Line::Pair("hw_clock_hz", Val::Int(hz)) if table == "capabilities" => {
                out.clock_hz = u32::try_from(hz).ok().filter(|&h| h > 0).ok_or_else(|| text(format_args!(
                    "contract.toml line {}: hw_clock_hz is a rate in Hz, 1 to {}", n, u32::MAX)))?;
            }
            Line::Pair("hw_device", Val::Str(s)) if table == "capabilities" => {
                out.device_kind = Some(device_kind(s).ok_or_else(|| text(format_args!(
                    "contract.toml line {}: hw_device `{}` is not a device kind a driver is given", n, s)))?);
            }
            Line::Pair("hw_dma", Val::Str(s)) if table == "capabilities" => {
                out.dma_bytes = size_of(s).ok_or_else(|| text(format_args!("contract.toml line {}: `{}` is not a size", n, s)))?;
            }
            Line::Pair("handover", Val::Bool(b)) if table == "capabilities" => out.handover = b,
            Line::Pair("machine_facts", Val::Bool(b)) if table == "capabilities" => out.machine_facts = b,
            Line::Pair("settings", Val::Bool(b)) if table == "capabilities" => out.settings = b,
            Line::Pair("net_frames", Val::Bool(b)) if table == "capabilities" => out.net_frames = b,
            Line::Pair("pci_cfg", Val::Bool(b)) if table == "capabilities" => out.pci_cfg = b,
            Line::Pair("resource_mint", Val::Bool(b)) if table == "capabilities" => out.resource_mint = b,
            Line::Pair("console_push", Val::Bool(b)) if table == "capabilities" => out.console_push = b,
            Line::Pair("hw_usb_class", Val::Str(s)) if table == "capabilities" => {
                // `08` only: no host reports any other class, so another would be granted nothing, silently (26.7).
                if s != "08" {
                    return Err(text(format_args!(
                        "contract.toml line {}: hw_usb_class `{}` is not reported by any USB host - `08` (mass storage) is", n, s)));
                }
                out.usb_class = Some(0x08);
            }
            Line::Pair("hw_confine", Val::Bool(b)) if table == "capabilities" => out.confine = b,
            Line::Pair("core", Val::Int(c)) if table == "placement" => place(&mut out, n, c, true)?,
            Line::Pair("prefer_core", Val::Int(c)) if table == "placement" => place(&mut out, n, c, false)?,
            Line::Pair("limit", Val::Str(s)) if table == "resources.memory" => {
                out.memory_limit = size_of(s).ok_or_else(|| text(format_args!("contract.toml line {}: `{}` is not a size", n, s)))?;
            }
            _ => {}
        }
    }
    // The ID says WHICH device of a class; the class is what the kernel checks the named device against, so an ID alone
    // is refused. Beside a device kind it is refused too: on a system-on-chip the kind is what is given, and the ID
    // would be dropped without a word (26.7).
    if !out.pci_id.is_empty() && out.pci_class.is_none() {
        return Err(text(format_args!("its contract names hw_pci_id and no hw_pci_class - the ID says which device of a class")));
    }
    if !out.pci_id.is_empty() && out.device_kind.is_some() {
        return Err(text(format_args!("its contract names both hw_pci_id and hw_device - a device on the board has no PCI ID")));
    }
    match (name, version) {
        (Some(n), Some(v)) => Ok((n, v, out)),
        _ => Err(text(format_args!("contract.toml has no top-level name and version"))),
    }
}

/// Where a built-in's replacement is unpacked: `<REPLACE_DIR><service>/`. Apart from `DIR`, so nothing that lists,
/// installs or starts a package ever sees one.
#[cfg(development)]
pub const REPLACE_DIR: &str = "/system/services/godspeed/replace/";
/// The publisher a replacement's manifest names, and the only one taken: an ordinary package is refused here, and
/// `install` refuses this name.
pub const BUILT_IN: &str = "built-in";
/// The public half of the key a replacement must be signed by: the developer's own, given to the build
/// (`GODSPEED_DEVELOPMENT_KEY`, `scripts/board.py --development`). A release image is built without it.
#[cfg(development)]
pub const DEVELOPMENT_KEY: &str = env!("GODSPEED_DEVELOPMENT_KEY");

/// The replacement file `file` of the built-in `service`.
#[cfg(development)]
pub fn replace_path(service: &str, file: &str) -> Text {
    text(format_args!("{}{}/{}", REPLACE_DIR, service, file))
}

/// Check the unpacked replacement of the built-in `service` from the disk (CLAUDE.md 14.1, backlog/fixed/149): signed by the
/// development key and no other, naming this service, for this machine, with the very contract the image was built
/// with (`contract_now`). What it asks for grants nothing; a contract that differs is a change that needs an image.
/// The binary goes to `image` as in [`package`]; its size is the answer.
#[cfg(development)]
#[inline(never)]
pub fn built_in(ctx: &ServiceContext, service: &str, arch: &str, contract_now: &str,
                image: &mut dyn FnMut(u64, &[u8]) -> bool) -> Result<u64, Text> {
    let mut fs = gs::fs::Fs::new(ctx);
    let read = |fs: &mut gs::fs::Fs<'_>, file: &str, buf: &mut [u8]| -> Result<usize, Text> {
        fs.read_into(replace_path(service, file).as_str(), buf)
            .map_err(|e| text(format_args!("{} could not be read: {:?}", file, e)))
    };
    let mut m = [0u8; MANIFEST_MAX];
    let ml = read(&mut fs, "manifest.toml", &mut m)?;
    let mut s = [0u8; MSIG_MAX];
    let sl = read(&mut fs, "manifest.sig", &mut s)?;
    let sig = ManifestSignature::parse(core::str::from_utf8(&s[..sl]).unwrap_or(""))
        .and_then(|g| g.verify(&m[..ml]).map(|()| g))
        .map_err(|e| text(format_args!("the signature does not verify over manifest.toml ({:?})", e)))?;
    if text(format_args!("{}", sig.key)).as_str() != DEVELOPMENT_KEY {
        return Err(text(format_args!("it is not signed by the development key this image was built with")));
    }
    let mut arts = Artifacts::new();
    let man = meta::manifest(core::str::from_utf8(&m[..ml]).unwrap_or(""), &mut arts)
        .map_err(|b| text(format_args!("manifest.toml line {}: {}", b.line, b.why)))?.manifest;
    if man.name.publisher() != BUILT_IN || man.name.name() != service {
        return Err(text(format_args!("it is {}/{}, not the built-in {}", man.name.publisher(), man.name.name(), service)));
    }
    let layout: godspeed_package::Version = gs::program::LAYOUT_RELEASE.parse()
        .map_err(|_| text(format_args!("this machine's layout release is not a version")))?;
    if man.os_release < layout {
        return Err(text(format_args!("it was built for GodspeedOS {}, which reads another layout at start", man.os_release)));
    }
    let mut c = [0u8; BUILT_IN_CONTRACT_MAX];
    let cl = read(&mut fs, godspeed_package::CONTRACT_FILE, &mut c)?;
    if Sha256Digest::of(&c[..cl]) != man.contract {
        return Err(text(format_args!("contract.toml is not the contract the manifest names")));
    }
    // LINE BY LINE, so a checkout's line endings are not a difference.
    if !core::str::from_utf8(&c[..cl]).unwrap_or("").lines().eq(contract_now.lines()) {
        return Err(text(format_args!("its contract is not the one this image was built with - a changed contract needs a new image")));
    }
    let art = *man.artifacts.iter().find(|a| a.arch.as_str() == arch)
        .ok_or_else(|| text(format_args!("it holds no {} binary, and this machine is {}", arch, arch)))?;
    let bin = replace_path(service, "image.elf");
    let mut v = ArtifactVerifier::new(art);
    let mut chunk = [0u8; gs::fs::IO_CHUNK];
    let mut off = 0u64;
    while off < art.size {
        let want = ((art.size - off) as usize).min(chunk.len());
        let got = fs.read_at(bin.as_str(), off, &mut chunk[..want])
            .map_err(|e| text(format_args!("the binary could not be read: {:?}", e)))?;
        if got == 0 { break; }
        v.update(&chunk[..got]).map_err(|e| text(format_args!("the binary is not the one the manifest names ({:?})", e)))?;
        if !image(off, &chunk[..got]) { return Err(text(format_args!("the binary is larger than a service image may be"))); }
        off += got as u64;
    }
    v.finish().map_err(|e| text(format_args!("the binary is not the one the manifest names ({:?})", e)))?;
    Ok(art.size)
}

/// Check `<DIR><publisher>/<name>/<version>` from the disk.
///
/// `arch`, when given, is the only architecture accepted - the supervisor passes this machine's, since an image
/// for another cannot run here; `godspeed verify` passes `None` and checks the one recorded at fetch. Every
/// chunk of the binary is handed to `image` as it is read and hashed, at its offset; `image` answers false when
/// it cannot hold it, which fails the check. A binary is accepted only when every byte the manifest names
/// arrived, so what `image` was given is exactly what was checked.
#[inline(never)]
pub fn package(ctx: &ServiceContext, publisher: &str, name: &str, version: &str, arch: Option<&str>,
               image: &mut dyn FnMut(u64, &[u8]) -> bool) -> Result<Checked, Text> {
    let mut fs = gs::fs::Fs::new(ctx);
    let mut dir = [0u8; 200];
    let dl = {
        let mut w = Text { b: [0; 160], n: 0 };
        let _ = core::fmt::Write::write_fmt(&mut w, format_args!("{}{}/{}/{}/", DIR, publisher, name, version));
        if w.n >= w.b.len() { return Err(text(format_args!("the package's folder name is too long"))); }
        dir[..w.n].copy_from_slice(&w.b[..w.n]);
        w.n
    };
    let path = |file: &str, out: &mut [u8; 240]| -> usize {
        let n = (dl + file.len()).min(out.len());
        out[..dl].copy_from_slice(&dir[..dl]);
        out[dl..n].copy_from_slice(&file.as_bytes()[..n - dl]);
        n
    };
    let read = |fs: &mut gs::fs::Fs<'_>, file: &str, buf: &mut [u8]| -> Result<usize, Text> {
        let mut p = [0u8; 240];
        let n = path(file, &mut p);
        fs.read_into(core::str::from_utf8(&p[..n]).unwrap_or(""), buf).map_err(|e| match e {
            gs::Error::NotFound => text(format_args!("{} is missing", file)),
            e => text(format_args!("{} could not be read: {:?}", file, e)),
        })
    };

    // The signature, over the manifest exactly as kept.
    let mut m = [0u8; MANIFEST_MAX];
    let ml = read(&mut fs, "manifest.toml", &mut m)?;
    let mut s = [0u8; MSIG_MAX];
    let sl = read(&mut fs, "manifest.sig", &mut s)?;
    let sig_text = core::str::from_utf8(&s[..sl]).map_err(|_| text(format_args!("manifest.sig is not text")))?;
    let sig = ManifestSignature::parse(sig_text).and_then(|g| g.verify(&m[..ml]).map(|()| g))
        .map_err(|e| text(format_args!("the signature does not verify over manifest.toml ({:?})", e)))?;

    // Where it came from, and the key that signed it then.
    let mut o = [0u8; ORIGIN_MAX];
    let ol = read(&mut fs, "origin", &mut o)?;
    let origin = core::str::from_utf8(&o[..ol]).unwrap_or("");
    let field = |k: &str| origin.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("");
    let mut key = Text { b: [0; 160], n: 0 };
    let _ = core::fmt::Write::write_fmt(&mut key, format_args!("{}", sig.key));
    if field("signed-by ") != key.as_str() {
        return Err(text(format_args!("signed by another key than the one recorded when it was fetched")));
    }
    // TRUSTED BY THE OPERATOR, not by a registry: the key must still be on this machine's list for this publisher,
    // so removing it there stops the package at its next start.
    if field("trusted ") == "operator" {
        match operator_trusts(&mut fs, publisher, key.as_str()) {
            Ok(true) => {}
            Ok(false) => return Err(text(format_args!(
                "its signing key is not one this machine's operator trusts for {} - an unpublished package needs `godspeed trust add`",
                publisher))),
            Err(e) => return Err(text(format_args!("the operator's trusted keys could not be read: {:?}", e))),
        }
    }
    let registry = field("registry ").split(' ').next().unwrap_or("");
    if field("trusted ") != "operator" && (registry.is_empty() || registry.contains('/') || registry.contains("..")) {
        return Err(text(format_args!("origin names no registry it came from")));
    }

    // The key's standing in this machine's trust record for that registry.
    if field("trusted ") != "operator" {
        let mut ns = [0u8; NAMESPACES_MAX];
        let mut p = Text { b: [0; 160], n: 0 };
        let _ = core::fmt::Write::write_fmt(&mut p, format_args!("{}{}/namespaces.toml", TRUST, registry));
        let nl = match fs.read_into(p.as_str(), &mut ns) {
            Ok(n) => n,
            Err(gs::Error::NotFound) => return Err(text(format_args!("this machine holds no trust record for `{}`", registry))),
            Err(e) => return Err(text(format_args!("the trust record for `{}` could not be read: {:?}", registry, e))),
        };
        let nt = core::str::from_utf8(&ns[..nl]).map_err(|_| text(format_args!("the trust record is not text")))?;
        let names = Namespaces::parse(nt).map_err(|e| text(format_args!("the trust record does not parse ({:?})", e)))?;
        // A release from a key retired since counts only if it was published before; a copy fetched before the
        // date was recorded has none to show, so it needs the key active.
        let published = field("published ");
        let ok = match names.status(publisher, &sig.key) {
            Some(KeyStatus::Active) => true,
            Some(KeyStatus::Retired(at)) => !published.is_empty() && published < at,
            Some(KeyStatus::Revoked(_)) => return Err(text(format_args!("its signing key has been REVOKED by the registry"))),
            None => false,
        };
        if !ok { return Err(text(format_args!("its signing key is not one this machine trusts for {}", publisher))); }
    }

    // The manifest names this package, and the contract it binds.
    let mtext = core::str::from_utf8(&m[..ml]).map_err(|_| text(format_args!("manifest.toml is not text")))?;
    let mut arts = Artifacts::new();
    let man = meta::manifest(mtext, &mut arts).map_err(|b| text(format_args!("manifest.toml line {}: {}", b.line, b.why)))?.manifest;
    let mut ver = Text { b: [0; 160], n: 0 };
    let _ = core::fmt::Write::write_fmt(&mut ver, format_args!("{}", man.version));
    if man.name.publisher() != publisher || man.name.name() != name || ver.as_str() != version {
        return Err(text(format_args!("the manifest names another package or version than its folder")));
    }
    // BUILT FOR A LAYOUT THIS MACHINE RUNS. A program reads the page the kernel writes for it at start, and
    // that page's layout changed at `LAYOUT_RELEASE` (names grew to 128 bytes). One built for an earlier
    // release would misread its own peers, so it is refused here, before anything of it runs.
    let layout: godspeed_package::Version = gs::program::LAYOUT_RELEASE.parse()
        .map_err(|_| text(format_args!("this machine's layout release is not a version")))?;
    if man.os_release < layout {
        return Err(text(format_args!("it was built for GodspeedOS {}, before {} changed what a program reads at start - its publisher must rebuild it for {} or later",
            man.os_release, layout, layout)));
    }
    let mut c = [0u8; CONTRACT_MAX];
    let cl = read(&mut fs, godspeed_package::CONTRACT_FILE, &mut c)?;
    if Sha256Digest::of(&c[..cl]) != man.contract {
        return Err(text(format_args!("contract.toml is not the contract the manifest names")));
    }
    let ctext = core::str::from_utf8(&c[..cl]).map_err(|_| text(format_args!("contract.toml is not text")))?;
    let (cname, cver, mut requested) = contract(ctext)?;
    if cname != name || cver != version {
        return Err(text(format_args!("the contract names another service or version than the package")));
    }
    // SYSTEM-ONLY AUTHORITY IS NEVER A PACKAGE'S (`docs/driver-library.md`, "The contributor's door"). Refused here,
    // where `godspeed verify` and the supervisor both check a package, so the operator hears it before anything runs.
    if requested.resource_mint {
        return Err(text(format_args!("its contract asks for resource_mint, making capabilities of its own - that is the system's alone, and no package is given it")));
    }
    if requested.pci_cfg {
        return Err(text(format_args!("its contract asks for pci_cfg, reading every PCI device's configuration - that is the system's alone, and no package is given it")));
    }
    let keyboard = requested.device_kind.is_some_and(|(k, _)| k == godspeed_supcmd::hwclass::KEYBOARD_CONTROLLER);
    // It is its driver's ONLY device. A contract may name a kind beside a PCI class, and a PC is then given the CLASS: one
    // that named both would be given a card and still be let type.
    let on_no_bus = requested.device_kind.filter(|(k, _)| matches!(*k, godspeed_supcmd::hwclass::KEYBOARD_CONTROLLER
        | godspeed_supcmd::hwclass::EMBEDDED_CONTROLLER | godspeed_supcmd::hwclass::SECURITY_CHIP
        | godspeed_supcmd::hwclass::KEY_MEMORY | godspeed_supcmd::hwclass::PROCESSOR_TEMPERATURE
        | godspeed_supcmd::hwclass::MEMORY_STICKS));
    if let (Some((_, name)), Some(_)) = (on_no_bus, requested.pci_class) {
        return Err(text(format_args!("its contract names the device kind {} and a PCI class - that device is on no bus, and a driver drives one device", name)));
    }
    if requested.console_push && !(keyboard && man.kind == Kind::Driver) {
        return Err(text(format_args!("its contract asks for console_push, typing into the shell's input as a keyboard does - only the driver of a keyboard controller (hw_device = \"keyboard_controller\") may ask for that")));
    }
    if requested.net_frames && !(man.kind == Kind::Driver && requested.receives) {
        return Err(text(format_args!("its contract says net_frames, answering for a network card - that is a driver's, and it needs ipc_receive to be asked on")));
    }
    // `nic-driver` is put in front of a card on the bus. A USB one would be carried by nobody, and not known for what it is.
    if requested.net_frames && !requested.usb.is_empty() {
        return Err(text(format_args!("its contract says net_frames and names a USB device - a package can carry the network only from a card that is not on USB")));
    }
    // Any stick, where a package must name one model with `hw_usb`. The disk the system keeps its files on is not among them: the host that
    // has it serves it itself, and never reports it for a driver of its own (`usbdev::STORAGE`).
    if let Some(class) = requested.usb_class {
        if man.kind != Kind::Driver || !requested.usb.is_empty() {
            return Err(text(format_args!("its contract asks for hw_usb_class, any USB stick or disk - that is for a driver, in place of hw_usb and not beside it")));
        }
        requested.usb = Ids::any_of(class);
    }
    if !requested.confine {
        return Err(text(format_args!("its contract asks not to be confined by the IOMMU (hw_confine = false) - only a built-in driver with a recorded reason may be, and no package is")));
    }
    // A PEER THAT IS A PACKAGE MUST BE REQUIRED (`docs/developer-services-design.md` 16.2). A built-in comes with the
    // OS; a package someone installs might not be there, and one that sends to it without requiring it would start
    // and find nobody. The CLI refuses to make such a package; this refuses to install one made some other way.
    for p in requested.peers().filter(|p| p.contains('/')) {
        if !man.requires.iter().any(|r| {
            let n = r.name();
            p.len() == n.publisher().len() + 1 + n.name().len() && p.starts_with(n.publisher()) && p.ends_with(n.name())
        }) {
            return Err(text(format_args!("its contract sends to the package {}, which its manifest does not require", p)));
        }
    }

    // The binary, every byte of it, handed on as it is hashed.
    let want = match arch { Some(a) => a, None => field("arch ") };
    let Some(artifact) = man.artifacts.iter().find(|a| a.arch.as_str() == want).copied() else {
        return Err(text(format_args!("the package has no binary for {}", if want.is_empty() { "the architecture recorded" } else { want })));
    };
    let file = artifact.arch.artifact_file();
    let mut verifier = ArtifactVerifier::new(artifact);
    let mut chunk = [0u8; gs::fs::IO_CHUNK];
    let mut off = 0u64;
    let mut bp = [0u8; 240];
    let bn = path(file, &mut bp);
    let bin = core::str::from_utf8(&bp[..bn]).unwrap_or("");
    loop {
        let got = fs.read_at(bin, off, &mut chunk).map_err(|e| match e {
            gs::Error::NotFound => text(format_args!("its {} binary is missing", artifact.arch.as_str())),
            e => text(format_args!("its {} binary could not be read: {:?}", artifact.arch.as_str(), e)),
        })?;
        if got == 0 { break; }
        verifier.update(&chunk[..got]).map_err(|_| text(format_args!("its {} binary is longer than the manifest says", artifact.arch.as_str())))?;
        if !image(off, &chunk[..got]) { return Err(text(format_args!("its {} binary is larger than this loader holds", artifact.arch.as_str()))); }
        off += got as u64;
    }
    verifier.finish().map_err(|_| text(format_args!("its {} binary is not the size or digest the manifest names", artifact.arch.as_str())))?;
    // ONLY A SERVICE IS REPLACED LIVE. A driver never is: a handover runs two instances side by side for a moment,
    // and two drivers on one device would both program it. A utility runs for one command, and an app is reloaded
    // by its user. Refused here, in the check every start and every `godspeed verify` runs, so a package that
    // declares it out of place is never started at all rather than started and handed over badly; `godspeed check`
    // in the CLI refuses it before it is built.
    // SETTINGS ARE A DRIVER'S OR A SERVICE'S, which runs on and is given its file as a message.
    if requested.settings && !(matches!(man.kind, Kind::Service | Kind::Driver) && requested.receives) {
        return Err(text(format_args!("its contract declares `settings`, which only a service or a driver with `ipc_receive` is given")));
    }
    if man.kind != Kind::Service && requested.handover {
        return Err(text(format_args!("it is {} and its contract declares `handover` - only a service is replaced live; this one is stopped and started on an upgrade",
            match man.kind { Kind::Driver => "a driver", Kind::App => "an app", Kind::Utility => "a utility", _ => "not a service" })));
    }
    let mut reqs = [godspeed_package::Requirement::default(); godspeed_package::MAX_REQUIRES];
    let nreq = man.requires.len().min(reqs.len());
    reqs[..nreq].copy_from_slice(&man.requires[..nreq]);
    Ok(Checked { arch: artifact.arch.as_str(), size: artifact.size, contract: requested, kind: man.kind, reqs, nreq })
}
