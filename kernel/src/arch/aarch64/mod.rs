// SPDX-License-Identifier: GPL-2.0-only
//! AArch64 arch layer - the Raspberry Pi 4 (BCM2711) port, complete and hardware-verified
//! (`docs/aarch64.md`).
//!
//! Every item here mirrors the `arch::imp` surface `arch/x86_64/` exposes. It began as a stub scaffold
//! for the demarcation test - a clean compile with only this file written proved no neutral file named
//! anything x86-specific - and the real bodies (GIC, MMU, EL0/EL1, PL011, generic timer, SMP via the
//! firmware spin table) were filled in behind the `pi4` feature. Without `pi4` (the QEMU `virt`
//! variant) the board modules are left out and their seam members answer with stubs.

#![allow(unused_variables, dead_code)]

use core::sync::atomic::{AtomicU32, AtomicBool, Ordering};

#[cfg(feature = "pi4")]
pub mod context;
#[cfg(feature = "pi4")]
pub mod ctxdemo;
#[cfg(feature = "pi4")]
pub mod exceptions;
#[cfg(feature = "pi4")]
pub mod gic;
#[cfg(feature = "pi4")]
pub mod mailbox;
#[cfg(feature = "pi4")]
pub mod memmap;
#[cfg(feature = "pi4")]
pub mod mmu;
#[cfg(feature = "pi4")]
pub mod ptables;
#[cfg(all(feature = "pi4", feature = "pi4-sched-demo"))]
pub mod sched_demo;
#[cfg(feature = "pi4")]
pub mod sched_supervisor;
#[cfg(all(feature = "pi4", feature = "pi4-sched-demo"))]
pub mod sched_user;
#[cfg(feature = "pi4")]
pub mod timer;
#[cfg(feature = "pi4")]
pub mod uart_rx;
#[cfg(feature = "pi4")]
pub mod genet;
#[cfg(feature = "pi4")]
pub mod pcie;
// Every address in this module is a BCM2711 fact - the peripheral base, the two SD controller
// offsets, the GPIO block - and it reaches the machine through `uaccess` and `mailbox`, both of which
// are pi4-gated themselves. It was declared unconditionally, so on the QEMU `virt` variant it failed to
// compile against two modules that are not there: an ungated module whose every dependency is gated
// only ever looks correct on the board it was written for.
#[cfg(feature = "pi4")]
pub mod sdio;
// Always compiled, even when SMP is off: `_start` branches secondaries here, and a `naked_asm!` symbol
// reference cannot be conditional. With the feature off nothing ever sets `AP_TABLES_READY`, so a
// secondary that reaches it simply parks in `wfe` - exactly the behaviour it had before, and reached by
// one code path rather than two.
#[cfg(feature = "pi4")]
pub mod smp_boot;
#[cfg(feature = "pi4")]
pub mod video;
#[cfg(feature = "pi4")]
pub mod uaccess;
#[cfg(feature = "pi4")]
pub mod usermode;

/// The exception level the firmware handed this kernel over at.
///
/// Recorded for the PSCI decision, which no longer exists: nothing reads `booted_at_el3` today, because
/// SMP releases the secondaries through the firmware spin table and never issues an `smc`.
/// `smp_boot.rs` records why: handed EL3 (QEMU) there is no handler behind an `smc`, and handed EL2
/// (the stock Pi 4 armstub) there is none either, and an unanswered `smc` hangs the machine.
#[cfg(feature = "pi4")]
static mut ENTRY_EL: u64 = 1;

/// Was this kernel handed control at EL3? Then it owns EL3, and there is no PSCI to call.
#[cfg(feature = "pi4")]
pub fn booted_at_el3() -> bool {
    // SAFETY: written once during single-threaded boot, read-only afterwards.
    unsafe { ENTRY_EL >= 3 }
}

/// Map a neutral IPI vector onto the GIC's 4-bit SGI id space.
///
/// The neutral layer names its IPIs with x86 vector numbers (0xF0 and 0xF2). An SGI id is four bits, so
/// writing a vector straight into that field truncates 0xF0 to 0 - a different interrupt, delivered
/// silently. The mapping is explicit for that reason.
#[cfg(feature = "pi4")]
pub fn vector_to_sgi(vector: u8) -> u32 {
    match vector {
        crate::smp::ipi::vectors::SCHEDULER_TICK => gic::SGI_TICK,
        _ => gic::SGI_WAKE,
    }
}

/// Framebuffer geometry, obtained before the MMU and consumed after the jump to the high half.
///
/// A static rather than a local because the jump abandons the low stack along with every local on it -
/// the same reason `memmap::current_map` exists.
#[cfg(feature = "pi4")]
static mut FB_INFO: Option<video::FbInfo> = None;

/// The xHCI controller found behind the PCIe root complex, if any. `None` means no USB this boot -
/// serial still works, so it is a degradation, not a failure.
#[cfg(feature = "pi4")]
static mut PCIE_XHCI: Option<pcie::Device> = None;

/// Reload value for the periodic tick, in generic-timer counter ticks. The timer is one-shot, so the
/// IRQ handler re-arms with this every time. Published here because the handler runs in an interrupt
/// context and must not recompute it.
#[cfg(feature = "pi4")]
pub static TIMER_INTERVAL: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

// ============================ Boot bring-up ============================
//
// Two boards share this file, selected by the `pi4` cargo feature:
//
// - **QEMU `virt`** (default): the arch-boundary demarcation target. PL011 at 0x0900_0000, image
//   loaded at 0x4008_0000, entry at EL1.
// - **Raspberry Pi 4 Model B** (`--features pi4`): BCM2711. Peripherals at 0xFE00_0000 (low-peripheral
//   mode), so PL011 is at 0xFE20_1000. The VideoCore firmware loads a flat `kernel8.img` at 0x80000 -
//   note 0x80000, not the 32-bit port's 0x8000 - and enters at **EL2**.

/// PL011 base for the selected board.
#[cfg(not(feature = "pi4"))]
const PL011_BASE: usize = 0x0900_0000; // QEMU `virt`
#[cfg(feature = "pi4")]
const PL011_BASE: usize = 0xFE20_1000; // BCM2711 (peripheral base 0xFE00_0000 + 0x20_1000)

/// Offset added to every peripheral address, so the same MMIO code works on both sides of the move to
/// the high half.
///
/// Before the kernel relocates, peripherals are reached at their physical addresses through the low
/// identity map, and this is `0`. Afterwards `TTBR0` belongs to a task and the low map is gone, so the
/// only route to a device register is the kernel's high direct map - and this becomes `KERNEL_VA_BASE`.
///
/// **This is what made the low map look load-bearing when it was not.** Retiring `TTBR0` immediately
/// killed the boot, and the cause was not the kernel's code or stack (both already high) but
/// `put_str` writing to the UART at `0xFE20_1000`. The machine went silent at exactly the instruction
/// that would have reported the problem, which is the least informative failure available.
#[cfg(feature = "pi4")]
static MMIO_OFF: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// A peripheral register's address, wherever the kernel currently reaches peripherals from.
#[cfg(feature = "pi4")]
#[inline]
fn mmio(phys: usize) -> usize {
    phys + MMIO_OFF.load(core::sync::atomic::Ordering::Relaxed)
}

/// Switch every peripheral access to the high half. Called once, right after the kernel relocates and
/// before the low map is retired.
#[cfg(feature = "pi4")]
fn mmio_go_high() {
    MMIO_OFF.store(
        mmu::KERNEL_VA_BASE as usize,
        core::sync::atomic::Ordering::Relaxed,
    );
}

#[cfg(not(feature = "pi4"))]
#[inline]
fn mmio(phys: usize) -> usize { phys }

const PL011_DR: *mut u8 = PL011_BASE as *mut u8;
/// Flag register (+0x18). Bit 5 = TXFF (transmit FIFO full), bit 3 = BUSY.
const PL011_FR: *const u32 = (PL011_BASE + 0x18) as *const u32;
const PL011_FR_TXFF: u32 = 1 << 5;
/// Receive FIFO empty. Bit 4 of the flag register.
#[cfg(feature = "pi4")]
const PL011_FR_RXFE: u32 = 1 << 4;
/// Error clear register (+0x04). Any write clears the sticky receive-error status.
#[cfg(feature = "pi4")]
const PL011_ECR: *mut u32 = (PL011_BASE + 0x04) as *mut u32;
#[cfg(feature = "pi4")]
const PL011_FR_BUSY: u32 = 1 << 3;
#[cfg(feature = "pi4")]
const PL011_LCRH: *mut u32 = (PL011_BASE + 0x2C) as *mut u32;
#[cfg(feature = "pi4")]
const PL011_CR: *mut u32 = (PL011_BASE + 0x30) as *mut u32;
#[cfg(feature = "pi4")]
const PL011_LCRH_8N1: u32 = (3 << 5) | (1 << 4); // WLEN=8, FIFOs enabled
#[cfg(feature = "pi4")]
const PL011_CR_ON: u32 = (1 << 0) | (1 << 8) | (1 << 9); // UARTEN | TXE | RXE

// BCM2711 GPIO. Peripheral base + 0x20_0000.
#[cfg(feature = "pi4")]
const GPIO_BASE: usize = 0xFE20_0000;
#[cfg(feature = "pi4")]
const GPFSEL1: *mut u32 = (GPIO_BASE + 0x04) as *mut u32; // function select, GPIO10-19
/// BCM2711 pull-up/down control. **This is not the BCM2835 mechanism.** The older SoC used a
/// GPPUD + GPPUDCLK strobe sequence; BCM2711 replaced it with direct 2-bits-per-pin registers
/// (00 = none, 01 = pull-up, 10 = pull-down). REG0 covers GPIO0-15, so GPIO14 is bits [29:28] and
/// GPIO15 is bits [31:30]. Porting the Pi 2's pull code verbatim would silently do nothing here.
#[cfg(feature = "pi4")]
const GPIO_PUP_PDN_CNTRL_REG0: *mut u32 = (GPIO_BASE + 0xE4) as *mut u32;

/// Mux GPIO14/15 to the PL011 and give the RX pin a pull-up.
///
/// The pull-up is not optional garnish: an undriven UART input floats, and a floating pin beside a
/// switching TX line frames noise into well-formed bytes with no error flags. That cost real time on
/// the Pi 2 (see `docs/arm32-status.md`), where a faulty RX line filled the shared input ring and
/// starved the keyboard. Set it here rather than rediscover it.
#[cfg(feature = "pi4")]
fn gpio_init_uart() {
    // SAFETY: BCM2711 GPIO registers, identity-mapped MMIO with the MMU off. Read-modify-write of
    // GPFSEL1 touches only GPIO14/15's function fields; the pull register is written whole with only
    // those two pins' fields changed.
    unsafe {
        let gpfsel1 = mmio(GPFSEL1 as usize) as *mut u32;
        let mut sel = gpfsel1.read_volatile();
        sel &= !((0b111 << 12) | (0b111 << 15)); // clear GPIO14, GPIO15 function fields
        sel |= (0b100 << 12) | (0b100 << 15);    // ALT0 = TXD0 / RXD0
        gpfsel1.write_volatile(sel);

        let pud_reg = mmio(GPIO_PUP_PDN_CNTRL_REG0 as usize) as *mut u32;
        let mut pud = pud_reg.read_volatile();
        pud &= !(0b11 << 28); // GPIO14 (TX): no pull - we drive it
        pud &= !(0b11 << 30);
        pud |= 0b01 << 30;    // GPIO15 (RX): pull-up, so an absent peer reads as idle, not noise
        pud_reg.write_volatile(pud);
    }
}

/// Bring the PL011 up for output, **preserving whatever baud divisors the firmware programmed**.
///
/// Do not assume the firmware did this - that lesson is already recorded for the 32-bit port, where an
/// uninitialised PL011 silently swallows every write. `enable_uart=1` in `config.txt` is what makes the
/// firmware configure it, and if that is missing (or the console was handed to Bluetooth instead of
/// GPIO14/15) the UART is off and `TXFF` never clears.
///
/// IBRD/FBRD are deliberately NOT touched: the reference clock differs between firmware versions and
/// boards, so recomputing the divisors is how you turn a working console into garbage.
#[cfg(feature = "pi4")]
fn pl011_init() {
    gpio_init_uart();
    // SAFETY: BCM2711 UART0 registers, identity-mapped MMIO, single-threaded boot. Writes in the order
    // the PL011 spec requires (disable, drain, set line control, enable).
    unsafe {
        let cr = mmio(PL011_CR as usize) as *mut u32;
        let fr = mmio(PL011_FR as usize) as *const u32;
        cr.write_volatile(0);
        // Bounded: a present-but-wedged UART must not hang the boot on BUSY (invariant 12).
        let mut t = 0u32;
        while fr.read_volatile() & PL011_FR_BUSY != 0 {
            t += 1;
            if t > 1_000_000 { break; }
        }
        (mmio(PL011_LCRH as usize) as *mut u32).write_volatile(PL011_LCRH_8N1);
        cr.write_volatile(PL011_CR_ON);
    }
}

/// ELF entry point - `qemu-system-aarch64 -M virt -kernel` jumps here (EL1/EL2). Park the secondary
/// cores (WFE loop), set the boot stack, zero BSS, then call the Rust boot. `.text.boot` so the linker
/// script places it first at the load address. First milestone: prove the toolchain + boot + UART.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.boot"]
pub unsafe extern "C" fn _start() -> ! {
    core::arch::naked_asm!(
        // --- Save the boot handoff BEFORE touching x0 ----------------------------------------
        // The firmware branches here with the **device tree pointer in x0** (the Linux AArch64 boot
        // protocol, which the Pi's stock firmware follows). The very next instruction clobbers x0, so
        // it is stashed in a callee-saved register first and stored once `.bss` is zeroed - storing it
        // before then would be overwritten by the zeroing loop.
        //
        // The DTB matters because it is the AUTHORITATIVE memory map on this board. The mailbox's
        // legacy GET-ARM-MEMORY tag returns a 32-bit size and, on firmware configured the usual way,
        // describes only the low portion of a >1 GiB board. Keeping the pointer costs one register and
        // leaves the door open; throwing it away would mean re-deriving the map from something worse.
        //
        // x19 survives the `eret` below - exception return does not alter general-purpose registers.
        "mov  x19, x0",
        // Capture the exception level we were HANDED OVER AT, before any of the drops below change it.
        // It is the only way to know afterwards whether EL3 firmware still exists - and therefore
        // whether a PSCI `smc` has anything to answer it. x20 survives `eret` like x19.
        "mrs  x20, CurrentEL",
        "lsr  x20, x20, #2",
        // --- Drop to EL2 if we entered at EL3 -------------------------------------------------
        // QEMU's `raspi4b` implements EL3 and starts there; the real board's armstub has already been
        // through EL3 and hands over at EL2. Nothing below is written for EL3 - the EL1 registers are
        // writable there but govern nothing, so a kernel that stayed at EL3 would enable an MMU that
        // does not translate it, and the first high-half access would fault with every register looking
        // correct. That is exactly what it did: `MMU ON` printed, and the high-half selftest died.
        //
        // So drop to EL2 and rejoin the path the hardware takes. This is dead code on a real Pi, and it
        // is worth its ten instructions anyway: without it the port can only ever be tested on hardware,
        // and a port that cannot be run under emulation cannot be run under chaos.
        "mrs  x0, CurrentEL",
        "lsr  x0, x0, #2",
        "cmp  x0, #3",
        "b.ne 5f",                           // not EL3: nothing to do here
        "mov  x0, #0x531",                   // SCR_EL3: NS | RW(EL2 is AArch64) | HCE | IRQ | RES1
        "movk x0, #0, lsl #16",
        "msr  scr_el3, x0",
        "msr  cptr_el3, xzr",                // do not trap FP/SIMD from lower ELs at EL3
        "mov  x0, #0x3c9",                   // SPSR_EL3: D|A|I|F masked, M[3:0] = 0b1001 (EL2h)
        "msr  spsr_el3, x0",
        "adr  x0, 5f",
        "msr  elr_el3, x0",
        "eret",
        "5:",
        // --- Drop to EL1 if we are at EL2 -----------------------------------------------------
        // QEMU `virt -kernel` enters at EL1, but the Pi 4's armstub hands the primary core over at
        // **EL2** (and the EL3 drop just above lands here too). At EL2 the EL1 system registers below
        // are writable but do not govern us, and FP/SIMD is gated by CPTR_EL2 rather than CPACR_EL1 -
        // so Rust's NEON memcpy would trap even though CPACR_EL1 says otherwise. Rather than
        // special-case the whole file by exception level, drop to EL1 and let everything after this
        // assume EL1.
        //
        // CurrentEL is re-read rather than assumed: we may have arrived here from either level.
        "mrs  x0, CurrentEL",
        "lsr  x0, x0, #2",
        "cmp  x0, #2",
        "b.ne 4f",                           // already EL1 (QEMU): skip the drop
        "mov  x0, #(1 << 31)",               // HCR_EL2.RW = 1: EL1 is AArch64, not AArch32
        "msr  hcr_el2, x0",
        "mrs  x0, cnthctl_el2",              // let EL1 read the physical counter/timer without trapping
        "orr  x0, x0, #3",                   //   EL1PCTEN | EL1PCEN
        "msr  cnthctl_el2, x0",
        "msr  cntvoff_el2, xzr",             // no virtual-time offset
        "mov  x0, #0x0800",                  // SCTLR_EL1: MMU off, caches off, res1 bits set
        "movk x0, #0x30d0, lsl #16",
        "msr  sctlr_el1, x0",
        "mov  x0, #0x3c5",                   // SPSR_EL2: D|A|I|F masked, M[3:0] = 0b0101 (EL1h)
        "msr  spsr_el2, x0",
        "adr  x0, 4f",                       // return to the next instruction, but at EL1
        "msr  elr_el2, x0",
        "eret",
        "4:",
        // --- From here on we are at EL1 on either board --------------------------------------
        "mov  x0, #(3 << 20)",               // CPACR_EL1.FPEN = 0b11: DON'T trap FP/SIMD at EL1.
        "msr  cpacr_el1, x0",                //   (Rust emits NEON for memcpy/byte-copy; default EL1
        "isb",                               //    traps it -> ESR 0x07 undefined-instruction fault.)
        "mrs  x1, mpidr_el1",                // only the primary core continues into the kernel boot
        "and  x1, x1, #0xff",
        // A secondary goes to the SAME entry the firmware release path uses, rather than parking here.
        // Environments differ on which of the two happens - firmware parks its cores and we release
        // them; QEMU delivers every core to this label - and a secondary that parked here would simply
        // never be reachable by the release. Converging both on one entry means one path gets tested.
        "cbnz x1, 6f",
        "adrp x1, __stack_top",              // sp = __stack_top
        "add  x1, x1, :lo12:__stack_top",
        "and  x1, x1, #0xfffffffffffffff0",   // SP must be 16-byte aligned (EL1 SP-align check)
        "mov  sp, x1",
        "adrp x1, __bss_start",              // zero [__bss_start, __bss_end)
        "add  x1, x1, :lo12:__bss_start",
        "adrp x2, __bss_end",
        "add  x2, x2, :lo12:__bss_end",
        "1:",
        "cmp  x1, x2",
        "b.hs 3f",
        "str  xzr, [x1], #8",
        "b    1b",
        "3:",
        "mov  x0, x19",                      // hand the DTB pointer to Rust as the first argument
        "mov  x1, x20",                      // and the exception level we were handed over at
        "bl   {main}",                       // -> aarch64_boot_main (never returns)
        "2:",
        "wfe",
        "b    2b",
        "6:",
        "b    {ap}",
        main = sym aarch64_boot_main,
        ap = sym crate::arch::aarch64::smp_boot::ap_entry_sym,
    )
}

/// Rust side of boot, and the ENTRY POINT FOR THIS PORT - it does not call `kernel_main`.
///
/// This comment described a milestone-1 stub that printed one line and halted, and said the function
/// would one day "finally call the neutral `kernel_main`". Neither half is true: the function is the
/// full boot (MMU, EL1 exceptions, GIC, generic timer, SMP through the firmware spin table) and `kernel_main` has exactly one
/// call site in the tree, in `arch/x86_64`. The statement four hundred lines below - "this port does
/// not reach `kernel_main`, so the call is here rather than there" - is the accurate one.
///
/// Why it matters beyond tidiness: anything added to the neutral boot path runs on x86-64 ALONE and
/// silently, because no other port passes through it.
extern "C" fn aarch64_boot_main(dtb: u64, entry_el: u64) -> ! {
    // SAFETY: single-threaded boot; written once here before anything reads it.
    unsafe { ENTRY_EL = entry_el };
    // Report the exception level we ended up in, not just that we printed something. On the Pi 4 the
    // armstub hands the primary core over at EL2 and `_start` drops to EL1; on QEMU `virt` we arrive at
    // EL1 already. Either way this must say EL1 - if it says EL2 the drop silently did not happen, and
    // the next thing to touch FP/SIMD would fault for a reason that has nothing to do with the code
    // that faulted.
    // Bring the UART up before trying to use it. On QEMU `virt` the UART needs no init; on the Pi the
    // firmware may or may not have configured it, and assuming is how you get silence with no clue.
    #[cfg(feature = "pi4")]
    pl011_init();

    let el: u64;
    // SAFETY: reading CurrentEL is a side-effect-free system-register read valid at any EL.
    unsafe { core::arch::asm!("mrs {}, CurrentEL", out(reg) el, options(nomem, nostack)) };
    let el = (el >> 2) & 0x3;

    put_str(b"\r\nGodspeedOS aarch64: PL011 alive at EL");
    put_byte(b'0' + el as u8);
    put_str(if cfg!(feature = "pi4") {
        b" (Raspberry Pi 4 / BCM2711, PL011 @ 0xFE201000)\r\n" as &[u8]
    } else {
        b" (QEMU virt, PL011 @ 0x09000000)\r\n" as &[u8]
    });
    if el != 1 {
        put_str(b"aarch64: WARN not at EL1 - the EL2 drop did not happen; FP/SIMD will trap\r\n");
    }

    // Ask the firmware about the machine BEFORE the MMU and caches come on. The GPU reads the request
    // buffer straight out of RAM, so a cacheable buffer would need explicit maintenance; asking now
    // makes that a non-question. See `mailbox` for the full reasoning.
    #[cfg(feature = "pi4")]
    let boot_map = {
        // Stamp the counter baseline first, so "seconds since boot" counts from as close to boot as the
        // counter can be read rather than from whenever the timer is later armed. Without it the
        // baseline stays 0 and elapsed time becomes the RAW counter, which QEMU seeds at a large value -
        // an uptime of several decades on the emulator and a plausible one on hardware, which is the
        // worse pairing of the two.
        timer::record_boot_baseline();

        let info = mailbox::query();
        mailbox::report(&info);

        // The device tree is the authoritative map; the mailbox tag is the fallback. Both are read
        // here, with caches off, and the result is kept for the allocator.
        put_str(b"aarch64: device tree pointer (x0 at entry) = ");
        put_hex(dtb);
        put_str(b"\r\n");
        let (map, source) = memmap::build(dtb, &info);
        memmap::report(map, source);

        // Ask the GPU for a framebuffer in the SAME caches-off window, and for the same reason: it
        // reads the request straight out of RAM. The console cannot start until the kernel is in the
        // high half, so the geometry is kept and used after the jump.
        // SAFETY: single-threaded boot; this static is written once here and read once after the jump.
        unsafe { FB_INFO = video::init() };

        map
    };

    // Turn translation on. The map is identity, so the PC, the stack and the UART all keep the
    // addresses they already had - which is the only reason the line after this can print.
    #[cfg(feature = "pi4")]
    {
        put_str(b"aarch64: enabling MMU (4 KiB granule, 39-bit VA, 2 MiB blocks over the low 4 GiB)\r\n");
        let ttbr = mmu::enable();
        // Read SCTLR_EL1.M back rather than assume the write took. Without this we would still be
        // printing with the MMU off, and the first fault later would be blamed on whatever touched
        // memory next rather than on translation never having been enabled.
        if mmu::is_enabled() {
            put_str(b"aarch64: MMU ON, TTBR0_EL1=");
            put_hex(ttbr);
            put_str(b" - this line is running translated\r\n");
        } else {
            put_str(b"aarch64: WARN MMU did NOT enable - SCTLR_EL1.M still clear\r\n");
        }
    }

    // Prove the high half translates while BOTH maps are live - the only window in which "these two
    // addresses are the same memory" can be checked at all.
    #[cfg(feature = "pi4")]
    match mmu::selftest_high_half() {
        Some((phys, high)) => {
            put_str(b"aarch64: TTBR1 high half LIVE - phys ");
            put_hex(phys);
            put_str(b" reads/writes as ");
            put_hex(high);
            put_str(b"\n");
        }
        None => put_str(b"aarch64: WARN high half did NOT translate - check TG1/EPD1/TTBR1_EL1\n"),
    }

    // --- Move the kernel into the high half --------------------------------------------------
    // Done here, while BOTH halves translate, and never later: from this point the kernel executes
    // from TTBR1 and TTBR0 belongs to whatever task is running. Everything past this line lives in
    // `boot_high`, because the jump abandons this stack along with every local on it.
    #[cfg(feature = "pi4")]
    // SAFETY: `mmu::enable` installed both TTBR0 (identity) and TTBR1 (high); `boot_high` is a
    // no-mangle extern "C" fn that never returns.
    unsafe { mmu::jump_high(boot_high) };

    put_str(b"aarch64: neutral kernel linked; arch/aarch64 stubs pending real bodies. halting.\r\n");
    loop {
        // SAFETY: WFI is always valid; wait for an interrupt that never comes (halt).
        unsafe { core::arch::asm!("wfi"); }
    }
}

