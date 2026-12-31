// SPDX-License-Identifier: MIT OR Apache-2.0
//! The supervisor's messages: what its endpoint receives, and the device word its answers carry.
//!
//! **A message format, never a library for writing programs.** Everything here is a constant or a
//! function that fills a byte buffer. Nothing sends, receives, waits or holds a capability: a program
//! that speaks this format still does all of that through `gs` (`gs::call`), and uses this crate only
//! to know what the bytes mean - the way a file format says what is on the disk and not how to read it.
//! It depends on nothing, so it cannot make a syscall, and `scripts/sdk_dependency_check.py` keeps it
//! that way.
//!
//! **Why it is not in the SDK, and not in `gs`.** It lived in the SDK's `service_context` until
//! 2026-12-09, and before that in three services at once (one definition, so a drifted copy cannot
//! send a byte the supervisor reads as a different opcode). It has no syscall in it, so it was never
//! the SDK's, which is what the kernel can do. And it is not the vocabulary a contributor writes
//! against: only a program built into the image can be given the supervisor as a peer (CLAUDE.md
//! 14.1), so `gs`'s compatibility promise would freeze a protocol no package can send. The supervisor
//! may reshape a reply here as an ordinary change inside the tree.
//!
//! Three parts:
//!
//! - [`supcmd`] - a command, its opcodes and reply statuses, and the events the supervisor records.
//! - [`death`] - how the kernel says a task ended, in the death notice the supervisor receives.
//! - [`hwclass`] - the device word: what a spawn request names, what the supervisor's `DEVICES`
//!   answer reports, and `hw-enumerator`'s which-device question. The SDK re-exports all three under
//!   `godspeed_sdk::service_context`, so the spawn request and the supervisor name them as before.

#![deny(unsafe_code)]
#![no_std]


/// Device classes a spawner can name in `SpawnRequest::hw_flags`. The kernel resolves the class to
/// what its own bus scan found - a CLASS rather than an address, because the kernel keeps a permanent
/// physical DMA reservation per device that a respawned driver must get back.
pub mod hwclass {
    /// `hw-enumerator`'s which-device question: `[BY_CLASS, class (3 bytes LE), PREFER_OWN]`, with `vendor u16,
    /// device u16` after it to ask for one chip of the class, answered `[bdf u32, class u32, vendor u16, device u16]`
    /// (the last two 0 when none was asked for). The supervisor asks it to choose a PCI driver's device, which the kernel
    /// then grants by that BDF; `hardware` asks it again to say which device that driver holds. One
    /// definition, so the two cannot disagree. `PREFER_OWN`: the first device of the class that is not
    /// a display's companion function, if there is one (the T630's HDMI audio, `docs/audio.md`).
    ///
    /// One byte more, after the vendor and device (0, 0 for any), asks for a later one, from 0: two drivers of one class
    /// each have a device of their own, the first driver the first. The answer ends with the number it was asked for.
    pub const BY_CLASS:    u8 = 3;
    pub const PREFER_OWN:  u8 = 1;
    pub const NONE:        u32 = 0;
    pub const NIC:         u32 = 2;
    pub const XHCI:        u32 = 3;
    pub const EHCI:        u32 = 4;
    pub const DWC2:        u32 = 5;
    pub const FRAMEBUFFER: u32 = 6;
    /// Not a device: the software-raised test interrupt (§22 IR1). A class, so that the probe which
    /// receives it names a CLASS like any driver and the kernel states the vector.
    pub const TEST_IRQ:    u32 = 7;
    /// An audio jack driven by PWM and fed by the SoC's DMA engine (the Pis, `docs/audio.md`). The kernel
    /// routes the jack's pins and starts the PWM clock as part of the grant, then maps the PWM block and
    /// the DMA engine side by side and grants a DMA arena.
    pub const AUDIO_PWM:   u32 = 8;
    /// A WiFi radio on an SDIO host at a fixed SoC address (the Pi 4's CYW43455 behind the Arasan, the
    /// VisionFive 2 Lite's AIC8800 behind a DesignWare `dw_mmc`). The
    /// kernel grants the host's window - and, where it can, the radio's power control - to the service
    /// whose request names this kind, never to a service because of its name.
    pub const WIFI_SDIO:   u32 = 9;
    /// A PC's keyboard controller, which answers at I/O ports and has no window to map: its grant is the `DevicePort`
    /// syscall and its interrupt (`docs/ps2-keyboard.md`).
    pub const KEYBOARD_CONTROLLER: u32 = 10;
    /// A laptop's embedded controller, the small chip that runs the lid, the battery, the fan and the special keys. At I/O ports too,
    /// with no interrupt, and the kernel lets its driver only read it (`docs/embedded-controller.md`).
    pub const EMBEDDED_CONTROLLER: u32 = 11;
    /// A PC's security chip (a TPM), at registers its specification fixes. Its driver is given that window and nothing else
    /// (`docs/random-numbers.md`).
    pub const SECURITY_CHIP: u32 = 12;
    /// Five bytes of the memory behind a ThinkPad's clock, where its firmware marks some of its own keys. Read only, through `DevicePort`,
    /// and there only on a model the kernel knows to keep them (`docs/embedded-controller.md`).
    pub const KEY_MEMORY: u32 = 13;
    /// How hot the processor says it is: one register, read whole through `DevicePort`, on the AMD processors the kernel knows to have it
    /// (`docs/processor-temperature.md`).
    pub const PROCESSOR_TEMPERATURE: u32 = 14;
    /// What the memory sticks say of themselves, over the slow bus they are on. Read a byte at a time through `DevicePort`, which starts nothing
    /// but the read of one of four sticks (`docs/memory-sticks.md`).
    pub const MEMORY_STICKS: u32 = 15;

