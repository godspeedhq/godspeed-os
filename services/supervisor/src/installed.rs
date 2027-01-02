// SPDX-License-Identifier: GPL-2.0-only
//! INSTALLED PACKAGES: services this machine starts from `/system/packages`, not from an image it was built with.
//!
//! `godspeed install` fetches nothing and starts nothing itself. It records the operator's answer - which of the
//! send peers the package's contract requests they approved - in the package's folder (`grant`), adds the package
//! to [`LIST`], and asks this supervisor to start it (`supcmd::INSTALL`). Starting it is here because only the
//! supervisor holds `IMAGE_SPAWN` (CLAUDE.md 14.1), and that authority is not delegatable.
//!
//! **What is checked, every time an installed package is started** - at install, at every boot, and at every restart:
//! the fetched copy, from the disk alone, by the same code `godspeed verify` runs (`godspeed-pm`'s `check.rs`, by
//! `#[path]`): the signature over its manifest, the signing key's standing in this machine's trust record, and the
//! contract and this machine's binary against the digests the manifest names. The binary is read ONCE, into
//! [`Region`] as it is hashed, and the bytes the kernel is handed are those bytes. Nothing is cached between starts,
//! so a copy damaged on disk stops starting rather than going on running from memory.
//!
//! **What it is given:** no privilege at all, a send capability to each peer that the grant names AND the contract
//! requests (never `supervisor`), an endpoint if its contract declares `ipc_receive`, and its contract's memory limit
//! up to [`MEMORY_MAX`]; a driver, its one device - a PCI device by class, with the registers, the interrupt its
//! contract asks for and a DMA arena the operator granted (`memory`), or a USB device by vendor and product, through
//! its host - taken over from a built-in driver if one holds it. It runs under its package name, `publisher/name`,
//! which no built-in service can hold.
//!
//! **What it is not, recorded rather than hidden (26.7):** the grant file and the trust record are as protected as
//! `/system` is. Anything that can write there can widen a grant up to what the signed contract requests, or swap the
//! trust record the signature is checked against. The supervisor narrows to the contract, so a grant can never exceed
//! what the publisher signed; it cannot tell an operator's answer from a forged one.

use godspeed::{self as gs, ServiceContext};
use godspeed_package::{Arch, Kind};
use godspeed::memory::Region;
use godspeed_usb::usbdev;
use godspeed_sdk::service_context::{SpawnRequest, SPAWN_FLAG_HANDOVER, SPAWN_FLAG_REQ_CONSOLE, SPAWN_FLAG_REQ_RECV, SPAWN_FLAG_WATCHED};

/// The word an app's grant uses for the console - the screen and the keyboard while it runs - beside its peers.
pub const CONSOLE_GRANT: &str = "console";
/// ...and the word a driver's uses for its device.
pub const DEVICE_GRANT: &str = "device";
/// ...and for its DMA arena, which the operator answers by a question of its own (`docs/developer-services-design.md`
/// 13.1): where no IOMMU confines the device, a driver with an arena can reach all of memory.
pub const MEMORY_GRANT: &str = "memory";
/// ...and that a driver of the keyboard controller may type into the console, as a keyboard does (`CONSOLE_PUSH`).
pub const TYPING_GRANT: &str = "typing";
/// The word in a grant that lets a network card's driver see what the machine sends and receives (`check::Contract::sees_network`).
pub const NETWORK_GRANT: &str = "network";
/// The built-in driver that keeps running when a package takes its device: started again WITHOUT the device and with the package
/// as its peer, because the network stack asks it by name and it alone chooses between cable and WiFi
/// (`docs/network-card-package.md`).
pub const LINK: &str = "nic-driver";

use crate::check::{self, Text, MAX_PEERS, PEER_MAX};
use crate::HeldBack;

/// The installed packages, one per line: `publisher/name version`.
pub const LIST: &str = "/system/packages/installed";
/// The most of [`LIST`] that is read: [`MAX_INSTALLED`] lines of the longest name and version (`services/godspeed-pm/src/install.rs`).
const LIST_MAX: usize = MAX_INSTALLED * (NAME_MAX + 24 + 2);
/// The largest `supcmd::INSTALLED` answer: a length, a name and a state for each.
pub const ANSWER_MAX: usize = 2 + MAX_INSTALLED * (NAME_MAX + 2);
/// The most lines of it one boot starts in order.
const BOOT_MAX: usize = 128;
/// The largest image an installed package may have. One region of this size is asked for, once, at the first install.
pub const IMAGE_MAX: usize = 2 * 1024 * 1024;
/// The most memory an installed package is given, whatever its contract says.
pub const MEMORY_MAX: u64 = 64 * 1024 * 1024;
/// ...and what it is given when its contract names no limit.
const MEMORY_DEFAULT: u64 = 32 * 1024 * 1024;
/// The most packages installed at once.
pub const MAX_INSTALLED: usize = godspeed_supcmd::supcmd::INSTALLED_MAX;
/// How many times an installed package is restarted after it dies, per boot of this supervisor, before it is left
/// down. A package that crashes as it starts would otherwise be read, checked and started forever (26.6).
pub const RESTARTS_MAX: u32 = 5;
/// The longest package name, `publisher/name`.
const NAME_MAX: usize = 80;
/// The largest DMA arena an installed driver is given, whatever its contract asks (`hw_dma`).
pub const DMA_MAX: u64 = 2 * 1024 * 1024;
/// How long a built-in driver is given to end when a package takes its device over, before the package is refused.
const STAND_DOWN_MS: u64 = 2000;

/// What a driver's contract is given for its PCI device. The SAME for a fetched package and a built-in driver
/// (`docs/driver-library.md`, "The contributor's door"): the built-in driver's contract is read by this, not
/// copied into a row, so neither can be given what the other could not ask for.
#[derive(Clone, Copy)]
pub struct DeviceGrant {
    /// The device class, its BAR and its interrupt, confined where an IOMMU can confine it (6.4); `NONE` for none.
    pub hw_flags: u32,
    /// An interrupt arrives as a message, so a driver that asks for one needs an endpoint: the kernel routes the
    /// vector to the task's endpoint at spawn, and to nothing when it has none (`irq: ... routed: NO - discarded`).
    pub needs_endpoint: bool,
    /// The DMA arena, in 4 KiB pages: a SIZE, never an address.
    pub dma_pages: u32,
    /// Which device it holds, as [`device_key`] spells it: what makes two drivers of one device exclusive.
    pub holds: Option<u32>,
    /// The device KIND, when the contract names one as well as a PCI class: given instead of the class on a
    /// system-on-chip ([`DeviceGrant::on`]).
    pub kind: Option<u32>,
}

impl DeviceGrant {
    /// The device this grant names on this machine. A contract that names a PCI class AND a device kind - one
    /// driver whose device is on a bus on some boards and soldered to the chip on others, as `nic-driver`'s is -
    /// is given the kind on a system-on-chip (`on_soc`, InspectKernel query 30, `gs::driver::device::soc`) and the
    /// class everywhere else. Decided 2026-12-04 (`docs/driver-library.md`, "What differs by board"): one contract
    /// for every board, and the board asked, never an instruction set or a word the spawner passes.
    pub fn on(&self, on_soc: bool) -> u32 {
        match self.kind {
            Some(k) if on_soc => k,
            _ => self.hw_flags,
        }
    }
}

/// The PCI class of a WiFi card, without its interface byte.
const WIFI_CLASS: u32 = 0x0280;

use godspeed_supcmd::supcmd::KIND_KEY;

/// The device a contract names, as one number: its PCI class, or its kind marked [`KIND_KEY`]. `None` for none.
pub fn device_key(c: &check::Contract) -> Option<u32> {
    c.pci_class.or(c.device_kind.map(|(k, _)| KIND_KEY | k))
}

/// The device an installed driver holds.
#[derive(Clone, Copy)]
struct Held {
    /// What its contract names ([`device_key`]).
    key: u32,
    /// The PCI class that device is looked for by, whether the contract named it by class or by kind ([`on_bus`]);
    /// `None` for a device no bus has.
    class: Option<u32>,
    /// Which device on the bus that is: `Some(0)` for one on no bus, `None` when a respawned supervisor could not ask, or
    /// could not tell which built-in driver's it is. Every built-in driver of the class is then kept down ([`Held::keeps_down`]).
    bdf: Option<u32>,
    /// The built-in driver of THIS device, stood down while the package holds it, and given it back after. `None` when
    /// no built-in driver drives it - a second card of a class whose first a built-in driver keeps (backlog/fixed/127).
    from: Option<&'static str>,
    /// It answers for its network card (`net_frames`), so [`LINK`] stands in front of it rather than down.
    frames: bool,
}

impl Held {
    /// Does [`LINK`] run in front of the package that holds this device?
    fn fronted(&self) -> bool { self.frames && self.from == Some(LINK) }

    /// Is `driver`, a built-in one, to stay down while the package holds this device? Its own driver is; where WHICH device
    /// it is is not known, so is each of the class (a machine has two EHCIs, and a driver for each).
    fn keeps_down(&self, driver: &str, nic_on_bus: bool) -> bool {
        !self.fronted() && (self.from == Some(driver)
            || (self.bdf.is_none() && crate::in_tree_drivers_of(self.key, nic_on_bus).any(|d| d == driver)))
    }

    /// Is it a WiFi card whose package carries the network?
    fn radio(&self) -> bool { self.frames && self.class.is_some_and(|c| c >> 8 == WIFI_CLASS) }

    /// Are these one device? By address where both are known, and by class, or by kind, where one is not: a device that
    /// could not be asked about is taken to be the same one, since two drivers on one device cost the machine.
    fn same(&self, o: &Held) -> bool {
        match (self.bdf, o.bdf) {
            (Some(a), Some(b)) if a != 0 || b != 0 => a == b,
            _ => self.class.unwrap_or(self.key) == o.class.unwrap_or(o.key),
        }
    }
}

/// Stop `driver`, a built-in one, that a respawned supervisor's startup brought back beside the package that has its device.
fn stand_down(ctx: &ServiceContext, driver: &str, pkg: &str) {
    if alive(ctx, driver) {
        let _ = ctx.kill(driver);
        ctx.log_fmt(format_args!("supervisor: {} stood down again - the installed {} still drives its device", driver, pkg));
    }
}

/// The question whose answer names the device a contract is given for the flags `hw`: a PCI class, and the chip when the
/// contract names one. `None` for a device no bus has. Asked at a start and again by a respawned supervisor, so both
/// record the same device.
fn on_bus(c: &check::Contract, hw: u32) -> Option<(u32, check::Ids)> {
    use godspeed_sdk::service_context::hwclass;
    if hw & hwclass::PCI != 0 { return Some((hw & 0x00FF_FFFF, c.pci_id)); }
    if hw & !hwclass::PCI_CONFINE == hwclass::EHCI { return Some((crate::EHCI_CLASS, check::Ids::NONE)); }
    crate::kind_bus_class(hw).map(|class| (class, check::Ids::NONE))
}