/// Transmit one byte, waiting for FIFO space with a **bounded** spin.
///
/// Every hardware wait in this kernel is bounded (invariant 12): a dead or absent UART must never hang
/// the boot. On a board where the firmware left the UART off, the FIFO never drains - dropping the byte
/// and continuing is right, because the alternative is a machine that appears bricked with no output at
/// all to say why.
pub(crate) fn put_byte(b: u8) {
    let mut spins = 0u32;
    // SAFETY: PL011_FR/PL011_DR are the flag and data registers of the board's UART, identity-mapped
    // MMIO. The MMU is off at this point, so these are physical addresses.
    unsafe {
        while (mmio(PL011_FR as usize) as *const u32).read_volatile() & PL011_FR_TXFF != 0 {
            spins += 1;
            if spins > 1_000_000 { return; } // drop the byte rather than hang forever
        }
        (mmio(PL011_DR as usize) as *mut u8).write_volatile(b);
    }
}

/// Where the kernel reaches a physical address: the high direct map.
///
/// Since the kernel moved to `TTBR1`, a physical address is not a pointer - `TTBR0` belongs to a task.
#[cfg(feature = "pi4")]
#[inline]
fn hhdm(pa: u64) -> u64 { mmu::KERNEL_VA_BASE + pa }

/// Prove the neutral frame allocator actually works on this board, rather than merely returning.
///
/// A count printed by `memory::init` shows the map was parsed; it does not show that a returned frame
/// is real, distinct, writable, or reusable. Each of those is checked:
///
/// 1. **Distinct and aligned** - a batch of frames, no repeats, all 4 KiB aligned and inside RAM the
///    map called usable. A double-hand-out is the failure that corrupts everything downstream.
/// 2. **Backed by real memory** - each frame is written with a value derived from its own address and
///    read back. Identity-mapped, so the physical address IS the pointer. This catches a map that
///    describes RAM the board does not have, which is exactly what a mis-parsed device tree produces.
/// 3. **Reusable** - free them all, and the free count must return to where it started. A leak here
///    would be invisible until the machine ran out much later.
#[cfg(feature = "pi4")]
fn allocator_selftest() {
    use crate::memory::allocator::{alloc_frame, free_frame, free_frame_count};

    const N: usize = 64;
    let before = free_frame_count();
    let mut frames = [0u64; N];
    let mut got = 0usize;

    while got < N {
        match alloc_frame() {
            Some(f) => {
                frames[got] = f.phys_addr().0;
                got += 1;
            }
            None => break,
        }
    }

    let mut bad_align = 0;
    let mut dupes = 0;
    let mut bad_readback = 0;

    for i in 0..got {
        let pa = frames[i];
        if pa & 0xFFF != 0 {
            bad_align += 1;
        }
        if frames[..i].contains(&pa) {
            dupes += 1;
        }
    }

    // Write EVERY frame first, then verify every frame - deliberately two passes rather than
    // write-then-read each in turn. A single pass cannot detect ALIASING: two distinct physical
    // addresses backed by the same RAM would each read back correctly the instant after being
    // written. Separating the passes means an alias overwrites the earlier frame's value and the
    // verify catches it. That matters here specifically, because a memory map claiming RAM the board
    // does not have usually shows up as address wrap or aliasing on real silicon, not as a fault.
    // The value is derived from the frame's own address so no two frames expect the same bytes.
    for i in 0..got {
        // SAFETY: `frames[i]` is a frame the allocator just handed us, reached through the kernel's
        // direct map (a physical address is not a pointer now that TTBR0 belongs to tasks). Nothing
        // else holds these frames.
        unsafe { (hhdm(frames[i]) as *mut u64).write_volatile(frames[i] ^ 0x5A5A_A5A5_DEAD_C0DE) };
    }
    for i in 0..got {
        // SAFETY: as above - the frame is still owned by this function until it is freed below.
        let got_val = unsafe { (hhdm(frames[i]) as *const u64).read_volatile() };
        if got_val != frames[i] ^ 0x5A5A_A5A5_DEAD_C0DE {
            bad_readback += 1;
        }
    }

    for i in 0..got {
        // SAFETY: each frame came from `alloc_frame` above and is freed exactly once.
        unsafe { free_frame(crate::memory::frame::Frame::from_phys(crate::memory::frame::PhysAddr(frames[i]))) };
    }

    let after = free_frame_count();
    let ok = got == N && bad_align == 0 && dupes == 0 && bad_readback == 0 && after == before;

    if ok {
        crate::kprintln!(
            "aarch64: frame allocator OK - {} frames distinct, aligned, read-back verified, all returned ({} free)",
            got, after
        );
    } else {
        crate::kprintln!(
            "aarch64: WARN allocator selftest FAILED - got {}/{}, {} misaligned, {} duplicate, {} bad read-back, free {} -> {}",
            got, N, bad_align, dupes, bad_readback, before, after
        );
    }
}

/// Prove a per-task address space works, including the `TTBR0_EL1` swap that had no exercise until now.
///
/// The checks, in the order they would fail:
///
/// 1. **A private space is built** from the kernel L1, with its own L2 copies.
/// 2. **A page maps at a VA the task owns outright** - above the low 4 GiB the kernel identity-maps,
///    so the walk allocates a fresh L2 and L3 rather than colliding with a kernel block. See `ptables`
///    for why a VA *below* 4 GiB cannot be used yet: it would shadow the kernel's identity mapping.
/// 3. **The switch actually takes**: install the new TTBR0, and read back a value written through the
///    new mapping. This is the first time `switch_context`'s TTBR0 install is exercised.
/// 4. **The kernel survived the switch** - it is still executing, printing, and its own data reads
///    back correctly under the task's table.
/// 5. **Switching back and reclaiming** returns every table frame, checked against the free count.
#[cfg(feature = "pi4")]
fn page_table_selftest() {
    use crate::memory::allocator::{alloc_frame, free_frame, free_frame_count};

    // ABOVE the kernel's identity map (which covers the low 4 GiB), so this address space genuinely
    // owns the address: no kernel block to collide with, no shadowing. Choosing a VA below 4 GiB is
    // what surfaced the TTBR1 finding recorded in `ptables` - a task page there would displace the
    // kernel's identity mapping of the same physical range.
    const TEST_VA: u64 = 0x1_0000_0000;
    const MAGIC: u64 = 0xC0FF_EE00_1234_5678;

    let before = free_frame_count();

    // A kernel-owned frame, written before the switch and read back through its IDENTITY address while
    // the task's table is installed. That is the real question about a copied kernel map: does kernel
    // memory stay reachable under a task's address space? If the L2 copies were wrong this read comes
    // back garbage, or the machine dies before printing at all.
    let canary_frame = match alloc_frame() {
        Some(f) => f,
        None => { crate::kprintln!("aarch64: WARN page-table selftest could not allocate"); return; }
    };
    let canary_pa = canary_frame.phys_addr().0;
    // SAFETY: a frame the allocator just handed us, reached through the kernel's direct map.
    unsafe { (hhdm(canary_pa) as *mut u64).write_volatile(MAGIC ^ 0xFFFF) };

    let mut pt = match page_tables::PageTable::new() {
        Ok(p) => p,
        Err(_) => { crate::kprintln!("aarch64: WARN page-table selftest could not build a space"); return; }
    };

    let data = match alloc_frame() {
        Some(f) => f,
        None => { crate::kprintln!("aarch64: WARN page-table selftest could not allocate"); return; }
    };
    let data_pa = data.phys_addr().0;
    // SAFETY: ours, reached through the direct map.
    unsafe { (hhdm(data_pa) as *mut u64).write_volatile(MAGIC) };

    let test_flags = page_tables::PageFlags::PRESENT
        | page_tables::PageFlags::WRITABLE
        | page_tables::PageFlags::NO_EXEC;
    if pt
        .map(
            page_tables::VirtAddr(TEST_VA),
            crate::memory::frame::PhysAddr(data_pa),
            test_flags,
        )
        .is_err()
    {
        crate::kprintln!("aarch64: WARN page-table selftest map failed");
        return;
    }

    let new_ttbr = pt.cr3_value();
    let old_ttbr: u64;
    // SAFETY: reading TTBR0_EL1 is side-effect free.
    unsafe { core::arch::asm!("mrs {}, ttbr0_el1", out(reg) old_ttbr, options(nomem, nostack)) };

    // --- the switch itself -------------------------------------------------------------------
    // SAFETY: `new_ttbr` maps the kernel (copied from the boot L1), so the instruction stream, the
    // stack and the UART all stay translated across the change. The invalidate is required: writing
    // TTBR0 flushes nothing on AArch64 (SEC-26).
    unsafe {
        core::arch::asm!(
            "msr ttbr0_el1, {t}", "isb", "dsb ish", "tlbi vmalle1", "dsb ish", "isb",
            t = in(reg) new_ttbr, options(nostack),
        );
    }

    // Read through the NEW mapping, and re-read the canary through the split block.
    // SAFETY: TEST_VA is mapped by the table now installed; the canary is read through the kernel's
    // high direct map, which every address space shares because it lives in TTBR1.
    let through_va = unsafe { (TEST_VA as *const u64).read_volatile() };
    let canary_back = unsafe { (hhdm(canary_pa) as *const u64).read_volatile() };

    // --- back to the kernel space ------------------------------------------------------------
    // SAFETY: `old_ttbr` is the boot L1 that was live a moment ago.
    unsafe {
        core::arch::asm!(
            "msr ttbr0_el1, {t}", "isb", "dsb ish", "tlbi vmalle1", "dsb ish", "isb",
            t = in(reg) old_ttbr, options(nostack),
        );
    }

    let mapped_ok = through_va == MAGIC;
    let canary_ok = canary_back == (MAGIC ^ 0xFFFF);

    // Exercise RECLAIM as well, because it is the path that fails silently: a reclaim that frees
    // nothing leaks every page of every task that ever dies, and shows up only as the machine slowly
    // running out of memory with nothing to point at. Map a few extra pages, hand the whole space to
    // `reclaim_user_frames`, and check both the count it reports and the frames it actually returned.
    let mut extra = 0usize;
    for i in 1..4u64 {
        if let Some(f) = alloc_frame() {
            if pt.map(page_tables::VirtAddr(TEST_VA + i * 0x1000), f.phys_addr(), test_flags).is_ok() {
                extra += 1;
            }
        }
    }
    let before_reclaim = free_frame_count();
    // SAFETY: nothing is executing under this space - TTBR0 was switched back above - so freeing the
    // pages it maps cannot pull memory out from under a live task.
    let reclaimed = unsafe { page_tables::reclaim_user_frames(pt.cr3_value()) };
    let reclaim_ok = reclaimed == extra + 1 && free_frame_count() == before_reclaim + reclaimed;

    // The data frame went back via reclaim, so `unmap` must now report it as already gone.
    let unmapped = pt.unmap(page_tables::VirtAddr(TEST_VA)).is_err();
    drop(pt);
    // `data` was returned by reclaim, so only the canary is still ours to free.
    // SAFETY: `canary_frame` came from the allocator and is freed exactly once.
    unsafe { free_frame(canary_frame) };
    let _ = data;

    let after = free_frame_count();
    if mapped_ok && canary_ok && unmapped && reclaim_ok && after == before {
        crate::kprintln!(
            "aarch64: per-task page table OK - own space built, TTBR0 swapped and read through, \
             kernel reachable under it, {} pages reclaimed, all frames returned ({} free)",
            reclaimed, after
        );
    } else {
        crate::kprintln!(
            "aarch64: WARN page-table selftest FAILED - mapped={} canary={} unmapped={} reclaim={} ({} of {}) frames {} -> {}",
            mapped_ok, canary_ok, unmapped, reclaim_ok, reclaimed, extra + 1, before, after
        );
    }
}