    /// Bit 31: the value is a PCI CLASS CODE, not one of the named kinds above.
    pub const PCI:         u32 = 1 << 31;
    /// Bit 28: place this device behind the IOMMU (§6.4).
    pub const PCI_CONFINE: u32 = 1 << 28;
    /// Bit 29: this driver wants an INTERRUPT. The kernel allocates a vector from its MSI pool and
    /// programs the device with it - the caller never names a vector, because routing one is
    /// authority (`task::hw_irqs_for`).
    pub const PCI_IRQ:     u32 = 1 << 29;

    /// Describe a PCI device by what the BUS says it is: the industry-standard 24-bit
    /// (class, subclass, prog-if) triple, plus which BAR holds its registers.
    ///
    /// This is what lets a driver be added with NO KERNEL CHANGE. `0x0C0330` is xHCI on every
    /// machine ever built, so the kernel needs no name for it - it looks the code up in the table
    /// its boot scan already filled. The BAR index is the one extra fact, because devices differ
    /// (xHCI 0, AHCI 5), and an INDEX is not an address, so it is safe to accept from a caller.
    pub const fn pci(class_code: u32, bar_ix: u32, confine: bool) -> u32 {
        PCI | (if confine { PCI_CONFINE } else { 0 }) | ((bar_ix & 0x7) << 24) | (class_code & 0x00FF_FFFF)
    }

    /// BAR index meaning "the first mapped MEMORY BAR" rather than a numbered one.
    ///
    /// Use this when one driver covers devices that put their registers in different BARs - the
    /// e1000 uses BAR0 where the RTL8168 puts I/O ports there and its registers in BAR2. Both are
    /// "the first memory BAR", and neither driver should have to know which it got.
    pub const BAR_AUTO: u32 = 7;

    /// `pci`, for a driver that needs an INTERRUPT as well.
    pub const fn pci_irq(class_code: u32, bar_ix: u32, confine: bool) -> u32 {
        pci(class_code, bar_ix, confine) | PCI_IRQ
    }
}