/// A device key as a person reads it.
fn device_text(key: u32) -> Text {
    if key & KIND_KEY != 0 {
        let k = key & !KIND_KEY;
        text(format_args!("{}", check::device_kind_name(k).unwrap_or("an unknown kind")))
    } else {
        text(format_args!("class {:06x}", key))
    }
}

/// The device a contract asks for, refused when it asks for more than any driver is given. A contract that names
/// no device is given none, and one that asks for an interrupt or DMA memory without naming a device is refused:
/// what it asked for would otherwise be dropped without a word (26.7).
pub fn device_grant(c: &check::Contract) -> Result<DeviceGrant, Text> {
    use godspeed_sdk::service_context::hwclass;
    if c.dma_bytes > DMA_MAX {
        return Err(text(format_args!("its contract asks for {} KiB of DMA memory, and a driver is given at most {} KiB",
            c.dma_bytes / 1024, DMA_MAX / 1024)));
    }
    let dma_pages = c.dma_bytes.div_ceil(4096) as u32;
    let holds = device_key(c);
    if let (Some((kind, _)), Some(class)) = (c.device_kind, c.pci_class) {
        // Both: the class as below, and the kind beside it, chosen by the board at spawn ([`DeviceGrant::on`]).
        //
        // `hw_pci_irq` is the CLASS's interrupt, a vector the kernel allocates for that PCI device. Where the kind is
        // given instead, the device's interrupt is the kind's, routed by the kernel where the board has one, exactly
        // as for a contract that names only the kind (12.3) - `xhci`'s on the Pi 4, none on the VisionFive, where
        // it polls. So the ask is honoured where it means something and nothing is dropped: until 2026-12-06 this
        // combination was refused, and `xhci`, the driver that needs it, could not come through the door.
        let hw_flags = if c.pci_irq { hwclass::pci_irq(class, c.pci_bar, c.confine) } else { hwclass::pci(class, c.pci_bar, c.confine) };
        return Ok(DeviceGrant { hw_flags, needs_endpoint: c.pci_irq, dma_pages, holds, kind: Some(kind) });
    }
    if let Some((kind, name)) = c.device_kind {
        // A FIXED DEVICE, BY KIND: the kernel maps the block it knows for that kind on this board, and its interrupt
        // where the kind has one, as it does for a built-in driver of that kind (CLAUDE.md 12.3). `hw_pci_irq` is a
        // PCI device's, and asking for it here would be dropped without a word.
        if c.pci_irq {
            return Err(text(format_args!("its contract asks for a PCI interrupt (hw_pci_irq) for the device kind {}, which is not on PCI", name)));
        }
        // A device at I/O ports moves no memory: an arena would be granted to nothing. The keyboard controller has its interrupt;
        // the embedded controller has none, nor have the key memory, the processor's temperature and the memory sticks. The security chip has registers, and moves no memory either.
        let keyboard = kind == hwclass::KEYBOARD_CONTROLLER;
        if (keyboard || matches!(kind, hwclass::EMBEDDED_CONTROLLER | hwclass::SECURITY_CHIP | hwclass::KEY_MEMORY | hwclass::PROCESSOR_TEMPERATURE
            | hwclass::MEMORY_STICKS)) && c.dma_bytes > 0 {
            return Err(text(format_args!("its contract asks for DMA memory for the {}, which cannot reach memory", name)));
        }
        return Ok(DeviceGrant { hw_flags: kind, needs_endpoint: keyboard, dma_pages, holds, kind: None });
    }
    let Some(class) = c.pci_class else {
        if c.pci_irq || c.dma_bytes > 0 {
            return Err(text(format_args!("its contract asks for an interrupt or DMA memory and names no device (hw_pci_class or hw_device)")));
        }
        return Ok(DeviceGrant { hw_flags: hwclass::NONE, needs_endpoint: false, dma_pages: 0, holds: None, kind: None });
    };
    // Confined where an IOMMU can (6.4) unless the contract says `hw_confine = false`, which a package cannot
    // (`check::package`) and a built-in can only where the supervisor records why (`UNCONFINED`).
    let hw_flags = if c.pci_irq { hwclass::pci_irq(class, c.pci_bar, c.confine) } else { hwclass::pci(class, c.pci_bar, c.confine) };
    Ok(DeviceGrant { hw_flags, needs_endpoint: c.pci_irq, dma_pages, holds, kind: None })
}

/// The memory a contract is given: its `limit`, at most [`MEMORY_MAX`], or [`MEMORY_DEFAULT`] when it names none.
pub fn memory_limit(c: &check::Contract) -> u64 {
    match c.memory_limit { 0 => MEMORY_DEFAULT, m => m.min(MEMORY_MAX) }
}

/// This machine's architecture, in the package format's spelling.
pub fn this_arch() -> Option<&'static str> {
    Arch::ALL.into_iter().find(|a| env!("SUPERVISOR_TARGET").starts_with(a.as_str())).map(|a| a.as_str())
}

#[derive(Clone, Copy)]
struct Entry {
    name: [u8; NAME_MAX],
    nl: usize,
    version: [u8; 24],
    vl: usize,
    restarts: u32,
    /// A utility: checked at install and at boot, started only when the shell asks, never restarted.
    utility: bool,
    /// ...and an app: a utility that owns the console while it runs.
    app: bool,
    /// The device a driver holds, once it has been started with it: one installed driver per device.
    device: Option<Held>,
    /// ...or the USB device (vendor, product) a driver HOLDS, through its host: one installed driver per device. Taken
    /// away when it gives the device back (`give_back`).
    usb: Option<(u16, u16)>,
    /// The USB devices its contract NAMES, kept when it gives the device back: a replug finds the package by them, and
    /// starts it again (`usb_report`).
    usb_named: check::Ids,
    /// The binding its host was asked to give it (`usbdev::Bound::gen`), of this device
    /// alone; 0 for none. Another binding of the same device is one it cannot reach.
    usb_gen: u32,
    /// The running version's contract declares `handover`: it can hand its state to a successor and end.
    handover: bool,
    /// Its contract declares `machine_facts`, and it can be asked: `hardware status` asks it.
    tells: bool,
    /// Its contract declares `settings`, and it was started with a key: it is given its settings file (`gs::settings`).
    settings: bool,
    /// Times left to have `fs` give it that file; 0 when it was, or none is owed.
    settings_owed: u8,
    /// The packages its contract sends to, by [`name_hash`]; 0 for none.
    asks: [u32; MAX_PEERS],
    /// The key it was started with (`gs::handover::mode`): an offer must carry it, so nobody else can make it hand over.
    key: u32,
    /// Found running, and which device it holds could not be read (`adopt_device`): the built-in drivers wait while it
    /// runs ([`Installed::held_back`]).
    unread: bool,
}

/// A package's name as a number (FNV-1a), for a list that need not hold the names. Two names that share one are refused for each
/// other's sake, which is the safe way to be wrong; never 0.
fn name_hash(name: &str) -> u32 {
    name.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193)).max(1)
}

impl Entry {
    /// Does it drive this machine's WiFi card for the network?
    fn radio(&self) -> bool { self.device.is_some_and(|d| d.radio()) }
    /// Is USB device `d` this driver's to keep a built-in one off? The one it holds - and, until a host's report says
    /// which that is (`usb_gen` 0), any its contract names.
    fn keeps(&self, d: (u16, u16)) -> bool {
        self.usb == Some(d) || (self.usb.is_some() && self.usb_gen == 0 && self.usb_named.has(d))
    }
    fn name(&self) -> &str { core::str::from_utf8(&self.name[..self.nl]).unwrap_or("") }
    fn version(&self) -> &str { core::str::from_utf8(&self.version[..self.vl]).unwrap_or("") }
}

/// Ask `host` to give the driver just started its USB device, sending it the capability to that driver
/// (`usbdev::DRIVER`). Consumes `driver`. Said when it fails: the driver then says it was given no device.
pub fn give_usb(ctx: &ServiceContext, pkg: &str, host: &str, gen: u32, driver: Option<gs::cap::Cap>) {
    let Some(driver) = driver else {
        ctx.log_fmt(format_args!("supervisor: {} has no endpoint, so {} cannot give it its USB device", pkg, host));
        return;
    };
    let (b, n) = usbdev::encode_driver(gen, Some(pkg));
    let msg = gs::ipc::Message::from_bytes(&b[..n]);
    let sent = match gs::cap::acquire(ctx, host) {
        Ok(to) => {
            // Sending a capability waits for room, and this supervisor waits for nobody: the same message goes first
            // without one, which the host ignores, until there is room or half a second has passed.
            let budget = godspeed::driver::wait::Budget::ms(500);
            let ok = godspeed::driver::wait::until(ctx, budget, || gs::ipc::try_send_to(ctx, to, &msg).is_ok()).is_ok()
                && gs::ipc::send_granting(ctx, to, driver, &msg).is_ok();
            gs::cap::remove(ctx, to);
            ok
        }
        Err(_) => false,
    };
    if !sent {
        gs::cap::remove(ctx, driver);
        ctx.log_fmt(format_args!("supervisor: {} could not be asked to give {} its USB device", host, pkg));
    }
}

fn text(args: core::fmt::Arguments<'_>) -> Text {
    let mut t = Text::new();
    let _ = core::fmt::Write::write_fmt(&mut t, args);
    t
}

/// `publisher/name`, each part a package-name part: lower-case letters, digits and `-`.
fn split(pkg: &str) -> Option<(&str, &str)> {
    let (p, n) = pkg.split_once('/')?;
    let part = |s: &str| !s.is_empty() && s.len() <= 39 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if part(p) && part(n) { Some((p, n)) } else { None }
}

fn version_ok(v: &str) -> bool {
    !v.is_empty() && v.len() <= 24 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'+')
}

/// How often `fs` is asked to give a package its settings file, some two seconds apart: it mounts in less, and a machine may have no disk.
const SETTINGS_TRIES: u8 = 15;

/// Is a task called `name` running? (The supervisor's own `name_alive`, which this module does not reach.)
fn alive(ctx: &ServiceContext, name: &str) -> bool {
    (0..256u32).any(|slot| {
        let st = ctx.task_stat(slot);
        st.valid && st.state != 4 && st.name_str() == name
    })
}

/// Is any package running? Only a package's task has a name of the form `publisher/name` (CLAUDE.md 14.1).
fn package_running(ctx: &ServiceContext) -> bool {
    (0..256u32).any(|slot| {
        let st = ctx.task_stat(slot);
        st.valid && st.state != 4 && split(st.name_str()).is_some()
    })
}

/// What a supervisor holds back as it starts (`crate::HeldBack`): nothing on a cold boot, when no package runs yet.
/// `fs` is asked once whether it answers, because when it does not, the drivers it needs must not wait for it.
pub fn held_at_start(ctx: &ServiceContext) -> HeldBack {
    if !package_running(ctx) { return HeldBack::Nobody; }
    if alive(ctx, "fs") && gs::fs::Fs::new(ctx).exists(LIST).is_ok() { HeldBack::Drivers } else { HeldBack::AllButStorage }
}