/// The boot, continued from the high half.
///
/// Split from `aarch64_boot_main` because [`mmu::jump_high`] relocates `SP` as well as `PC`: every
/// frame pointer and return address on the old stack names a low address, so the jump cannot return and
/// the remaining work has to live in a function it branches to instead. Nothing here differs in kind
/// from what ran before - only the addresses it runs at.
#[cfg(feature = "pi4")]
#[no_mangle]
extern "C" fn boot_high() -> ! {
    if mmu::running_high() {
        put_str(b"aarch64: kernel RUNNING FROM THE HIGH HALF (TTBR1), PC above ");
        put_hex(mmu::KERNEL_VA_BASE);
        put_str(b"\r\n");
    } else {
        put_str(b"aarch64: WARN jump_high did not take - PC is still low\r\n");
    }

    // Report SP, not just PC. The jump relocates BOTH, and the stack is the half that fails silently:
    // a PC that did not move stops the machine instantly, whereas an SP that did not move keeps
    // working perfectly until the low map is retired and then dies somewhere unrelated. That is not
    // hypothetical - it is exactly what happened here, and this line is what settled it.
    {
        let sp: u64;
        // SAFETY: reading SP is side-effect free.
        unsafe { core::arch::asm!("mov {}, sp", out(reg) sp, options(nomem, nostack)) };
        if sp >= mmu::KERNEL_VA_BASE {
            put_str(b"aarch64: stack relocated too, SP = ");
            put_hex(sp);
            put_str(b"\r\n");
        } else {
            put_str(b"aarch64: WARN SP is STILL LOW after the jump - it will die when TTBR0 is dropped\r\n");
        }
    }

    // Peripherals move first. The kernel's code and stack are already high, but a device register is
    // still named by its physical address, and the UART is the one thing that must keep working across
    // this step or the next failure reports nothing at all.
    mmio_go_high();

    // Retire the low identity map IMMEDIATELY, not eventually. Everything below then runs with TTBR0
    // empty, so any surviving reliance on "a physical address is a pointer" faults HERE, in a boot that
    // is still printing, rather than surviving until the first real task installs its own address space
    // and turns it into a mystery.
    // SAFETY: we are executing from the high half (checked just above), so nothing the kernel needs is
    // reached through TTBR0 any more.
    unsafe { mmu::drop_low_map() };
    put_str(b"aarch64: low identity map RETIRED - TTBR0_EL1 is free for a task\r\n");

    // Now that the kernel addresses memory through the high half, the framebuffer can be handed to the
    // shared console as a slice. Before the jump its only name was a physical address.
    // SAFETY: single-threaded boot; `FB_INFO` was written before the jump and is read exactly once here.
    if let Some(fb) = unsafe { FB_INFO } {
        // First make the kernel's own map of it Normal non-cacheable, the type the `console` service
        // maps it with - one physical page, one memory type (backlog/fixed/80 K21). Still single-core here.
        let len = (fb.pitch as u64) * (fb.height as u64);
        if mmu::remap_high_nc(fb.base, len) {
            put_str(b"aarch64: framebuffer remapped Normal non-cacheable in the direct map\r\n");
        }
        video::start_console(fb);
    }

    // Which image, which machine (see `crate::banner`). OUTSIDE the framebuffer check on purpose: a
    // headless Pi is exactly the case whose log is read over the serial cable. This port does not
    // reach `kernel_main`, so the call is here rather than there.
    crate::banner();

    // Vectors AFTER the MMU, because VBAR_EL1 holds a virtual address and installing it before
    // translation is live would point at an address that is about to mean something else. From here on
    // a fault reports itself instead of wandering off into whatever sits at the reset vector.
    #[cfg(feature = "pi4")]
    {
        let vbar = exceptions::init();
        if exceptions::installed() == vbar {
            put_str(b"aarch64: exception vectors installed, VBAR_EL1=");
            put_hex(vbar);
            put_str(b"\r\n");
        } else {
            put_str(b"aarch64: WARN VBAR_EL1 did not take the write\r\n");
        }
        // The deliberate `brk #0` that proved this table lived here. It has served its purpose - the
        // vectors reported it correctly on hardware (ESR EC 0b111100, vector 4) - and it is removed
        // rather than left behind, because it halts the boot and everything past this point needs to
        // run. The synchronous path it exercised is unchanged.
    }

    // --- The neutral frame allocator ---------------------------------------------------------
    //
    // The first arch-neutral kernel code to run on this board. Everything above is `arch/aarch64/`;
    // `crate::memory` is the same code the x86 build has used since v1, reached through the same
    // `BootInfo` the seam defines. If it runs here unmodified, the demarcation claim holds on a
    // second ISA in the place it is easiest to get wrong.
    //
    // AFTER the MMU (the bitmaps are written through the identity map, and a cacheable write of
    // 128 KiB with caches off would be needlessly slow) and AFTER the vectors, so a fault in the
    // allocator reports itself instead of wandering.
    #[cfg(feature = "pi4")]
    let boot_info = {
        let bi = memmap::boot_info(memmap::current_map());
        crate::memory::init(&bi);
        allocator_selftest();

        // Kernel-stack guard pages. RIGHT HERE and nowhere else: after `memory::init` so the page
        // tables are live, and before the secondaries are released and before the first kstack is
        // handed out - so this core owns the only TLB that can hold these translations, and every
        // stack ever allocated already carries its guard.
        //
        // The neutral `main.rs` calls this at the equivalent point on x86; the Pi 4 boot path does not
        // go through there, so without this line the whole mechanism was inert on this arch - 224
        // stacks packed end to end with nothing between them, where an overflow silently corrupts the
        // neighbouring task's stack instead of faulting. That is the exact bug guard pages exist to
        // turn into a loud one.
        crate::task::install_kstack_guards();

        // What `mmu::enable` made of the kernel's W^X, now that a line can be printed (backlog/90 D21).
        mmu::report_wx();
        // `kernel-wx-test`: write one byte of the kernel's own code back to itself, so W^X is shown to
        // refuse it - a permission fault, reported - where the old map took it in silence (backlog/90 D21).
        #[cfg(feature = "kernel-wx-test")]
        {
            crate::kprintln!("kernel-wx-test: writing to the kernel's own text");
            let at = mmu::report_wx as *const () as *mut u8;
            // SAFETY: test builds only. The byte written is the byte read, so the image is unchanged if
            // the store is allowed; with W^X it faults, which is the point.
            unsafe { at.write_volatile(at.read_volatile()) };
            crate::kprintln!("kernel-wx-test: the write to text was ALLOWED");
        }

        // The neutral subsystems, in the order the x86 boot brings them up. Done HERE rather than only
        // in the scheduler demo, because a real syscall reaches `current_task_lookup_cap`, which indexes
        // per-core state - and reaching that before it exists is how the user-copy seam went silent
        // earlier today.
        // Release the other cores FIRST: `percpu_init` sizes its per-core arenas from `ap_count()`, so
        // it has to run after they have checked in. They park immediately afterwards and do not enter a
        // scheduler until `release_secondaries` says the arenas exist.
        //
        // Sized for EVERY secondary released, not for those that checked in within the second. They were
        // the same number only when all three were on time: `release_secondaries` lets every parked core
        // go by hardware id, so a core that checked in late - or one numbered past a late one - ran on
        // arenas sized without it, indexing past their end (backlog/90 D17). A slot for a core that never
        // arrives costs a little memory and nothing else, since placement and the watchdog ask by READY id.
        #[cfg(feature = "pi4-smp")]
        {
            let _up = smp_boot::start_secondaries();
            AP_COUNT.store(smp_boot::SECONDARIES as u32, core::sync::atomic::Ordering::Release);
        }

        crate::smp::percpu_init(&bi);
        crate::task::scheduler::init_arenas(crate::smp::percpu::num_cores());
        crate::capability::init();
        // 6.4 asks that whether DMA can be confined be SAID at boot. This board has no IOMMU (no SMMU is
        // wired up on any Pi), so `iommu::confine_device` refuses every request; said once, in the shape
        // x86 and riscv64 use, so nobody reading the log believes a DMA driver is confined (backlog/90 D21,
        // SEC-34).
        crate::kprintln!("iommu: none on this board (no SMMU) - a driver given a DMA arena is not confined, and drivers stay in TCB (CLAUDE.md 6.4)");

        // Tell the neutral SMP layer this core exists. Easy to omit, because almost nothing notices:
        // most placement paths fall back with `.max(1)` and land on core 0 regardless. The one that
        // does notice is the STRICT contracted-placement rule (§9.2), which refuses an explicitly
        // requested core that is not ready - correctly, and with `PlacementInvalid`, which reads like a
        // spec decision rather than a missing init call. Marked here rather than in `smp::init`, which
        // this port does not run: it starts its secondaries itself (`smp_boot`, the firmware spin table).
        // The boot core registers its own mapping too. `mark_ready` alone is not enough: the lookup
        // matches on the lapic-id TABLE, not on the ready flag, and core 0 only resolved correctly
        // because an unregistered core falls back to 0 - the right answer for exactly one core.
        crate::smp::core::set_core_lapic_id(0, 0);
        crate::smp::core::mark_ready(0);

        // The arenas exist and core 0 is registered: the parked secondaries may now enter the scheduler.
        #[cfg(feature = "pi4-smp")]
        {
            smp_boot::release_secondaries();
            smp_boot::report_cores_up();
        }

        // The PCIe root complex, and the xHCI controller the USB-A ports hang off. After the frame
        // allocator, because the inbound DMA window is sized from the memory map; before the scheduler,
        // because a keyboard that appears after the shell has already decided the input path is up is
        // a keyboard nobody is reading. `None` is not fatal - the machine still has serial.
        //
        // The window is sized from the TOP of the memory map, not the sum of the usable regions: it
        // has to cover the highest address a bus master may be handed, and a map with a hole in it
        // (which the Pi 4's is - the GPU carve sits between the two banks) sums to less than that.
        let ram_top = bi.memory_map.iter().map(|r| r.base + r.len).max().unwrap_or(0);
        // The on-board ethernet controller. Identified here, next to the other device probes, and
        // inside the same window: an absent controller answers with an abort, not a value.
        // WHICH SD HOST CONTROLLER IS THE WIFI RADIO BEHIND - a census, not a driver.
        //
        // `docs/wifi.md` section 4 rests its whole phase-1 estimate on the CYW43455 sitting behind the
        // older Arasan block (the one `services/block-driver/src/sdhci.rs` already drives) with the SD
        // card on the other controller. That was recorded as needing a device-tree read; it does not.
        // The machine can be asked, and asking is both safer and more honest than believing a
        // specification.
        //
        // READS AND PRINTS. Its answer (`sdio::radio_present`) is what gates the `WIFI_SDIO` window in
        // `map_fixed_device` and the DEVICE_POWER mint - which this said it left untouched until the boot
        // log named the window (corrected 2026-10-08), because that table's comment records what getting it wrong costs: a
        // service handed a range whose first read aborts dies on that read, forever.
        //
        // Inside the probe window on purpose - one of the two addresses is this author's recollection
        // rather than an in-repo fact, and it is labelled as such in the log.
        #[cfg(feature = "pi4")]
        sdio::census();
        // The random-number generator, probed like every other device a model of this board may lack:
        // query 19 reaches it from ANY service with no capability, so an absent block must answer
        // "unavailable" rather than abort the kernel (see `rng_probe`).
        #[cfg(feature = "pi4")]
        rng_probe();
        // The audio jack's PWM block, the same way: QEMU's `raspi4b` models none, and a driver granted
        // a block that aborts on its first write dies and is respawned forever (found that way,
        // 2026-10-03). Probed here, so `pwm-audio` is granted the jack only where it answers.
        #[cfg(feature = "pi4")]
        pwm_probe();
        if genet::probe().is_some() {
            // The controller answered, and that is the LAST thing this kernel does about ethernet.
            // Commandment I: an ethernet driver is not the kernel's business (§4.4). The kernel
            // establishes that the controller is there and says so; the `nic-driver` SERVICE does
            // everything else, through the register window and DMA arena the spawn path grants it.
            //
            // There is no build-time choice here any more. The kernel driver USED to be the default
            // and the service was reached with a `--genet-userspace` flag, which meant the shipping
            // machine ran the constitutional violation and the compliant path was the opt-in. A
            // second path also has to be kept working to be worth having, and this one was not being
            // exercised. The driver is deleted, so this is the only path and cannot rot.
            //
            // `GENET_PRESENT`, which `soc_nic` reads, is what gates the DMA arena (`HwClass::needs_dma`
            // through `found()`), and it is set HERE
            // rather than after a bring-up that no longer happens. Its meaning is "a NIC this port
            // can drive was found", which a probed-and-present GENET satisfies.
            GENET_PRESENT.store(true, core::sync::atomic::Ordering::Release);
            // Route GENET's interrupt to userspace. Registered LEVEL-triggered, which is what makes
            // `route::deliver` mask it before handing it over: GENET holds its line until the driver
            // clears `INTRL2_0`, and that register is in MMIO only the driver maps.
            //
            // Safe even if the driver never unmasks - it would take exactly one interrupt and then
            // stay masked, leaving the service on its existing poll. The failure mode of this half
            // alone is "no interrupts", never a storm.
            ioapic::register_route(exceptions::GENET_VECTOR, exceptions::GENET_SPI, true);
            gic::enable(exceptions::GENET_SPI);
            put_str(b"genet: controller present - left to the nic-driver SERVICE (Commandment I)\r\n");
        }

        // The whole USB bring-up runs inside the probe window, not just the PCIe half. A read that does
        // not reach the controller completes with a poison value rather than faulting, but the WRITES
        // that go with it can be refused - and that refusal arrives later, as an asynchronous SError
        // that detonates at the next entry to EL0 and blames a userspace task. That is what happened on
        // the second hardware iteration: xhci reported "reads are not reaching the controller" and
        // returned cleanly, and the machine died 190 ms later in the EL0 selftest.
        exceptions::begin_probe();
        // SAFETY: single-threaded boot; written once here, read by the USB driver afterwards.
        unsafe { PCIE_XHCI = pcie::init(ram_top) };
        // SAFETY: read-once of the static just written, still single-threaded.
        if let Some(dev) = unsafe { PCIE_XHCI } {
            // NOTHING TO RECORD HERE ANY MORE. This stored the VL805's BAR0, BDF and a
            // "found" flag into three per-class statics; `pcie::init` has already put the same
            // device in the generic table, and `pci::xhci()` is a lookup in that table (D3d). The
            // statics were a second copy of a fact one line of enumeration already held.

            // The kernel does not drive USB. There is no longer a build in which it does.
            {
                // Commandment I: a USB stack is not the kernel's business (§4.4). The kernel does
                // exactly two things about USB - it establishes that the controller is there and
                // reachable, and it says so - and the `xhci` SERVICE does the rest through the BAR
                // window and DMA arena the spawn path grants it.
                let _ = &dev;
                put_str(b"xhci: controller present - left to the xhci SERVICE \
                          (kernel drives no USB, Commandment I)\r\n");
                put_str(b"xhci: the service drives HID and mass storage; block-driver reaches the disk through it\r\n");
            }
        }
        let aborts = exceptions::end_probe();
        if aborts > 0 {
            crate::kprintln!(
                "usb: {} device access(es) were REFUSED by the interconnect during bring-up", aborts);
        }

        page_table_selftest();
        bi
    };

    // --- The neutral scheduler, preempting spinning tasks ------------------------------------
    // Placed after the GIC + timer come up (below) via a second gate: the demo needs a live tick, and
    // it never returns, so it must be the last thing the boot does.

    // --- GIC-400 + generic timer -------------------------------------------------------------
    #[cfg(feature = "pi4")]
    {
        gic::init();
        let freq = timer::frequency();
        put_str(b"aarch64: generic timer CNTFRQ_EL0=");
        put_dec(freq);
        put_str(b" Hz (read from the register, never assumed)\r\n");

        const TICK_HZ: u64 = 100; // 10 ms, matching §9.1's quantum
        let interval = timer::start(TICK_HZ);
        TIMER_INTERVAL.store(interval, Ordering::Relaxed);
        put_str(b"aarch64: tick armed at 100 Hz (reload ");
        put_dec(interval);
        put_str(b" counter ticks), PPI 30 enabled at the GIC\r\n");

        // Nothing is delivered until PSTATE.I is cleared, however well the GIC is programmed.
        timer::unmask_irqs();

        // Wait for the tick to prove itself, BOUNDED - a timer that never fires must report that
        // rather than hang the boot looking busy (invariant 12).
        let mut spins: u64 = 0;
        while exceptions::TICKS.load(Ordering::Relaxed) < 10 && spins < 500_000_000 {
            spins += 1;
            core::hint::spin_loop();
        }
        let ticks = exceptions::TICKS.load(Ordering::Relaxed);
        if ticks >= 10 {
            put_str(b"aarch64: timer IRQs DELIVERING - ");
            put_dec(ticks);
            put_str(b" ticks taken through the GIC and the IRQ vector\r\n");
        } else {
            put_str(b"aarch64: WARN no timer IRQ after a bounded wait (ticks=");
            put_dec(ticks);
            put_str(b") - GIC or CNTP configuration is wrong\r\n");
        }
    }

    // --- Context switch ----------------------------------------------------------------------
    // Proven on its own before anything is built on it: a wrong offset or a dropped callee-saved
    // register does not fault, it resumes a task holding someone else's value and the damage surfaces
    // somewhere unrelated later.
    #[cfg(feature = "pi4")]
    {
        if ctxdemo::run() {
            put_str(b"aarch64: context switch OK - callee-saved integer AND d8-d15 state preserved\r\n");
        } else {
            put_str(b"aarch64: WARN context switch LOST register state - see the CORRUPT lines above\r\n");
        }
        put_str(b"aarch64: ticks since boot = ");
        put_dec(exceptions::TICKS.load(Ordering::Relaxed));
        put_str(b" (the timer kept running throughout)\r\n");
    }

    // --- EL0 + the svc syscall path ------------------------------------------------------------
    //
    // RETIRED BY THE TTBR1 SPLIT, deliberately, and worth understanding rather than just skipping.
    //
    // The milestone-6 demo put its EL0 code and stack in a linker-placed `.el0` region and reached them
    // through the kernel's own identity map, granting EL0 access to those 2 MiB blocks. That worked
    // only because kernel and user shared one address space. Now the kernel lives in TTBR1, which EL0
    // cannot reach **at all** - the architecture gives EL0 no access to the high half - so running the
    // demo unchanged takes an instruction abort from the lower EL the instant it `eret`s (observed:
    // `ESR 0x8200000e`, `FAR 0xffffff8000200000`, reported cleanly by the vectors).
    //
    // That is the split working, not breaking. What replaces it is a real EL0 task: its code and stack
    // in frames mapped into its OWN TTBR0 address space, at a low VA it now genuinely owns because the
    // kernel is no longer sitting there. Every piece of that exists - `ptables` builds the space,
    // `switch_context` installs it - so this is the next milestone rather than a gap.
    //
    // The mechanism it proved (EL0 entry, `svc` decode from `ESR_EL1.imm16`, the return value, the
    // clean exit) is unchanged and hardware-verified; only where the code LIVES changes.
    #[cfg(feature = "pi4")]
    {
        if usermode::run() {
            put_str(b"aarch64: EL0 TASK OK - own address space, syscall round trip checked, exited cleanly\r\n");
        } else {
            put_str(b"aarch64: WARN EL0 task did NOT check out\r\n");
        }
        put_str(b"aarch64: ticks since boot = ");
        put_dec(exceptions::TICKS.load(Ordering::Relaxed));
        put_str(b" (the timer ticked through EL0 too)\r\n");
    }

    // --- The neutral scheduler (gated) -------------------------------------------------------
    // LAST, and last for two reasons. `scheduler::run` IS the idle loop and never returns, so anything
    // placed after it is dead code the linker removes - including, when this sat higher up, the entire
    // `.el0` region, which silently turned the image into one that could not exercise milestones 5 and
    // 6 at all. Running it here means a single boot re-verifies everything above and then hands the
    // machine to the scheduler.
    // A REAL service through the neutral spawn path. Checked first: if both features are on, running a
    // compiled service is the more informative of the two, and neither returns.
    // A demo, if one was asked for. Explicit request wins: the point of building with one is to watch it.

    #[cfg(all(feature = "pi4", feature = "pi4-sched-demo"))]
    sched_demo::run(&boot_info);

    // Otherwise the real OS bootstrap: the kernel's ONE direct spawn is the supervisor, which spawns
    // the rest. This is the DEFAULT, so `--features pi4` builds the OS rather than a kernel that boots
    // and halts - the deployed image and the tested image are then the same build.
    #[cfg(all(feature = "pi4", not(feature = "pi4-sched-demo")))]
    sched_supervisor::run();

    put_str(b"aarch64: neutral kernel linked; arch/aarch64 stubs pending real bodies. halting.\n");
    loop {
        // SAFETY: WFE is always valid.
        unsafe { core::arch::asm!("wfe") };
    }
}

/// Print a u64 as `0x...` - enough diagnostics to report a register without pulling in formatting.
/// RESIDUAL, recorded rather than left to be discovered (§26.7): a line assembled from SEVERAL calls
/// is not atomic, even though each call is.
///
/// `put_str` claims the UART for its own run and releases it, so a boot line built as
/// `put_str(..) + put_dec(..) + put_str(..)` has gaps another core can write into. The claim is
/// owner-aware and nests, so the fix is bracketing helpers around a whole line rather than a claim per
/// token - but every such site is boot-time code, where contention is lowest, and the interleaving
/// actually observed on hardware came from the runtime paths (kernel log against service console),
/// which are now serialised per line. Left open deliberately, not overlooked.
pub(crate) fn put_hex(v: u64) {
    put_str(b"0x");
    let mut started = false;
    for shift in (0..16).rev() {
        let nib = ((v >> (shift * 4)) & 0xF) as u8;
        if nib != 0 { started = true; }
        if started || shift == 0 {
            put_byte(if nib < 10 { b'0' + nib } else { b'a' + nib - 10 });
        }
    }
}

/// Print a u64 in decimal. Frequencies and tick counts read as nonsense in hex, and a reader should
/// not have to convert to check whether 54 MHz is what the board reports.
pub(crate) fn put_dec(v: u64) {
    if v == 0 {
        put_byte(b'0');
        return;
    }
    let mut buf = [0u8; 20];
    let mut n = v;
    let mut i = buf.len();
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    put_str(&buf[i..]);
}

pub(crate) fn put_str(s: &[u8]) {
    // Serialised on the same claim as the log path. Locking one and not the other leaves exactly the
    // hole it was meant to close: with four cores logging, a boot-core line written through here was
    // still being shredded by an AP's `kprintln` - including, on two runs out of three, the very line
    // reporting how many cores had come up. An instrument that loses the measurement is worse than no
    // instrument, because it looks like a result.
    #[cfg(feature = "pi4")]
    let claim = claim_serial();
    for &b in s {
        put_byte(b);
    }
    // The EL0 fault report is written through here with IRQs masked; this is how a kill waiting on
    // this core knows it is printing rather than wedged (`note_output_progress`, backlog/fixed/48).
    crate::task::scheduler::note_output_progress();
    #[cfg(feature = "pi4")]
    release_serial(claim);
    // Serial first, then the display: serial is the source of truth, and a mirror that ran first would
    // put the display ahead of the log it is mirroring.
    #[cfg(feature = "pi4")]
    video::mirror_log(s);
}


// ---- Boot info (shape shared with x86; a real port fills it from the DTB / UEFI) ----
#[repr(C)]
pub struct BootInfo {
    pub memory_map: &'static [MemoryRegion],
    pub kernel_phys_start: u64,
    pub kernel_phys_end: u64,
    pub hhdm_offset: u64,
    pub rsdp_addr: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryRegion {
    pub base: u64,
    pub len: u64,
    pub kind: MemoryKind,
}

#[repr(u32)]
#[derive(Clone, Copy)]
pub enum MemoryKind {
    Usable = 1,
    Reserved = 2,
    AcpiReclaimable = 3,
    KernelImage = 4,
    BootloaderReclaimable = 5,
}

// ---- Lifecycle ----
/// How many secondaries were RELEASED, which is what the per-core arenas are sized for: zero without
/// the SMP feature, else every one, whether or not it checked in in time (a late one still runs; D17).
/// Which of them reached the scheduler is `smp::core::is_ready`, not this.
#[cfg(feature = "pi4")]
static AP_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "pi4")]
pub fn ap_count() -> usize { AP_COUNT.load(Ordering::Acquire) as usize }
#[cfg(not(feature = "pi4"))]
pub fn ap_count() -> usize { 0 }
pub fn init(boot_info: &BootInfo) { unimplemented!("aarch64::init") }
pub fn init_timer() { unimplemented!("aarch64::init_timer") }
pub fn ap_init(core_id: u32) { unimplemented!("aarch64::ap_init") }

pub use interrupts::{disable_interrupts, enable_interrupts, wait_for_interrupt, local_irq_save, local_irq_restore};
pub use page_tables::{read_page_table_base, write_page_table_base, invalidate_tlb_page};
/// Non-PCI fixed-physical peripheral MMIO grant (ARM Pi path); no fixed windows on this arch stub.
/// Where a driver service sees its device registers, in ITS OWN address space.
///
/// Chosen well above any service image and below the 39-bit VA ceiling this MMU translates.
pub const DRIVER_MMIO_VA: u64 = 0x6000_0000;

/// Grant a driver the MMIO window its device lives at - by the device KIND its spawn request names, at
/// spawn, and nothing else (§3.1: authority is granted deliberately or not at all).
///
/// This returned `None`, which is why `genet` and `xhci` were still IN the kernel: a service cannot
/// drive a device whose registers it cannot name. Step 2 of getting them out (step 1 was routing the
/// device IRQ, `exceptions.rs`).
///
/// The grant is conditional on the device having ANSWERED the boot probe, which is the same posture
/// x86 already has (the PCI scan finds the BAR, or the driver gets nothing). It is not tidiness: on a
/// board with no GENET the read that discovers the absence is an **external abort**, and userspace has
/// no `probe_read32` to survive one. Granting the window regardless would hand `nic-driver` a range
/// whose first register read kills it, and the supervisor would respawn it forever. QEMU's `raspi4b`
/// emulates no GENET, so that is not a hypothetical board.
///
/// Mapped Device-nGnRnE via `PCD` (`ptables::map_raw` reads that as the device attribute) and
/// NO_EXEC - a register window is never code. USER because the point is for EL0 to reach it.
///
/// **BY DEVICE KIND, NEVER BY SERVICE NAME** (`docs/audio.md`, "No service names in the kernel"). Keyed
/// on the name, this was the name-keyed authority table `docs/service-ownership.md` says cannot be
/// enforced once the supervisor holds the images. The kind is what the spawn request asks for.
pub fn map_fixed_device(pt: &mut page_tables::PageTable, kind: u32, param: u32) -> Option<(u64, u64)> {
    #[cfg(not(feature = "pi4"))]
    {
        // No fixed peripheral windows on the QEMU `virt` variant: it has no GENET and no Pi
        // peripherals at all, so there is nothing to grant.
        let _ = (pt, kind, param);
        None
    }

    #[cfg(feature = "pi4")]
    {
        use crate::memory::frame::PhysAddr;
        use page_tables::{PageFlags, VirtAddr};

        // One entry per device this port knows how to grant. A kind that is not here gets NOTHING,
        // which is the default that keeps this a grant rather than an ambient window.
        use crate::task::kind as k;
        let (phys, pages): (u64, u64) = match kind {
            // The GENET v5 ethernet MAC. 64 KiB covers the SYS/EXT/RBUF/UMAC/MDIO blocks, both DMA
            // register files (the RDMA/TDMA rings sit at +0x2000 and +0x4000), and the hardware
            // filter block at +0x8000 that has to be cleared before a frame can reach the DMA.
            k::NIC if genet::present() => (0xFD58_0000, 16),
            // The Arasan SD host controller, which on THIS board is the CYW43455 WiFi radio's SDIO
            // bus - the vendor device tree's `mmcnr@7e300000` (bus-width 4, `sdio_pins`), the same
            // controller as `sdhci@7e300000` under a different driver's name. 0x100 of registers, so
            // one page.
            //
            // Gated on the census having SEEN it answer, for the reason this function's header gives
            // and QEMU makes concrete: `raspi4b` emulates no Arasan, so an ungated grant would hand
            // the service a window whose first read aborts, and the supervisor would respawn it
            // forever. The census runs earlier in the same boot (`sdio::census`).
            k::WIFI_SDIO if sdio::radio_present() => (0xFE30_0000, 1),
            // The audio jack (`docs/audio.md`): TWO pages that are not adjacent, mapped side by side -
            // the PWM block at +0 (PWM1 is at +0x800 within it) and the DMA engine at +0x1000. The DMA
            // page holds all fifteen channels and their shared status, so granting it grants every
            // channel: no more DMA reach than an unconfined driver has on this board anyway (6.4), and
            // more than the grant names, which is recorded.
            k::AUDIO_PWM if fixed_device_present(k::AUDIO_PWM) => {
                let Some(divi) = audio_pwm_divider(param) else {
                    crate::kprintln!("audio: a PWM clock of {} Hz cannot be made from PLLD ({} Hz) by an integer divider - REFUSED, no window granted", param, PLLD_HZ);
                    return None;
                };
                if !audio_jack_prepare(divi) {
                    crate::kprintln!("audio: the PWM clock did not report stopping - started anyway; the driver will say what it hears");
                }
                let flags = PageFlags::PRESENT | PageFlags::USER | PageFlags::WRITABLE
                    | PageFlags::NO_EXEC | PageFlags::PCD;
                pt.map(VirtAddr(DRIVER_MMIO_VA), PhysAddr(0xFE20_C000), flags).ok()?;
                pt.map(VirtAddr(DRIVER_MMIO_VA + 0x1000), PhysAddr(0xFE00_7000), flags).ok()?;
                crate::kprintln!("audio: jack pins 40/41 on PWM1, PWM clock PLLD/{} = {} Hz - granting PWM + DMA", divi, param);
                return Some((DRIVER_MMIO_VA, 0x2000));
            }
            _ => return None,
        };

        let flags = PageFlags::PRESENT | PageFlags::USER | PageFlags::WRITABLE
            | PageFlags::NO_EXEC | PageFlags::PCD;
        for i in 0..pages {
            let off = i * 0x1000;
            pt.map(VirtAddr(DRIVER_MMIO_VA + off), PhysAddr(phys + off), flags).ok()?;
        }
        Some((DRIVER_MMIO_VA, pages * 0x1000))
    }
}

/// The BCM2711's RNG200 block.
#[cfg(feature = "pi4")]
const RNG200_BASE: usize = 0xFE10_4000;

/// Whether the RNG200 ANSWERED the boot probe (`rng_probe`). `hw_random` touches the block only if it
/// did. On the board it always does; QEMU's `raspi4b` models no RNG200, and there the first read is an
/// external abort that halts the kernel - reached from an unprivileged syscall (query 19), so any
/// service could take the machine down with one call. Found when the `time` service began asking for a
/// nonce on every boot (2026-10-01); until then only a configured `net-stack` asked, which never happens
/// in that emulator. The same posture as `GENET_PRESENT` and the PCIe root complex: probe once, then
/// believe the answer.
#[cfg(feature = "pi4")]
static RNG_PRESENT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Whether the audio jack's PWM block (PWM1) answered the boot probe - see `pwm_probe`.
#[cfg(feature = "pi4")]
static PWM_PRESENT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Probe PWM1 once at boot and record whether it is there, said either way. The posture of `rng_probe`
/// and GENET: probe once, then believe the answer.
#[cfg(feature = "pi4")]
fn pwm_probe() {
    // SAFETY: 4-byte aligned (PWM1's CTL register), inside the peripheral Device mapping the kernel
    // built; `probe_read32` survives the external abort an absent block raises.
    let answered = unsafe { uaccess::probe_read32(mmio(0xFE20_C800) as u64) }.is_some();
    PWM_PRESENT.store(answered, core::sync::atomic::Ordering::Release);
    put_str(if answered {
        b"audio: PWM1 present - the 3.5 mm jack can be driven" as &[u8]
    } else {
        b"audio: no PWM1 at 0xFE20C800 (this machine has none) - no audio jack" as &[u8]
    });
    put_str(b"\n");
}

/// Probe the RNG200 once at boot, inside the probe window, and record whether it is there. Said either
/// way, so a missing `rng:` line means this never ran rather than that the block is absent.
#[cfg(feature = "pi4")]
fn rng_probe() {
    // SAFETY: 4-byte aligned (the block's CTRL register), inside the peripheral Device mapping the
    // kernel built; `probe_read32` survives the external abort an absent block raises.
    let answered = unsafe { uaccess::probe_read32(mmio(RNG200_BASE) as u64) }.is_some();
    RNG_PRESENT.store(answered, core::sync::atomic::Ordering::Release);
    put_str(if answered {
        b"rng: RNG200 present - hardware random numbers available" as &[u8]
    } else {
        b"rng: no RNG200 at 0xFE104000 (this machine has none) - hardware random numbers unavailable" as &[u8]
    });
    put_str(b"\r\n");
}