/// How a task ended, as the kernel says it in the death notice (`name`, NUL, then one of these). The
/// kernel's `task::death` holds the same values; `ask` asserts its copy against these.
pub mod death {
    /// Ended by the `kill` syscall; the name of the task that called it follows.
    pub const KILLED: u8 = b'K';
    /// Ended by a user-mode CPU fault; the kind below and the address (u64 LE) follow.
    pub const FAULT: u8 = b'F';
    /// Ended itself with `exit`; the status it gave (u32 LE) follows.
    pub const EXITED: u8 = b'E';
    /// A fault the port does not classify.
    pub const F_OTHER: u8 = 0;
    /// A load or store its page tables do not allow; the address is the data address.
    pub const F_MEMORY: u8 = 1;
    /// An instruction fetch its page tables do not allow; the address is the fetch address.
    pub const F_INSTRUCTION: u8 = 2;
    /// An instruction the CPU will not run; the address is the instruction's.
    pub const F_ILLEGAL: u8 = 3;
    /// x86's general protection fault; the address is the instruction's.
    pub const F_PROTECTION: u8 = 4;
    /// A misaligned access the CPU refuses.
    pub const F_ALIGNMENT: u8 = 5;
}

/// The supervisor's command channel wire format.
///
/// ONE definition. This lived in three services at once (`supervisor`, `control`, `shell`) - three
/// copies of a protocol, which is the second-truth problem this project rejects everywhere else
/// (26.4, Commandment III). A drifted copy would not fail loudly; it would send a byte the supervisor
/// reads as a different opcode.
///
/// The supervisor's endpoint receives two kinds of message, told apart by the first byte:
///
/// ```text
///   death notice   "pong" 0 how...               <- kernel-generated; a name, [a-z0-9-], then how it
///                                                   ended (`death`, CLAUDE.md 6.2 amendment 2026-10-11)
///   command        0x01 op <core u32 LE> name    <- 0x01 cannot begin a name
///                                    name may be followed by NUL-separated PEER names
/// ```
///
/// Choosing an impossible first byte means a death notice needs nothing to set it apart: it still
/// begins with the name, as it always has (what follows the NUL is `death`'s, added 2026-10-11), so
/// the two are unambiguous without the kernel learning anything about commands.
pub mod supcmd {
    /// The kernel's longest name - a task's, a peer's - which bounds a command. A copy, because this crate
    /// depends on nothing: the SDK asserts at compile time that it equals its own `NAME_MAX`, so a drift stops
    /// the build rather than shortening a command the supervisor would accept.
    pub const NAME_MAX: usize = 128;
    /// The most send peers a spawn names - `kernel::task::MAX_SEND_PEERS`, asserted by the SDK as above.
    pub const MAX_SEND_PEERS: usize = 6;

