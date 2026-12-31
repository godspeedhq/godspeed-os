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
//!
//! A DEVICE HERE IS ITS FACTS: its two ports, whether it is there, and the commands that stay within it.

use super::{acpi, inb, interrupts, ioapic, outb, pci, rtc};
use core::sync::atomic::{AtomicU8, Ordering};
use crate::task::{kind, PortAnswer};

/// The PC keyboard controller (Intel's 8042, or what behaves as one): data, and status when read or command when written.
const KEYBOARD_DATA: u16 = 0x60;
const KEYBOARD_STATUS: u16 = 0x64;
/// The ISA lines the keyboard controller raises: the keyboard's and the pointer's.
const KEYBOARD_IRQS: [u8; 2] = [1, 12];

/// May this command be sent to the keyboard controller? Each entry reaches no further than the controller and what is
/// plugged into it: read and write its settings (0x20, 0x60), the pointer's port off, on and tested (0xA7, 0xA8, 0xA9),
/// the controller tested (0xAA), the keyboard's port tested, off and on (0xAB, 0xAD, 0xAE), and the next data byte to the
/// pointer (0xD4). Not here, and the reason the list exists: 0xFE and its neighbours pulse the output lines, one of
/// which is the processor's reset, and 0xD1 writes them.
const fn keyboard_command_allowed(cmd: u8) -> bool {
    matches!(cmd, 0x20 | 0x60 | 0xA7 | 0xA8 | 0xA9 | 0xAA | 0xAB | 0xAD | 0xAE | 0xD4)
}

/// A laptop's embedded controller, at the ports the ACPI specification gives for its example and nearly every laptop uses:
/// data, and status when read or command when written.
const EMBEDDED_DATA: u16 = 0x62;
const EMBEDDED_STATUS: u16 = 0x66;

/// May this command be sent to the embedded controller? Only 0x80, which reads one of its registers. The chip runs the fan, the
/// battery's charging and the power button, so 0x81, which writes a register, reaches the machine: it can stop the fan. 0x82 and
/// 0x83 make the chip wait for its caller, and 0x84 takes an event that the firmware may want. `docs/embedded-controller.md`.
const fn embedded_command_allowed(cmd: u8) -> bool {
    cmd == 0x80
}

/// The clock's battery-backed memory, where a ThinkPad's firmware notes some of its own keys. Linux's ThinkPad driver reads these five
/// (its numbers are 14 lower: its helper adds the clock's own registers). Another machine may keep anything here, so they are read on
/// the model they were seen on and nowhere else, and never written.
const fn key_byte(at: u8) -> bool { matches!(at, 0x65 | 0x66 | 0x67 | 0x6C | 0x6E) }
fn keeps_keys() -> bool { matches!(acpi::maker_and_model(), Some((b"LENOVO", b"TP-6Q   "))) }
/// The byte a read is of, or 0 while none was chosen. Only `key_memory` writes it, and only one of the five goes in.
static KEY_BYTE: AtomicU8 = AtomicU8::new(0);

/// One access to those bytes. The clock's two ports hold the time and the machine's settings too, so a driver never names a port: its
/// command is the byte it wants, any but the five is refused, and its read is of that byte. There is no write.
fn key_memory(op: u64, val: u8) -> PortAnswer {
    match op {
        3 if key_byte(val) => { KEY_BYTE.store(val, Ordering::Relaxed); PortAnswer::Value(0) }
        2 | 3 => PortAnswer::Refused,
        1 => match KEY_BYTE.load(Ordering::Relaxed) {
            0 => PortAnswer::Unanswered,
            at => PortAnswer::Value(rtc::memory_byte(at).into()),
        },
        // There is no status. 0 says that the device is granted and here, which is what a driver asks it for first.
        0 => PortAnswer::Value(0),
        _ => PortAnswer::Unanswered,
    }
}

/// The processor's own word for how hot it is: one register, read whole and never written. AMD's processors of 2015 to 2017 answer for it through
/// a pair of the root complex's configuration registers, and the same pair reaches the processor's management controller. So its driver names
/// nothing: there is one read, and no command. It exists where the root complex is the one it was seen on (`docs/processor-temperature.md`).
fn processor_temperature(op: u64) -> PortAnswer {
    match op {
        1 => PortAnswer::Value(pci::reported_temperature()),
        2 | 3 => PortAnswer::Refused,
        // There is no status. 0 says that the device is granted and here.
        0 => PortAnswer::Value(0),
        _ => PortAnswer::Unanswered,
    }
}

/// The device of `kind`: its data port, its status and command port, and the commands that stay within it.
fn device(kind: u32) -> Option<(u16, u16, fn(u8) -> bool)> {
    match kind {
        kind::KEYBOARD_CONTROLLER => Some((KEYBOARD_DATA, KEYBOARD_STATUS, |c| keyboard_command_allowed(c))),
        kind::EMBEDDED_CONTROLLER => Some((EMBEDDED_DATA, EMBEDDED_STATUS, |c| embedded_command_allowed(c))),
        _ => None,
    }
}

/// Is there a device of `kind` reached through ports on this machine? The hardware's word: an absent one's status reads as all
/// ones. For the keyboard controller the firmware's comes first. The embedded controller is described in the firmware's bytecode, which
/// this kernel does not interpret, so there the hardware alone answers.
pub fn present(kind: u32) -> bool {
    if kind == kind::KEY_MEMORY { return keeps_keys(); }
    if kind == kind::PROCESSOR_TEMPERATURE { return pci::reports_temperature(); }
    let Some((_, status, _)) = device(kind) else { return false };
    if kind == kind::KEYBOARD_CONTROLLER && !acpi::has_8042() { return false; }
    // SAFETY: reading the status port changes nothing, whatever is behind it.
    unsafe { inb(status) != 0xFF }
}

/// One access to the device of `kind`. The caller (`handle_device_port`) has checked that the task holds the grant.
pub fn access(kind: u32, op: u64, val: u8) -> PortAnswer {
    if kind == kind::KEY_MEMORY { return key_memory(op, val); }
    if kind == kind::PROCESSOR_TEMPERATURE { return processor_temperature(op); }
    let Some((data, status, allowed)) = device(kind) else { return PortAnswer::Unanswered };
    if op == 3 && !allowed(val) { return PortAnswer::Refused; }
    // SAFETY: the two ports are the device's own. Only the task granted the device gets here, a spawn
    // grants it only where `present` said it exists, and a command that reaches past it was refused above.
    unsafe {
        match op {
            0 => PortAnswer::Value(inb(status).into()),
            1 => PortAnswer::Value(inb(data).into()),
            2 => { outb(data, val); PortAnswer::Value(0) }
            3 => { outb(status, val); PortAnswer::Value(0) }
            _ => PortAnswer::Unanswered,
        }
    }
}

/// Aim the device's interrupt lines at `core_id`, where its driver is being started. Only the keyboard controller has any here: an
/// embedded controller's is the firmware's event line, which nothing routes. Both of the keyboard's share one vector, because the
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
    // And the embedded controller is only read.
    let mut c = 0u16;
    while c <= 0xFF { assert!(embedded_command_allowed(c as u8) == (c == 0x80)); c += 1; }
    // The clock's own registers and the firmware's settings (below 0x40) are never among the key bytes, and there are five.
    let (mut c, mut n) = (0u16, 0);
    while c <= 0xFF { if key_byte(c as u8) { assert!(c >= 0x40 && c < 0x80); n += 1; } c += 1; }
    assert!(n == 5);
};