/// One 32-bit word from the BCM2711's hardware random number generator - the RNG200 block, `rng@7e104000`
/// in the device tree, `iproc-rng200` in Linux - or `None` when it has produced nothing inside a bounded
/// wait or is locked out and one reset did not clear it. Serves `InspectKernel` query 19; the wifi
/// driver's handshake nonce is what asked for it (`docs/wifi.md` 40: until this existed the nonce was
/// hashed from the cycle counter and the driver said so on every join).
///
/// Registers and sequence as Linux's driver names them (26.14: the silicon's requirement, not its model):
/// `CTRL` +0x00 (bits 0x1FFF are the generator enable field, 1 = on), `RNG_SOFT_RESET` +0x04 and
/// `RBG_SOFT_RESET` +0x08 (write 1 then 0), `INT_STATUS` +0x18 (0x8000_0000 master-fail lockout, 0x20
/// NIST fail; writing clears), `FIFO_DATA` +0x20, `FIFO_COUNT` +0x24 (low byte = words waiting). Linux
/// allows one restart per read on a fail bit and then gives up; so does this. The block is inside the
/// 0xFC00_0000+ window `mmu.rs` maps Device-nGnRnE, and is reached through `mmio()` so it holds on both
/// sides of the jump to the high half.
///
/// The wait is a bound in READS of the count register, not a duration: it is there so a block that never
/// fills - unclocked, or absent on a board this feature was built for by mistake - returns `None` rather
/// than holding the core, and `None` is the honest answer the caller already handles.
#[cfg(feature = "pi4")]
pub fn hw_random() -> Option<u32> {
    use core::sync::atomic::{AtomicBool, Ordering};
    // Never touch a block the boot probe did not find - see `RNG_PRESENT`.
    if !RNG_PRESENT.load(Ordering::Acquire) {
        return None;
    }
    const CTRL: usize = 0x00;
    const RNG_SOFT_RESET: usize = 0x04;
    const RBG_SOFT_RESET: usize = 0x08;
    const INT_STATUS: usize = 0x18;
    const FIFO_DATA: usize = 0x20;
    const FIFO_COUNT: usize = 0x24;
    const CTRL_RBGEN_MASK: u32 = 0x0000_1FFF;
    const CTRL_ENABLE: u32 = 0x0000_0001;
    const INT_MASTER_FAIL_LOCKOUT: u32 = 0x8000_0000;
    const INT_NIST_FAIL: u32 = 0x0000_0020;
    const FIFO_COUNT_MASK: u32 = 0x0000_00FF;
    /// Reads of the count register before giving up. A word is ready within microseconds when the block
    /// runs at all; this is thousands of times that.
    const WAIT_READS: u32 = 200_000;
    static ENABLED: AtomicBool = AtomicBool::new(false);

    // SAFETY: the RNG200's registers, at a fixed BCM2711 address inside the Device-nGnRnE peripheral
    // window `mmu.rs` maps, through `mmio()` like every other peripheral in this file. Each access is a
    // 32-bit volatile read or write of one register the datasheet (Linux's driver, quoted above) defines;
    // no memory the kernel owns is touched. The enable is done once (the swap) and the restart sequence
    // only on a fail bit the block itself reported. Two cores calling at once each read their own word
    // from the FIFO; the block serialises the FIFO pop. Every loop is bounded.
    unsafe {
        let ctrl = mmio(RNG200_BASE + CTRL) as *mut u32;
        let rng_reset = mmio(RNG200_BASE + RNG_SOFT_RESET) as *mut u32;
        let rbg_reset = mmio(RNG200_BASE + RBG_SOFT_RESET) as *mut u32;
        let int_status = mmio(RNG200_BASE + INT_STATUS) as *mut u32;
        let fifo_data = mmio(RNG200_BASE + FIFO_DATA) as *const u32;
        let fifo_count = mmio(RNG200_BASE + FIFO_COUNT) as *const u32;

        if !ENABLED.swap(true, Ordering::Relaxed) {
            ctrl.write_volatile((ctrl.read_volatile() & !CTRL_RBGEN_MASK) | CTRL_ENABLE);
        }
        let mut restarted = false;
        let mut reads = 0u32;
        loop {
            let status = int_status.read_volatile();
            if status & (INT_MASTER_FAIL_LOCKOUT | INT_NIST_FAIL) != 0 {
                if restarted {
                    return None;
                }
                restarted = true;
                // `iproc_rng200_restart`: disable, clear every status bit, RBG reset, RNG reset, enable.
                ctrl.write_volatile(ctrl.read_volatile() & !CTRL_RBGEN_MASK);
                int_status.write_volatile(0xFFFF_FFFF);
                rbg_reset.write_volatile(1);
                rbg_reset.write_volatile(0);
                rng_reset.write_volatile(1);
                rng_reset.write_volatile(0);
                ctrl.write_volatile((ctrl.read_volatile() & !CTRL_RBGEN_MASK) | CTRL_ENABLE);
                continue;
            }
            if fifo_count.read_volatile() & FIFO_COUNT_MASK != 0 {
                return Some(fifo_data.read_volatile());
            }
            reads += 1;
            if reads > WAIT_READS {
                return None;
            }
            core::hint::spin_loop();
        }
    }
}
/// Without the `pi4` feature this port names no board, so there is no RNG to reach. `None` is the honest
/// answer and the caller (query 19) already reports it as unavailable.
#[cfg(not(feature = "pi4"))]
pub fn hw_random() -> Option<u32> { None }

/// Whether the device of fixed `kind` can have its power cut and restored by this port. The one such device is the Pi 4's radio: the CYW43455 behind the Arasan SDIO host, powered
/// through WL_ON on the firmware's GPIO expander. Answered at spawn, so `DEVICE_POWER` is minted only to
/// the service that holds that window, and only where the boot census saw the radio's controller.
#[cfg(feature = "pi4")]
pub fn device_power_control(kind: u32) -> bool {
    let ok = kind == crate::task::kind::WIFI_SDIO && sdio::radio_present();
    // THE OTHER HALF OF THE CHIP'S POWER, measured once per spawn (docs/wifi.md 53): BT_ON as the firmware
    // left it. A cut that drops WL_ON alone leaves the chip's shared domain powered if this is high.
    #[cfg(feature = "pi4")]
    if ok {
        match mailbox::get_expander_gpio(mailbox::EXPGPIO_BT_ON) {
            Some(l) => crate::kprintln!("device-power: BT_ON (the same chip's Bluetooth enable) reads {}", l),
            None => crate::kprintln!("device-power: BT_ON did not answer the read"),
        }
    }
    ok
}

/// Cut (`on = false`) or restore (`on = true`) the power of the device of fixed `kind`. The
/// `DevicePower` syscall has already checked the caller holds `DEVICE_POWER`; this resolves WHICH pin
/// and drives it - the same WL_ON that Linux's `mmc-pwrseq-simple` toggles to power-cycle this chip. How
/// long to hold it off and how long to wait after is the driver's to decide, in the driver (26.10).
#[cfg(feature = "pi4")]
pub fn device_power(kind: u32, on: bool) -> bool {
    if kind != crate::task::kind::WIFI_SDIO { return false; }
    // WL_ON ALONE. BT_ON - the same chip's Bluetooth enable - reads 0 on this board (logged at spawn), so
    // there is no second enable holding the chip's shared domain up through a cut (docs/wifi.md 53).
    let took = mailbox::set_expander_gpio(mailbox::EXPGPIO_WL_ON, on);
    // READ IT BACK, because the SET tag answers "accepted" whether or not the pin moved, and three
    // reloads on hardware (2026-10-01) gave one cold chip and two that reset without losing their warm
    // state. What the firmware says the pin is NOW is the one fact that separates "the write did not
    // take" from "the chip keeps state in a domain this pin does not cut".
    // And the RESULT follows the read-back: a pin that reads back the wrong level is a request that did not
    // happen, and reporting success for it - which this did, in QEMU, where the pin is not emulated - would
    // let the caller verify a cut that never occurred.
    let want = if on { 1 } else { 0 };
    match mailbox::get_expander_gpio(mailbox::EXPGPIO_WL_ON) {
        Some(level) => {
            crate::kprintln!("device-power: WL_ON asked {} - the firmware reads the pin back as {}", want, level);
            took && level == want
        }
        None => {
            crate::kprintln!("device-power: WL_ON asked {} - the firmware did not answer the read-back", want);
            false
        }
    }
}

/// Without the `pi4` feature this port names no board, so no device's power is reachable.
#[cfg(not(feature = "pi4"))]
pub fn device_power_control(_kind: u32) -> bool { false }
#[cfg(not(feature = "pi4"))]
pub fn device_power(_kind: u32, _on: bool) -> bool { false }

/// Set the Arm cores to the firmware's minimum (`max = false`) or maximum (`max = true`) rate, and return
/// what they read back in Hz. The two rates are the FIRMWARE'S - `GET_MIN_CLOCK_RATE` and
/// `GET_MAX_CLOCK_RATE` for the ARM clock - so the caller can only choose between the firmware's own ends
/// of the range, never name a frequency. `None` when the firmware does not answer - including the
/// read-back: the result is the rate the clock READS, never the rate the set call claimed (CLAUDE.md
/// 12.3; backlog/fixed/80 K23 - this returned the set call's answer when the read-back failed).
///
/// Why a board needs this at all: with no OS asking for a rate, the Pi firmware holds the cores at turbo
/// for `initial_turbo` seconds after boot (60 by default) and then at their minimum for good
/// (`docs/wifi.md` 55). The `power` service decides which end, and when (`docs/power.md`).
#[cfg(feature = "pi4")]
pub fn cpu_clock(max: bool) -> Option<u32> {
    let target = mailbox::arm_clock(if max { mailbox::TAG_GET_MAX_CLOCK_RATE } else { mailbox::TAG_GET_MIN_CLOCK_RATE })?;
    let set = mailbox::set_arm_clock(target)?;
    let now = mailbox::arm_clock(mailbox::TAG_GET_CLOCK_RATE);
    crate::kprintln!("cpu-clock: {} rate {} Hz asked - the firmware set {} Hz, the clock reads back {:?}",
                     if max { "maximum" } else { "minimum" }, target, set, now);
    if now.is_none() {
        crate::kprintln!("cpu-clock: the read-back did not answer - reporting failure, not the {} Hz the set claimed", set);
    }
    now
}
#[cfg(not(feature = "pi4"))]
pub fn cpu_clock(_max: bool) -> Option<u32> { None }

/// The SD/EMMC controller's base clock in Hz, or 0 where the platform does not report one
/// (the block driver then refuses to guess a divider). Only the Pi's ARM port learns this,
/// from the VideoCore mailbox at boot.
/// The Arasan's base clock in Hz, as the VideoCore reported it at boot (InspectKernel query 20).
///
/// This returned a flat 0, which on this port meant `wifi-driver` could not set a card clock at all -
/// and 0 is a REFUSAL, not a default, so the honest consequence was a driver that declined to start.
/// The mailbox knows the answer and is asked for it beside the SD census; arm32 has asked the same
/// question (clock id 1 = EMMC) since its card worked.
///
/// Zero still means "the firmware declined to say", and a driver reading it must refuse rather than
/// guess: every card clock derives from this, and a divider from a wrong base runs the identification
/// clock at the wrong speed so that nothing answers - silently, and on hardware only.
#[cfg(feature = "pi4")]
pub fn emmc_base_clock_hz() -> u32 { sdio::base_clock_hz() }
/// No Pi peripherals on the QEMU `virt` variant, so no SD controller and no clock to report.
#[cfg(not(feature = "pi4"))]
pub fn emmc_base_clock_hz() -> u32 { 0 }
/// No board mailbox on this architecture: the driver uses whatever the chip holds. See query 23.
pub fn board_mac_packed() -> Option<u64> { None }


/// No-op: this arch counts every IRQ in its own dispatcher, not on the timer path.
pub fn note_irq(_vector: u32) {}

/// Publish this core's identity for interrupt-destination programming, once, at `smp::init`.
///
/// Part of the `arch::imp` seam because the neutral scheduler needs it done BEFORE the branch that
/// decides whether to start APs - on x86 the work used to live inside AP startup, so a single-core
/// build skipped it and every fallback MSI was addressed to core 0's unwritten id.
///
/// AArch64 publishes core 0 unconditionally at boot (`set_core_lapic_id(0, 0)`), which is the
/// thing x86 was missing, so there is nothing left to do here.
pub fn publish_bsp_lapic_id() {}

/// (interrupts dispatched, last GIC interrupt ID) for `core` - what the liveness panic reports.
/// Tallied at IRQ entry in `exceptions.rs`; the 32-bit port's twin lives in `arch/arm/irq.rs`.
pub fn core_irq_debug(core: u32) -> (u32, u32) {
    exceptions::core_irq_debug(core)
}

/// Counter ticks a core may make NO forward progress before the liveness watchdog panics.
///
/// Ten seconds of `CNTPCT_EL0`, from the frequency the hardware reports in `CNTFRQ_EL0` rather than a
/// constant - the Pi 4 runs the generic timer at 54 MHz where QEMU says 62.5 MHz, so a hardcoded rate
/// would make the margin wrong on one of them.
///
/// **This is answered rather than left at `0` deliberately.** `0` disables the check, and the 32-bit
/// ARM port spent its entire bring-up silently undefended that way - the watchdog was inert because it
/// keyed off an unrelated stubbed constant, so a real wedge produced no diagnostic at all. A safety net
/// that is absent should at least be absent loudly (§26.4); here it is simply present.
#[cfg(feature = "pi4")]
pub fn liveness_deadline_cycles() -> u64 { timer::frequency().saturating_mul(10) }
#[cfg(not(feature = "pi4"))]
pub fn liveness_deadline_cycles() -> u64 { 0 }

/// Hook called when the scheduler commits a **user** task. x86 ignores it; ARM records the slot so the
/// timer runs its syscalls atomically. Nothing to do here yet.
pub fn note_user_task(_slot: usize) {}

// --- Boot/panic console floor backend (`crate::bootcon`) ---
//
// The floor owes each arch ONE thing (see `crate::bootcon`'s module header): publish a written
// rectangle. On the Pi 4 it lives in `video`, next to the mailbox call that obtained the framebuffer in
// the first place - the framebuffer is ordinary RAM the GPU scans out of, covered by the kernel's direct
// map as Normal CACHEABLE memory, so a written rectangle genuinely has to be cleaned to the point of
// coherency before the GPU can see it.
//
// That cacheable mapping is why this said the port did not yet hand the framebuffer to the `console`
// service: the service maps the same physical pages Normal non-cacheable (`WRITE_COMBINE`, MAIR slot
// 2), and ARM leaves mismatched memory attributes for one physical page UNPREDICTABLE.
// (Note 2026-10-09: the grant DOES happen now. `video::start_console` gives `bootcon` the physical
// base, so `bootcon::grant` answers and the spawn path maps the framebuffer into the task whose
// request names the `FRAMEBUFFER` kind - the supervisor's `console` row. The kernel's direct map of
// those pages is still Normal cacheable, so the mismatch this paragraph warned about is live.
// Carving the framebuffer out of the blanket block mapping is the open work.)
// (Note 2026-10-10: carved. `mmu::remap_high_nc` splits the blocks the framebuffer touches and maps its
// pages Normal non-cacheable before `start_console`, `backlog/fixed/80` K21. The clean in `fb_commit` is now
// a no-op on those pages and is kept because it is correct on either type.)
#[cfg(feature = "pi4")]
pub use video::fb_commit;

#[cfg(not(feature = "pi4"))]
pub fn fb_commit(
    _base: usize, _pitch: usize, _bpp: usize,
    _x: usize, _y: usize, _w: usize, _h: usize,
) {}



// No GPIO on this arch (the ARM `gpio` shell command is Pi-only).
pub fn gpio_op(_op: u32, _pin: u32) -> i64 { -1 }

pub use syscall_entry::{read_cycle_counter, read_user_bytes, validate_user_ptr, write_user_bytes, copy_user_to_kernel};

/// Switch to a new stack top - `sp` on AArch64. `#[inline(always)]` for the same reason as x86.
/// # Safety: caller guarantees `top` is a valid aligned stack top; nothing live is on the old stack.
#[inline(always)]
pub unsafe fn switch_to_boot_stack(top: u64) { unimplemented!("aarch64::switch_to_boot_stack") }

/// The ELF `e_machine` and `EI_CLASS` this arch's service binaries carry (AArch64, ELFCLASS64).
/// The neutral loader checks a candidate ELF against these, so it can parse a 32-bit ARM
/// service ELF or a 64-bit one without any arch-specific code in the loader itself.
pub const ELF_MACHINE: u16 = 183;
pub const ELF_CLASS: u8 = 2; // 1 = ELFCLASS32, 2 = ELFCLASS64

/// A10-1: a panic must stop the MACHINE, not just the panicking core.
///
/// This was `loop { spin_loop() }`, which halted nothing. It did not mask the panicking core's own
/// interrupts, so the timer ISR fired and the scheduler switched away - the "halted" core carried on
/// running tasks - and the other cores never learned a panic had happened. A kernel that keeps
/// scheduling after a panic is the silent-corruption case §19 and §6.2 exist to forbid, and it is the
/// same defect SEC-18 fixed on x86.
///
/// Two halves, because either alone is insufficient:
///   - THIS core masks D/A/I/F immediately, so nothing can preempt it out of the halt.
///   - `PANIC_HALT` is published for every other core; the timer tick checks it and parks the core.
///
/// A flag rather than an SGI broadcast is deliberate: the panic path must not depend on the GIC still
/// being sane. The cost is that another core halts at its next tick rather than instantly.
pub static PANIC_HALT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Park THIS core forever with interrupts masked.
pub fn park_core_forever() -> ! {
    // SAFETY: masking DAIF and halting is always valid at EL1, and this never returns, so no state is
    // left inconsistent by the mask.
    unsafe {
        core::arch::asm!("msr daifset, #0xf", options(nostack));
        loop { core::arch::asm!("wfi", options(nomem, nostack)); }
    }
}

/// Park this core if a panic has been declared anywhere. Called from the timer tick on EVERY core -
/// see the note at that call site for why the previous placement (core 0 only) did not halt the
/// machine.
pub fn panic_halt_check() {
    if PANIC_HALT.load(core::sync::atomic::Ordering::Acquire) {
        park_core_forever();
    }
}

pub fn halt_all_cores() -> ! {
    PANIC_HALT.store(true, core::sync::atomic::Ordering::Release);
    park_core_forever()
}
/// Reset the SoC through the BCM2711 watchdog, exactly as the 32-bit port does.
///
/// This was a `loop { spin_loop() }` stub, which is why `reboot` printed "rebooting..." and then did
/// nothing at all - the shell had already done its part, the kernel simply never asked the hardware.
///
/// **Clearing the boot partition in `PM_RSTS` is not optional.** The firmware reads that field back out
/// after the watchdog fires to decide what to boot; left at whatever it held, the SoC resets and then
/// sits dark, which reads as "reboot does nothing" in precisely the same way. The 32-bit port hit that
/// and recorded it, so this inherits the fix rather than the symptom.
#[cfg(feature = "pi4")]
pub fn hardware_reset() -> ! {
    // The last line first: the watchdog fires about 150 us after it is armed, and `rebooting...` was cut to
    // `rebooti` on the board (2026-10-15), as the power-off line was before `uart_drain` (`power_off`).
    uart_drain();
    const PM_RSTC: usize = 0xFE10_001C;
    const PM_RSTS: usize = 0xFE10_0020;
    const PM_WDOG: usize = 0xFE10_0024;
    const PM_PASSWORD: u32 = 0x5A00_0000;
    const PM_RSTC_WRCFG_FULL_RESET: u32 = 0x0000_0020;
    const PM_RSTC_WRCFG_CLR: u32 = 0xFFFF_FFCF;
    /// The boot partition, scattered across these bits. Clearing them selects partition 0 - the
    /// normal boot.
    const PM_RSTS_PARTITION: u32 = 0xFFFF_FAAA;

    // SAFETY: the BCM2711 power-management registers, reached through the kernel's Device mapping
    // (`mmio` resolves correctly on both sides of the high-half jump). Volatile 32-bit writes gated by
    // the 0x5A password - the documented reset poke, and the only thing these writes can do.
    unsafe {
        let rstc = mmio(PM_RSTC) as *mut u32;
        let rsts = mmio(PM_RSTS) as *mut u32;
        let wdog = mmio(PM_WDOG) as *mut u32;

        let rsts_val = PM_PASSWORD | (rsts.read_volatile() & !PM_RSTS_PARTITION);
        rsts.write_volatile(rsts_val);
        let rstc_val =
            PM_PASSWORD | (rstc.read_volatile() & PM_RSTC_WRCFG_CLR) | PM_RSTC_WRCFG_FULL_RESET;

        // POKE ONCE, THEN LET THE WATCHDOG RUN OUT. This re-issued the poke on EVERY iteration, which is the
        // defect the Pi 2's `hardware_reset` records and fixed: PM_WDOG is a COUNTDOWN and writing it RESTARTS
        // it, so a tight loop keeps the ten-tick count from ever reaching zero. Found by the shutdown audit
        // (`audits/2026-10-14-shutdown-docs-and-comments-audit.md`, defect 8); the Pi 4's `reboot` was checked on
        // the board after the fix, 2026-10-14: about 7 s from Enter to the next boot.
        //
        // BOUNDED, because "this never returns" is an assumption about hardware, and assumptions are what
        // invariant 12 exists for. If the SoC has not reset after a generous window the reset did NOT work, and
        // an operator staring at `rebooting...` deserves to be told. A write that genuinely did not land gets
        // another chance at a cadence far LONGER than the timeout it drives.
        wdog.write_volatile(PM_PASSWORD | 10);
        rstc.write_volatile(rstc_val);
        let mut n: u32 = 0;
        let mut said = false;
        loop {
            n = n.saturating_add(1);
            if n % 20_000_000 == 0 {
                if !said {
                    said = true;
                    serial_write_bytes_lockfree(
                        b"\r\nreset: the SoC did NOT reset - the watchdog poke had no effect.\r\n",
                    );
                    serial_write_bytes_lockfree(
                        b"reset: power-cycle the board. (re-arming slowly in case it takes late)\r\n",
                    );
                }
                wdog.write_volatile(PM_PASSWORD | 10);
                rstc.write_volatile(rstc_val);
            }
            core::hint::spin_loop();
        }
    }
}

#[cfg(not(feature = "pi4"))]
pub fn hardware_reset() -> ! { loop { core::hint::spin_loop(); } }

/// Turn the machine off (`PowerOff`, syscall 56) as far as a Pi 4 can: `hardware_reset`'s watchdog reset
/// with the boot partition set to 63, which the firmware reads as HALT (Linux `bcm2835_power_off`). The
/// firmware then also turns the power rails off if `POWER_OFF_ON_HALT=1` is set in the board's EEPROM;
/// otherwise the board is halted and still powered (`docs/shutdown.md` 5). Returns only if the watchdog did
/// not fire, with the reason.
#[cfg(feature = "pi4")]
pub fn power_off() -> &'static str {
    const PM_RSTC: usize = 0xFE10_001C;
    const PM_RSTS: usize = 0xFE10_0020;
    const PM_WDOG: usize = 0xFE10_0024;
    const PM_PASSWORD: u32 = 0x5A00_0000;
    const PM_RSTC_WRCFG_FULL_RESET: u32 = 0x0000_0020;
    const PM_RSTC_WRCFG_CLR: u32 = 0xFFFF_FFCF;
    const PM_RSTS_PARTITION: u32 = 0xFFFF_FAAA;
    /// Partition 63: every partition bit set (Linux `PM_RSTS_RASPBERRYPI_HALT`).
    const PM_RSTS_HALT: u32 = !PM_RSTS_PARTITION;
    crate::kprintln!("power-off: halting through the firmware (boot partition 63); the rails go off only if \
                      the EEPROM sets POWER_OFF_ON_HALT=1");
    uart_drain();
    // SAFETY: the same BCM2711 power-management registers `hardware_reset` writes, through the kernel's
    // Device mapping; volatile 32-bit writes gated by the 0x5A password. Poked once: re-arming the watchdog
    // restarts its countdown.
    unsafe {
        let rstc = mmio(PM_RSTC) as *mut u32;
        let rsts = mmio(PM_RSTS) as *mut u32;
        let wdog = mmio(PM_WDOG) as *mut u32;
        rsts.write_volatile(PM_PASSWORD | (rsts.read_volatile() & PM_RSTS_PARTITION) | PM_RSTS_HALT);
        let rstc_val = PM_PASSWORD | (rstc.read_volatile() & PM_RSTC_WRCFG_CLR) | PM_RSTC_WRCFG_FULL_RESET;
        wdog.write_volatile(PM_PASSWORD | 10);
        rstc.write_volatile(rstc_val);
    }
    for _ in 0..80_000_000u32 {
        core::hint::spin_loop();
    }
    "the power-management watchdog did not fire - the board is still running"
}