    /// First byte of a command. Not a legal first byte of a service name.
    pub const MARKER:  u8 = 0x01;
    /// Kill if alive, then spawn.
    pub const RESTART: u8 = b'R';
    /// Spawn a service that is not running.
    pub const SPAWN:   u8 = b'S';
    /// Which devices does the supervisor drive? Read only: `[MARKER, DEVICES]`, answered with
    /// `[OK, count, entries...]` - per entry `b'H'`, the spawn row's device word (u32 LE, `hwclass`),
    /// the service's name (length byte, bytes); or `b'U'`, a USB device it starts a driver for (vid
    /// u16 LE, pid u16 LE, attached 0/1, the reporting host's name, the driver's name, each a length
    /// byte and bytes); or `b'K'`, a device a running installed package drives (what its contract names: a PCI class, or
    /// [`KIND_KEY`] with a kind of `hwclass`, u32 LE; its place on the PCI bus u32 LE, 0 for one on no bus and
    /// `u32::MAX` when it is not known; the package's name); or `b'V'`, a USB device one drives (vid u16 LE, pid u16 LE,
    /// the package's name); or, always last, `b'P'`, a device on a USB host's sockets, whoever drives it (port u16 LE, kind and
    /// state as `godspeed_usb::devlist` has them, vid u16 LE, pid u16 LE, the host's name). The `hardware` utility's DRIVER column (`docs/hardware-design.md`).
    pub const DEVICES: u8 = b'D';
    /// A device KIND in a device key, beside a PCI class, which is 24 bits and never reaches this bit.
    pub const KIND_KEY: u32 = 1 << 24;
    /// Why is this driver's device handled as it is? Read only: `[MARKER, WHY, name...]`, answered
    /// with `[OK, text...]` - the reason the supervisor keeps beside the spawn rows - or `[UNKNOWN]`
    /// for a service with none recorded. `hardware why` (`docs/hardware-design.md` 11).
    pub const WHY:     u8 = b'W';
    /// What has happened to the devices this supervisor drives since it started. Read only:
    /// `[MARKER, EVENTS]`, answered with `[OK, since u32 LE, recorded u32 LE, count, entries...]` - since:
    /// when this supervisor began its record (after its boot spawns), in seconds of uptime; recorded: every
    /// event noted, so `recorded - count`
    /// were overwritten; per entry the uptime second (u32 LE), an `EV_*` code, the USB vid and pid (u16
    /// LE each, 0 for a driver event), and the driver's name (length byte, bytes). `hardware events`.
    pub const EVENTS:  u8 = b'E';
    /// Which services does this supervisor keep running right now? Read only: `[MARKER, MANAGED]`,
    /// answered with `[OK, count, (len, name)*]` - the `MANAGED` services this build carries and wants
    /// now (a USB device's driver only while its device is attached). The question `ask`'s health
    /// answer turns on: a service on this list that is not running is down when it should be up.
    pub const MANAGED: u8 = b'M';
    /// How did this service last end? Read only: `[MARKER, DEATH, name...]`, answered with `[OK, since
    /// u32 LE, deaths u32 LE, secs u32 LE, how, kind, addr u64 LE, by_len, by...]` - since: when this
    /// supervisor began its record; deaths: the notices it has read for this name since then (0 = none,
    /// and the rest is zero); then the newest one: its uptime second, how it ended (`death::KILLED`,
    /// `death::FAULT`), the fault kind and address, and the name of the task that called `kill`. The
    /// kernel says how, in the death notice; the supervisor only keeps the newest per name. `ask`.
    pub const DEATH:   u8 = b'X';
    /// Start an installed package: `[MARKER, INSTALL, "publisher/name version"]`. The supervisor checks the fetched
    /// copy from the disk, grants the send peers its `grant` file names and its contract requests, and starts it
    /// under the task name `publisher/name` (`services/supervisor/src/installed.rs`). Answered `[OK]`, or
    /// `[FAILED, reason...]` - the reason is a sentence.
    pub const INSTALL: u8 = b'I';
    /// Stop an installed package and forget it: `[MARKER, UNINSTALL, "publisher/name"]`. `[OK]`, or `[UNKNOWN]` when
    /// it was not installed.
    pub const UNINSTALL: u8 = b'O';
    /// Which packages has this supervisor started from the disk? Read only: `[MARKER, INSTALLED]`, answered with
    /// `[OK, count, (len, name, state)*]`. `godspeed list installed`. The state is 0 not running, 1 running, 2 a utility or
    /// 3 an app, with `TELLS` added for one that answers `hardware status`.
    pub const INSTALLED: u8 = b'L';
    /// The most packages installed at once, for everything that keeps a list of them: the supervisor, the package manager and the shell.
    /// A laptop has a driver of its own for a dozen parts.
    pub const INSTALLED_MAX: usize = 32;
    /// In an `INSTALLED` state: its contract declares `machine_facts` (`gs::driver::machine`).
    pub const TELLS: u8 = 0x80;
    /// In an `INSTALLED` state: it drives this machine's WiFi card and carries the network over it (`net_frames`), so it answers
    /// `wifi` as the built-in radios do.
    pub const RADIO: u8 = 0x40;
    /// The state itself, without the marks beside it.
    pub const STATE: u8 = 0x3F;
    /// Replace a running installed package with another version WITHOUT STOPPING IT: `[MARKER, HANDOVER, "publisher/name
    /// version"]`. The supervisor checks the new version, starts it beside the running one, and tells the running one to
    /// hand over (`gs::handover`). Where either version cannot - it is not running, or a contract does not declare
    /// `handover` - it stops the old and starts the new, as INSTALL after UNINSTALL would. Answered `[OK, how]`, `how`
    /// `b'H'` handed over live or `b'R'` restarted, or `[FAILED, reason...]`.
    pub const HANDOVER: u8 = b'H';
    /// Restart a BUILT-IN service from an image unpacked on the disk, in place of the one it was built with:
    /// `[MARKER, REPLACE, name...]` (CLAUDE.md 14.1, backlog/fixed/149). A development image only; any other answers
    /// `[UNKNOWN]`. The supervisor reads and checks the whole image before it stops the running service. Answered
    /// `[OK]`, or `[FAILED, reason...]`, and after a failure the service is as it was.
    pub const REPLACE: u8 = b'P';
    /// Put a replaced built-in back on the image's own: `[MARKER, BUILTIN, name...]`. `[OK]`, `[FAILED, reason...]`,
    /// or `[UNKNOWN]` when it was not replaced.
    pub const BUILTIN: u8 = b'B';
    /// Which built-ins run from an image on the disk? Read only: `[MARKER, REPLACED]`, answered with
    /// `[OK, count, (len, name)*]`, or `[UNKNOWN]` on an image that cannot replace any.
    pub const REPLACED: u8 = b'Q';
    /// Switch one USB device off or on: `[MARKER, SWITCH, host, on 0/1, port u16 LE, vid u16 LE, pid u16 LE]`, host, port and IDs
    /// as `DEVICES` gave them. For a sender that holds `service_control`. `[OK]`: its host was told, and `DEVICES` shows
    /// when it is done; or `[FAILED, reason...]`. `hardware <device> off`.
    pub const SWITCH: u8 = b'T';
    /// A device's driver died and was restarted.
    pub const EV_RESTARTED: u8 = 1;
    /// A device's driver died and its restart failed.
    pub const EV_RESTART_FAILED: u8 = 2;
    /// A USB device was reported attached and its driver started.
    pub const EV_ATTACHED: u8 = 3;
    /// A USB device was reported gone and its driver stopped.
    pub const EV_DETACHED: u8 = 4;
    /// A device's driver was found dead by the sweep - its death notice never arrived - and restarted.
    pub const EV_SWEPT: u8 = 5;
    /// A USB device was reported attached and its driver could not be started.
    pub const EV_START_FAILED: u8 = 6;

