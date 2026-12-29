// SPDX-License-Identifier: GPL-2.0-only
//! Capability system - §7.
//!
//! Public API for the rest of the kernel. All cap operations go through here;
//! the internal table and generation logic are private to this module.

pub mod cap;
pub mod delegated;
pub mod generation;
pub mod rights;
pub mod table;

pub use cap::{Capability, CapError, ResourceId};
pub use generation::next_generation;
pub use rights::Rights;
pub use table::{CapTable, mint_cap, mint_cap_at, register_resource, register_resource_at_gen,
                get_resource_generation, mark_dead_resource, revoke_resource, cap_read_rights};

// ---------------------------------------------------------------------------
// Well-known kernel resource IDs.
// ---------------------------------------------------------------------------

/// The kernel log (ring buffer + serial). A task must hold this resource with
/// `Rights::WRITE` to call `SyscallNumber::Log` (syscall 5).
pub const LOG_WRITE_RESOURCE: ResourceId = ResourceId(1);

/// The spawn authority. A task must hold this resource with `Rights::WRITE`
/// to call `SyscallNumber::Spawn` (syscall 7).
pub const SPAWN_RESOURCE: ResourceId = ResourceId(2);

/// The console read authority. A task must hold this resource with `Rights::READ`
/// to call `SyscallNumber::ConsoleRead` (syscall 17).
pub const CONSOLE_READ_RESOURCE: ResourceId = ResourceId(3);

/// The console push authority - inject a byte into the console input ring (§12).
/// Held only by an input-driver service (the USB keyboard driver) with
/// `Rights::WRITE` to call `SyscallNumber::ConsolePush` (syscall 20). Gating
/// this prevents an arbitrary service from forging keystrokes into the shell.
pub const CONSOLE_PUSH_RESOURCE: ResourceId = ResourceId(4);

/// The introspection authority - read another task's or system-wide kernel state
/// via `InspectKernel` (syscall 13, the system-state queries) and `TaskStat`
/// (syscall 16). A task must hold this resource with `Rights::READ`. Self-state
/// queries (own alloc bytes) and the TSC clock remain ungated. Gating prevents an
/// arbitrary service from enumerating every task's name / memory / restart count
/// (§3.1). See `docs/introspection-capability.md`.
pub const INTROSPECT_RESOURCE: ResourceId = ResourceId(5);

/// The service-control authority - kill a service via `Kill` (syscall 8), and so
/// the kill half of restart. A task must hold this resource with `Rights::WRITE`.
/// Held by the shell (the interactive broker) and the test-driver probes (they
/// kill victim services to exercise the kill/revocation machinery), plus the
/// supervisor (§14.4). Gating closes the §3.1 ambient-authority hole: without it,
/// any service could kill any non-trusted-root service. See
/// `docs/service-control-cap.md`.
pub const SERVICE_CONTROL_RESOURCE: ResourceId = ResourceId(6);

/// The resource-mint authority - allocate a **delegated resource** and mint a cap for it
/// via `ResourceMint` (syscall 30, §7.10, P2 file-as-capability). A task must hold this
/// resource with `Rights::WRITE`. Granted only to services that legitimately issue
/// resources whose meaning they define - `fs` (files) in v1 - so delegated minting is
/// explicit authority, never ambient (§3.1). See `docs/persistence.md` §7.4.
pub const RESOURCE_MINT_RESOURCE: ResourceId = ResourceId(7);

/// The reboot authority - hardware-reset the machine via `Reboot` (syscall 18). A reset is a
/// denial-of-service, so it is a privileged action (§3.1): a task must hold this resource with
/// `Rights::WRITE`. Granted only to the legitimate rebooters - the `shell` (its `reboot` command) and
/// the USB drivers `xhci`/`ehci` (the Ctrl+Alt+Del secure-attention reboot) - so no other service can
/// reset the box. Validated by holdings (like `kill`/8 and the introspection reads), since `Reboot`
/// takes no arguments and leaves no slot to pass.
pub const REBOOT_RESOURCE: ResourceId = ResourceId(8);

/// The broad-acquire authority - mint a SEND cap to ANY registered service by name (`AcquireSendCap`,
/// syscall 10), bypassing the default restriction to the caller's contract-declared send-peers. A task
/// must hold this resource with `Rights::WRITE`. Granted only to the operator/test instruments that
/// legitimately reach arbitrary services - the `shell` (chaos flooding, pipe sinks), the `supervisor`
/// (reconcile by name), and test probes. Without it, `AcquireSendCap` is limited to declared peers
/// (recovery, §13/§14.2), so an ordinary service holds no ambient send authority (§3.1).
pub const ACQUIRE_ANY_RESOURCE: ResourceId = ResourceId(9);

// ResourceId 10 was NET_DEVICE_RESOURCE, the authority to move frames through an in-kernel network
// device (syscalls 42-44). No port has had one since the USB-net device moved into `dwc2` and GENET into
// `nic-driver`, and nothing was granted it after 2026-09-13; removed with its syscalls (backlog/fixed/21).
// Not reused.