#[cfg(not(feature = "pi4"))]
pub fn power_off() -> &'static str { "this board has no way to turn itself off" }

/// Wait for the UART's FIFO and shift register to empty (BUSY), before the watchdog is armed for a reset or a
/// halt. The watchdog fires about 150 us after it is armed, long before a line has left at 115200 baud: the Pi 2
/// lost the end of its power-off line this way (2026-10-14), and the Pi 4 its reboot lines (2026-10-15). Bounded,
/// so a wedged UART delays the reset and never stops it.
#[cfg(feature = "pi4")]
fn uart_drain() {
    // SAFETY: a volatile read of the PL011 flag register through the kernel's Device mapping, as at init.
    unsafe {
        let fr = mmio(PL011_FR as usize) as *const u32;
        let mut t = 0u32;
        while fr.read_volatile() & PL011_FR_BUSY != 0 && t < 1_000_000 { t += 1; }
    }
}

// ---- Serial / console ----
// These go through `put_byte`, which POLLS the TX FIFO before writing. They previously wrote straight
// to the data register: correct-looking, and fine while nothing called them (this file was a boundary
// stub). The moment neutral kernel code logs through `kprintln!` that becomes byte loss the instant
// the 32-entry FIFO fills, presenting as garbled or truncated kernel output rather than as a UART
// problem. `put_byte`'s wait is bounded, so a wedged UART still cannot hang the log path.
//
// `\n` is expanded to `\r\n`: the neutral log emits bare LF, and a serial terminal needs the CR or
// every line starts where the last one ended.
/// Who made this CPU, and which one - written into a caller-supplied buffer, returning its length.
///
/// **A log has to say which MACHINE it came from.** The boot banner reports the ARCH, and an arch name
/// is not a board: this project runs two ARM boards whose behaviour has already diverged in ways that
/// mattered (one has PCIe and an SMMU-less DMA posture, the other has no PCI at all), and reading a
/// serial log while having to ASK which produced it is how a fact about one board becomes a claim
/// about the port.
///
/// `MIDR` carries the implementer in bits [31:24] and the part number in [15:4]. Only the parts this
/// project actually runs on are named; anything else prints its raw ids rather than a guess, because a
/// wrong name is worse than a number a reader can look up.
pub fn cpu_identity(buf: &mut [u8]) -> usize {
    let midr: u64;
    // SAFETY: reading MIDR is a side-effect-free system-register read, available at this exception level.
    unsafe { core::arch::asm!("mrs {}, midr_el1", out(reg) midr, options(nomem, nostack)) };
    let implementer = ((midr >> 24) & 0xFF) as u32;
    let part        = ((midr >> 4) & 0xFFF) as u32;

    let name: &[u8] = match (implementer, part) {
        (0x41, 0xD08) => b"ARM Cortex-A72",       // Raspberry Pi 4 (BCM2711)
        (0x41, 0xC07) => b"ARM Cortex-A7",        // Raspberry Pi 2 (BCM2836)
        (0x41, 0xD03) => b"ARM Cortex-A53",
        (0x41, 0xD0B) => b"ARM Cortex-A76",
        (0x42, _)     => b"Broadcom",
        (0x41, _)     => b"ARM",
        _             => b"",
    };

    let mut n = 0usize;
    for &b in name { if n < buf.len() { buf[n] = b; n += 1; } }
    // Always append the raw ids. A named part still benefits from them (two boards can share a core),
    // and an unnamed one has nothing else to go on.
    for &b in b" (impl 0x" { if n < buf.len() { buf[n] = b; n += 1; } }
    n = push_hex(buf, n, implementer);
    for &b in b" part 0x" { if n < buf.len() { buf[n] = b; n += 1; } }
    n = push_hex(buf, n, part);
    if n < buf.len() { buf[n] = b')'; n += 1; }
    n
}

/// Lower-case hex, no padding - enough for the two small ids above.
fn push_hex(buf: &mut [u8], mut n: usize, v: u32) -> usize {
    let mut started = false;
    for shift in (0..8).rev() {
        let nib = ((v >> (shift * 4)) & 0xF) as u8;
        if nib == 0 && !started && shift != 0 { continue; }
        started = true;
        let c = if nib < 10 { b'0' + nib } else { b'a' + nib - 10 };
        if n < buf.len() { buf[n] = c; n += 1; }
    }
    n
}

pub fn serial_write_byte(b: u8) {
    if b == b'\n' { put_byte(b'\r'); }
    put_byte(b);
}
/// Held by whichever core is mid-line on the UART, as `core_id + 1`. `0` means free.
///
/// **Without this, multi-core logging is not merely untidy - it is unreadable, and it lies.** Four cores
/// writing a byte at a time into one FIFO interleave at character granularity, so lines vanish into each
/// other. The first four-core hardware boot printed `3 of 3 secondaries checked in` and then **no**
/// "core N online" lines at all, while QEMU printed every one: not because the cores did not run, but
/// because their output was shredded by the boot core's. Debugging SMP through that instrument means
/// drawing conclusions from evidence the instrument destroyed.
///
/// The claim is BOUNDED and never fatal: a core that cannot get it within a deadline writes anyway
/// rather than spinning forever. A garbled line is bad; a core deadlocked inside the panic handler
/// trying to report why is worse, and this path is reachable from panics and ISRs.
///
/// The OWNER is stored, not just a flag, so a write that re-enters this path on the same core - an ISR
/// logging while that core is mid-line, or a panic raised inside a write - is recognised as nested and
/// proceeds instead of waiting for a claim it already holds.
#[cfg(feature = "pi4")]
static SERIAL_OWNER: AtomicU32 = AtomicU32::new(0);

/// Guards the DISPLAY mirror, separately from the UART.
///
/// Two different costs want two different policies. The UART run is the bottleneck and is worth waiting
/// for; the framebuffer render is expensive, happens only while the boot log still mirrors, and is
/// never worth making another core wait for. So the mirror keeps the original try-once rule - a
/// contended core simply skips it - while the UART gets a bounded wait.
#[cfg(feature = "pi4")]
static MIRROR_BUSY: AtomicBool = AtomicBool::new(false);

/// What a claim attempt produced.
#[cfg(feature = "pi4")]
enum SerialClaim {
    /// Acquired here; this writer must release it.
    Held,
    /// Already held BY THIS CORE further up the stack. Proceed, and do NOT release - the outer writer
    /// still owns it and releasing here would hand the UART away mid-line.
    Nested,
    /// The deadline passed with another core still holding. Write anyway: interleaved output is bad,
    /// a stalled core is worse, and this is exactly the behaviour the port had before the wait existed.
    Expired,
}

/// Longest a core will wait for the UART before writing anyway.
///
/// A DURATION, not a spin count, because a count means a different wait on every machine and the two
/// boards this runs on clock the generic timer differently (54 MHz on the Pi 4, 62.5 MHz under QEMU).
///
/// **DELIBERATELY SHORTER THAN THE LONGEST WRITE, which is a compromise and not an oversight.**
///
/// The tempting reasoning is: the neutral log flushes up to `SERIAL_STAGE` (512) bytes in one call,
/// 512 bytes at 115200 baud is ~44 ms, so a deadline below that expires mid-write and accomplishes
/// nothing. That reasoning is correct about the mechanism and wrong about the remedy. Raising the
/// deadline to 150 ms was tried on hardware and made chaos rounds take 6.4 SECONDS each against a
/// baseline near 1 - cores spending their quanta waiting on a UART instead of running services. That
/// is the 104-second-boot failure returning by a different route, and it is a far worse bug than a
/// garbled log line.
///
/// So the wait is sized to serialise SHORT lines and to give up rather than queue behind a long flush.
///
/// **THE RING IS WHAT ACTUALLY FIXED THE SPLICE, and it is built - this is no longer an interim.** An
/// earlier revision of this comment ended "this constant is the honest interim" and said splices still
/// occurred; both were true when written and neither is true now. Runtime writers queue whole lines and
/// never wait (see `serial_emit`), and hardware measured ZERO splices across 100 chaos rounds on both
/// the Pi 4 and two x86 boards.
///
/// What still uses this deadline is therefore narrow: `put_str`, the EARLY BOOT writer that is
/// deliberately left off the ring, and the drainer, which is the one core already doing everyone's
/// wire work. Neither is an ordinary runtime writer, and no ordinary runtime writer waits at all.
#[cfg(feature = "pi4")]
fn serial_claim_deadline_ticks() -> u64 {
    // 10 ms - about one short line's worth of UART time. `timer::frequency` reads CNTFRQ_EL0; a
    // machine reporting 0 gets no wait at all, which is the old behaviour rather than an unbounded one.
    timer::frequency() / 100
}

/// Claim the UART for one line, waiting a BOUNDED time for it.
///
/// **Why waiting is affordable here, when spinning for this claim once cost a 104-second boot.** That
/// disaster was not the wait itself: it was holding the claim across the framebuffer render, so every
/// core queued behind every other core's glyph drawing and cache maintenance. The render is now outside
/// the claim entirely (see `MIRROR_BUSY`), and what remains inside it is the UART byte run.
///
/// THE WAIT IS VERY NEARLY FREE, and that is the argument this rests on rather than a measurement.
/// `put_byte` spins for FIFO space, so a contended writer was never proceeding cheaply - it was
/// already blocking, just destructively. The UART is the bottleneck either way: two cores interleaving
/// two 80-byte lines occupy it for the same total time as writing those lines one after the other, and
/// the last core to finish finishes at the same moment under both schemes. Serialising spends time
/// that was being spent anyway, and buys whole lines with it. What it does NOT do is add a new class
/// of stall: the pre-existing one is simply relocated from the FIFO wait to the claim wait.
///
/// Heavy contention degrades to the OLD behaviour rather than to a stalled core: past the deadline a
/// writer interleaves exactly as it always did. So this is a strict improvement in the common case
/// (one other core mid-line, waited out) and a no-op in the pathological one.
#[cfg(feature = "pi4")]
fn claim_serial() -> SerialClaim {
    // SAFETY: a side-effect-free MPIDR_EL1 read. Valid at any point including early boot, which is why
    // the owner can be identified on THIS path - unlike x86, where core identity costs an APIC MMIO
    // read with a boot-ordering precondition and must not be taken on every log line.
    let me = unsafe { boot::get_lapic_id() } + 1;
    if SERIAL_OWNER.load(Ordering::Acquire) == me {
        return SerialClaim::Nested;
    }
    let deadline = read_cycle_counter().wrapping_add(serial_claim_deadline_ticks());
    loop {
        if SERIAL_OWNER
            .compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return SerialClaim::Held;
        }
        if read_cycle_counter() >= deadline {
            return SerialClaim::Expired;
        }
        core::hint::spin_loop();
    }
}

/// Release the claim, but ONLY if this writer is the one that took it.
///
/// A nested writer must not release: the outer one on this core still owns the line it is midway
/// through, and handing the UART away here would let another core land inside it - reintroducing
/// exactly the interleaving the claim exists to prevent.
#[cfg(feature = "pi4")]
fn release_serial(claim: SerialClaim) {
    if matches!(claim, SerialClaim::Held) {
        SERIAL_OWNER.store(0, Ordering::Release);
    }
}

// ---------------------------------------------------------------------------
// THE SERIAL LINE RING - why no RUNTIME writer waits for the UART.
//
// Four cores writing a byte at a time into one 32-entry FIFO interleave at character granularity, so
// lines vanish into each other. An instrument that destroys its own measurement is worse than none,
// because it looks like a result.
//
// THREE DESIGNS WERE TRIED ON HARDWARE. Recording the failures, because each one is the argument for
// what came after it:
//
//   1. Claim the UART and SPIN. Held the claim across the framebuffer render too: boot took 104
//      seconds and cores were declared wedged.
//   2. Claim it and spin for a BOUNDED time. At 10 ms chaos rounds ran ~2x slow and splices survived;
//      at 150 ms - sized to actually cover a 512-byte flush, ~44 ms of wire time - rounds went from
//      about a second to 6.4. Waiting is never worth it: interleaving, a core makes progress and
//      produces ugly output; waiting, it does nothing at all.
//   3. A ring, with EVERY writer queueing into it - `put_str` included. That hung the machine before
//      its first line: no serial output at all, just the firmware's rainbow. `put_str` is the EARLY
//      BOOT writer, running before the MMU and before the vector table, and it has no splice problem
//      to fix - every interleave observed was runtime, kernel log against service console. Extending
//      a runtime fix into the one context with no safety net bought nothing and cost the boot.
//
// So: the ring serves the RUNTIME writers only. `put_str` is left exactly as it was, direct and
// claimed, because that is the code that boots.
// ---------------------------------------------------------------------------

/// Longest line the ring will take. Matches `log::SERIAL_STAGE`, the largest single flush the neutral
/// log produces; anything longer goes straight to the wire rather than being truncated.
#[cfg(feature = "pi4")]
const SERIAL_LINE_MAX: usize = 512;

/// Lines the ring holds. 128 KiB of `.bss`, fixed - no heap (§26.6.1), bound readable off the constant.
///
/// Was 24, sized before the kernel had a name-directory trace. That trace is arch-NEUTRAL
/// (`ipc/names.rs`) and adds roughly 1,100 lines to a three-minute chaos run, which on the arm32 port
/// overflowed a 96-line ring three times over. Matching that port's 256 here rather than waiting to
/// discover the same thing on this one: a full ring drops whole lines, loudly and counted, and a
/// dropped line is a step missing from the history the trace exists to provide.
#[cfg(feature = "pi4")]
const SERIAL_RING_LINES: usize = 256;

/// Lines one core puts on the wire before letting another take over.
///
/// A WRITER BECOMES THE DRAINER, so this is work conscripted from whoever happened to log next - and
/// at a full ring's worth (24) over two passes that was up to 48 lines, roughly a third of a second of
/// wire time at 115200. A core disappearing for 340 ms to do everyone else's logging is not bounded
/// behaviour in any useful sense (§26.6); it is the same "one core pays for everyone" shape that made
/// the spin design unusable, just relocated.
///
/// Four lines is enough to keep the wire busy - the next writer along picks up where this one stopped,
/// and under any load worth draining there is always a next writer. If there is not, an idle core sends
/// the rest (`serial_drain_idle`). Until 2026-12-29 the rest waited for the next writer instead, so a
/// long answer stopped part-way until somebody typed (`backlog/fixed/177`).
#[cfg(feature = "pi4")]
const SERIAL_DRAIN_BUDGET: usize = 4;

#[cfg(feature = "pi4")]
struct SerialRing {
    buf: [[u8; SERIAL_LINE_MAX]; SERIAL_RING_LINES],
    len: [u16; SERIAL_RING_LINES],
    head: usize,
    count: usize,
    /// The newest line is console output with no newline yet, so the next console write joins it. The shell writes
    /// a table a cell at a time, and with an entry for each cell one screenful overflowed the ring (`backlog/fixed/177`).
    open: bool,
    /// Lines lost to a full ring. REPORTED on the next drain, never silently discarded (invariant 12).
    dropped: u32,
}

#[cfg(feature = "pi4")]
impl SerialRing {
    const fn new() -> Self {
        SerialRing {
            buf: [[0; SERIAL_LINE_MAX]; SERIAL_RING_LINES],
            len: [0; SERIAL_RING_LINES],
            head: 0,
            count: 0,
            open: false,
            dropped: 0,
        }
    }

    /// Add `s` to entry `idx`, `\n` as `\r\n` unless `raw`. All of it, or none and `false`.
    fn append(&mut self, idx: usize, s: &[u8], raw: bool) -> bool {
        let mut n = self.len[idx] as usize;
        for &b in s {
            if !raw && b == b'\n' {
                if n == SERIAL_LINE_MAX { return false; }
                self.buf[idx][n] = b'\r';
                n += 1;
            }
            if n == SERIAL_LINE_MAX { return false; }
            self.buf[idx][n] = b;
            n += 1;
        }
        self.len[idx] = n as u16;
        true
    }
}

/// The queue.
///
/// **Every acquisition is `try_lock`, never `lock`.** This path is reachable from ordinary code, from
/// interrupt handlers, and from the panic path, and it must not be able to spin or to touch interrupt
/// state. A failed try writes straight to the wire instead - so a same-core ISR that logs while the
/// task it interrupted holds the lock DEGRADES to an interleaved line rather than deadlocking, and no
/// caller can ever be parked here. The hold is a memcpy, so a failed try is rare.
#[cfg(feature = "pi4")]
static SERIAL_RING: crate::smp::SpinLock<SerialRing> = crate::smp::SpinLock::new(SerialRing::new());

/// Set while a core is putting queued lines on the wire. Not a lock anyone waits on: a core that finds
/// it taken has already handed its line over and simply returns.
#[cfg(feature = "pi4")]
static SERIAL_DRAINING: AtomicBool = AtomicBool::new(false);

/// Once a panic starts the ring is bypassed entirely: a machine that is stopping may never drain a
/// queue, and the last thing it says is the thing worth saying.
#[cfg(feature = "pi4")]
static SERIAL_PANIC_MODE: AtomicBool = AtomicBool::new(false);

/// Stop queueing; write straight to the wire from here on. Called before the panic's first line.
#[cfg(feature = "pi4")]
pub fn serial_enter_panic_mode() {
    SERIAL_PANIC_MODE.store(true, Ordering::Release);
}

/// Straight onto the wire. `raw` writes bytes verbatim; otherwise `\n` becomes `\r\n`, which a serial
/// terminal needs or every line starts where the last one ended.
#[cfg(feature = "pi4")]
fn serial_write_direct(s: &[u8], raw: bool) {
    if raw {
        for &b in s { put_byte(b); }
    } else {
        for &b in s { serial_write_byte(b); }
    }
}

/// Hand one whole line to the ring, then put queued lines on the wire if nobody else is.
///
/// CR expansion happens HERE, so the ring holds bytes exactly as they belong on the wire and the
/// drainer needs to know nothing about who queued them.
#[cfg(feature = "pi4")]
fn serial_emit(s: &[u8], raw: bool, console: bool) {
    if SERIAL_PANIC_MODE.load(Ordering::Acquire) {
        serial_write_direct(s, raw);
        return;
    }

    let queued = match SERIAL_RING.try_lock() {
        None => false, // contended for the microsecond of a memcpy - just write it
        Some(mut r) => {
            // The newest line, when this carries it on and both fit; else a new one. `append` changes nothing
            // when the bytes do not fit.
            let last = (r.head + r.count + SERIAL_RING_LINES - 1) % SERIAL_RING_LINES;
            let ends = s.last() == Some(&b'\n');
            if console && r.open && r.count > 0 && r.append(last, s, raw) {
                r.open = !ends;
                true
            } else if r.count == SERIAL_RING_LINES {
                // The wire is slower than the system is talking. Count it and say so on the next
                // drain rather than pretending the line was written.
                r.dropped = r.dropped.saturating_add(1);
                true
            } else {
                let idx = (r.head + r.count) % SERIAL_RING_LINES;
                r.len[idx] = 0;
                if r.append(idx, s, raw) {
                    r.count += 1;
                    r.open = console && !ends;
                    true
                } else {
                    false // too long to queue whole; a half-queued line is worse than an interleaved one
                }
            }
        }
    };

    if !queued {
        serial_write_direct(s, raw);
        return;
    }
    serial_drain();
}

/// Put queued lines on the wire. At most one core at a time; the rest have handed their line over.
#[cfg(feature = "pi4")]
fn serial_drain() {
    // Two passes: the second closes the window where a line is queued between the last pop and the
    // release, which would otherwise sit until some later write happened to drain it.
    for _ in 0..2 {
        if serial_drain_pass(SERIAL_DRAIN_BUDGET) == 0 || !serial_pending() { return; }
    }
}

/// Whether a line is waiting. A contended ring answers no: whoever holds it is about to write or drain.
#[cfg(feature = "pi4")]
fn serial_pending() -> bool {
    match SERIAL_RING.try_lock() {
        Some(r) => r.count > 0,
        None => false,
    }
}

/// An idle core puts ONE waiting line on the wire, and says whether it did (`backlog/fixed/177`). One, because the idle
/// path calls this with interrupts masked: at most a line's wire time, where a writer's own drain is eight lines.
#[cfg(feature = "pi4")]
fn serial_drain_idle() -> bool {
    !SERIAL_PANIC_MODE.load(Ordering::Acquire) && serial_pending() && serial_drain_pass(1) > 0
}

/// Take the wire and send up to `budget` lines. Returns how many; 0 when another core has the wire.
#[cfg(feature = "pi4")]
fn serial_drain_pass(budget: usize) -> usize {
    if SERIAL_DRAINING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return 0; // someone else has the wire; our line is queued and they will write it
    }

    // Serialised against `put_str`, which writes directly under the same claim. Only the DRAINER
    // ever waits here - one core doing everyone's wire work - and ordinary writers have already
    // returned. If the claim expires it writes anyway, exactly as `put_str` would.
    let claim = claim_serial();

    let mut line = [0u8; SERIAL_LINE_MAX];
    let mut lost = 0u32;
    let mut wrote = 0usize;
    while wrote < budget {
        let n = match SERIAL_RING.try_lock() {
            None => break, // contended; leave the rest for the next writer
            Some(mut r) => {
                if r.dropped > 0 {
                    lost = lost.saturating_add(r.dropped);
                    r.dropped = 0;
                }
                if r.count == 0 { break; }
                let idx = r.head;
                let n = r.len[idx] as usize;
                line[..n].copy_from_slice(&r.buf[idx][..n]);
                r.head = (r.head + 1) % SERIAL_RING_LINES;
                r.count -= 1;
                n
            }
        };
        serial_write_direct(&line[..n], true);
        wrote += 1;
    }

    if lost > 0 {
        serial_write_direct(b"\r\nserial: log lines lost to a full ring\r\n", true);
    }

    release_serial(claim);
    SERIAL_DRAINING.store(false, Ordering::Release);
    wrote
}

#[cfg(feature = "pi4")]
pub fn serial_write_bytes_lockfree(s: &[u8]) {
    // Queued, not written here: this is a RUNTIME path and no runtime writer may wait for the wire.
    serial_emit(s, false, false);

    // The mirror keeps the ORIGINAL rule: one attempt, and a contended core skips it. It is expensive,
    // it only does anything while the boot log still reaches the display, and nobody is reading the
    // screen during contention anyway. Serial keeps the full record either way.
    if MIRROR_BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        video::mirror_log(s);
        MIRROR_BUSY.store(false, Ordering::Release);
    }
}

