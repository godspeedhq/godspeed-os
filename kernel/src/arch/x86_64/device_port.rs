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
use core::sync::atomic::{AtomicU16, AtomicU8, Ordering};
use crate::smp::SpinLock;
use crate::task::{kind, scheduler, PortAnswer};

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

/// The two ports an AMD chipset answers about its own set-up at: a register's number goes in at the first, its value comes out at the second.
const CHIPSET_INDEX: u16 = 0xCD6;
const CHIPSET_VALUE: u16 = 0xCD7;
/// Where the controller of the memory sticks' bus answers, or 0 while it was not looked for. Only `find_stick_bus` writes it.
static STICK_BUS: AtomicU16 = AtomicU16::new(0);
/// The bus controller's registers, from that base: status, control, which byte, whose, what came, and whose turn it is.
const STICK_STATUS: u16 = 0;
const STICK_CONTROL: u16 = 2;
const STICK_BYTE: u16 = 3;
const STICK_ADDRESS: u16 = 4;
const STICK_DATA: u16 = 5;
const STICK_TURN: u16 = 8;
/// In `STICK_TURN`: ask for the turn (and, read back, it is ours), and give it up.
const TURN_OURS: u8 = 0x10;
const TURN_OVER: u8 = 0x20;
/// In `STICK_CONTROL`: the read of one byte, and start.
const READ_ONE_BYTE: u8 = 0x08;
const START: u8 = 0x40;

/// The four places a memory stick can be on its bus. Nothing else on the bus may be spoken to: a write to a stick's description can ruin
/// the stick for good, and other chips are beside them.
const fn stick_address(a: u8) -> bool { a >= 0x50 && a <= 0x53 }

/// Is there a memory sticks' bus this kernel can use? AMD's controller `1022:790b` in the makes that Linux (`i2c-piix4`) reaches through the
/// two ports above, switched on, and set to the first of its four buses, which is the sticks'. Its set-up is read and never changed.
fn find_stick_bus() -> bool {
    const CONTROLLER: u32 = 0x14 << 11; // 00:14.0, as a configuration selector
    if pci::cfg_read_gated(CONTROLLER, 0) != Some(0x790B_1022) { return false; }
    let make = pci::cfg_read_gated(CONTROLLER, 8).unwrap_or(0) as u8;
    if !(0x49..=0x50).contains(&make) { return false; }
    // SAFETY: the number written chooses which register of its set-up the chipset shows, and changes none. This runs for a spawn, on a
    // machine whose chipset was just seen to be the one these two ports belong to, and nothing else in the kernel uses them.
    let [on, base, bus] = [0u8, 1, 2].map(|at| unsafe { outb(CHIPSET_INDEX, at); inb(CHIPSET_VALUE) });
    if on & 0x10 == 0 || base == 0 || bus & 0x18 != 0 { return false; }
    STICK_BUS.store(u16::from(base) << 8, Ordering::Relaxed);
    true
}

/// One access to the memory sticks' bus. A command is 1 to ask for the bus, 2 to give it back, or a stick's address to start the read of the
/// byte written before it. THE READ BIT IS SET HERE and is not the driver's to leave out, so no stick can be written to. The machine's own
/// small controller may use the same bus, so nothing starts before the turn is ours. No wait is made here: the driver looks at the status.
fn memory_sticks(op: u64, val: u8) -> PortAnswer {
    let base = STICK_BUS.load(Ordering::Relaxed);
    if base == 0 { return PortAnswer::Unanswered; }
    if op == 3 && !matches!(val, 1 | 2) && !stick_address(val) { return PortAnswer::Refused; }
    // SAFETY: every port is the bus controller's own, found by `find_stick_bus`. Only the task granted the bus gets here, and what it may
    // start was checked above.
    unsafe {
        let ours = || inb(base + STICK_TURN) & TURN_OURS != 0;
        match (op, val) {
            (0, _) => return PortAnswer::Value(inb(base + STICK_STATUS).into()),
            (1, _) => return PortAnswer::Value(inb(base + STICK_DATA).into()),
            (3, 1) => {
                outb(base + STICK_TURN, inb(base + STICK_TURN) | TURN_OURS);
                if !ours() { return PortAnswer::Unanswered; }
            }
            (3, 2) => outb(base + STICK_TURN, inb(base + STICK_TURN) | TURN_OVER),
            (2, _) if ours() => outb(base + STICK_BYTE, val),
            (3, _) if ours() && inb(base + STICK_STATUS) & 1 == 0 => {
                outb(base + STICK_STATUS, inb(base + STICK_STATUS)); // what the last one left is cleared by writing it back
                outb(base + STICK_ADDRESS, val << 1 | 1);
                outb(base + STICK_CONTROL, READ_ONE_BYTE);
                outb(base + STICK_CONTROL, READ_ONE_BYTE | START);
            }
            _ => return PortAnswer::Unanswered,
        }
    }
    PortAnswer::Value(0)
}

/// The task that was granted a device of `kind` is gone. The memory sticks' bus is given back, or the machine's own controller could never
/// use it again. The others hold nothing.
pub fn release(kind: u32) {
    if kind == kind::MEMORY_STICKS {
        let _turn = STICK_LOCK.lock_irq();
        let _ = memory_sticks(3, 2);
    }
}

/// Held for each whole access to the memory sticks' bus and for its release. A kill marks the task dead, then calls `release`, and does not wait
/// for the core the task is on: without this, an access under way there could take the bus just after it was given back, for a task that is
/// gone. An access now either ended before the release or finds its task dead (`stick_access`). Interrupts are off for the hold, a few port
/// accesses, so the stop that a kill sends cannot leave it held.
static STICK_LOCK: SpinLock<()> = SpinLock::new(());

/// The calling driver's one access to the memory sticks' bus, if it is still alive once the bus is its own to touch.
fn stick_access(op: u64, val: u8) -> PortAnswer {
    let _turn = STICK_LOCK.lock_irq();
    if scheduler::current_task_is_dead() { return PortAnswer::Unanswered; }
    memory_sticks(op, val)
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
    if kind == kind::MEMORY_STICKS { return find_stick_bus(); }
    let Some((_, status, _)) = device(kind) else { return false };
    if kind == kind::KEYBOARD_CONTROLLER && !acpi::has_8042() { return false; }
    // SAFETY: reading the status port changes nothing, whatever is behind it.
    unsafe { inb(status) != 0xFF }
}

/// One access to the device of `kind`. The caller (`handle_device_port`) has checked that the task holds the grant.
pub fn access(kind: u32, op: u64, val: u8) -> PortAnswer {
    if kind == kind::KEY_MEMORY { return key_memory(op, val); }
    if kind == kind::PROCESSOR_TEMPERATURE { return processor_temperature(op); }
    if kind == kind::MEMORY_STICKS { return stick_access(op, val); }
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
    // Four places on the memory sticks' bus, and the addresses that lock or erase a stick (0x30 to 0x37) and the X201's own chip (0x54 up) are not.
    let (mut a, mut n) = (0u16, 0);
    while a <= 0xFF { if stick_address(a as u8) { assert!(a >= 0x50 && a < 0x54); n += 1; } a += 1; }
    assert!(n == 4);
};
