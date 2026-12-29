// SPDX-License-Identifier: GPL-2.0-only
//! Devices reached through I/O PORTS rather than registers in memory (`DevicePort`, syscall 59; CLAUDE.md 12.3).
//!
//! A port has no page to map, so a driver cannot be handed one the way it is handed a register window, and only ring 0
//! may touch it. The kernel makes each access for the task that was granted the device.
//!
//! WHAT IT REFUSES, AND WHY. A command that could reach beyond the granted device is refused: the keyboard controller's
//! 0xFE resets the whole machine (`hardware_reset` uses it), and a keyboard driver does not hold the power to reboot. The
//! commands are a list of what is ALLOWED, because a controller may answer to commands nobody wrote down, and an unknown
//! one must count as unsafe. It is a limit on authority and not an opinion about keyboards (26.10). `docs/ps2-keyboard.md`.

use super::{acpi, inb, interrupts, ioapic, outb, pci};
use crate::task::{kind, PortAnswer};

/// The PC keyboard controller (Intel's 8042, or what behaves as one): data, and status when read or command when written.
const KEYBOARD_DATA: u16 = 0x60;
const KEYBOARD_STATUS: u16 = 0x64;
/// The ISA lines it raises: the keyboard's and the pointer's.
const KEYBOARD_IRQS: [u8; 2] = [1, 12];

/// May this command be sent to the keyboard controller? Each entry reaches no further than the controller and what is
/// plugged into it: read and write its settings (0x20, 0x60), the pointer's port off, on and tested (0xA7, 0xA8, 0xA9),
/// the controller tested (0xAA), the keyboard's port tested, off and on (0xAB, 0xAD, 0xAE), and the next data byte to the
/// pointer (0xD4). Not here, and the reason the list exists: 0xFE and its neighbours pulse the output lines, one of
/// which is the processor's reset, and 0xD1 writes them.
const fn keyboard_command_allowed(cmd: u8) -> bool {
    matches!(cmd, 0x20 | 0x60 | 0xA7 | 0xA8 | 0xA9 | 0xAA | 0xAB | 0xAD | 0xAE | 0xD4)
}

/// Is there a device of `kind` reached through ports on this machine? The firmware's word, and then the hardware's: an
/// absent controller's status reads as all ones.
pub fn present(kind: u32) -> bool {
    // SAFETY: reading the status port changes nothing, whatever is behind it.
    kind == kind::KEYBOARD_CONTROLLER && acpi::has_8042() && unsafe { inb(KEYBOARD_STATUS) } != 0xFF
}

/// One access to the device of `kind`. The caller (`handle_device_port`) has checked that the task holds the grant.
pub fn access(kind: u32, op: u64, val: u8) -> PortAnswer {
    if kind != kind::KEYBOARD_CONTROLLER { return PortAnswer::Unanswered; }
    if op == 3 && !keyboard_command_allowed(val) { return PortAnswer::Refused; }
    // SAFETY: the two ports are the keyboard controller's own. Only the task granted the controller gets here, a spawn
    // grants it only where `present` said it exists, and a command that reaches past it was refused above.
    unsafe {
        match op {
            0 => PortAnswer::Value(inb(KEYBOARD_STATUS)),
            1 => PortAnswer::Value(inb(KEYBOARD_DATA)),
            2 => { outb(KEYBOARD_DATA, val); PortAnswer::Value(0) }
            3 => { outb(KEYBOARD_STATUS, val); PortAnswer::Value(0) }
            _ => PortAnswer::Unanswered,
        }
    }
}

/// Aim the device's interrupt lines at `core_id`, where its driver is being started. Both share one vector, because the
/// controller's status says which of the two a byte came from, and a driver is given one interrupt.
///
/// AN EDGE LINE IS LEFT OPEN AND NEVER MASKED, as an MSI is: an edge that comes while an IOAPIC entry is masked is lost, so
/// masking it while the driver works would lose the byte that arrives just then, and the controller raises nothing more
/// until that byte is read. It cannot storm for the same reason, driver or no driver. A level line, where a board has one,
/// is a level route like any other: opened by `route::register`, masked on delivery.
pub fn route(kind: u32, core_id: u32) {
    if kind != kind::KEYBOARD_CONTROLLER { return; }
    let dest = pci::msi_dest_lapic(core_id);
    for irq in KEYBOARD_IRQS {
        let line = acpi::isa_line(irq);
        ioapic::set_line(line.gsi, interrupts::KEYBOARD_VECTOR, dest, line.level, line.level, line.active_low);
        if line.level { ioapic::set_level_route(interrupts::KEYBOARD_VECTOR, line.gsi); }
        crate::kprintln!("keyboard: IRQ {} -> GSI {} ({}) -> vector {:#x} on core {}", irq, line.gsi,
                         if line.level { "level" } else { "edge" }, interrupts::KEYBOARD_VECTOR, core_id);
    }
}

const _: () = {
    // The rule the list is for, held at build time.
    assert!(!keyboard_command_allowed(0xFE) && !keyboard_command_allowed(0xD1));
    let mut c = 0xF0u16;
    while c <= 0xFF { assert!(!keyboard_command_allowed(c as u8)); c += 1; }
};