pub struct Installed {
    e: [Option<Entry>; MAX_INSTALLED],
    /// The round-robin cursor for a package whose core is the supervisor's to choose (`crate::place`): the packages
    /// take their turns among themselves, as the built-ins do in the name-cap map (backlog/fixed/130).
    next_core: core::cell::Cell<u32>,
    image: Option<Region>,
    /// The installed list is still to be read at boot: `fs` has not answered yet (`try_boot`).
    boot_pending: bool,
    /// The list has not been read, pending or given up on: what a running package holds is not known.
    boot_unread: bool,
    /// When the boot read was first asked, in seconds of uptime, and whether the wait has been said.
    boot_since: i64,
    boot_said: bool,
    /// The packages the boot did not start because one they require was not running yet, by [`name_hash`]; 0 for none. A driver of a
    /// USB device runs only once its host has found the device, which is after the list is read (`start_left`).
    left: [u32; MAX_INSTALLED],
    /// A built-in driver an installed package has just given its device back to, for the reconcile sweep to say
    /// why it starts it - not a death notice it missed (`returned`).
    returned: [Option<&'static str>; 4],
    /// What each USB host has bound for drivers of their own, as it last reported, by the host's number
    /// (`usbdev::HOST_*`). A PC has two such hosts, and one saying it has nothing says nothing of the other.
    usb: [usbdev::Report; usbdev::HOSTS],
    /// The kernel's `NIC` kind is a PCI ethernet controller here (`crate::in_tree_drivers_of`). Asked once, at start.
    nic_on_bus: bool,
}

/// No USB host has reported anything yet.
pub const NO_USB: [usbdev::Report; usbdev::HOSTS] =
    [usbdev::Report::new(usbdev::HOST_DWC2), usbdev::Report::new(usbdev::HOST_XHCI), usbdev::Report::new(usbdev::HOST_EHCI),
     usbdev::Report::new(usbdev::HOST_EHCI2)];

/// How long the boot read waits for `fs` to answer before it says it gave up. `fs` mounts, and replays its
/// journal, after the supervisor is ready; on a USB stick that is seconds, and a read asked before it is
/// done is not answered in time. Not answered is not a "no": the list is asked again until `fs` says what
/// is there, for this long at most.
const BOOT_WAIT_SECS: i64 = 120;

impl Installed {
    pub fn new(ctx: &ServiceContext) -> Installed {
        // An ethernet controller on a bus, as `hw-enumerator` reports it (it is running by now): a SoC MAC is on
        // none. Asked of the bus's reporter, not of the kernel, whose query 14 answers only for the device its
        // CALLER was granted (backlog/fixed/129).
        #[cfg(has_hw_enumerator)]
        let nic_on_bus = crate::ask_bdf_answer(ctx, 0x02_00_00, &check::Ids::NONE, 0).is_some_and(|bdf| bdf != 0);
        #[cfg(not(has_hw_enumerator))]
        let nic_on_bus = false;
        Installed { e: [None; MAX_INSTALLED], next_core: core::cell::Cell::new(0), image: None, boot_pending: false, boot_unread: true, boot_since: 0, boot_said: false, left: [0; MAX_INSTALLED], returned: [None; 4], usb: NO_USB, nic_on_bus }
    }

    /// The built-in driver of the device `key` ([`device_key`]) on this machine: of the first device of a PCI class
    /// (`crate::in_tree_drivers_of`), or of a device kind (`crate::in_tree_driver_of_kind`).
    fn in_tree_driver(&self, key: u32) -> Option<&'static str> {
        if key & KIND_KEY != 0 { crate::in_tree_driver_of_kind(key & !KIND_KEY) }
        else { crate::in_tree_drivers_of(key, self.nic_on_bus).next() }
    }