#[cfg(not(feature = "pi4"))]
pub fn serial_write_bytes_lockfree(s: &[u8]) {
    for &b in s { serial_write_byte(b); }
    // Mirror the whole run to the display, not byte by byte: the neutral log stages a complete line
    // before calling here, and the console's lock is worth taking once per line rather than per byte.
    // Log traffic stops mirroring once the shell owns the console - see `video::boot_complete`.
    #[cfg(feature = "pi4")]
    video::mirror_log(s);
}
/// A service's CONSOLE output - the shell's prompt, and everything it prints.
///
/// A no-op stub until now, which is why the shell spawned, ran, and produced nothing: it was writing
/// into a function that discarded every byte. Distinct from `serial_write_bytes_lockfree`, which is the
/// KERNEL log; this is userspace console output, and the two are separate so a full-screen app can own
/// the display while kernel logging continues.
///
/// `to_fb` is the foreground gate: false means a full-screen app owns the display and this text belongs
/// on serial only; otherwise the text is also mirrored to the kernel's framebuffer floor (`video::mirror`,
/// a no-op until `start_console` has run).
#[cfg(feature = "pi4")]
pub fn console_write_bytes_gated(s: &[u8], to_fb: bool) {
    // TAKES THE SAME CLAIM AS THE KERNEL LOG, because the UART does not care which side of the
    // syscall boundary a byte came from. This path was unclaimed while the log path was serialised,
    // so the two shredded each other: a chaos separator woven through a `cap::get:` line, a device
    // descriptor spliced into a service banner. Serialising only the kernel's own writers fixes half
    // a problem and leaves the half a person actually reads - the shell's output - still broken.
    // Queued like the kernel log, and against the SAME ring - the wire does not care which side of
    // the syscall boundary a byte came from, and serialising only one of the two is what left the
    // visible half of the log still shredded.
    //
    // Output from the foreground owner RENEWS its claim, as on the Pi 2 (`arch/arm`). `to_fb` is true exactly when
    // the writer owns the console or nobody does - the gate's own predicate - and drawing is the evidence a
    // full-screen app is still doing its job. Nothing renewed it here, so every claim lapsed 45 s after it was
    // taken, whatever the owner drew: `chaos max-carnage` lost the console part-way through on the Pi 4 card
    // (2026-12-11, `its claim lapsed` with chaos still drawing), and the shell could take keys meant for chaos.
    if to_fb && CONSOLE_FOREGROUND.load(Ordering::Acquire) != u32::MAX {
        CONSOLE_FG_RENEWED.store(read_cycle_counter(), Ordering::Relaxed);
    }
    serial_emit(s, false, true);
    // The gate is now real: `false` means a full-screen app owns the display, so this text belongs on
    // serial only.
    if to_fb {
        video::mirror(s);
    }
}
#[cfg(not(feature = "pi4"))]
pub fn console_write_bytes_gated(s: &[u8], to_fb: bool) {}
/// The kernel echoes nothing on this port, so there is nothing to turn on or off; `ConsoleEcho` answers -1
/// (backlog/90 D27).
pub fn set_console_echo(on: bool) -> bool { false }

// Console FOREGROUND. `u32::MAX` = unclaimed (anyone may read, everything reaches the display);
// otherwise the task slot of the full-screen app that owns the console.
//
// These were empty stubs with `console_foreground_allows` hardwired to `true`, and that single `true`
// is the whole reason a `chaos` run on this board looked broken. The SAME predicate gates console reads
// and console writes, so with it always true: the shell kept consuming input while `chaos` was drawing,
// which is why `q` reached the shell instead of the app waiting for it and why a typed line came back
// mangled (two writers, one line); and when the app finally exited, nothing woke the shell out of its
// blocked read, so the prompt never came back and the machine looked frozen. Same semantics as x86 and
// the Pi 2 port - this port simply had not implemented its half.
#[cfg(feature = "pi4")]
static CONSOLE_FOREGROUND: AtomicU32 = AtomicU32::new(u32::MAX);

/// How long a console claim survives without the owner producing output. A full-screen app renews by
/// DRAWING - which is what such an app does, every frame - so a working one never notices this. One
/// that has stopped drawing has stopped being a full-screen app, whatever its task state says.
///
/// Without the lease, a claim is the one authority here a task can hold forever after it has stopped
/// using it: the shell stays muted, the screen keeps the dead app's last frame, and the only way back
/// is the power switch. Generous enough to cover the slowest legitimate gap between repaints.
#[cfg(feature = "pi4")]
const CONSOLE_FG_LEASE_SECS: u64 = 45;
#[cfg(feature = "pi4")]
static CONSOLE_FG_RENEWED: portable_atomic::AtomicU64 = portable_atomic::AtomicU64::new(0);

/// Claim exclusive console input and output, for a BOUNDED term.
#[cfg(feature = "pi4")]
pub fn claim_console_foreground(task_slot: u32) -> bool {
    CONSOLE_FG_RENEWED.store(read_cycle_counter(), Ordering::Relaxed);
    CONSOLE_FOREGROUND.store(task_slot, Ordering::Release);
    true
}

/// Has the current claim lapsed? Released and reported once, at the moment it happens (invariant 12).
#[cfg(feature = "pi4")]
fn console_fg_lapsed() -> bool {
    if CONSOLE_FOREGROUND.load(Ordering::Acquire) == u32::MAX {
        return false;
    }
    let hz = timer::frequency().max(1);
    let since = read_cycle_counter().wrapping_sub(CONSOLE_FG_RENEWED.load(Ordering::Relaxed));
    if since / hz < CONSOLE_FG_LEASE_SECS {
        return false;
    }
    CONSOLE_FOREGROUND.store(u32::MAX, Ordering::Release);
    wake_console_waiter();
    put_str(b"console: the foreground app stopped drawing - its claim lapsed, console returned\r\n");
    true
}

#[cfg(feature = "pi4")]
pub fn release_console_foreground() -> bool {
    CONSOLE_FOREGROUND.store(u32::MAX, Ordering::Release);
    wake_console_waiter();
    true
}

#[cfg(feature = "pi4")]
pub fn release_console_foreground_if_owner(task_slot: u32) {
    if CONSOLE_FOREGROUND
        .compare_exchange(task_slot, u32::MAX, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        wake_console_waiter();
    }
}

/// May `task_slot` read console input, and does its output reach the display? True when the foreground
/// is unclaimed or this task holds it.
#[cfg(feature = "pi4")]
pub fn console_foreground_allows(task_slot: u32) -> bool {
    let owner = CONSOLE_FOREGROUND.load(Ordering::Acquire);
    if owner == u32::MAX || owner == task_slot {
        return true;
    }
    console_fg_lapsed() // a claim nobody is renewing does not keep the console
}

/// Is the console unclaimed - nobody painting a full screen right now?
#[cfg(feature = "pi4")]
pub fn console_foreground_is_free() -> bool {
    CONSOLE_FOREGROUND.load(Ordering::Acquire) == u32::MAX
}

/// Print an operator-facing notice: serial always, and the display too unless a full-screen app owns
/// it. For the small class of events the person at the keyboard needs to see because they just caused
/// them - a USB cable going in or out. Ordinary logging stays on `kprintln!`.
#[cfg(feature = "pi4")]
pub fn console_notice(s: &[u8]) {
    serial_write_bytes_lockfree_no_fb(s);
    video::notice(s);
}

/// Serial only, no display mirror - the mirror is decided by the caller.
///
/// Takes the same claim as every other writer. It is the tail of `console_notice_fmt`, which renders a
/// whole line into a fixed buffer precisely so it can be emitted in ONE call - and a single unlocked
/// call is still a line another core can land inside.
#[cfg(feature = "pi4")]
fn serial_write_bytes_lockfree_no_fb(s: &[u8]) {
    serial_emit(s, false, false);
}

/// A fixed stack buffer that `write!` can render into. No heap (§26.6.1): the bound is the buffer,
/// and a message that would not fit is TRUNCATED rather than dropped - a clipped notice still tells
/// the operator a cable moved, which is the whole job.
#[cfg(feature = "pi4")]
struct NoticeBuf {
    buf: [u8; 160],
    n: usize,
}

#[cfg(feature = "pi4")]
impl core::fmt::Write for NoticeBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &b in s.as_bytes() {
            if self.n < self.buf.len() {
                self.buf[self.n] = b;
                self.n += 1;
            }
        }
        Ok(())
    }
}

/// Render a formatted operator notice and print it. See [`console_notice`].
#[cfg(feature = "pi4")]
pub fn console_notice_fmt(args: core::fmt::Arguments) {
    use core::fmt::Write;
    let mut nb = NoticeBuf { buf: [0; 160], n: 0 };
    let _ = nb.write_fmt(args);
    let _ = nb.write_str("\n");
    console_notice(&nb.buf[..nb.n]);
}

/// Wake a task parked in a muted blocking console read, so releasing the foreground resumes it at once
/// instead of leaving it asleep until the next keystroke - which is exactly why the prompt did not come
/// back on its own when `chaos` exited.
#[cfg(feature = "pi4")]
fn wake_console_waiter() {
    let waiter = CONSOLE_READ_WAITER.load(Ordering::Acquire);
    if waiter != u32::MAX {
        crate::task::scheduler::wake_by_slot(waiter as usize, 0);
    }
}

#[cfg(not(feature = "pi4"))]
pub fn claim_console_foreground(task_slot: u32) -> bool { false }
#[cfg(not(feature = "pi4"))]
pub fn release_console_foreground() -> bool { false }
#[cfg(not(feature = "pi4"))]
pub fn release_console_foreground_if_owner(task_slot: u32) {}
#[cfg(not(feature = "pi4"))]
pub fn console_foreground_allows(task_slot: u32) -> bool { true }
/// The shell has the console: dismiss the boot screen and present a clean prompt.
#[cfg(feature = "pi4")]
pub fn console_boot_complete() -> bool { video::boot_complete(); true }
#[cfg(not(feature = "pi4"))]
pub fn console_boot_complete() -> bool { false }
/// A non-UART producer (a keyboard) delivering one byte to the console input ring.
#[cfg(feature = "pi4")]
pub fn console_push_byte(b: u8) { uart_rx::push(b) }
#[cfg(not(feature = "pi4"))]
pub fn console_push_byte(b: u8) {}
/// Whether the machine's console INPUT path is up, which gates the shell's prompt.
///
/// On x86 this is raised when `xhci` comes up, because a USB keyboard is the input path. Here the
/// input path is the PL011 receiver, which is up from boot - and `xhci` is a placeholder that never
/// spawns. Left as the `false` stub it was, the supervisor-spawned shell would wait for its prompt
/// forever, with nothing in the log to say why.
#[cfg(feature = "pi4")]
static INPUT_READY: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "pi4")]
pub fn set_input_ready() { INPUT_READY.store(true, Ordering::Release); }
#[cfg(feature = "pi4")]
pub fn input_ready() -> bool { INPUT_READY.load(Ordering::Acquire) }

#[cfg(not(feature = "pi4"))]
pub fn set_input_ready() {}
#[cfg(not(feature = "pi4"))]
pub fn input_ready() -> bool { false }
pub fn com2_init() {}
pub fn com2_try_read_byte() -> Option<u8> { None }
/// Serial input. Real bodies in `uart_rx`, which is where the reasoning about a misbehaving line lives.
#[cfg(feature = "pi4")]
pub fn uart_rx_pop() -> Option<u8> { uart_rx::pop() }
/// Called from the core-0 timer tick, every 10 ms.
#[cfg(feature = "pi4")]
pub fn uart_rx_poll() {
    uart_rx::drain();
    // The USB keyboard shares this tick. It is polled rather than interrupt-driven for the reason in
    // `xhci`'s module header, and it no-ops in a few instructions when no keyboard was found.
    //
    // Nothing to poll HERE: the driver is a task, and a task polls itself on its own schedule
    // (`recv_timeout`) without borrowing the tick. Keystrokes still land in this same ring - the
    // service pushes them through the CONSOLE_PUSH capability, which is exactly the authority the
    // in-tick call this replaced took ambiently by being kernel code.
}
/// Called directly by a blocked console reader: a timer ISR starved under load would otherwise leave a
/// byte stranded in the FIFO with a reader asleep waiting for it.
#[cfg(feature = "pi4")]
pub fn uart_rx_drain_now() { uart_rx::drain() }

#[cfg(not(feature = "pi4"))]
pub fn uart_rx_pop() -> Option<u8> { None }
#[cfg(not(feature = "pi4"))]
pub fn uart_rx_poll() {}
#[cfg(not(feature = "pi4"))]
pub fn uart_rx_drain_now() {}

pub static CONSOLE_READ_WAITER: AtomicU32 = AtomicU32::new(u32::MAX);

// ---------------------------------------------------------------------------
pub mod boot {
    use super::*;
    pub static TSC_DEADLINE_MODE: AtomicBool = AtomicBool::new(false);
    pub fn init_gdt_arenas(n: usize) {}
    /// Idle-tick pacing (v0.7.0 power work, x86 Phase 2a). Neutral `scheduler.rs` calls these around
    /// its idle `wait_for_interrupt`: slow the timer while a core sleeps, restore the quantum on wake.
    /// A no-op here is CORRECT for a stub - the tick simply never slows - and a real port implements
    /// them on its own timer (generic timer on ARM, CLINT/mtimecmp on RISC-V).
    pub fn rearm_idle_timer() {}
    pub fn rearm_quantum_timer() {}
    pub fn audit_wx() {}
    /// Counter ticks in one 10 ms scheduler quantum.
    ///
    /// **`0` means "this arch cannot say", and the neutral code takes it literally**: `cycles_to_ticks`
    /// collapses EVERY timed wait to a single tick. Left stubbed, a service asking to sleep one second
    /// slept 10 ms - so `ping`, which sends once a second by contract, sent about a hundred times that
    /// and buried the shell's prompt under 96,000 log lines. The 32-bit port spent its whole bring-up
    /// with the same stub and the same silent 100x error.
    ///
    /// Derived from the frequency the hardware reports, not a constant: the Pi 4's generic timer runs at
    /// 54 MHz where QEMU says 62.5 MHz.
    #[cfg(feature = "pi4")]
    pub fn tsc_ticks_per_quantum() -> u64 { (super::timer::frequency() / 100).max(1) }
    #[cfg(not(feature = "pi4"))]
    pub fn tsc_ticks_per_quantum() -> u64 { 0 }
    pub unsafe fn rearm_tsc_deadline() {}
    pub unsafe fn apic_send_eoi() {}
    /// Which core is executing this.
    ///
    /// **This returned a hardcoded 0**, and with one core that was indistinguishable from correct. The
    /// neutral `scheduler::current_core_id` is built on it, so the moment the other three cores came up
    /// every one of them believed it was core 0: four cores sharing one run queue, one scheduler
    /// context and one set of per-core state. The symptom was an intermittent hang during boot, which
    /// is what that race looks like from outside.
    ///
    /// The 32-bit port has always returned `mpidr & 3` here. Comparing the two ports is what found this
    /// - the missing piece was never SMP-specific machinery, it was a stub that only one core could
    /// make look right.
    ///
    /// # Safety
    /// A side-effect-free system-register read.
    pub unsafe fn get_lapic_id() -> u32 {
        let m: u64;
        // SAFETY: reading MPIDR_EL1 at EL1 is side-effect free.
        unsafe { core::arch::asm!("mrs {}, mpidr_el1", out(reg) m, options(nomem, nostack)) };
        (m & 0xFF) as u32
    }
    /// Wake another core. The neutral layer speaks in x86 vector numbers; the GIC speaks in 4-bit SGI
    /// ids, so they are mapped rather than passed through - see `gic::SGI_WAKE`.
    ///
    /// # Safety
    /// Raises an interrupt on the target core and nothing else.
    pub unsafe fn send_ipi_to_lapic(lapic_id: u32, vector: u8) {
        super::gic::send_sgi(super::gic::SgiTarget::Core(lapic_id), super::vector_to_sgi(vector));
    }

    pub unsafe fn set_tss_rsp0(core_id: usize, rsp: u64) {}
}

// ---------------------------------------------------------------------------
pub mod page_tables {

    pub const PAGE_SIZE: usize = 4096;

    /// Arch hook run once a service's address space is built, before anything runs in it.
    ///
    /// No kernel map to clone - unlike the 32-bit port, this kernel lives in `TTBR1` - but there IS
    /// cache maintenance to do, and it is not optional. The loader has just written the service's text
    /// through the kernel's cacheable direct map; the I-cache is not coherent with that, and the frames
    /// it used may be ones a previous task executed from. Without this the core fetches the previous
    /// task's instructions.
    ///
    /// That is not hypothetical: it looped the boot on hardware until the endpoint table filled. The
    /// hand-written payload paths had already been fixed individually, which is precisely why fixing it
    /// **here** matters - this hook covers every service the loader will ever produce.
    ///
    /// # Safety
    /// `root` must be a page-table root this task owns, with nothing executing under it yet.
    #[cfg(feature = "pi4")]
    pub unsafe fn finalize_service_address_space(root: u64) {
        // PUBLISH THE PAGE TABLES before anything can walk them.
        //
        // `ptables` builds this address space with ordinary stores and contains not one barrier. On
        // x86 that is free: page-table walks are strongly ordered, so entries are visible as soon as
        // they are written. On AArch64 they are plain memory writes, and nothing orders them against
        // the TTBR0 install that follows - the hardware walker can observe entries that have not
        // reached the point of unification yet, and report a TRANSLATION FAULT for a page whose
        // descriptor this core has already written.
        //
        // That is the respawn fault exactly: ESR 0x82000007, an instruction abort on the first fetch of
        // a freshly-spawned supervisor whose 69 pages were all mapped correctly. Boot spawns survive
        // because plenty of other work (and its incidental barriers) happens between building a space
        // and entering it; a respawn does both back to back, which is why it is the respawn that dies
        // and why it is intermittent rather than reliable.
        //
        // `dsb ishst` is the whole obligation: make the stores visible inner-shareable before the space
        // is installed anywhere. This is the SEC-25/SEC-27 weak-memory contract in `arch/README.md` -
        // "every `arch::imp` primitive owes a documented SEMANTIC, not just a signature" - met at the
        // one point where a new address space becomes reachable.
        //
        // SAFETY: a barrier; no memory is accessed.
        unsafe {
            core::arch::asm!("dsb ishst", options(nostack));
        }
        // SAFETY: caller's contract - the space belongs to a task that has not started.
        let synced = unsafe { super::ptables::sync_all_pages(root) };
        // Report the count. QEMU cannot demonstrate this fix - it models no separate I-cache - so the
        // only evidence available in emulation is that the hook ran and did work. A silent hook is
        // exactly how the same bug got shipped once already: the fix existed, in two other places.
        crate::kprintln!("aarch64: service address space finalized - {} pages I-cache synced", synced);
    }
    #[cfg(not(feature = "pi4"))]
    pub unsafe fn finalize_service_address_space(_root: u64) {}

    /// Free a task's page-table root and the structure below it, at task death.
    ///
    /// # Safety
    /// `root` must belong to a task already marked Dead, and no core may be RUNNING it. A core that last
    /// ran it may still hold it in `TTBR0_EL1` while it idles and walk it speculatively; that is tolerated
    /// because the flush below drops what it cached, and the next `switch_context` on that core installs
    /// a live root and flushes again before anything runs (`context.rs`, `backlog/fixed/72`).
    #[cfg(feature = "pi4")]
    pub unsafe fn free_page_table_root(root: u64) {
        // Invalidate every translation this address space owned, on EVERY core, BEFORE its frames go
        // back to the allocator.
        //
        // Without this a respawn could inherit the dead space's TLB. `switch_context` USED TO skip the
        // TTBR install when the incoming base equalled the outgoing one - sound only while a TTBR value
        // identifies an address space, which stops being true the moment root frames are recycled: the
        // allocator hands a just-freed frame straight back, so a respawn can get the SAME root physical
        // address with entirely different contents. It now installs and flushes on every switch
        // (`context.rs`); this flush is still owed, because it drops the dead space's entries on cores
        // that will not switch again soon.
        //
        // That is what killed `chaos kill-storm supervisor` on this port. Seven fresh boot spawns were
        // fine - all distinct roots - and the first RESPAWN took an instruction abort (ESR 0x82000007,
        // translation fault level 3) on its very first fetch, then wedged core 0 hard enough that the
        // other three cores raised the liveness panic.
        //
        // `vmalle1is` is the inner-shareable form on purpose: the dying task's entries may sit in a
        // core other than the one running the kill, and a local `vmalle1` would leave them there.
        //
        // SAFETY: TLB maintenance, and the caller's contract that the space is dead and unreachable.
        unsafe {
            core::arch::asm!(
                "dsb ishst",
                "tlbi vmalle1is",
                "dsb ish",
                "isb",
                options(nostack),
            );
        }
        // SAFETY: caller's contract - the space is dead and unreachable.
        unsafe { super::ptables::free_all(root) }
    }
    #[cfg(not(feature = "pi4"))]
    pub unsafe fn free_page_table_root(_root: u64) {}

    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    pub struct VirtAddr(pub u64);

    bitflags::bitflags! {
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub struct PageFlags: u64 {
            const PRESENT  = 1 << 0;
            const WRITABLE = 1 << 1;
            const USER     = 1 << 2;
            const PWT      = 1 << 3;
            const PCD      = 1 << 4;
            // A framebuffer, not device registers: RAM the display controller scans out. Each arch
            // picks the weakest type that is still coherent without cache maintenance - on AArch64
            // Normal Non-cacheable, which gathers and buffers writes where Device-nGnRnE cannot. An
            // arch that has nothing better may ignore it and keep its uncached-MMIO type.
            const WRITE_COMBINE = 1 << 5;
            const NO_EXEC  = 1 << 63;
        }
    }

    #[derive(Debug)]
    pub enum MapError { FrameAllocFailed, AlreadyMapped, NotMapped }

    /// On the Pi 4 this IS the real implementation (`ptables`), hardware-proven since milestone 10.
    /// The stub below remains for the QEMU `virt` demarcation build, which only has to compile.
    #[cfg(feature = "pi4")]
    pub use super::ptables::PageTable;

    #[cfg(not(feature = "pi4"))]
    pub struct PageTable { root: u64 }
    #[cfg(not(feature = "pi4"))]
    impl PageTable {
        pub fn new() -> Result<Self, MapError> { unimplemented!() }
        pub fn map(&mut self, virt: VirtAddr, phys: PhysAddr, flags: PageFlags) -> Result<(), MapError> { unimplemented!() }
        pub fn unmap(&mut self, virt: VirtAddr) -> Result<Frame, MapError> { unimplemented!() }
        pub fn cr3_value(&self) -> u64 { self.root }
        pub fn into_cr3(self) -> u64 { self.root }
    }

    /// A physical address is NOT directly addressable on the Pi 4 any more.
    ///
    /// It was, while the kernel ran identity-mapped from `TTBR0`. Now the kernel lives in the high half
    /// and `TTBR0` belongs to a task, so physical memory is reached only through the direct map at
    /// `KERNEL_VA_BASE` - the same arrangement as x86's Limine HHDM, and `false` for the same reason.
    #[cfg(feature = "pi4")]
    pub const PHYS_IS_IDENTITY: bool = false;
    #[cfg(not(feature = "pi4"))]
    pub const PHYS_IS_IDENTITY: bool = true;
    /// The lowest physical address the frame allocator may hand out. Nothing below it is reserved on this
    /// port (x86 reserves its first 1 MiB to firmware; backlog/fixed/134).
    pub const FIRST_ALLOCATABLE_PHYS: u64 = 0;

    /// No bootloader placed page tables for this port - the kernel builds its own, in `.bss` inside
    /// the kernel image, which the memory map already excludes from usable RAM. So there is nothing
    /// for `protect_kernel_page_table_frames` to protect, and its x86-format PML4 walk must not run.
    ///
    /// This constant exists because that walk was previously gated on `hhdm == 0`, which is a
    /// different claim that merely happened to hold here. Giving this port a real direct-map offset
    /// turned the walk loose on the ARM tables and it took a data abort on hardware.
    pub const BOOTLOADER_PLACED_TABLES: bool = false;
    /// The direct-map base the neutral allocator was handed. Stored rather than assumed so a caller
    /// that forgot `set_hhdm_offset` reads zero and fails loudly instead of quietly translating wrong.
    static HHDM: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
    pub fn get_hhdm_offset() -> u64 { HHDM.load(core::sync::atomic::Ordering::Acquire) }
    /// # Safety
    /// Called once by `memory::init` before any physical address is dereferenced through the map.
    pub unsafe fn set_hhdm_offset(offset: u64) {
        HHDM.store(offset, core::sync::atomic::Ordering::Release);
    }
    /// The running address space, as `TTBR0_EL1` holds it.
    ///
    /// Returned raw. The ASID lives in the top 16 bits and is 0 on this port, but neutral callers mask
    /// with `& !0xFFF` anyway, so returning the register verbatim keeps this honest if an ASID is ever
    /// used.
    pub fn read_page_table_base() -> u64 {
        let v: u64;
        // SAFETY: a side-effect-free system-register read.
        unsafe { core::arch::asm!("mrs {}, ttbr0_el1", out(reg) v, options(nomem, nostack)) };
        v
    }