    /// `nic-driver`'s mode (`gs::program::mode`), which says what the packages among its peers are to it: the first of them drives
    /// the network card. No package is named without one of these.
    pub const LINK_CARD: u32 = 1;
    /// ...and one of them, after the card's where there is one, drives the WiFi card.
    pub const LINK_RADIO: u32 = 2;

    /// Reply status, one byte, so a caller can log the truth rather than assume success.
    pub const OK:      u8 = 0;
    pub const FAILED:  u8 = 1;
    pub const UNKNOWN: u8 = 2;

    /// Longest command payload: opcode + core + a name and its peers, each at most `NAME_MAX` bytes.
    pub const MAX: usize = 6 + (MAX_SEND_PEERS + 1) * (NAME_MAX + 1);

    /// Build `MARKER op <core> name[\0peer]*` into `buf`, returning its length.
    pub fn encode(buf: &mut [u8; MAX], op: u8, core: u32, name: &str, peers: &[&str]) -> Option<usize> {
        if name.is_empty() { return None; }
        buf[0] = MARKER;
        buf[1] = op;
        buf[2..6].copy_from_slice(&core.to_le_bytes());
        let mut n = 6usize;
        let put = |b: &[u8], buf: &mut [u8; MAX], n: &mut usize| -> bool {
            if *n + b.len() > MAX { return false; }
            buf[*n..*n + b.len()].copy_from_slice(b);
            *n += b.len();
            true
        };
        if !put(name.as_bytes(), buf, &mut n) { return None; }
        for p in peers {
            if !put(&[0u8], buf, &mut n) || !put(p.as_bytes(), buf, &mut n) { return None; }
        }
        Some(n)
    }
}