    /// The built-in driver of the device at `bdf`, which a package naming `key` and `id` was given: the driver to stand
    /// down, or `None` when the built-in driver of the class drives another device and keeps it (backlog/fixed/127). An error
    /// when `hw-enumerator` does not say which device that driver has: then nothing is stood down on a guess.
    fn driver_of(&self, ctx: &ServiceContext, key: u32, id: &check::Ids, bdf: u32) -> Result<Option<&'static str>, Text> {
        let Some(driver) = self.in_tree_driver(key) else { return Ok(None) };
        // The same question has the same answer: a package that names only the class is given the device the built-in is.
        if id.is_empty() || key & KIND_KEY != 0 { return Ok(Some(driver)); }
        #[cfg(has_hw_enumerator)]
        {
            // Each built-in driver of the class: a machine with two EHCIs has one for each.
            for driver in crate::in_tree_drivers_of(key, self.nic_on_bus) {
                match crate::ask_bdf_answer(ctx, key, &crate::pci_id_of(driver), crate::nth_of(driver)) {
                    Some(b) if b == bdf => return Ok(Some(driver)),
                    // It has none here, and keeps nothing.
                    Some(0) => {}
                    Some(b) => ctx.log_fmt(format_args!("supervisor: {} keeps its device ({:02x}:{:02x}.{}) - the package's is {:02x}:{:02x}.{}",
                        driver, b >> 8, (b >> 3) & 0x1f, b & 7, bdf >> 8, (bdf >> 3) & 0x1f, bdf & 7)),
                    None => return Err(text(format_args!("hw-enumerator did not say which device {} drives, so whether to stop it is not known", driver))),
                }
            }
            Ok(None)
        }
        #[cfg(not(has_hw_enumerator))]
        {
            let _ = (ctx, bdf);
            Ok(Some(driver))
        }
    }

    /// Is the installed list still to be read (`fs` has not answered yet)? The supervisor's loop then waits
    /// with a bound rather than forever, and asks again (`try_boot`).
    pub fn boot_pending(&self) -> bool { self.boot_pending }

    /// What the supervisor still holds back (`crate::HeldBack`): asked on every pass, so it ends when the packages have
    /// been read, or when the one that could not be is gone.
    pub fn held_back(&self, ctx: &ServiceContext) -> HeldBack {
        let unknown = (self.boot_unread && package_running(ctx))
            || self.e.iter().flatten().any(|x| x.unread && alive(ctx, x.name()));
        if unknown { HeldBack::AllButStorage } else { HeldBack::Nobody }
    }

    /// Was `driver` given its device back, and is not started again yet? [`Installed::returned`] takes the answer.
    pub fn gave_back(&self, driver: &str) -> bool { self.returned.contains(&Some(driver)) }

    /// `driver` may be started again. A place is free: a machine has fewer built-in drivers of one class than there are.
    fn give(&mut self, driver: &'static str) {
        if self.gave_back(driver) { return; }
        if let Some(place) = self.returned.iter_mut().find(|p| p.is_none()) { *place = Some(driver); }
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.e.iter().position(|x| x.is_some_and(|x| x.name() == name))
    }

    /// Is this the name of a package that nothing here knows the contract of? One whose list or whose package could not be read
    /// after this supervisor took over.
    fn stranger(&self, name: &str) -> bool {
        split(name).is_some() && self.find(name).and_then(|i| self.e[i]).is_none_or(|e| e.unread)
    }

    /// Is `task` an installed package's? Its death is this module's to answer.
    pub fn has(&self, task: &str) -> bool { self.find(task).is_some() }

    /// Record what the version of `pkg` now running says in its contract: whether it answers `hardware status`, and which packages it
    /// may send to.
    fn note_tells(&mut self, pkg: &str, c: &check::Contract) {
        if let Some(i) = self.find(pkg) {
            if let Some(mut e) = self.e[i] { 
                e.tells = c.machine_facts && c.receives;
                e.settings = c.settings;
                e.asks = [0; MAX_PEERS];
                for (a, p) in e.asks.iter_mut().zip(c.peers().filter(|p| p.contains('/'))) { *a = name_hash(p); }
                self.e[i] = Some(e);
            }
        }
    }

    /// Record whether the version of `pkg` now running can hand over, and the key it was started with.
    fn note_handover(&mut self, pkg: &str, (can, key): (bool, u32)) {
        if let Some(i) = self.find(pkg) {
            if let Some(mut e) = self.e[i] {
                e.handover = can;
                e.key = key;
                e.unread = false;
                e.settings_owed = if e.settings && key != 0 { SETTINGS_TRIES } else { 0 };
                self.e[i] = Some(e);
            }
        }
    }

    /// Is a package still owed its settings file? The supervisor then looks again before long.
    pub fn settings_owed(&self) -> bool { self.e.iter().flatten().any(|e| e.settings_owed > 0) }

    /// `fs` was started again, and what it had given is dead: every running package is owed its file once more.
    pub fn fs_restarted(&mut self) {
        for e in self.e.iter_mut().flatten() {
            if e.settings && e.key != 0 { e.settings_owed = SETTINGS_TRIES; }
        }
    }

    /// Have `fs` give each package its settings file (`gs::settings::give`), those that are owed it. A package that is not given one runs with its defaults and
    /// says "not saved" (`backlog/fixed/255`), so this gives up, loudly, and never holds a start back.
    pub fn give_settings(&mut self, ctx: &ServiceContext) {
        for e in self.e.iter_mut().flatten().filter(|e| e.settings_owed > 0) {
            if !alive(ctx, "fs") { return; }
            e.settings_owed -= 1;
            let pkg = *e;
            if !alive(ctx, pkg.name()) { continue; }
            let path = text(format_args!("/system/services/{}/settings", pkg.name()));
            match gs::settings::give(ctx, path.as_str(), pkg.name(), pkg.key) {
                Ok(()) => e.settings_owed = 0,
                Err(why) if e.settings_owed == 0 || why == gs::Error::InvalidInput => {
                    e.settings_owed = 0;
                    ctx.log_fmt(format_args!("supervisor: installed {} was not given {} ({:?}) - it runs with its defaults and saves nothing until it is started again", pkg.name(), path.as_str(), why));
                }
                Err(_) => {}
            }
        }
    }

    /// Replace the running `pkg` with `version` LIVE: start it beside the running one as its successor and tell the
    /// running one to hand over. True when that happened; false when it could not - nothing running, or the running
    /// version cannot hand over - and the caller restarts instead. An error is a successor that would not start.
    pub fn hand_over(&mut self, ctx: &ServiceContext, pkg: &str, version: &str) -> Result<bool, Text> {
        let Some((publisher, name)) = split(pkg) else { return Err(text(format_args!("`{}` is not a package name", pkg))) };
        // Every way out to a restart says why: a fallback that is not said is the silent kind (26.7).
        let cold = |why: &str| {
            ctx.log_fmt(format_args!("supervisor: installed {} -> {}: not live - {}; stopped and started instead", pkg, version, why));
            Ok(false)
        };
        let Some(e) = self.find(pkg).and_then(|i| self.e[i]) else { return cold("it is not installed here") };
        let i = self.find(pkg).unwrap_or(0);
        if e.utility { return cold("it is a utility or an app, which is not replaced live"); }
        if !e.handover { return cold("the running version cannot hand over (no `handover` in its contract, or no key)"); }
        if !alive(ctx, pkg) { return cold("it is not running"); }
        // The running one's endpoint, by its name, BEFORE the successor takes the name.
        let Ok(old) = gs::cap::acquire(ctx, pkg) else { return cold("its endpoint could not be found by its name") };
        let started = self.run_as(ctx, publisher, name, pkg, version, None, true, None);
        let (_, successor, can) = match started {
            Ok(x) => x,
            Err(why) => { gs::cap::remove(ctx, old); return Err(why); }
        };
        // The new version cannot take over: nothing was started, and the caller stops and starts instead.
        if !can.0 { gs::cap::remove(ctx, old); return Ok(false); }
        let Some(succ) = successor else {
            gs::cap::remove(ctx, old);
            return Err(text(format_args!("the successor started with no endpoint to hand to")));
        };
        // The offer, with the successor's endpoint attached: the running version's key, which it checks, and the
        // successor's, which the state must carry.
        let mut offer = [0u8; 16];
        offer[..8].copy_from_slice(godspeed::handover::OFFER);
        offer[8..12].copy_from_slice(&e.key.to_le_bytes());
        offer[12..16].copy_from_slice(&can.1.to_le_bytes());
        let sent = gs::ipc::send_granting(ctx, old, succ.into(), &gs::ipc::Message::from_bytes(&offer)).is_ok();
        if !sent { gs::cap::remove(ctx, succ.into()); }
        gs::cap::remove(ctx, old);
        let restarts = e.restarts;
        let slot = i;
        self.remember(slot, pkg, version, restarts, (false, false));
        self.note_handover(pkg, can);
        ctx.log_fmt(format_args!("supervisor: installed {} {} -> {}: handover {}", pkg, e.version(), version,
            if sent { "offered - the running version hands its state over and ends" } else { "could NOT be offered - the old version keeps running beside it" }));
        Ok(true)
    }

    /// The package [`LINK`] stands in front of, if one drives its card and answers for it.
    pub fn network_package(&self) -> Option<&str> {
        self.e.iter().flatten().find(|x| x.device.is_some_and(|d| d.fronted())).map(|x| x.name())
    }

    /// The package that drives this machine's WiFi card and carries the network over it, if one is installed.
    pub fn radio_package(&self) -> Option<&str> {
        self.e.iter().flatten().find(|x| x.radio()).map(|x| x.name())
    }

    /// Is `driver`, a built-in driver, stood down because an installed package holds its device? The death notice,
    /// the reconcile sweep and the startup convergence all ask, so none of them starts it beside the package.
    pub fn holds(&self, driver: &str) -> bool {
        self.e.iter().flatten().any(|x| x.device.is_some_and(|d| d.keeps_down(driver, self.nic_on_bus))
            || x.usb_named.iter().any(|d| x.keeps(d) && self.in_tree_usb_driver(d) == Some(driver)))
    }

    /// The host that has `dev` bound, as it last reported - `None` while none has it.
    fn host_of(&self, dev: (u16, u16)) -> Option<u8> {
        self.usb.iter().position(|r| r.of(dev).is_some()).map(|h| h as u8)
    }

    /// The built-in driver of USB device `dev` where it is bound: one wired to the host that has it, or - while no
    /// host has said, as after a supervisor restart - the one that names it on any host.
    fn in_tree_usb_driver(&self, dev: (u16, u16)) -> Option<&'static str> {
        crate::in_tree_usb_driver_of(dev.0, dev.1, self.host_of(dev))
    }

    /// `pkg` no longer drives its device: its class or USB device is forgotten, so a built-in driver it took the device
    /// from is wanted again, and said.
    fn give_back(&mut self, ctx: &ServiceContext, pkg: &str) {
        let Some(i) = self.find(pkg) else { return };
        let Some(mut e) = self.e[i] else { return };
        let device = e.device.take();
        let kept: [Option<&'static str>; check::IDS_MAX] = {
            let mut of = e.usb_named.iter().map(|d| e.keeps(d).then(|| self.in_tree_usb_driver(d)).flatten());
            core::array::from_fn(|_| of.next().flatten())
        };
        e.usb = None;
        self.e[i] = Some(e);
        if let Some((key, holder)) = device.and_then(|d| d.from.map(|h| (d.key, h))) {
            ctx.log_fmt(format_args!("supervisor: {}'s device ({}) goes back to {}", pkg, device_text(key).as_str(), holder));
            // `LINK` ran in front of it, without the card: ended, so that it is started with the card.
            if !(device.is_some_and(|d| d.fronted()) && alive(ctx, LINK) && ctx.kill(LINK).is_ok()) {
                self.give(holder);
            }
        }
        // Which of its class it was could not be asked, so each of them was kept down.
        if let Some(d) = device.filter(|d| d.bdf.is_none() && !d.fronted()) {
            for driver in crate::in_tree_drivers_of(d.key, self.nic_on_bus) { self.give(driver); }
        }
        for holder in kept.into_iter().flatten() {
            ctx.log_fmt(format_args!("supervisor: {}'s USB device goes back to {}", pkg, holder));
            self.give(holder);
        }
    }

    /// Record the USB devices `pkg`'s contract names, and the one it holds: the first of them until a host has one of them.
    fn usb_of(&mut self, pkg: &str, named: check::Ids, holds: Option<(u16, u16)>) {
        if let Some(i) = self.find(pkg) {
            if let Some(mut e) = self.e[i] {
                e.usb = holds;
                e.usb_named = named;
                self.e[i] = Some(e);
            }
        }
    }

    /// `pkg` was not started, so it holds no USB device. Its contract still names them.
    fn usb_none(&mut self, pkg: &str) {
        if let Some(i) = self.find(pkg) {
            if let Some(mut e) = self.e[i] { e.usb = None; self.e[i] = Some(e); }
        }
    }

    /// A USB host reported what it has bound for drivers of their own (`usbdev`).
    /// A device this host had before and has no more - unplugged, or replaced by another - has its installed driver
    /// stopped, and kept installed, to be started again when its device returns: on THIS host's word only, so a
    /// report from one host never stops the driver of a device bound on the other.
    pub fn usb_report(&mut self, ctx: &ServiceContext, now: usbdev::Report) {
        let Some(slot) = self.usb.get_mut(now.host as usize) else { return };
        let before = core::mem::replace(slot, now);
        for d in before.iter().map(|b| (b.vid, b.pid)).filter(|&d| self.host_of(d).is_none()) {
            for x in self.e.iter().flatten() {
                if x.usb == Some(d) && alive(ctx, x.name()) {
                    let _ = ctx.kill(x.name());
                    ctx.log_fmt(format_args!("supervisor: installed {} stopped - its USB device is not attached", x.name()));
                }
            }
        }
    }

    /// Host `host` has bound a device it had not bound before, or bound it afresh. True when an installed package
    /// drives that device - it is started now if it is not running, and the caller starts no built-in driver for it.
    pub fn usb_arrived(&mut self, ctx: &ServiceContext, host: u8, dev: usbdev::Bound) -> bool {
        let usbdev::Bound { gen, vid, pid, class } = dev;
        // Of two alike, a package drives the first: this is the other.
        if self.usb.get(host as usize).and_then(|r| r.of((vid, pid))) != Some(&dev) { return false; }
        // One that names this very model comes before one for any device of its class.
        let names = |id| self.e.iter().position(|x| x.is_some_and(|x| x.usb_named.has(id)));
        let Some(i) = names((vid, pid)).or_else(|| names(usbdev::any_of(class))) else { return false };
        let Some(mut e) = self.e[i] else { return false };
        if alive(ctx, e.name()) {
            if e.usb == Some((vid, pid)) && e.usb_gen == gen { return true; }
            // It drives another of the devices its contract names, which is still here. One at a time: this one is not its.
            if e.usb_gen != 0 && e.usb.is_some_and(|d| d != (vid, pid) && self.host_of(d).is_some()) { return false; }
            // Started by the supervisor before this one, so which binding it was given is not known: taken to be this one.
            // Where the host bound the device afresh in between, the driver finds it has no device.
            if e.usb_gen == 0 {
                e.usb_gen = gen;
                e.usb = Some((vid, pid));
                self.e[i] = Some(e);
                return true;
            }
            // The host bound the device afresh (it was restarted, or the device replugged): what this driver holds is dead.
            let _ = ctx.kill(e.name());
            if godspeed::driver::wait::until(ctx, godspeed::driver::wait::Budget::ms(STAND_DOWN_MS), || !alive(ctx, e.name())).is_err() {
                ctx.log_fmt(format_args!("supervisor: installed {} did not stop within {} ms, and its USB device was bound afresh - it has no device", e.name(), STAND_DOWN_MS));
                return true;
            }
            ctx.log_fmt(format_args!("supervisor: installed {} stopped, to be given its USB device again - its host bound it afresh", e.name()));
        }
        // Its device attached again - a replug, or a host that bound it afresh: a new start, with a fresh allowance of
        // restarts, whether it had ended itself or been left down before.
        e.restarts = 0;
        self.e[i] = Some(e);
        let (pkg, version) = (e.name(), e.version());
        let Some((publisher, name)) = split(pkg) else { return true };
        let mut p = [0u8; NAME_MAX];
        p[..pkg.len()].copy_from_slice(pkg.as_bytes());
        let pkg = core::str::from_utf8(&p[..pkg.len()]).unwrap_or("");
        let mut v = [0u8; 24];
        v[..version.len()].copy_from_slice(version.as_bytes());
        let version = core::str::from_utf8(&v[..version.len()]).unwrap_or("");
        if let Err(why) = self.run(ctx, publisher, name, pkg, version, None) {
            ctx.log_fmt(format_args!("supervisor: installed {} could not be started for its USB device {:04x}:{:04x}: {}", pkg, vid, pid, why.as_str()));
        } else {
            self.start_left(ctx);
        }
        true
    }

    /// Start what the boot left waiting for a package that runs by now.
    fn start_left(&mut self, ctx: &ServiceContext) {
        if self.left == [0; MAX_INSTALLED] { return; }
        let mut list = [0u8; LIST_MAX];
        let Ok(n) = gs::fs::Fs::new(ctx).read_into(LIST, &mut list) else {
            ctx.log_fmt(format_args!("supervisor: {} could not be read, so what waits for another package still does", LIST));
            return;
        };
        let left = self.left;
        self.start_listed(ctx, core::str::from_utf8(&list[..n]).unwrap_or(""), &|pkg| left.contains(&name_hash(pkg)));
    }

    /// Was `driver` given its device back since the sweep last asked? Asked once: the answer is taken.
    pub fn returned(&mut self, driver: &str) -> bool {
        match self.returned.iter_mut().find(|p| **p == Some(driver)) {
            Some(place) => { *place = None; true }
            None => false,
        }
    }

    /// Record the device `pkg` was started with.
    fn device_of(&mut self, pkg: &str, device: Option<Held>) {
        if let Some(i) = self.find(pkg) {
            if let Some(mut e) = self.e[i] { e.device = device; self.e[i] = Some(e); }
        }
    }

    /// Is `task` an installed UTILITY - one the shell may ask to run (`supcmd::SPAWN`)?
    pub fn is_utility(&self, task: &str) -> bool {
        self.find(task).and_then(|i| self.e[i]).is_some_and(|e| e.utility)
    }

    /// The running drivers, for `hardware`: each with its name, the device it holds (`device_key`, and where that is on the PCI bus), and its
    /// USB device.
    pub fn drivers<'a>(&'a self, ctx: &'a ServiceContext) -> impl Iterator<Item = (&'a str, Option<(u32, Option<u32>)>, Option<(u16, u16)>)> + 'a {
        self.e.iter().flatten().filter(|e| e.device.is_some() || e.usb.is_some()).filter(|e| alive(ctx, e.name()))
            .map(|e| (e.name(), e.device.map(|h| (h.key, h.bdf)), e.usb))
    }

    /// `[OK, count, (len, name, state)*]` of what is installed - state 0 not running, 1 running, 2 a utility, run
    /// when typed, 3 an app, the same with the console: for `godspeed list installed` and the shell's lookup.
    pub fn answer(&self, ctx: &ServiceContext, out: &mut [u8]) -> usize {
        out[0] = gs_ok();
        let mut n = 2usize;
        let mut count = 0u8;
        for x in self.e.iter().flatten() {
            let name = x.name().as_bytes();
            if n + 2 + name.len() > out.len() { break; }
            out[n] = name.len() as u8;
            out[n + 1..n + 1 + name.len()].copy_from_slice(name);
            out[n + 1 + name.len()] = if x.app { 3 } else if x.utility { 2 } else { alive(ctx, x.name()) as u8 }
                | if x.tells { godspeed_supcmd::supcmd::TELLS } else { 0 }
                | if x.radio() { godspeed_supcmd::supcmd::RADIO } else { 0 };
            n += 2 + name.len();
            count += 1;
        }
        out[1] = count;
        n
    }

    /// Start `pkg` (`publisher/name`) at `version`, checked from the disk; remember it so its death restarts it.
    /// Check `version` of `pkg` from the disk exactly as a start would, and start nothing. Run BEFORE a cold
    /// replacement stops the running version, so a package that would not start leaves the running one alone
    /// rather than costing a stop, a failed start and a restore. The start checks again: nothing is trusted from
    /// this check but the decision to stop.
    pub fn verify(&mut self, ctx: &ServiceContext, pkg: &str, version: &str) -> Result<(), Text> {
        let Some((publisher, name)) = split(pkg) else { return Err(text(format_args!("`{}` is not a package name", pkg))) };
        if !version_ok(version) { return Err(text(format_args!("`{}` is not a version", version))); }
        let arch = this_arch().ok_or_else(|| text(format_args!("this machine's architecture has no package spelling")))?;
        if self.image.is_none() {
            self.image = Some(Region::alloc(ctx, IMAGE_MAX)
                .map_err(|e| text(format_args!("no memory to hold an image ({:?})", e)))?);
        }
        let Some(region) = self.image.as_mut() else { return Err(text(format_args!("no memory to hold an image"))) };
        let buf = region.bytes_mut();
        check::package(ctx, publisher, name, version, Some(arch), &mut |off, bytes| {
            let (o, end) = (off as usize, off as usize + bytes.len());
            if end > buf.len() { return false; }
            buf[o..end].copy_from_slice(bytes);
            true
        }).map(|_| ())
    }

    pub fn start(&mut self, ctx: &ServiceContext, pkg: &str, version: &str) -> Result<(), Text> {
        // One that runs already is this version only if this supervisor knows it to be. Taken on under the version ASKED FOR, an older
        // one would run with a contract that is not its own.
        let known = self.find(pkg).and_then(|i| self.e[i]).is_some_and(|e| !e.unread && e.version() == version);
        if alive(ctx, pkg) && !known {
            self.stop(ctx, pkg);
            if godspeed::driver::wait::until(ctx, godspeed::driver::wait::Budget::ms(STAND_DOWN_MS), || !alive(ctx, pkg)).is_err() {
                return Err(text(format_args!("the one that runs did not stop within {} ms", STAND_DOWN_MS)));
            }
        }
        self.take_on(ctx, pkg, version)
    }

    /// [`start`](Installed::start), for a package on the installed list: one that runs already is what the list says.
    fn take_on(&mut self, ctx: &ServiceContext, pkg: &str, version: &str) -> Result<(), Text> {
        let Some((publisher, name)) = split(pkg) else { return Err(text(format_args!("`{}` is not a package name", pkg))) };
        if !version_ok(version) { return Err(text(format_args!("`{}` is not a version", version))); }
        let slot = match self.find(pkg) {
            Some(i) => i,
            None => self.e.iter().position(|x| x.is_none())
                .ok_or_else(|| text(format_args!("{} packages are installed already, the most this machine runs", MAX_INSTALLED)))?,
        };
        let restarts = self.e[slot].map_or(0, |x| x.restarts);
        if alive(ctx, pkg) {
            // A respawned supervisor finds what the last one started still running: adopt it, do not start a second.
            let kind = self.e[slot].map_or((false, false), |x| (x.utility, x.app));
            self.remember(slot, pkg, version, restarts, kind);
            self.adopt_device(ctx, publisher, name, pkg, version);
            return Ok(());
        }
        // Listed before it starts, so a device it takes over is recorded against it from the first moment.
        let new = self.e[slot].is_none();
        if new { self.remember(slot, pkg, version, restarts, (false, false)); }
        let started = self.run_as(ctx, publisher, name, pkg, version, None, false, None).map(|(k, c, h)| ((k, c), h));
        let ((kind, _), handover) = match started {
            Ok(x) => x,
            Err(why) => { if new { self.e[slot] = None; } return Err(why); }
        };
        self.remember(slot, pkg, version, restarts, kind);
        self.note_handover(pkg, handover);
        Ok(())
    }

    /// A driver package found running by a respawned supervisor: its contract read from the disk again, so the device
    /// it holds is recorded and the built-in driver this supervisor's startup brought back is stood down once more.
    fn adopt_device(&mut self, ctx: &ServiceContext, publisher: &str, name: &str, pkg: &str, version: &str) {
        let c = match check::package(ctx, publisher, name, version, this_arch(), &mut |_, _| true) {
            Ok(c) => c,
            Err(_) => {
                if let Some(i) = self.find(pkg) {
                    if let Some(mut e) = self.e[i] { e.unread = true; self.e[i] = Some(e); }
                }
                ctx.log_fmt(format_args!("supervisor: installed {} runs, and its package could not be read to say which device it holds - no built-in driver is started while it runs", pkg));
                return;
            }
        };
        self.note_tells(pkg, &c.contract);
        if c.kind != Kind::Driver { return; }
        let holder = match device_key(&c.contract) {
            Some(key) => {
                // WHICH device it holds is asked again, by the question its start asked. Unanswered, the built-in
                // driver of its class is taken to be the one it displaced, and the device to be any of its class
                // ([`Held::same`]): a driver kept stopped costs its device, two on one device cost the machine.
                let hw = device_grant(&c.contract).map(|g| g.on(ctx.soc() != godspeed_sdk::service_context::soc::NONE));
                let ask = hw.ok().and_then(|hw| on_bus(&c.contract, hw));
                #[cfg(has_hw_enumerator)]
                let mut bdf = match ask { Some((class, id)) => crate::ask_bdf_answer(ctx, class, &id, 0), None => Some(0) };
                #[cfg(not(has_hw_enumerator))]
                let mut bdf = Some(0);
                let from = match bdf.map(|b| self.driver_of(ctx, key, &c.contract.pci_id, b)) {
                    Some(Ok(from)) => from,
                    _ => {
                        ctx.log_fmt(format_args!("supervisor: installed {}: which device it holds could not be asked - every built-in driver of its class stays down", pkg));
                        bdf = None;
                        self.in_tree_driver(key)
                    }
                };
                let held = Held { key, class: ask.map(|(class, _)| class), bdf, from, frames: c.contract.net_frames };
                self.device_of(pkg, Some(held));
                if bdf.is_none() {
                    for driver in crate::in_tree_drivers_of(key, self.nic_on_bus).filter(|d| held.keeps_down(d, self.nic_on_bus)) {
                        stand_down(ctx, driver, pkg);
                    }
                }
                from
            }
            None if c.contract.usb.is_empty() => return,
            // Which of them it holds is not known until a host reports it (`usb_arrived`), so the built-in driver of each stays down.
            None => {
                let named = c.contract.usb;
                self.usb_of(pkg, named, named.first());
                for d in named.iter() {
                    if let Some(holder) = self.in_tree_usb_driver(d) { stand_down(ctx, holder, pkg); }
                }
                None
            }
        };
        if let Some(holder) = holder { stand_down(ctx, holder, pkg); }
    }

    /// Run the installed utility `task`, for the shell: `peers` are the shell's own (it reads the output), and
    /// its grant adds the rest. One at a time: a utility still running is refused rather than started twice.
    pub fn run_utility(&mut self, ctx: &ServiceContext, task: &str, peers: &[&str]) -> Result<(), Text> {
        let Some(e) = self.find(task).and_then(|i| self.e[i]) else { return Err(text(format_args!("`{}` is not installed", task))) };
        if !e.utility { return Err(text(format_args!("`{}` is a service, started at boot - not run on demand", task))); }
        if peers.iter().any(|p| *p != "shell" && *p != "remote-shell") {
            return Err(text(format_args!("a utility is started for the shell, with the shell as its peer and nothing else asked")));
        }
        if alive(ctx, task) { return Err(text(format_args!("`{}` is already running", task))); }
        let Some((publisher, name)) = split(e.name()) else { return Err(text(format_args!("`{}` is not a package name", task))) };
        self.run(ctx, publisher, name, e.name(), e.version(), Some(peers)).map(|_| ())
    }

    fn remember(&mut self, slot: usize, pkg: &str, version: &str, restarts: u32, (utility, app): (bool, bool)) {
        let device = self.e[slot].and_then(|x| x.device);
        let usb = self.e[slot].and_then(|x| x.usb);
        let usb_named = self.e[slot].map_or(check::Ids::NONE, |x| x.usb_named);
        let usb_gen = self.e[slot].map_or(0, |x| x.usb_gen);
        let handover = self.e[slot].is_some_and(|x| x.handover);
        let key = self.e[slot].map_or(0, |x| x.key);
        let tells = self.e[slot].is_some_and(|x| x.tells);
        let asks = self.e[slot].map_or([0; MAX_PEERS], |x| x.asks);
        let settings = self.e[slot].is_some_and(|x| x.settings);
        let settings_owed = self.e[slot].map_or(0, |x| x.settings_owed);
        let mut e = Entry { name: [0; NAME_MAX], nl: pkg.len(), version: [0; 24], vl: version.len(), restarts, utility, app, device,
                            usb, usb_named, usb_gen, handover, tells, settings, settings_owed, asks, key, unread: false };
        e.name[..pkg.len()].copy_from_slice(pkg.as_bytes());
        e.version[..version.len()].copy_from_slice(version.as_bytes());
        self.e[slot] = Some(e);
    }

    /// Check the fetched copy, read its grant, and spawn it. Whether it is a utility, and an app. A utility (and an
    /// app) is spawned only when `first` is given - the shell asking to run it, with its own peers first - and
    /// otherwise only checked.
    fn run(&mut self, ctx: &ServiceContext, publisher: &str, name: &str, pkg: &str, version: &str,
           first: Option<&[&str]>) -> Result<(bool, bool), Text> {
        // Every start records its handover key, a restart's included: an offer to it must carry the key it runs with.
        self.run_on(ctx, publisher, name, pkg, version, first, None)
    }

    /// [`run`](Installed::run), on `core` when one is asked for.
    #[allow(clippy::too_many_arguments)]
    fn run_on(&mut self, ctx: &ServiceContext, publisher: &str, name: &str, pkg: &str, version: &str,
              first: Option<&[&str]>, core: Option<u32>) -> Result<(bool, bool), Text> {
        let (kind, _, handover) = self.run_as(ctx, publisher, name, pkg, version, first, false, core)?;
        self.note_handover(pkg, handover);
        Ok(kind)
    }

    /// `restart <package> [core]`: started again now, the caller having killed it. A core asked for is required
    /// (CLAUDE.md 14.4), so it goes before the contract's. It is no failure, so it is not one of the [`RESTARTS_MAX`].
    /// Refused, the package's own death notice, which is on its way, starts it where its contract says.
    pub fn restart(&mut self, ctx: &ServiceContext, task: &str, core: Option<u32>) -> Result<(), Text> {
        let Some(e) = self.find(task).and_then(|i| self.e[i]) else { return Err(text(format_args!("`{}` is not installed", task))) };
        let Some((publisher, name)) = split(e.name()) else { return Err(text(format_args!("`{}` is no package's name", task))) };
        self.run_on(ctx, publisher, name, e.name(), e.version(), None, core).map(|_| ())
    }

    /// [`run`](Installed::run), and when `successor` is set, started BESIDE the running version as its successor
    /// (`SPAWN_FLAG_HANDOVER`, the handover spawn mode). The new endpoint's capability comes back for the offer.
    #[allow(clippy::too_many_arguments)]
    fn run_as(&mut self, ctx: &ServiceContext, publisher: &str, name: &str, pkg: &str, version: &str,
              first: Option<&[&str]>, successor: bool, core: Option<u32>)
        -> Result<((bool, bool), Option<godspeed_sdk::capability::CapHandle>, (bool, u32)), Text> {
        // A package runs under its name and is reached by it, so a name longer than the kernel's directory
        // holds would start and then be unreachable by its own clients. Refused, never truncated.
        if pkg.len() > godspeed_sdk::service_context::NAME_MAX {
            return Err(text(format_args!("its name is {} bytes, and a package name is at most {} - the longest this machine reaches a program by",
                pkg.len(), godspeed_sdk::service_context::NAME_MAX)));
        }
        let arch = this_arch().ok_or_else(|| text(format_args!("this machine's architecture has no package spelling")))?;
        if self.image.is_none() {
            self.image = Some(Region::alloc(ctx, IMAGE_MAX)
                .map_err(|e| text(format_args!("no memory to hold an image ({:?})", e)))?);
        }
        let Some(region) = self.image.as_mut() else { return Err(text(format_args!("no memory to hold an image"))) };
        let buf = region.bytes_mut();
        let checked = check::package(ctx, publisher, name, version, Some(arch), &mut |off, bytes| {
            let (o, end) = (off as usize, off as usize + bytes.len());
            if end > buf.len() { return false; }
            buf[o..end].copy_from_slice(bytes);
            true
        })?;

        // The operator's answer, narrowed to what the signed contract requests.
        let mut grant = [0u8; 512];
        let gl = {
            let mut p = Text::new();
            let _ = core::fmt::Write::write_fmt(&mut p, format_args!("{}{}/{}/{}/grant", check::DIR, publisher, name, version));
            match gs::fs::Fs::new(ctx).read_into(p.as_str(), &mut grant) {
                Ok(n) => n,
                // `install` writes one even for a package that asks for nothing, and a copy that takes another's place has none until it
                // is agreed to. So none is "not approved", never "approved for nothing" (backlog/fixed/188).
                Err(gs::Error::NotFound) => return Err(text(format_args!("nobody has approved this copy of it: `godspeed install {}` asks", pkg))),
                Err(e) => return Err(text(format_args!("its grant could not be read: {:?}", e))),
            }
        };
        let app = checked.kind == Kind::App;
        let driver = checked.kind == Kind::Driver;
        let utility = checked.kind == Kind::Utility || app;
        if utility && first.is_none() {
            ctx.log_fmt(format_args!("supervisor: installed {} {} checked from disk - {}, run when typed", pkg, version,
                if app { "an app" } else { "a utility" }));
            return Ok(((utility, app), None, (false, 0)));
        }
        // The console: for an app, and only when the operator's answer gave it. The device, likewise, for a driver.
        let mut console = false;
        let mut device = false;
        let mut memory = false;
        let mut typing = false;
        let mut network = false;
        let mut peers: [&str; MAX_PEERS + 1] = [""; MAX_PEERS + 1];
        let mut np = 0usize;
        // The shell first: a utility's output goes to its first peer (`gs::program::Output`).
        for p in first.unwrap_or(&[]) { if np < peers.len() { peers[np] = p; np += 1; } }
        for p in core::str::from_utf8(&grant[..gl]).unwrap_or("").lines().map(str::trim).filter(|p| !p.is_empty()) {
            if p == CONSOLE_GRANT {
                if !app { return Err(text(format_args!("its grant names the console, which only an app is given"))); }
                console = true;
                continue;
            }
            if p == DEVICE_GRANT {
                if !driver { return Err(text(format_args!("its grant names a device, which only a driver is given"))); }
                device = true;
                continue;
            }
            if p == MEMORY_GRANT {
                if !driver { return Err(text(format_args!("its grant names DMA memory, which only a driver is given"))); }
                memory = true;
                continue;
            }
            if p == TYPING_GRANT {
                // Asked for in the signed contract, by the keyboard controller's driver alone (`check::package`).
                if !driver || !checked.contract.console_push {
                    return Err(text(format_args!("its grant lets it type into the console, which its contract does not request")));
                }
                typing = true;
                continue;
            }
            if p == NETWORK_GRANT {
                if !checked.contract.sees_network() {
                    return Err(text(format_args!("its grant lets it reach the network card, and its contract asks for nothing that does")));
                }
                network = true;
                continue;
            }
            if p == "supervisor" { return Err(text(format_args!("its grant names `supervisor`, which no package is given"))); }
            if !checked.contract.peers().any(|q| q == p) {
                return Err(text(format_args!("its grant names `{}`, which its contract does not request", p)));
            }
            if np < peers.len() && p.len() <= PEER_MAX && !peers[..np].contains(&p) { peers[np] = p; np += 1; }
        }

        let region = self.image.as_ref().ok_or_else(|| text(format_args!("no memory to hold an image")))?;
        let mut req = SpawnRequest::new(&region.bytes()[..checked.size as usize], pkg);
        req.core = u32::MAX;
        // A utility always has an endpoint: its arguments arrive on it.
        req.flags = SPAWN_FLAG_WATCHED | if checked.contract.receives || utility { SPAWN_FLAG_REQ_RECV } else { 0 };
        if app {
            // An app without the console it was approved for cannot be what it is: refused, not run blind.
            if !console { return Err(text(format_args!("it is an app, and its grant does not give it the console"))); }
            req.flags |= SPAWN_FLAG_REQ_CONSOLE;
        }
        if checked.contract.sees_network() && !network {
            return Err(text(format_args!("it reaches the network card, and its grant does not allow that - `godspeed install {}` asks", pkg)));
        }
        // THE PACKAGE THAT ANSWERS FOR A CARD IS ASKED BY [`LINK`] ALONE. Any other would be given frames that are not its own, and
        // could send as the machine, and its operator was asked only whether it may send to a package. Refused whichever of the two
        // starts second.
        // One that runs and is not known (`stranger`) counts as either.
        if let Some(p) = checked.contract.peers().find(|p| self.stranger(p) && alive(ctx, p)) {
            return Err(text(format_args!("its contract sends to {}, which runs, and whose package could not be read to say whether it carries the network", p)));
        }
        if checked.contract.net_frames {
            for slot in 0..256u32 {
                let st = ctx.task_stat(slot);
                if st.valid && st.state != 4 && st.name_str() != pkg && self.stranger(st.name_str()) {
                    return Err(text(format_args!("it carries the network, and {} runs, whose package could not be read to say whether it may send to it", st.name_str())));
                }
            }
        }
        if let Some(p) = checked.contract.peers().find(|p| self.find(p).and_then(|i| self.e[i]).and_then(|e| e.device).is_some_and(|d| d.frames)) {
            return Err(text(format_args!("its contract sends to {}, which carries the network, and only `{}` may ask that one", p, LINK)));
        }
        if let Some(other) = self.e.iter().flatten().find(|x| checked.contract.net_frames && x.name() != pkg && x.asks[..].contains(&name_hash(pkg))) {
            return Err(text(format_args!("it carries the network, and the installed {} may send to it - only `{}` may", other.name(), LINK)));
        }
        // A built-in driver this package takes a device over from: stood down below, just before the spawn.
        let mut stood_down: Option<&'static str> = None;
        // The device it drives, for one that is not a USB device.
        let mut held: Option<Held> = None;
        // A USB driver's host, which it reaches its device through: its peer, beside the ones its grant names.
        let mut usb_host: Option<&'static str> = None;
        // ...and where that host gives the driver a capability to its device instead of being its peer, the binding's number.
        let mut usb_by_cap: Option<(&'static str, u32)> = None;
        if driver && !checked.contract.usb.is_empty() {
            // ONE USB DEVICE, BY VENDOR AND PRODUCT, the first of those its contract names that is attached. A USB device has no registers of its own: the USB host it is
            // plugged into binds it, reports it, and serves its transfers to the one driver given that host as a peer
            // (`gs::driver::bus`). So it is started only while the host reports it attached, and no interrupt or DMA
            // arena is its to have - those are the host's.
            let named = checked.contract.usb;
            if device_key(&checked.contract).is_some() {
                return Err(text(format_args!("its contract names both a USB device and a PCI class or device kind - a driver drives one device")));
            }
            if !device { return Err(text(format_args!("it is a driver, and its grant does not give it its device"))); }
            if checked.contract.pci_irq || checked.contract.dma_bytes > 0 {
                return Err(text(format_args!("it drives a USB device and asks for an interrupt or DMA memory, which are its host's - it reaches its device through the host")));
            }
            for (v, p) in named.iter() {
                if let Some(other) = self.e.iter().flatten().find(|x| x.name() != pkg && x.usb_named.has((v, p))) {
                    return Err(text(format_args!("its USB device {:04x}:{:04x} is driven already by the installed {}", v, p, other.name())));
                }
            }
            if crate::usb_host().is_none() {
                return Err(text(format_args!("this machine has no USB host that binds a device for a driver of its own")));
            }
            self.usb_of(pkg, named, named.first());
            // The host that HAS its device - on a PC, `xhci` or `ehci` - not one named in advance.
            // Not one that another package drives: of several sticks, one that names any of them is given the first that is free.
            let free = |b: &&usbdev::Bound| !self.e.iter().flatten().any(|x| x.name() != pkg && x.usb == Some((b.vid, b.pid)));
            let Some((h, usbdev::Bound { gen, vid, pid, .. })) = named.iter().find_map(|d| (0u8..).zip(&self.usb).find_map(|(h, r)|
                r.iter().filter(|b| b.is(d)).find(free).map(|b| (h, *b)))) else {
                ctx.log_fmt(format_args!("supervisor: installed {} {} checked from disk - it starts when a USB host reports its device: {}",
                    pkg, version, named));
                return Ok(((utility, app), None, (false, 0)));
            };
            self.usb_of(pkg, named, Some((vid, pid)));
            let host = usbdev::host_name(h).unwrap_or("xhci");
            // It gives the driver a capability to the device alone, once that runs (`give_usb`), and is not its peer.
            // The very binding chosen above, not looked up again by what the device says it is.
            usb_by_cap = Some((host, gen));
            // Its host's answers and notices arrive as messages, so it needs an endpoint of its own to receive them.
            req.flags |= SPAWN_FLAG_REQ_RECV;
            usb_host = Some(host);
            stood_down = crate::in_tree_usb_driver_of(vid, pid, Some(h));
        } else if driver {
            // ONE DEVICE, BY CLASS OR BY KIND. The class or kind is the contract's, signed; the operator approved it
            // ("device"). WHICH device: for a PCI class, the one `hw-enumerator` names, exactly as for a built-in driver
            // (`crate::pci_device_for`), or none and the package is not started; for a kind, what the kernel knows of
            // the board (docs/developer-services-design.md 13.1). An
            // interrupt and a DMA arena are given when the contract asks, the arena only when the operator answered
            // its own question.
            let Some(key) = device_key(&checked.contract) else {
                return Err(text(format_args!("it is a driver, and its contract names no device (hw_pci_class or hw_device)")));
            };
            if !device { return Err(text(format_args!("it is a driver, and its grant does not give it its device"))); }
            let grant = device_grant(&checked.contract)?;
            if grant.dma_pages > 0 && !memory {
                return Err(text(format_args!("its contract asks for DMA memory, and its grant does not give it - its device could not reach memory")));
            }
            // A keyboard that may not type would take the keys and lose them: refused, not run.
            if checked.contract.console_push && !typing {
                return Err(text(format_args!("its contract asks to type into the console, and its grant does not let it - its keys would go nowhere")));
            }
            req.hw_flags = grant.on(ctx.soc() != godspeed_sdk::service_context::soc::NONE);
            // A kind is confined on the contract's word, as a class is (`hw_confine`; a package cannot say false).
            use godspeed_sdk::service_context::hwclass;
            if req.hw_flags != 0 && req.hw_flags & hwclass::PCI == 0 && checked.contract.confine {
                req.hw_flags |= hwclass::PCI_CONFINE;
            }
            // Typing goes with the keyboard controller and no other device, looked at in the REQUEST the kernel is sent.
            if typing && req.hw_flags & !hwclass::PCI_CONFINE != hwclass::KEYBOARD_CONTROLLER {
                return Err(text(format_args!("its grant lets it type into the console, and its device is not the keyboard controller")));
            }
            if grant.needs_endpoint { req.flags |= SPAWN_FLAG_REQ_RECV; }
            // Named BEFORE anything is stood down, so a package whose device cannot be named takes nothing with it.
            req.bdf = 0;
            if req.hw_flags & godspeed_sdk::service_context::hwclass::PCI != 0 {
                let class = req.hw_flags & 0x00FF_FFFF;
                req.bdf = crate::pci_device_for(ctx, pkg, class, &checked.contract.pci_id, false).map_err(|_| text(format_args!(
                    "no device of its class {:06x}{} was named by hw-enumerator on this machine, so it is given none",
                    class, crate::WithId(&checked.contract.pci_id))))?;
            }
            // The EHCI kind names its device as a class does (backlog/fixed/129).
            if req.hw_flags & !hwclass::PCI_CONFINE == hwclass::EHCI {
                req.bdf = crate::pci_device_for(ctx, pkg, crate::EHCI_CLASS, &check::Ids::NONE, false).map_err(|_| text(format_args!(
                    "no EHCI was named by hw-enumerator on this machine, so it is given none")))?;
            }
            // The xHCI and NIC kinds: a card on the bus where there is one, else the SoC's controller (backlog/fixed/130).
            if let Some(class) = crate::kind_bus_class(req.hw_flags) {
                req.bdf = crate::kind_device_for(ctx, pkg, class).ok_or_else(|| text(format_args!(
                    "hw-enumerator did not say whether a device of class {:06x} is on the bus, so it is given none", class)))?;
            }
            req.dma_pages = grant.dma_pages;
            req.hw_clock_hz = checked.contract.clock_hz;
            let mine = Held { key, class: on_bus(&checked.contract, req.hw_flags).map(|(class, _)| class), bdf: Some(req.bdf), from: None, frames: checked.contract.net_frames };
            if let Some(other) = self.e.iter().flatten().find(|x| x.name() != pkg && x.device.is_some_and(|d| d.same(&mine))) {
                return Err(text(format_args!("its device ({}) is driven already by the installed {}", device_text(key).as_str(), other.name())));
            }
            stood_down = self.driver_of(ctx, key, &checked.contract.pci_id, req.bdf)?;
            held = Some(Held { from: stood_down, ..mine });
        }
        req.memory_limit = memory_limit(&checked.contract);
        // Where its contract says, and how: a required core (`core`) is named as it is, so a machine without it refuses
        // the package with `PlacementInvalid` rather than moving it; a preferred one (`prefer_core`) is moved by the
        // supervisor when it is down, loudly ([`crate::place`]).
        // A core the operator asked for goes before either, and is required too.
        let (wanted, strict) = match core {
            Some(c) => (c, true),
            None => (checked.contract.placement.map_or(u32::MAX, |p| p.core()), checked.contract.placement.is_some_and(|p| p.strict())),
        };
        req.core = crate::place(ctx, &self.next_core, pkg, wanted, strict);
        // A handover-capable start carries a fresh KEY in its spawn mode, which only this supervisor can set: an offer
        // must carry it, so no client of the service can make it hand its state away (`gs::handover`).
        // No random numbers, no key, and so no handover for this start: it is recorded as unable, and an upgrade
        // stops and starts it instead. A clock-derived key would be guessable (the commit's security review).
        // The settings file is given with the same key, which says to the program that it is its own (`gs::settings`). No key, no file.
        let key = if checked.contract.handover || checked.contract.settings { handover_key(ctx) } else { None };
        if checked.contract.settings && key.is_none() {
            ctx.log_fmt(format_args!("supervisor: installed {} {}: no random numbers for a key, so it is not given its settings - it runs with its defaults and saves nothing", pkg, version));
        }
        if checked.contract.handover && key.is_none() {
            ctx.log_fmt(format_args!("supervisor: installed {} {}: no random numbers for a handover key - it will be stopped and started on an upgrade, not handed over", pkg, version));
        }
        let can_hand_over = checked.contract.handover && key.is_some();
        let keyed = key.is_some();
        let key = key.unwrap_or(0);
        if keyed { req.probe_mode = godspeed::handover::mode(key, successor); }
        if successor {
            // A version that cannot take over - its contract does not declare `handover`, or there is no key - is NOT
            // started here: the caller stops the running one and starts this one instead, and says so.
            if !can_hand_over {
                ctx.log_fmt(format_args!("supervisor: installed {} {} cannot take over live ({}) - stopped and started instead", pkg, version,
                    if checked.contract.handover { "no random numbers for a key" } else { "its contract does not declare `handover`" }));
                return Ok(((utility, app), None, (false, 0)));
            }
            req.flags |= SPAWN_FLAG_HANDOVER | SPAWN_FLAG_REQ_RECV;
        }
        // No privilege, but the one a keyboard's driver is approved for by name.
        req.privileges = if typing { godspeed_sdk::service_context::privbits::CONSOLE_PUSH } else { 0 };
        if let Some(holder) = stood_down {
            // TAKEN OVER, never shared: the built-in driver is stopped and kept stopped while this package holds its
            // device. The device is recorded FIRST, so the death notice and the reconcile sweep both find it held and
            // leave its driver down; it is given back when the package is uninstalled, ends, or is left down (`holds`).
            // Started again after it died: `LINK` runs in front of it already, without the card, and finds it by name.
            let fronted = usb_host.is_none() && held.is_some_and(|h| h.fronted())
                && self.find(pkg).and_then(|i| self.e[i]).and_then(|e| e.device).is_some_and(|d| d.fronted());
            // The kernel keeps the memory a device was first given, and gives no larger one until the machine restarts: a device may
            // still be writing to the old one. Said here with both sizes, before anything is stopped for it.
            let given = crate::dma_pages_of(holder);
            if !fronted && alive(ctx, holder) && given > 0 && req.dma_pages > given {
                return Err(text(format_args!("it asks for {} KiB of device memory (hw_dma), and `{}` was given {} KiB for that device: ask for no more than that",
                    req.dma_pages * 4, holder, given * 4)));
            }
            if usb_host.is_none() { self.device_of(pkg, held); }
            if !fronted && alive(ctx, holder) {
                let _ = ctx.kill(holder);
                let budget = godspeed::driver::wait::Budget::ms(STAND_DOWN_MS);
                if godspeed::driver::wait::until(ctx, budget, || !alive(ctx, holder)).is_err() {
                    if usb_host.is_none() { self.device_of(pkg, None); } else { self.usb_none(pkg); }
                    return Err(text(format_args!("`{}` drives its device and did not stop within {} ms", holder, STAND_DOWN_MS)));
                }
                ctx.log_fmt(format_args!("supervisor: {} stood down - the installed {} drives its device until it is uninstalled",
                    holder, pkg));
            }
        }
        let mut out = [0u8; 128];
        match ctx.spawn_image(&mut req, &mut out, &peers[..np]) {
            Ok(cap) => {
                // Nobody asked for a capability to it here; clients reach it by name, as every service. A successor's
                // goes back to the caller, which hands it to the running version with the offer. A USB driver's goes to
                // its host, which gives the driver its device over it.
                if let Some((host, gen)) = usb_by_cap {
                    if let Some(i) = self.find(pkg) {
                        if let Some(mut e) = self.e[i] { e.usb_gen = gen; self.e[i] = Some(e); }
                    }
                    give_usb(ctx, pkg, host, gen, cap.map(Into::into));
                }
                let kept = if usb_by_cap.is_some() { None } else if successor { cap } else { if let Some(c) = cap { gs::cap::remove(ctx, c.into()); } None };
                let gave = if !driver { "" }
                    else if usb_by_cap.is_some() { ", its USB device by a capability from its host" }
                    else if usb_host.is_some() { ", its USB device through its host" }
                    else if req.dma_pages > 0 && checked.contract.pci_irq { ", its device with its interrupt and DMA memory" }
                    else if req.dma_pages > 0 { ", its device with DMA memory" }
                    else if checked.contract.pci_irq { ", its device with its interrupt" }
                    else { ", its device" };
                ctx.log_fmt(format_args!("supervisor: installed {} {} started ({} bytes, {} peer(s){}, checked from disk)",
                    pkg, version, checked.size, np, gave));
                if driver && usb_host.is_none() { self.device_of(pkg, held); }
                self.note_tells(pkg, &checked.contract);
                Ok(((utility, app), kept, (can_hand_over, key)))
            }
            Err(e) => {
                // Not started: a device taken over goes back to its built-in driver, which the reconcile sweep restarts.
                if let Some(holder) = stood_down {
                    if usb_host.is_none() { self.device_of(pkg, None); } else { self.usb_none(pkg); }
                    // In front of a package that is not there: ended, so that it is started with the card.
                    if held.is_some_and(|h| h.fronted()) && alive(ctx, LINK) { let _ = ctx.kill(LINK); }
                    ctx.log_fmt(format_args!("supervisor: installed {} did not start - its device goes back to {}", pkg, holder));
                }
                // The kernel gives one answer for every refusal but two, and says which it was in the log. For a device that is on no bus the
                // usual one is that this machine has none, which nobody can look up beforehand: it is said as likely, not as known.
                Err(match (&e, checked.contract.device_kind) {
                    (godspeed_sdk::Error::InvalidArgument, Some((_, name))) => text(format_args!("the kernel did not start it: most likely this machine has no {} (the serial log says why)", name)),
                    _ => text(format_args!("the kernel refused to start it: {:?}", e)),
                })
            }
        }
    }

    /// Stop `pkg` and forget it. False when it was not installed here.
    pub fn stop(&mut self, ctx: &ServiceContext, pkg: &str) -> bool {
        let Some(i) = self.find(pkg) else {
            // Not known here, and a package's all the same: one the last supervisor started, whose list was not read.
            let runs = split(pkg).is_some() && alive(ctx, pkg);
            if runs {
                let _ = ctx.kill(pkg);
                ctx.log_fmt(format_args!("supervisor: {} stopped - it ran, and was not on the list of what is installed", pkg));
            }
            return runs;
        };
        self.give_back(ctx, pkg);
        // Forgotten FIRST, so its death notice finds nothing to restart.
        self.e[i] = None;
        let _ = ctx.kill(pkg);
        ctx.log_fmt(format_args!("supervisor: installed {} stopped and forgotten", pkg));
        true
    }

    /// An installed package died: start it again from the disk, up to [`RESTARTS_MAX`] times - unless it ENDED
    /// ITSELF (`exited`), which is a program that finished, not one that failed, and is not started again.
    pub fn on_death(&mut self, ctx: &ServiceContext, task: &str, how: &dyn core::fmt::Display, exited: bool) {
        let Some(i) = self.find(task) else { return };
        let Some(mut e) = self.e[i] else { return };
        if alive(ctx, task) { return; }
        if exited || e.utility {
            // Finished (it said so), or a utility, which runs for one command and is never kept running.
            ctx.log_fmt(format_args!("supervisor: installed {} ended{} - not restarted", task, how));
            self.give_back(ctx, task);
            return;
        }
        if !e.usb_named.is_empty() && e.usb_named.iter().all(|d| self.host_of(d).is_none()) {
            // Stopped because its device left (`usb_report`), or died after it did: started again when it returns.
            ctx.log_fmt(format_args!("supervisor: installed {} ended{} - not restarted, its USB device is not attached", task, how));
            return;
        }
        if e.restarts >= RESTARTS_MAX {
            ctx.log_fmt(format_args!("supervisor: installed {} died{} - restarted {} times already, left down",
                task, how, RESTARTS_MAX));
            self.give_back(ctx, task);
            return;
        }
        e.restarts += 1;
        self.e[i] = Some(e);
        ctx.log_fmt(format_args!("supervisor: installed {} died{}, restarting ({} of {})", task, how, e.restarts, RESTARTS_MAX));
        let Some((publisher, name)) = split(e.name()) else { return };
        if let Err(why) = self.run(ctx, publisher, name, e.name(), e.version(), None) {
            ctx.log_fmt(format_args!("supervisor: installed {} restart FAILED: {}", task, why.as_str()));
        }
    }

    /// At boot: start every package [`LIST`] names. A missing list is nothing installed.
    pub fn boot(&mut self, ctx: &ServiceContext) {
        self.boot_pending = true;
        self.boot_since = gs::task::uptime_secs(ctx);
        self.try_boot(ctx);
    }

    /// Read the installed list and start what is on it, if it is still owed. An answer from `fs` - the list,
    /// or that there is none - settles it. NO answer does not: `fs` may still be mounting, so it is asked
    /// again on the next pass, said once, for `BOOT_WAIT_SECS` at most, and then given up on out loud.
    pub fn try_boot(&mut self, ctx: &ServiceContext) {
        if !self.boot_pending { return; }
        let waited = gs::task::uptime_secs(ctx) - self.boot_since;
        let mut list = [0u8; LIST_MAX];
        let n = match gs::fs::Fs::new(ctx).read_into(LIST, &mut list) {
            Ok(n) => n,
            Err(gs::Error::NotFound) => { self.boot_pending = false; self.boot_unread = false; return; }
            // `Malformed` only once a read has gone unanswered: it is that read's answer, arriving late and
            // taken as this one's (seen 2026-10-18, the boot right after a reboot) - stale, not a "no".
            Err(e @ (gs::Error::OutcomeUnknown | gs::Error::Unreachable | gs::Error::Busy | gs::Error::Unavailable))
                if waited < BOOT_WAIT_SECS => {
                if !self.boot_said {
                    ctx.log_fmt(format_args!("supervisor: {} - fs has not answered yet ({:?}); installed packages start when it does (waiting {} s at most)",
                        LIST, e, BOOT_WAIT_SECS));
                    self.boot_said = true;
                }
                return;
            }
            Err(gs::Error::Malformed) if self.boot_said && waited < BOOT_WAIT_SECS => return,
            Err(e) => {
                self.boot_pending = false;
                ctx.log_fmt(format_args!("supervisor: {} could not be read ({:?}) after {} s - no installed package started", LIST, e, waited));
                return;
            }
        };
        self.boot_pending = false;
        self.boot_unread = false;
        if self.boot_said {
            ctx.log_fmt(format_args!("supervisor: {} read after {} s - starting the installed packages", LIST, waited));
        }
        self.start_listed(ctx, core::str::from_utf8(&list[..n]).unwrap_or(""), &|_| true);
    }

    /// Start every package of the installed list `text` that `wanted` says, and keep in `left` what waits for one that is not running.
    fn start_listed(&mut self, ctx: &ServiceContext, text: &str, wanted: &dyn Fn(&str) -> bool) {
        // IN DEPENDENCY ORDER (`docs/developer-services-design.md` 16.5): the list's order is the order things were
        // installed, and an upgrade moves a package to the end - after what needs it. So each pass starts every
        // package whose requirements are running, until a pass starts nothing; what is left waits on something
        // that is not running, and says which. Each pass starts at least one or ends the loop, so there are at most
        // as many passes as lines; and a cycle cannot be installed, so nothing is left waiting on one.
        let mut done = [false; BOOT_MAX];
        let entries = || text.lines().filter_map(|l| { let mut it = l.split_whitespace(); Some((it.next()?, it.next()?)) })
            .filter(|(pkg, _)| wanted(pkg)).take(BOOT_MAX);
        // Those that run already first, whatever they require: a new supervisor has to know what is running before it starts a package
        // that may not run beside another (`stranger`).
        for (i, (pkg, version)) in entries().enumerate() {
            if !alive(ctx, pkg) { continue; }
            done[i] = true;
            if let Err(why) = self.take_on(ctx, pkg, version) {
                ctx.log_fmt(format_args!("supervisor: installed {} {} runs, and could not be taken on: {}", pkg, version, why.as_str()));
            }
        }
        loop {
            let mut progressed = false;
            for (i, (pkg, version)) in entries().enumerate() {
                if done[i] { continue; }
                if self.waiting_on(ctx, pkg, version).is_some() { continue; }
                done[i] = true;
                progressed = true;
                if let Err(why) = self.take_on(ctx, pkg, version) {
                    ctx.log_fmt(format_args!("supervisor: installed {} {} NOT started: {}", pkg, version, why.as_str()));
                }
            }
            if !progressed { break; }
        }
        let before = core::mem::replace(&mut self.left, [0; MAX_INSTALLED]);
        for (i, (pkg, version)) in entries().enumerate() {
            if done[i] { continue; }
            let hash = name_hash(pkg);
            if let Some(free) = self.left.iter_mut().find(|h| **h == 0) { *free = hash; }
            if before.contains(&hash) { continue; }
            if let Some(waiting) = self.waiting_on(ctx, pkg, version) {
                ctx.log_fmt(format_args!("supervisor: installed {} {} NOT started: it requires {}, which is not running. It is started if that one starts for its USB device", pkg, version, waiting.as_str()));
            }
        }
    }

    /// The first requirement of `pkg` `version` that is not running, read from its manifest, or `None` when all are -
    /// or when the manifest cannot be read, which `start` then refuses on its own, saying why.
    fn waiting_on(&self, ctx: &ServiceContext, pkg: &str, version: &str) -> Option<Text> {
        let mut path = Text::new();
        let _ = core::fmt::Write::write_fmt(&mut path, format_args!("{}{}/{}/manifest.toml", check::DIR, pkg, version));
        let mut buf = [0u8; check::MANIFEST_MAX];
        let n = gs::fs::Fs::new(ctx).read_into(path.as_str(), &mut buf).ok()?;
        let text_ = core::str::from_utf8(&buf[..n]).ok()?;
        let mut arts = crate::meta::Artifacts::new();
        let m = crate::meta::manifest(text_, &mut arts).ok()?.manifest;
        // One that runs when typed says itself what does not answer.
        if matches!(m.kind, Kind::Utility | Kind::App) { return None; }
        for r in m.requires {
            let mut name = Text::new();
            let _ = core::fmt::Write::write_fmt(&mut name, format_args!("{}", r.name()));
            if !alive(ctx, name.as_str()) { return Some(name); }
        }
        None
    }
}

fn gs_ok() -> u8 { godspeed_sdk::service_context::supcmd::OK }

/// A fresh handover key, 30 bits from the `random` service - or `None` where it has none to give, which fails closed:
/// that start cannot hand over. Never derived from the clock, which an attacker can guess.
fn handover_key(ctx: &ServiceContext) -> Option<u32> {
    let r = u32::from_le_bytes(gs::random::bytes(ctx).ok()?);
    Some((r & godspeed::handover::KEY_MASK).max(1))
}