    /// Install an address space.
    ///
    /// **No TLB maintenance here, and that is deliberate** (SEC-26, `arch/README.md`): on AArch64 a
    /// `TTBR0_EL1` write flushes nothing, so an address-space *change* must invalidate - and it does,
    /// in `context::switch_context`, which is the only path that switches between two task spaces.
    /// It is a seam member every port answers. No neutral code calls it since the shootdown path that
    /// reloaded the installed base was deleted (`backlog/fixed/80` K20); adding a flush here would be a
    /// second, redundant one on any switch that used it.
    ///
    /// # Safety
    /// `base` must be a live L1 root for the calling core.
    pub unsafe fn write_page_table_base(base: u64) {
        // SAFETY: caller's contract. The `isb` orders the switch against the instructions after it, so
        // the next access is translated by the new table rather than possibly by the old one.
        unsafe {
            core::arch::asm!("msr ttbr0_el1, {}", "isb", in(reg) base, options(nostack));
        }
    }

    /// Invalidate one page's translation.
    ///
    /// `tlbi vaae1is`: by VA, ALL ASIDs, Inner-Shareable (every core), so an invalidate made here is
    /// visible machine-wide whoever calls it. (The neutral shootdown path that called it was deleted,
    /// `backlog/fixed/80` K20; the seam member stays because every port answers it.) The `dsb ish` before it orders the
    /// page-table write that preceded; the one after waits for the invalidate to complete, and the
    /// `isb` keeps already-fetched instructions from using a stale translation.
    ///
    /// # Safety
    /// Cache/TLB maintenance alters no architectural state beyond the TLB.
    pub unsafe fn invalidate_tlb_page(addr: u64) {
        // TLBI operands are VA >> 12.
        let page = addr >> 12;
        // SAFETY: as above.
        unsafe {
            core::arch::asm!(
                "dsb ishst",
                "tlbi vaae1is, {}",
                "dsb ish",
                "isb",
                in(reg) page,
                options(nostack),
            );
        }
    }

    /// Map a page into the **running** task's address space.
    ///
    /// The neutral `AllocMem` syscall grows the calling task's heap, and the calling task's table is
    /// whatever `TTBR0_EL1` holds during the syscall. This was an `unimplemented!()`, which is not a
    /// stub that fails at the caller: it PANICS THE KERNEL, and the first thing to reach it was a chaos
    /// run's memory pressure - a service asking for heap took the whole machine down with it.
    ///
    /// # Safety
    /// `virt` is a user address in the calling task's space and `phys` comes from the frame allocator;
    /// the caller has already decided the page is unmapped.
    pub unsafe fn map_in_active_tables(virt: u64, phys: u64, flags: u64) -> Result<(), MapError> {
        let root = read_page_table_base() & !0xFFF_u64;
        // SAFETY: `root` is the live L1 this core is executing under, borrowed rather than owned - see
        // `ptables::map_in_root`. The mapping is fresh, so there is no stale TLB entry to invalidate.
        unsafe {
            super::ptables::map_in_root(
                root,
                virt,
                phys,
                PageFlags::from_bits_truncate(flags),
            )
        }
    }
    /// Kernel-stack guard pages. Real on the Pi 4, where the high half is a live 2 MiB-block map that
    /// `mmu` can split; a no-op on the QEMU `virt` build, which does not run tasks.
    #[cfg(feature = "pi4")]
    pub fn entry_for_va(virt: u64) -> Option<u64> { super::mmu::entry_for_va(virt) }
    #[cfg(feature = "pi4")]
    pub fn unmap_4k_strided(base: u64, stride: u64, count: usize) {
        super::mmu::unmap_4k_strided(base, stride, count)
    }
    #[cfg(not(feature = "pi4"))]
    pub fn entry_for_va(_virt: u64) -> Option<u64> { None }
    #[cfg(not(feature = "pi4"))]
    pub fn unmap_4k_strided(_base: u64, _stride: u64, _count: usize) {}
    pub fn harden_hhdm_nx() {}
    /// Free every page a dead task mapped, returning how many.
    ///
    /// An empty stub here would not fail loudly - it would leak every frame of every task that ever
    /// died, and only show up as the machine slowly running out of memory with nothing to point at.
    ///
    /// # Safety
    /// `cr3` must belong to a task already Dead that no core is running or still leaving
    /// (`core_still_using`). An IDLE core may still have this root in `TTBR0_EL1`: it is invalidated
    /// inner-shareable by `free_page_table_root`, after this walk and before the root is freed, and
    /// an idle core makes no access through TTBR0 before its next switch, which flushes first.
    #[cfg(feature = "pi4")]
    pub unsafe fn reclaim_user_frames(cr3: u64) -> usize {
        // SAFETY: caller's contract.
        unsafe { super::ptables::reclaim_pages(cr3) }
    }
    #[cfg(not(feature = "pi4"))]
    pub unsafe fn reclaim_user_frames(cr3: u64) -> usize { 0 }
}

// ---------------------------------------------------------------------------
pub mod syscall_entry {
    #[repr(C)]
    pub struct PerCoreSyscallData { pub user_rsp: u64, pub kernel_rsp: u64 }

    pub const USER_END: u64 = 0x0000_8000_0000_0000;
    /// Per-core syscall scratch the neutral scheduler maintains for every user task.
    ///
    /// **These fields are not used by this port's syscall path**, and that is worth saying plainly. On
    /// x86 the entry stub has to switch stacks itself, so it reads `kernel_rsp` from here; on AArch64
    /// the exception mechanism does it architecturally (`SP_EL1` is selected by the hardware on entry
    /// from EL0), so nothing here is consulted. The neutral scheduler still writes them for every
    /// ring-3 switch, so they need real storage.
    ///
    /// It returned `null_mut()` until a task was first marked `is_user` - at which point
    /// `prepare_ring3_switch` wrote through it. A stub that is only reachable down one path stays
    /// invisible until something takes that path, which is why the crash arrived a whole milestone
    /// after the stub was written.
    ///
    /// A fixed array, not the per-core arena, for the same reason `uaccess` uses one: this is on the
    /// context-switch path and must not depend on an allocation having happened.
    #[cfg(feature = "pi4")]
    pub fn syscall_slot(core_id: usize) -> *mut PerCoreSyscallData {
        const MAX_CORES: usize = 4; // the BCM2711 has exactly four Cortex-A72 cores
        static mut SLOTS: [PerCoreSyscallData; MAX_CORES] =
            [const { PerCoreSyscallData { user_rsp: 0, kernel_rsp: 0 } }; MAX_CORES];
        // SAFETY: one slot per core, written only by the core that owns it.
        unsafe { (&raw mut SLOTS[core_id.min(MAX_CORES - 1)]) as *mut PerCoreSyscallData }
    }
    #[cfg(not(feature = "pi4"))]
    pub fn syscall_slot(core_id: usize) -> *mut PerCoreSyscallData { core::ptr::null_mut() }
    pub fn init_percore_syscall_arena(n: usize) {}
    pub fn init_percore_arenas(n: usize) {}
    /// The user-pointer seam. Real bodies live in `uaccess`, which is where the reasoning about what
    /// the kernel may and may not trust belongs.
    #[cfg(feature = "pi4")]
    pub fn validate_user_ptr(ptr: u64, len: usize) -> bool { super::uaccess::validate_user_ptr(ptr, len) }
    #[cfg(feature = "pi4")]
    pub fn read_user_bytes(ptr: u64, len: usize) -> Option<&'static [u8]> { super::uaccess::read_user_bytes(ptr, len) }
    #[cfg(feature = "pi4")]
    pub fn copy_user_to_kernel(src: u64, dst: *mut u8, len: usize) -> bool { super::uaccess::copy_user_to_kernel(src, dst, len) }
    #[cfg(feature = "pi4")]
    pub fn write_user_bytes(dst: u64, src: &[u8]) -> bool { super::uaccess::write_user_bytes(dst, src) }

    #[cfg(not(feature = "pi4"))]
    pub fn validate_user_ptr(ptr: u64, len: usize) -> bool { false }
    #[cfg(not(feature = "pi4"))]
    pub fn read_user_bytes(ptr: u64, len: usize) -> Option<&'static [u8]> { None }
    #[cfg(not(feature = "pi4"))]
    pub fn copy_user_to_kernel(_src: u64, _dst: *mut u8, _len: usize) -> bool { false }
    #[cfg(not(feature = "pi4"))]
    pub fn write_user_bytes(dst: u64, src: &[u8]) -> bool { false }
    /// The free-running physical counter. Monotonic, never reset, shared by all cores - which is what
    /// the neutral liveness watchdog needs to compare a timestamp taken on one core against a deadline
    /// checked on another.
    #[cfg(feature = "pi4")]
    pub fn read_cycle_counter() -> u64 {
        let v: u64;
        // SAFETY: CNTPCT_EL0 is readable at EL1 (EL2 granted EL1 access during the boot drop via
        // CNTHCTL_EL2). `isb` first because the counter read is otherwise free to be speculated
        // earlier, which would make a duration measured across it come out short.
        unsafe { core::arch::asm!("isb", "mrs {}, cntpct_el0", out(reg) v, options(nomem, nostack)) };
        v
    }
    #[cfg(not(feature = "pi4"))]
    pub fn read_cycle_counter() -> u64 { 0 }                 // CNTPCT_EL0
}

// ---------------------------------------------------------------------------
/// No unlocked-fault-write counter on this arch: the x86 fault handlers are the ones that bypass the
/// serial lock (audits/kernel-audit.md Audit 10). Reports 0 rather than pretending to measure
/// something - a zero it HAS earned, because nothing here writes unlocked.
///
/// Lives at the ARCH TOP LEVEL, not inside `mod pci`, because `syscall::dispatch` reaches it as
/// `crate::arch::imp::serial_unlocked_emit_count` - which is where x86 defines it too.
// PCI CONFIGURATION ACCESS for a userspace enumerator (step D2, aarch64).
//
// This board has no port I/O - `in`/`out` are x86 instructions - but it DOES have PCIe, and its
// configuration space is reached through an INDEX/DATA pair that is structurally the same shape as
// x86's CF8/CFC, just memory-mapped. So the same single primitive serves, with the same division of
// knowledge: the kernel performs the access and enforces which register may be touched, the service
// knows what the bits mean.
//
// WHY THE KERNEL MEDIATES RATHER THAN GRANTING AN MMIO WINDOW. The obvious alternative - hand the
// service a mapping of the root-complex registers and let it drive the pair itself - cannot be made
// safe here. MMIO grants are PAGE-granular, and `EXT_CFG_INDEX` (0x9000) shares its 4 KiB page with
// `RGR1_SW_INIT_1` (0x9210), the bridge's software-reset control. Granting the page to read config
// space would also grant the power to reset the root complex out from under every device on it.
// Register granularity is only available from in here, which is exactly the argument the x86 port
// allowlist makes (docs/service-ownership.md, D2).

/// One complete PCI configuration read, for a holder of `PCI_CFG`.
///
/// The work - the lock, the bus-range check, the register access - is in `pcie`, beside the pair it
/// serializes and the code that programmed the bus range. This is the arch's entry point for the
/// syscall and nothing more.
pub fn pci_cfg_read32(sel: u32, off: u16) -> Option<u32> {
    pcie::cfg_read_gated(sel, off)
}

pub fn serial_unlocked_emit_count() -> u64 { 0 }

/// Drain any queued console output NOW, blocking until it is on the wire.
///
/// Called once, from the panic path, after no tick will ever run again - so on an arch that drains
/// its console from the timer the panic message would otherwise sit in a buffer forever. Blocking is
/// correct here and nowhere else: there is nothing left to starve. An arch that does not queue has
/// nothing to flush.
pub fn tx_ring_flush_blocking() {}

/// Page flags this arch wants ADDED when mapping a framebuffer, beyond the neutral set.
///
/// A framebuffer is RAM the display controller scans out, not device registers, and the two want
/// opposite memory types - so the neutral mapper states the intent (`WRITE_COMBINE`) and the arch
/// states what its own page tables need to express it.
///
/// This was `#[cfg(not(target_arch = "x86_64"))] flags |= PageFlags::PWT;` in `task/mod.rs`, with a
/// comment explaining that arm32 and x86 read PCD and PWT in OPPOSITE senses. That is exactly a fact
/// about silicon (26.14) and exactly what does not belong in a neutral file: the note was correct and
/// the placement left a fifth port inheriting arm32's answer by default.
pub fn fb_extra_page_flags() -> page_tables::PageFlags {
    page_tables::PageFlags::PWT
}

/// Devices reached through I/O ports (`DevicePort`, syscall 59): none on this port. `arch/x86_64/device_port.rs` has them.
pub mod device_port {
    pub fn access(_kind: u32, _op: u64, _val: u8) -> crate::task::PortAnswer { crate::task::PortAnswer::Unanswered }
    pub fn release(_kind: u32) {}
    pub fn route(_kind: u32, _core_id: u32) {}
}

pub mod interrupts {
    /// The MSI vector pool is x86-only (`arch/x86_64/interrupts.rs`, step D1b). Neither Pi has one:
    /// a pool hands vectors to devices found on a PCI bus, and there is no PCI bus here to find them
    /// on - `pci::find_by_class` returns `None`, so `task::pci_msi_vector` returns before it ever
    /// consults these. LEN 0 states that plainly ("the pool holds nothing") rather than naming a
    /// range of vectors this arch does not route.
    pub const MSI_POOL_BASE: u8 = 0;
    pub const MSI_POOL_LEN: usize = 0;
    pub use crate::task::scheduler::Armed;
    /// This arch has no sub-tick one-shot wired up, so every request falls through to the tick path -
    /// which is what every port but arm32 did anyway, previously by not being compiled at all.
    /// `Full` is the ANSWER, not a stub: it says "no capacity", which is a state arm32 also reports.
    pub fn hires_arm(_slot: u32, _us: u32) -> Armed { Armed::Full }
    pub fn hires_release(_slot: u32) {}
    /// Nothing is ever armed here, so nothing is pending.
    pub fn hires_pending(_slot: u32) -> bool { false }

    pub const XHCI_MSI_VECTOR: u8 = 0x28;

    /// Vectors for a device class this arch's kernel actually routes, `&[]` where the controller
    /// does not exist here.
    ///
    /// These answer `task::hw_irqs_for`, which used to ask `#[cfg(target_arch)]` directly - one arm
    /// naming the vector and a `not(...)` arm returning `&[]` - for the two classes that only one
    /// port routes. That is the leak CLAUDE.md 4.1 is about: a neutral file knowing which ISA it was
    /// built for, so the NEXT port has to edit it. `XHCI_MSI_VECTOR` beside them was always done the
    /// right way round, which is why these are shaped to match it.
    ///
    /// An IRQ vector is AUTHORITY, not a setting (`hw_irqs_for`'s own header): routing one to a task
    /// is what makes that task receive the device's interrupts. `&[]` therefore means "this arch
    /// routes nothing for that class", which is a refusal, not a default.
    pub const DWC2_VECTORS: &[u8] = &[];
    pub const KEYBOARD_VECTORS: &[u8] = &[];
    /// GENET's macirq on the Pi 4 (SPI 157, mapped to neutral vector 0x2A).
    pub const SOC_NIC_VECTORS: &[u8] = &[super::exceptions::GENET_VECTOR];
    pub const EHCI_MSI_VECTOR: u8 = 0x29;
    /// `DAIF.I` is the IRQ mask. It is a MASK, so **clearing** it enables interrupts and setting it
    /// disables them - the opposite polarity to x86's `IF`, and an easy place to write a plausible
    /// inversion that deadlocks the machine at the first critical section.
    #[cfg(feature = "pi4")]
    pub fn enable_interrupts() {
        // SAFETY: unmasking IRQs at EL1 is architecturally always valid.
        unsafe { core::arch::asm!("msr daifclr, #2", options(nostack)) };
    }
    #[cfg(feature = "pi4")]
    pub fn disable_interrupts() {
        // NOT `nomem`, on purpose: masking interrupts is what protects the memory a critical section
        // touches, so the compiler must not move those accesses across it (backlog/90 D28).
        // SAFETY: masking IRQs at EL1 is architecturally always valid.
        unsafe { core::arch::asm!("msr daifset, #2", options(nostack)) };
    }
    /// Returns whether IRQs were ENABLED, matching the neutral `local_irq_restore(was_enabled)`
    /// contract. Note the inversion: `DAIF.I` set means masked, so "enabled" is the bit being clear.
    #[cfg(feature = "pi4")]
    pub fn local_irq_save() -> bool {
        let daif: u64;
        // SAFETY: reading DAIF is a side-effect-free system-register read.
        unsafe { core::arch::asm!("mrs {}, daif", out(reg) daif, options(nomem, nostack)) };
        disable_interrupts();
        daif & (1 << 7) == 0 // I bit clear == IRQs were enabled
    }
    #[cfg(feature = "pi4")]
    pub fn local_irq_restore(was_enabled: bool) {
        if was_enabled { enable_interrupts(); }
    }
    #[cfg(feature = "pi4")]
    pub fn wait_for_interrupt() {
        // Watch the USB hub's ports from HERE, not from the timer tick.
        //
        // Enumerating a device takes ~100 ms of port resets, descriptor fetches and - for a USB stick -
        // SCSI retries while it finishes coming ready. Doing that inside the tick means that long with
        // interrupts masked, which is not a delay but a **frozen machine**: no scheduling, no console,
        // no liveness stamp. Unplugging a stick did exactly that. The idle loop is interruptible, so
        // the tick keeps running underneath and the work simply takes as long as it takes.
        //
        // Exclusion was a claim flag rather than masking, and the visit was rate-limited to one a
        // second, so an idle machine spent nothing here.
        //
        // Hot-plug is the driver's own outer `'reenum` loop, which is preemptible because it is a
        // task rather than the idle path of a core. Nothing to poll here.
        //
        // CALLED WITH INTERRUPTS MASKED (`idle_mask_before_halt` answers yes below), so this is the
        // arm64 idle sequence Linux's `cpu_do_idle` uses: `wfi` under the mask, then unmask. WFI wakes on
        // an interrupt that is PENDING whether or not PSTATE.I masks it - that is the architectural
        // property the sequence rests on - and the interrupt is then taken the instant the mask clears.
        // A wake that landed between the scheduler's "nothing to run" and this instruction is therefore
        // still pending when `wfi` executes and returns at once, instead of being consumed by the
        // handler beforehand and slept through. Unmasking when already unmasked is harmless, so this
        // holds for a caller that did not mask.
        //
        // A core with nothing to run sends what is waiting for the serial wire before it sleeps, a line a visit:
        // the caller looks for work again between lines, and a core that sent nothing sleeps.
        if super::serial_drain_idle() {
            enable_interrupts();
            return;
        }
        // SAFETY: WFI at EL1 is always valid. It returns on any pending interrupt (or spuriously),
        // so every caller must re-check its condition rather than assume a wake means progress.
        unsafe { core::arch::asm!("wfi", options(nomem, nostack)) };
        enable_interrupts();
    }
    #[cfg(feature = "pi4")]
    /// May the idle loop MASK interrupts, re-check for runnable work, and then halt - relying on the
    /// halt to unmask and halt in one indivisible step?
    ///
    /// This exists to close a lost-wakeup window, and the answer is a property of the silicon, so each
    /// arch answers for itself rather than inheriting x86's. The window: the idle loop asks `pick_next`
    /// for work, is told there is none, and halts. With interrupts ENABLED across that gap, a wake
    /// landing in it is taken and consumed BEFORE the halt - and the halt then sleeps through the very
    /// event it was told about, until the next timer tick. An idle core's tick is deliberately slowed to
    /// about a second, so the cost of losing one is about a second.
    ///
    /// x86 says yes: `sti; hlt` is architecturally atomic, so masking first, re-checking, and then
    /// executing it cannot lose an interrupt raised in between - it is latched while masked and taken
    /// the instant `sti` retires.
    ///
    /// This port said NO when the question was written, for a reason that was true then: both ARM ports
    /// did real work inside `wait_for_interrupt` (draining the UART so a keystroke could wake a blocked
    /// shell, watching hub ports so a replug was noticed), and that work needed interrupts enabled.
    /// On the Pi 4 that work is gone - the USB stack and the terminal are services now, and the halt
    /// above is a bare `wfi` whose own comment says "nothing to poll here" - but the answer was never
    /// revisited, and on 2026-09-30 the window it leaves was measured: `net-stack` in its polling mode
    /// blocks and wakes every 20-100 ms on core 1, the core idles hundreds of times a minute, and a
    /// cross-core wake (the radio answering `nic-driver` from core 3, or core 0's deadline scan waking
    /// `net-stack`) fell into the gap almost every time. `nic-driver` woke to serve each request about
    /// 950 ms after it was sent, every wake on a one-second grid, and `ping` over the radio ran at one
    /// echo every three seconds - the x86 "slow filesystem" of August, on this board, one core over.
    ///
    /// So this port says YES now, by the arm64 idiom rather than x86's: mask, re-check, `wfi` (which
    /// wakes on a pending interrupt even under the mask), unmask - see `wait_for_interrupt`.
    pub fn idle_mask_before_halt() -> bool { true }

    /// The idle loop may `wfi`: the generic timer keeps ticking through it, so a halted core is woken
    /// by its own 100 Hz tick even if nothing else ever targets it.
    #[cfg(feature = "pi4")]
    pub fn idle_can_halt() -> bool { true }

    #[cfg(not(feature = "pi4"))]
    pub fn enable_interrupts() {}                            // msr daifclr
    #[cfg(not(feature = "pi4"))]
    pub fn disable_interrupts() {}                           // msr daifset
    #[cfg(not(feature = "pi4"))]
    pub fn local_irq_save() -> bool { false }                // mrs DAIF
    #[cfg(not(feature = "pi4"))]
    pub fn local_irq_restore(was_enabled: bool) {}
    #[cfg(not(feature = "pi4"))]
    pub fn wait_for_interrupt() {}                           // wfi
    #[cfg(not(feature = "pi4"))]
    pub fn idle_mask_before_halt() -> bool { false }
    /// The stub arch layer cannot wake a halted core, so its idle loop must not halt.
    #[cfg(not(feature = "pi4"))]
    pub fn idle_can_halt() -> bool { false }
    pub fn send_eoi() {}                                     // GIC EOIR
    /// No software-injected interrupt here; `FireIrq` answers -1 (backlog/90 D27).
    pub fn fire_test_irq(irq: u8) -> bool { false }
}

// ---------------------------------------------------------------------------
/// On the Pi 4 the neutral scheduler's context switch IS the real, hardware-proven one in `context`
/// (milestone 5: callee-saved integers, `d8`-`d15`, SP, plus the `TTBR0_EL1` swap SEC-26 requires).
/// The stub below remains for the QEMU `virt` boundary-demarcation build, which only has to compile.
#[cfg(feature = "pi4")]
pub use context as context_switch;