/// Authority to drive the SoC GPIO pins (the ARM `Gpio` syscall: set a pin's direction, drive it high/low,
/// read its level). Real hardware reach - GPIO pins carry the UART console and the SD card, so toggling the
/// wrong one breaks the machine; granted only to the `shell` (its `gpio` command, the operator interface).
/// A no-op off ARM. Like REBOOT, it is explicit authority, never ambient.
pub const GPIO_DEVICE_RESOURCE: ResourceId = ResourceId(11);

// ResourceId 12 was USB_DISK_RESOURCE, the authority to read and write the in-kernel USB disk
// (syscalls 46-49). The disk is served by the `dwc2` and `xhci` SERVICES over IPC on every port, the
// kernel claimed no device, and nothing held it (audit SEC-37); removed with its syscalls (backlog/fixed/21).
// Not reused.

// ResourceId 13 was SET_CLOCK_RESOURCE, the authority to set the wall clock. Nothing checked it once
// the clock moved to the `time` service (clock slice 3, and since 2026-10-01 `time` fetches the network
// time itself), so it was granted and never spent - dead authority 26.9 says a reviewer must be able to
// see. Removed with its two privilege bits (backlog/fixed/59). 13 is not reused, so an old capability or log
// line naming it can never be read as a different authority.

/// Inject a test interrupt (`FireIrq`, syscall 51). Held ONLY by the control service.
///
/// This exists so `control.rs` can leave the kernel (C1-6). `KILL` and `RESTART` already map onto
/// SERVICE_CONTROL + SPAWN, but injecting an interrupt had no capability at all, so the module could
/// not fully move and the finding could not close. Naming the authority is the honest way to hand it
/// out: a test hook that pokes the interrupt controller IS real authority, and pretending otherwise by
/// leaving it un-named in ring 0 was the weaker position.
///
/// The trade is deliberate and worth stating: the syscall and authority pins GROW by one each so that a
/// 123-line module of developer tooling can leave the kernel entirely. The pins count SURFACES, and a
/// gated syscall is a smaller, more visible surface than an ungated command interpreter.
pub const FIRE_IRQ_RESOURCE: ResourceId = ResourceId(14);

/// Start a task from a CALLER-SUPPLIED IMAGE (`SpawnImage`, syscall 52). Held ONLY by the supervisor.
///
/// Distinct from `SPAWN`, and that distinction is the whole point. `SPAWN` means "start a service the
/// system already knows"; this means "start ARBITRARY BYTES, under a name you choose". They were the
/// same capability until now, so every SPAWN holder - the shell, `chaos`, `control`, every probe -
/// could introduce new code under a real service's name in the window while that service is dead, and
/// clients reacquiring by name (§14.3) would wire themselves to it.
///
/// That widening arrived with step C (`docs/service-ownership.md`): before it, the kernel held every
/// image and a spawner could only ask for one the kernel already had. Once images moved to the
/// supervisor, `SpawnImage` had to accept bytes from userspace - and it was gated by the capability
/// the shell happens to hold for entirely unrelated reasons.
///
/// NOT DELEGATABLE, deliberately: it is absent from `SUPERVISOR_DELEGATABLE`, so the supervisor cannot
/// pass it on even to a service it trusts. A delegatable version would re-open the hole one grant
/// later, and nothing else has a reason for it - the only two callers in the tree are the supervisor's
/// own `spawn_by_image` and `spawn_probe_row`. Everything else asks the supervisor over IPC.
///
/// This does not make a compromised supervisor safe - it is the trusted root and always could do this.
/// It stops the authority leaking to the twelve services that merely wanted to start something.
pub const IMAGE_SPAWN_RESOURCE: ResourceId = ResourceId(15);

/// Authority to read PCI configuration space through the legacy CF8/CFC port pair (step D2).
///
/// Held by ONE service - `hw-enumerator` - and READ-ONLY, permanently. CF8 selects which config
/// register CFC reaches, so CFC WRITE authority is effectively write access across the whole of PCI
/// configuration space: every BAR, every command register, every device. There is no narrower form
/// of it at port granularity, because the target is chosen by data rather than by the interface. So
/// the write side is not granted, and if a future need requires configuration-space mutation a
/// different mechanism must be designed rather than this one widened (docs/service-ownership.md, D2).
///
/// The kernel enforces WHICH PORTS this permits and nothing else. It does not know that 0xCF8 means
/// PCI configuration, how to walk a bus, or what a class code identifies - that is hardware SEMANTICS
/// and it lives in the service (§26.10).
pub const PCI_CFG_RESOURCE: ResourceId = ResourceId(16);