#[cfg(not(feature = "pi4"))]
pub mod context_switch {
    // AArch64: callee-saved x19-x28, fp/lr, sp + the page-table base. Field names kept x86-ish for the
    // stub compile; a real port renames them (and `cr3` in the neutral scheduler is a leak to address).
    #[repr(C)]
    pub struct TaskContext {
        pub rbx: u64, pub rbp: u64, pub r12: u64, pub r13: u64, pub r14: u64, pub r15: u64,
        pub rip: u64, pub rsp: u64, pub cr3: u64,
    }
    impl TaskContext {
        /// All-zero context. Neutral code builds zero contexts via this, naming no register.
        pub const ZERO: Self = Self { rbx: 0, rbp: 0, r12: 0, r13: 0, r14: 0, r15: 0, rip: 0, rsp: 0, cr3: 0 };

        pub unsafe fn new_kernel(entry: unsafe extern "C" fn() -> !, stack_top: *mut u8, cr3: u64) -> Self {
            Self { rbx: 0, rbp: 0, r12: 0, r13: 0, r14: 0, r15: 0, rip: entry as u64, rsp: stack_top as u64, cr3 }
        }
        pub unsafe fn new_user(kernel_stack_top: *mut u8, user_entry: u64, user_stack_top: u64, cr3: u64) -> Self {
            Self { rbx: 0, rbp: 0, r12: 0, r13: 0, r14: 0, r15: 0, rip: user_entry, rsp: kernel_stack_top as u64, cr3 }
        }
    }
    pub unsafe extern "C" fn switch_context(current: *mut TaskContext, next: *const TaskContext) {}
}

// ---------------------------------------------------------------------------
pub mod rtc {
    pub use crate::clock::epoch_secs;
    pub fn capture_boot_time() {}
    pub fn boot_datetime() -> u64 { 0 }
    /// The packed hardware wall-clock datetime (query 11): 0, because the Pi 4 has no RTC. The wall clock
    /// on this board is the `time` service's, from the network. The kernel's network-set anchor, and the
    /// function that wrote it, had no caller after clock slice 3 and went with the dead
    /// authority that gated it (backlog/fixed/59).
    pub fn read_datetime() -> u64 { 0 }
    /// Seconds since the Unix epoch - or, on a board with no clock, seconds since boot.
    ///
    /// **The Pi 4 has no RTC.** Returning a constant 0 made this read as 1970 and, worse, made `uptime`
    /// stand still and `date epoch` report a negative year-0 timestamp: a machine that had been up for
    /// twenty minutes insisted it had been up for none. Seconds-since-boot is not the wall clock, but it
    /// is MONOTONIC and it is true, which is what everything measuring a duration actually needs. The
    /// wall clock is the `time` service's, from the network, as on the Pi 2.
    pub fn now_epoch_monotonic() -> i64 { super::timer::secs_since_boot() }
}

// ---------------------------------------------------------------------------
/// The Pi 4 has GENET on the SoC. Presence is what the boot probe found - the flag it used to
/// set was `pci::NIC_FOUND`, which put a non-PCI device into a PCI variable and is exactly the
/// conflation step D removes.
/// Which system-on-chip this is (`task::soc`): the `pi4` build is the Raspberry Pi 4's, a BCM2711 (and QEMU's
/// `raspi4b`, which models one); without it this port is QEMU's `virt`, which has none.
pub fn soc() -> u32 {
    if cfg!(feature = "pi4") { crate::task::soc::BCM2711 } else { crate::task::soc::NONE }
}

/// The PCI device the kernel keeps for its serial console: none, it is on no bus here.
pub fn serial_console_bdf() -> Option<u32> { None }
/// A file this machine was started from. The boot firmware here does not say where it put any.
pub fn boot_file(_which: usize) -> &'static [u8] { &[] }

pub fn soc_nic() -> u32 {
    if GENET_PRESENT.load(core::sync::atomic::Ordering::Acquire) { crate::task::soc_nic::GENET }
    else { crate::task::soc_nic::NONE }
}

/// Is a device of this fixed kind (`task::kind`) on this board - answered by KIND, never by the name of a
/// service (`docs/audio.md`, "No service names in the kernel"). The audio jack (`AUDIO_PWM`): the Pi 4 has
/// PWM1's two channels on GPIO 40 (right) and 41 (left), through the board's filter to the 3.5 mm jack.
/// Only where the boot probe found PWM1 answering (`pwm_probe`): not QEMU's `raspi4b`, which models
/// none, and not the `virt` variant, which has no Pi peripherals at all.
pub fn fixed_device_present(kind: u32) -> bool {
    use crate::task::kind as k;
    match kind {
        #[cfg(feature = "pi4")]
        k::AUDIO_PWM => PWM_PRESENT.load(core::sync::atomic::Ordering::Acquire),
        #[cfg(feature = "pi4")]
        k::WIFI_SDIO => sdio::radio_present(),
        _ => false,
    }
}

/// The clock manager's PWM pair and the GPIO registers the jack needs (BCM2711 peripherals). Every
/// clock-manager write carries the password in the top byte, or the block ignores it.
#[cfg(feature = "pi4")]
const CM_PWMCTL: usize = 0xFE10_10A0;
#[cfg(feature = "pi4")]
const CM_PWMDIV: usize = 0xFE10_10A4;
#[cfg(feature = "pi4")]
const CM_PASSWORD: u32 = 0x5A << 24;
/// PLLD, 750 MHz on this board: the steady source. PLLC is the core clock and moves with it.
#[cfg(feature = "pi4")]
const CM_SRC_PLLD: u32 = 6;
/// PLLD's rate on this board.
#[cfg(feature = "pi4")]
const PLLD_HZ: u32 = 750_000_000;
#[cfg(feature = "pi4")]
/// The PWM clock's integer divider for `hz` from PLLD: `None` when PLLD does not divide into it exactly or the
/// divider is outside its 12-bit field. A rate the clock cannot make is refused, never approximated. The rate is
/// the driver's, from its contract (`hw_clock_hz`); the kernel chose the divider itself until 2026-12-14 (26.10,
/// backlog/fixed/130).
fn audio_pwm_divider(hz: u32) -> Option<u32> {
    if hz == 0 || PLLD_HZ % hz != 0 { return None; }
    let d = PLLD_HZ / hz;
    (1..=4095).contains(&d).then_some(d)
}

/// Make the audio jack usable, as part of granting it: route its two pins to PWM1 and start the PWM
/// clock. Both live in SHARED blocks - every pin's function in the GPIO page, every clock in the clock
/// manager's - so the kernel does them here, as it powers the SD domain before granting the radio's
/// window, and the driver is granted only the PWM block and the DMA engine (CLAUDE.md 12.3, as amended
/// for audio). The PWM1 DMA request is muxed with DSI0, and its reset value already selects PWM1.
///
/// Circle's sequence (`lib/gpioclock.cpp`): kill the clock and wait for BUSY to clear, set the divider,
/// set the source, then enable. The BUSY wait is bounded and its failure reported, not fatal.
#[cfg(feature = "pi4")]
fn audio_jack_prepare(divi: u32) -> bool {
    // SAFETY: GPFSEL4, GPIO_PUP_PDN_CNTRL_REG2 and the clock manager's PWM pair are BCM2711 MMIO reached
    // through `mmio()`. Read-modify-write of GPFSEL4 and the pull register changes only pins 40 and 41;
    // CM_PWMCTL/DIV belong to the PWM clock alone.
    unsafe {
        let fsel4 = mmio(GPIO_BASE + 0x10) as *mut u32;
        let mut v = fsel4.read_volatile();
        v = (v & !((7 << 0) | (7 << 3))) | (4 << 0) | (4 << 3); // GPIO40, GPIO41 -> ALT0 = PWM1
        fsel4.write_volatile(v);
        // No pull on either: outputs now. REG2 covers GPIO32-47, two bits a pin.
        let pud2 = mmio(GPIO_BASE + 0xEC) as *mut u32;
        let p = pud2.read_volatile() & !((3 << 16) | (3 << 18));
        pud2.write_volatile(p);

        let ctl = mmio(CM_PWMCTL) as *mut u32;
        let div = mmio(CM_PWMDIV) as *mut u32;
        ctl.write_volatile(CM_PASSWORD | (1 << 5)); // KILL
        let mut stopped = false;
        for _ in 0..1_000_000 {
            if ctl.read_volatile() & (1 << 7) == 0 { stopped = true; break; } // BUSY clear
        }
        div.write_volatile(CM_PASSWORD | (divi << 12));
        for _ in 0..1000 { core::hint::spin_loop(); }
        ctl.write_volatile(CM_PASSWORD | CM_SRC_PLLD);
        for _ in 0..1000 { core::hint::spin_loop(); }
        ctl.write_volatile(CM_PASSWORD | CM_SRC_PLLD | (1 << 4)); // ENAB
        stopped
    }
}
static GENET_PRESENT: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

pub mod pci {
    use core::sync::atomic::{AtomicBool, AtomicU32};
    use portable_atomic::AtomicU64;

    /// No EHCI on this port - the Pi 4's USB is the VL805 xHCI.
    pub fn ehci() -> Option<PciDevice> { None }
    /// The Pi 4's USB host is a VL805 xHCI over PCIe, not a DWC2.
    /// Not a scan result: there is no bus to scan for an on-SoC part, which is why
    /// `HwClass::found` asked `cfg!(target_arch = "arm")` here before this existed.
    pub fn dwc2_present() -> bool { false }

    /// Take the EHCI controller off the firmware, if this arch's firmware ever held it.
    ///
    /// A no-op where there is no BIOS to hand off from. `task/mod.rs` called it under
    /// `#[cfg(target_arch = "x86_64")]`, which is a fact about firmware written into a neutral file.
    pub fn ehci_bios_handoff(_bdf: u32) {}

    /// The xHCI controller on this machine, from the generic table - `None` if there is none.
    ///
    /// Replaces `XHCI_FOUND`/`XHCI_MMIO_BASE`/`XHCI_IRQ`/`XHCI_BDF` and, with them, a four-entry array of
    /// every xHCI on the bus plus a picker that took index 0. The comment above that picker said what it
    /// was: "a general design would enumerate every controller + device and bind by class". This is that
    /// design, and it is one line, because `find_by_class` already returns the first match - the pick the
    /// array existed to make.
    ///
    /// The kernel choosing WHICH of several controllers a driver gets is exactly the interpretation step D
    /// removes. Where there is more than one, the supervisor supplies a BDF and that wins (D3); this
    /// answers only "is there one, and what is it" when nobody said.
    pub fn xhci() -> Option<PciDevice> { find_by_class(0x0C_03_30) }

    /// The Pi 4 HAS PCIe and a real table - what it has NOT is a PCI ethernet controller. GENET is on the
    /// SoC (`soc_nic`), so a class lookup is the right question and `None` is the right
    /// answer. (This comment previously said "no PCI on this port", copied from the arm32 stub where
    /// it is true; here it was not, and a false statement in a comment is a trap for whoever reads it
    /// next looking for the table that does exist twenty lines below.)
    pub fn nic() -> Option<PciDevice> { None }
    /// The xHCI soldered to this board's SoC, offered as a window; `None`: none here (backlog/fixed/130).
    pub fn xhci_on_soc() -> Option<PciDevice> { None }
    /// The ethernet MAC soldered to this board's SoC, offered as a window; `None`: none here, or a fixed block the
    /// arch maps by kind instead (backlog/fixed/130).
    pub fn nic_on_soc() -> Option<PciDevice> { None }
    /// Sized BAR lengths, [device][bar] by table index; 0 = not sized yet. A BAR's size is fixed by the
    /// device, so it is measured once, on the first grant, and reused by every respawn.
    static DEV_BAR_LEN: [AtomicU64; MAX_DEVICES * 6] = [const { AtomicU64::new(0) }; MAX_DEVICES * 6];

    /// The length of memory BAR `ix` of `d`, in bytes, or 0 when it cannot be told - then the spawn maps
    /// the fixed 64 KiB window and says so. Measured by `pcie::bar_len`, the standard probe on this root
    /// complex's config pair, so the window a driver is granted is its device's BAR (backlog/fixed/85, as x86's
    /// since backlog/fixed/80 K1).
    pub fn bar_len(d: &PciDevice, ix: usize) -> u64 {
        use core::sync::atomic::Ordering;
        if ix >= 6 || d.index >= MAX_DEVICES || d.bar[ix] == 0 { return 0; }
        let slot = &DEV_BAR_LEN[d.index * 6 + ix];
        let known = slot.load(Ordering::Relaxed);
        if known != 0 { return known; }
        // Only the `pi4` build has a root complex to ask; any other aarch64 build keeps the fixed window.
        #[cfg(feature = "pi4")]
        let len = super::pcie::bar_len(d.bdf, ix);
        #[cfg(not(feature = "pi4"))]
        let len = 0;
        slot.store(len, Ordering::Relaxed);
        len
    }
    pub fn first_memory_bar(_d: &PciDevice) -> u64 { 0 }

    // ---- The generic device table (step D1). See `arch/x86_64/pci.rs` for the real one.
    /// One device as the bus reports it. Same shape on every arch so the spawn path is arch-neutral.
    #[derive(Clone, Copy)]
    pub struct PciDevice {
        pub index: usize,
        pub bdf: u32,
        pub class_code: u32,
        pub bar: [u64; 6],
        pub irq_line: u8,
        pub vendor: u16,
        pub device: u16,
    }
    /// The Pi 4 has PCIe (the VL805 hangs the USB-A ports off it), so unlike arm32 this table is
    /// REAL - filled by `pcie::init` as it walks the bridge (step D1 for this port).
    ///
    /// Small because the bus is: the Pi 4's root complex carries one device. 8 leaves room for a
    /// board that carries more without pretending the machine is a PC.
    pub const MAX_DEVICES: usize = 8;

    static DEV_BDF:   [AtomicU32; MAX_DEVICES] = [const { AtomicU32::new(0xFFFF) }; MAX_DEVICES];
    static DEV_CLASS: [AtomicU32; MAX_DEVICES] = [const { AtomicU32::new(0) }; MAX_DEVICES];
    static DEV_BARS:  [AtomicU64; MAX_DEVICES * 6] = [const { AtomicU64::new(0) }; MAX_DEVICES * 6];
    static DEV_IRQ:   [core::sync::atomic::AtomicU8; MAX_DEVICES] =
        [const { core::sync::atomic::AtomicU8::new(0) }; MAX_DEVICES];
    static DEV_VEN:   [AtomicU32; MAX_DEVICES] = [const { AtomicU32::new(0) }; MAX_DEVICES];
    pub static DEVICE_COUNT: AtomicU32 = AtomicU32::new(0);

    /// Record one device exactly as the bus reported it. Called by `pcie::init` for EVERY device it
    /// meets, before any per-class branch decides whether it is one this kernel cares about - that
    /// order is the point: a table built from what the bus says is a table that can serve a driver
    /// for a device the kernel has no name for.
    pub fn record_device(bdf: u32, class_code: u32, bars: [u64; 6], irq_line: u8,
                         vendor: u16, device: u16) {
        use core::sync::atomic::Ordering;
        let n = DEVICE_COUNT.load(Ordering::Relaxed) as usize;

        // UPDATE IN PLACE if this BDF is already recorded, rather than appending a second entry.
        //
        // This port records each device TWICE on purpose: once from raw config space as the scan
        // meets it, and again for the controller it drives once this code has ASSIGNED that device's
        // BAR (the firmware here assigns none). Appending both would leave two rows for one device
        // with `find_by_class` returning the FIRST - the one whose BAR0 is still 0 - so every lookup
        // would hand back the useless row and the driver would get no mapping.
        let existing = (0..n.min(MAX_DEVICES)).find(|&i| DEV_BDF[i].load(Ordering::Relaxed) == bdf);
        let slot = match existing {
            Some(i) => i,
            None if n < MAX_DEVICES => { DEVICE_COUNT.store(n as u32 + 1, Ordering::Relaxed); n }
            None => {
                crate::kprintln!("pcie: device table full ({}) - {:#06x} class {:#08x} NOT recorded",
                                 MAX_DEVICES, bdf, class_code);
                return;
            }
        };
        let n = slot;
        DEV_BDF[n].store(bdf, Ordering::Relaxed);
        DEV_CLASS[n].store(class_code, Ordering::Relaxed);
        for (i, b) in bars.iter().enumerate() { DEV_BARS[n * 6 + i].store(*b, Ordering::Relaxed); }
        DEV_IRQ[n].store(irq_line, Ordering::Relaxed);
        DEV_VEN[n].store(((vendor as u32) << 16) | device as u32, Ordering::Relaxed);
    }

    /// The `n`th device the scan found, or `None`.
    pub fn device_at(n: usize) -> Option<PciDevice> {
        use core::sync::atomic::Ordering;
        if n >= DEVICE_COUNT.load(Ordering::Relaxed) as usize { return None; }
        let vd = DEV_VEN[n].load(Ordering::Relaxed);
        let mut bar = [0u64; 6];
        for (i, b) in bar.iter_mut().enumerate() { *b = DEV_BARS[n * 6 + i].load(Ordering::Relaxed); }
        Some(PciDevice {
            index:      n,
            bdf:        DEV_BDF[n].load(Ordering::Relaxed),
            class_code: DEV_CLASS[n].load(Ordering::Relaxed),
            bar,
            irq_line:   DEV_IRQ[n].load(Ordering::Relaxed),
            vendor:     (vd >> 16) as u16,
            device:     vd as u16,
        })
    }

    /// The FIRST device whose class code matches, or `None`. Same rule as x86: first, not best - a
    /// driver that must have a SPECIFIC instance names a BDF, which is what `device_at` is for.
    pub fn find_by_class(class_code: u32) -> Option<PciDevice> {
        use core::sync::atomic::Ordering;
        let n = DEVICE_COUNT.load(Ordering::Relaxed) as usize;
        (0..n.min(MAX_DEVICES)).find_map(|i| match device_at(i) {
            Some(d) if d.class_code == class_code => Some(d),
            _ => None,
        })
    }

    pub fn init() {}
    pub fn clear_bus_master(bdf: u32) {}
    pub fn set_bus_master(bdf: u32) {}
    pub fn set_power_d0(bdf: u32) {}
    pub fn xhci_bios_handoff() {}
    pub fn ehci_flr_probe() {}
    pub fn program_msi(_bdf: u32, _vector: u8, _dest: u8) -> bool { false }
    pub fn program_msix(_bdf: u32, _vector: u8, _dest: u8) -> bool { false }
    /// No LAPIC on ARM; the pool is x86-only until this port grows a generic MSI path.
    pub fn msi_dest_lapic(_core_id: u32) -> u8 { 0 }
    pub fn program_ehci_msi(_core_id: u32, _bdf: u32) -> bool { false }
    pub fn route_ehci_intx(_bdf: u32) {}
}

// ---------------------------------------------------------------------------
pub mod iommu {
    pub fn detect(rsdp_addr: u64, hhdm: u64) {}
    pub fn bringup(hhdm: u64) {}
    pub fn confine_device(bdf: u32, arena_phys: u64, arena_len: u64) -> bool { false }
    pub fn release_device(bdf: u32) {}
    pub fn drain_event_log() {}
}

// ---------------------------------------------------------------------------
/// Masking a device interrupt while a userspace driver handles it.
///
/// Named `ioapic` because that is the x86 mechanism the neutral layer calls through; here it is the
/// GIC distributor. The neutral `interrupt::route::deliver` masks a source before handing it to a
/// driver, and the driver unmasks with the `IrqUnmask` syscall once it has cleared the device's own
/// status register.
///
/// These were EMPTY STUBS, and that was survivable for exactly one reason: the only interrupt routed
/// to userspace on this port is the xHCI's MSI, which is edge-triggered and needs no masking. A
/// LEVEL-triggered source is different - its line stays asserted until the device is acked, and the
/// kernel cannot ack it because the register lives in MMIO only the driver maps. Deliver, return,
/// re-enter, forever.
///
/// ## Why the table carries a trigger mode
///
/// Masking an EDGE source would be actively harmful, not merely useless: the xHCI service does not
/// call `irq_unmask` (it has never needed to), so masking its vector would stop USB interrupts after
/// the first one and silently return the driver to polling. So the mask is applied ONLY to vectors
/// registered as level-triggered. Edge vectors are recorded too, rather than omitted, so the table
/// states the fact instead of leaving it to a missing entry.
pub mod ioapic {
    use core::sync::atomic::{AtomicU32, Ordering};

    /// One slot per routed device interrupt. Four is more than this board uses; a fixed table keeps
    /// the bound readable and needs no allocator (§26.6).
    const MAX_ROUTES: usize = 4;
    /// Packed `vector | intid << 8 | level << 24`, or 0 for an empty slot. Vector 0 is not routable,
    /// so 0 is unambiguous as "empty".
    static ROUTES: [AtomicU32; MAX_ROUTES] = [
        AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0),
    ];

    pub fn init() {}

    /// Record that neutral `vector` is GIC `intid`, and whether it is level-triggered.
    ///
    /// Returns false if the table is full - loudly at the call site rather than silently dropping a
    /// route, which would present as an interrupt that is simply never masked.
    pub fn register_route(vector: u8, intid: u32, level: bool) -> bool {
        let packed = vector as u32 | (intid << 8) | ((level as u32) << 24);
        for slot in ROUTES.iter() {
            if slot.compare_exchange(0, packed, Ordering::Release, Ordering::Relaxed).is_ok() {
                return true;
            }
        }
        false
    }

    fn lookup(vector: u8) -> Option<(u32, bool)> {
        for slot in ROUTES.iter() {
            let v = slot.load(Ordering::Acquire);
            if v != 0 && (v & 0xFF) as u8 == vector {
                return Some(((v >> 8) & 0xFFFF, v & (1 << 24) != 0));
            }
        }
        None
    }

    pub fn mask_vector(vector: u8) {
        if let Some((intid, level)) = lookup(vector) {
            // Edge sources are left alone - see the module doc. This is the line that keeps the
            // working xHCI path working.
            if level {
                super::gic::disable(intid);
            }
        }
    }

    pub fn unmask_vector(vector: u8) {
        if let Some((intid, level)) = lookup(vector) {
            if level {
                super::gic::enable(intid);
            }
        }
    }
}

// ---------------------------------------------------------------------------
pub mod ap_boot {
    pub unsafe fn start_all_aps(boot_info: &super::BootInfo) -> u32 { 0 }
}

/// Must a driver's DMA arena be mapped UNCACHED on this architecture?
///
/// AArch64 DMA is NOT coherent (SEC-28). The arena is mapped UNCACHED so a userspace driver
/// cannot silently exchange stale data with its device - the in-kernel GENET driver hit exactly that
/// and needed explicit `dma_sync` on every buffer; a service has no such primitive, so the mapping
/// must remove the need rather than rely on the driver author remembering.
pub const DMA_ARENA_UNCACHED: bool = true;
/// Make a driver's DMA arena, just zeroed through the kernel's own mapping, what the driver and its device read
/// (`task::spawn_service_with_image`). The kernel's mapping is cacheable and the driver's is not, so the zeroes
/// sit in dirty lines the driver cannot see, and a line evicted later would be written over whatever the device
/// had put there since. Cleaned and invalidated to the point of coherency, before the driver ever runs.
pub fn publish_dma_arena(phys: u64, len: usize) {
    mmu::dma_sync(page_tables::get_hhdm_offset() + phys, len);
}

/// Where a driver's DMA arena is mapped in ITS address space.
///
/// Per-arch because it is an ADDRESS, and an address is only meaningful in an address space that can
/// hold it. The shared constant was `0x2_0000_0000`, an x86_64 value: on ARMv7 that is above the 32-bit
/// ceiling, and the mapper truncated it to 0, laying the arena over the kernel's low megabyte.
pub const DRIVER_DMA_VA: u64 = 0x2_0000_0000;