/// Authority to cut and restore the power of the ONE device whose fixed peripheral window the holder
/// was granted (`DevicePower`, syscall 54). Derived from the device grant rather than from a privilege
/// bit: the kernel mints it at spawn for a service it hands such a window to, when the arch layer can
/// power the device behind it (`arch::imp::device_power_control`), and for no one else - a window has
/// exactly one holder. It is the grant made renewable: the kernel already powers the Pi 4's SD domain
/// at boot before it can grant the radio's window, and this lets the holder ask for that again. Why a
/// driver needs it is `docs/wifi.md` 45-46: the CYW43455 returns to its power-on state only when its
/// power is cut, and every host-side reset leaves a chip whose ROM will not boot a new firmware. The
/// kernel learns which pin; the driver decides when (§12.3 amendment 2026-10-01).
pub const DEVICE_POWER_RESOURCE: ResourceId = ResourceId(17);

/// Authority to set the Arm cores' clock to the platform's minimum or maximum rate (`CpuClock`, syscall
/// 55). Held by ONE service, `power`, which the supervisor names in the spawn request - a privilege bit,
/// delegatable, exactly like `PCI_CFG`. The kernel learns two rates, the lowest and the highest the
/// firmware offers, and nothing about WHY: who may ask for speed, for how long, and when to go back to
/// saving power are the service's (26.10). Added because the Pi firmware drops the cores to their
/// minimum a minute after boot when no OS sets a rate, and the WiFi chip's firmware traps when it is
/// loaded that slowly (`docs/wifi.md` 55, `docs/power.md`).
pub const CPU_CLOCK_RESOURCE: ResourceId = ResourceId(18);

/// Authority to turn the machine off (`PowerOff`, syscall 56), now or at the one deadline the kernel holds -
/// or, where the hardware cannot cut its own power, to halt every core so it is safe to switch off. Held by
/// the SHELL, beside `REBOOT`: ending the session is the operator's. A privilege bit, delegatable, named by
/// the supervisor in the spawn request. The kernel learns how each board turns off (`arch::imp::power_off`)
/// and holds the deadline; when, and whether at all, are the holder's (26.10, `docs/shutdown.md`).
pub const POWER_OFF_RESOURCE: ResourceId = ResourceId(19);

/// Authority to ask the supervisor to start, stop or replace an INSTALLED PACKAGE (`supcmd` `INSTALL`,
/// `UNINSTALL`, `HANDOVER`), and nothing else. NO SYSCALL CHECKS IT: the kernel's only part is to mint it at spawn
/// and to stamp, on every message its holder sends, that the sender held it (`Message::sender_packages`), as it
/// stamps SERVICE_CONTROL. The supervisor reads the stamp. Held by `godspeed-pm`, which used to need
/// SERVICE_CONTROL for this and so could also `Kill` any task (backlog/fixed/118, narrowed 2026-12-13). A privilege
/// bit, delegatable. What a package is, and what starting one means, the kernel never learns (26.10).
pub const PACKAGE_CONTROL_RESOURCE: ResourceId = ResourceId(20);

/// Authority to use the one device the holder was granted that is reached through I/O PORTS (`DevicePort`, syscall 59).
/// From the device GRANT and never a privilege bit, as DEVICE_POWER is: a port has no page to map, so this is what a register
/// window is to any other driver. The arch layer names the ports and refuses a command that reaches past the device
/// (`arch/x86_64/device_port.rs`, `docs/ps2-keyboard.md`).
pub const DEVICE_PORT_RESOURCE: ResourceId = ResourceId(21);

pub fn init() {
    table::init_global();
    // Register stable kernel resources (generation 0 forever - §7.5).
    table::register_resource(LOG_WRITE_RESOURCE);
    table::register_resource(FIRE_IRQ_RESOURCE);
    table::register_resource(SPAWN_RESOURCE);
    table::register_resource(CONSOLE_READ_RESOURCE);
    table::register_resource(CONSOLE_PUSH_RESOURCE);
    table::register_resource(INTROSPECT_RESOURCE);
    table::register_resource(SERVICE_CONTROL_RESOURCE);
    table::register_resource(RESOURCE_MINT_RESOURCE);
    table::register_resource(REBOOT_RESOURCE);
    table::register_resource(ACQUIRE_ANY_RESOURCE);
    table::register_resource(GPIO_DEVICE_RESOURCE);
    table::register_resource(IMAGE_SPAWN_RESOURCE);
    table::register_resource(PCI_CFG_RESOURCE);
    // The device grant made renewable (12.3 amendment 2026-10-01). Registered like every other kernel
    // authority, because `mint_cap` refuses - by panic - a resource the table has never heard of, and the
    // first boot without this line proved it at wifi-driver's spawn.
    table::register_resource(DEVICE_POWER_RESOURCE);
    table::register_resource(CPU_CLOCK_RESOURCE);
    table::register_resource(POWER_OFF_RESOURCE);
    table::register_resource(PACKAGE_CONTROL_RESOURCE);
    table::register_resource(DEVICE_PORT_RESOURCE);
    crate::kprintln!("capability: subsystem ready");
}
