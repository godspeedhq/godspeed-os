// SPDX-License-Identifier: GPL-2.0-only
//! s390x (IBM Z) arch layer - STUB scaffold. The FIFTH ISA, and the first BIG-ENDIAN one.
//!
//! Same `arch::imp` surface; the neutral kernel compiles for s390x with only this file written - the
//! boundary generalised to a big-endian mainframe ISA. The console is SCLP (a Service-Call protocol),
//! not a memory-mapped UART, so `sclp_putc` is a real (still-stubbed) body, not a register poke.
//!
//! **BEFORE YOU WRITE THE TRAP HANDLER, read "How an arch implementation HALTS THE MACHINE" in
//! `kernel/src/arch/README.md`.** The single most expensive bug on the RISC-V port was a fault
//! report that could itself fault: the handler re-entered, reported, faulted, forever - no output,
//! no panic, one hart dark. The re-entrancy guard belongs in the handler from the first line of it,
//! not after the first mystery halt, and the second report must say the least it possibly can
//! through the lock-free writer below and then stop.

#![allow(unused_variables, dead_code)]

use core::sync::atomic::{AtomicU32, AtomicBool, Ordering};

// ============================ Boot bring-up (QEMU s390-ccw) ============================
/// Write one byte to the SCLP console. STUB for now (SCLP needs an SCCB + Service Call); the boundary
/// compile test does not need it, and the visible boot is the follow-up. Kept as the seam for output.
fn sclp_putc(_b: u8) { /* TODO: SCLP SCCB + service call (0xb220) */ }

/// ELF entry - QEMU loads the kernel and IPLs to here. s390x: r15 = stack pointer (with a 160-byte ABI
/// register save area below it). Set the stack and call Rust. Big-endian; softfloat (no FP setup).
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.boot"]
pub unsafe extern "C" fn _start() -> ! {
    core::arch::naked_asm!(
        "larl %r15, __stack_top",            // r15 = &__stack_top
        "aghi %r15, -160",                   // s390x ABI: 160-byte register save area below sp
        "brasl %r14, {main}",                // call s390_boot_main
        "0:",
        "j 0b",
        main = sym s390_boot_main,
    )
}

/// Rust side of boot. Milestone (follow-up): drive the SCLP console. For now it reaches Rust and halts;
/// the compile test already proves the boundary (and that the neutral kernel compiles big-endian).
extern "C" fn s390_boot_main() -> ! {
    for &b in b"GodspeedOS s390x: _start reached, neutral kernel linked (big-endian, FIFTH arch). SCLP console TBD.\n" {
        sclp_putc(b);
    }
    loop { core::hint::spin_loop(); }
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
pub fn ap_count() -> usize { 0 }
pub fn init(boot_info: &BootInfo) { unimplemented!("s390x::init") }
pub fn init_timer() { unimplemented!("s390x::init_timer") }
pub fn ap_init(core_id: u32) { unimplemented!("s390x::ap_init") }

pub use interrupts::{disable_interrupts, enable_interrupts, wait_for_interrupt, local_irq_save, local_irq_restore};
pub use page_tables::{read_page_table_base, write_page_table_base, invalidate_tlb_page};
/// Non-PCI fixed-physical peripheral MMIO grant (ARM Pi path); no fixed windows on this arch stub.
pub fn map_fixed_device(_pt: &mut page_tables::PageTable, _kind: u32, _param: u32) -> Option<(u64, u64)> { None }

// No hardware-RNG backend exposed on this arch yet (x86 RDRAND is a trivial follow-up).
pub fn hw_random() -> Option<u32> { None }

/// Device power behind a fixed peripheral window (`DevicePower`, syscall 54): none on this port. The
/// boards with it are the Pi 4 (`arch/aarch64`, WL_ON), whose radio's power is WL_ON on the firmware's
/// GPIO expander, and the VisionFive 2 Lite (`arch/riscv64`, the radio's power pin). `false` is the honest answer; the syscall reports it as "no control over it".
pub fn device_power_control(_kind: u32) -> bool { false }
pub fn device_power(_kind: u32, _on: bool) -> bool { false }

/// The Arm cores' clock (`CpuClock`, syscall 55): no control on this port. The one Arm board with it is the
/// Pi 4 (`arch/aarch64`), whose firmware takes a rate request over the mailbox. `None` is the honest
/// answer; the syscall reports it as "no control over its clock".
pub fn cpu_clock(_max: bool) -> Option<u32> { None }
// No GPIO on this arch (the ARM `gpio` shell command is Pi-only).
pub fn gpio_op(_op: u32, _pin: u32) -> i64 { -1 }
pub use syscall_entry::{read_cycle_counter, read_user_bytes, validate_user_ptr, write_user_bytes};

/// Switch to a new stack top - r15 on this ISA. `#[inline(always)]` for the same reason as x86.
/// Unimplemented on this stub.
/// # Safety: caller guarantees `top` is a valid aligned stack top; nothing live is on the old stack.
#[inline(always)]
pub unsafe fn switch_to_boot_stack(top: u64) { unimplemented!("s390x::switch_to_boot_stack") }

/// The ELF `e_machine` and `EI_CLASS` this arch's service binaries carry (S/390, ELFCLASS64).
/// The neutral loader checks a candidate ELF against these, so it can parse a 32-bit ARM
/// service ELF or a 64-bit one without any arch-specific code in the loader itself.
pub const ELF_MACHINE: u16 = 22;
pub const ELF_CLASS: u8 = 2; // 1 = ELFCLASS32, 2 = ELFCLASS64

/// A11-1 hook: called from the timer tick on every core so a panic can stop the machine, not just the
/// panicking core. See the aarch64 implementation for the shape (a published flag, checked here).
///
/// **STUB: a no-op here means the panic on another core never reaches this one.** Pairs with
/// `halt_all_cores` below and is useless until that signals anybody. `arch/README.md`, item 5.
pub fn panic_halt_check() {}

/// Stop EVERY core, not just this one. Called from the panic path (§6.2, §19).
///
/// **STUB, and the consequence is the point: a panic on one core currently leaves the others
/// RUNNING**, executing against whatever state the panic was about - a machine in an undefined
/// state, reporting nothing. This spins the CALLER and signals nobody.
///
/// A real body must reach the other cores (IPI, SBI HSM, SGI - whatever this ISA has), and it must
/// do so BEFORE SMP is enabled, not after. See "How an arch implementation HALTS THE MACHINE" in
/// `kernel/src/arch/README.md`, item 5.
pub fn halt_all_cores() -> ! { loop { core::hint::spin_loop(); } }
pub fn hardware_reset() -> ! { loop { core::hint::spin_loop(); } }
/// `PowerOff` (syscall 56): this port has no route, and says so; the caller halts every core.
pub fn power_off() -> &'static str { "this port has no way to turn the machine off" }

// ---- Serial / console (s390x SCLP console; stubbed - see sclp_write) ----
pub fn serial_write_byte(b: u8) { sclp_putc(b); }
pub fn serial_write_bytes_lockfree(s: &[u8]) { for &b in s { sclp_putc(b); } }
pub fn console_write_bytes_gated(s: &[u8], to_fb: bool) {}
pub fn set_console_echo(on: bool) -> bool { false }
pub fn claim_console_foreground(task_slot: u32) -> bool { false }
pub fn release_console_foreground() -> bool { false }
pub fn release_console_foreground_if_owner(task_slot: u32) {}
pub fn console_foreground_allows(task_slot: u32) -> bool { true }
pub fn console_boot_complete() -> bool { false }
pub fn console_push_byte(b: u8) {}
pub fn set_input_ready() {}
pub fn input_ready() -> bool { false }
pub fn com2_init() {}
pub fn com2_try_read_byte() -> Option<u8> { None }
pub fn uart_rx_pop() -> Option<u8> { None }
pub fn uart_rx_poll() {}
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
    pub fn tsc_ticks_per_quantum() -> u64 { 0 }
    pub unsafe fn rearm_tsc_deadline() {}
    pub unsafe fn apic_send_eoi() {}
    pub unsafe fn get_lapic_id() -> u32 { 0 }
    pub unsafe fn send_ipi_to_lapic(lapic_id: u32, vector: u8) {}
    pub unsafe fn set_tss_rsp0(core_id: usize, rsp: u64) {}
}

// ---------------------------------------------------------------------------
/// Hook called when the scheduler commits a **user** task. x86 ignores it; ARM records the slot so the
/// timer runs its syscalls atomically. Nothing to do on this stub yet.
pub fn note_user_task(_slot: usize) {}

// --- Boot/panic console floor backend (`crate::bootcon`) ---
// The kernel's boot/panic floor owes each arch one item (see `crate::bootcon`). No framebuffer is
// mapped on this stub, so the console never initialises and every entry point no-ops.

/// Publish a written rectangle. Nothing to publish yet.
pub fn fb_commit(
    _base: usize, _pitch: usize, _bpp: usize,
    _x: usize, _y: usize, _w: usize, _h: usize,
) {}

pub mod page_tables {

    /// Arch hook run once a service's address space is built. x86 needs nothing; ARM clones the kernel
    /// identity mapping into it. Its other job is the one below:
    ///
    /// Make a service's freshly written TEXT visible to the INSTRUCTION fetcher, on every hart that
    /// could run it.
    ///
    /// **STUB, and this is the one that executes GARBAGE rather than failing.** A loader writes text
    /// through the DATA path; on a split-cache arch the instruction fetcher does not see it, and a
    /// sync instruction is often HART-LOCAL - so a core that did not run the loader executes whatever
    /// its I-cache still holds, which is a DEAD service's text out of a recycled frame.
    ///
    /// Boot spawns look fine; only RESPAWNS fail, because a boot spawn gets fresh frames. The
    /// signature is unmistakable once known: the same faulting PC every time, only on SOME cores, and
    /// the PC disassembles mid-instruction.
    ///
    /// x86-64 is a legitimate no-op here (coherent with respect to instruction fetch). **Copying that
    /// no-op onto a weak arch is the mistake.** See `arch/README.md`, item 3, and
    /// `arch/aarch64/mod.rs` / `arch/arm/page_tables.rs` for real bodies.
    ///
    /// # Safety
    /// `_root` must be a page-table root this task owns.
    pub unsafe fn finalize_service_address_space(_root: u64) {}

    /// Free a task's page-table root and the structure below it, at task death.
    ///
    /// # Safety
    /// `_root` must belong to a task already marked Dead that no core is running or still leaving.
    pub unsafe fn free_page_table_root(_root: u64) {}

    use crate::memory::frame::{Frame, PhysAddr};

    pub const PAGE_SIZE: usize = 4096;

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

    pub struct PageTable { root: u64 }
    impl PageTable {
        pub fn new() -> Result<Self, MapError> { unimplemented!() }
        pub fn map(&mut self, virt: VirtAddr, phys: PhysAddr, flags: PageFlags) -> Result<(), MapError> { unimplemented!() }
        pub fn unmap(&mut self, virt: VirtAddr) -> Result<Frame, MapError> { unimplemented!() }
        pub fn cr3_value(&self) -> u64 { self.root }
        pub fn into_cr3(self) -> u64 { self.root }
    }

    pub const PHYS_IS_IDENTITY: bool = false;
    /// The lowest physical address the frame allocator may hand out. Nothing below it is reserved on this
    /// port (x86 reserves its first 1 MiB to firmware; backlog/fixed/134).
    pub const FIRST_ALLOCATABLE_PHYS: u64 = 0;

    /// No bootloader placed page tables for this port - the kernel builds its own, in `.bss` inside the
    /// kernel image, which the memory map already excludes from usable RAM. So there is nothing for
    /// `protect_kernel_page_table_frames` to protect, and its x86-format walk must not run here.
    pub const BOOTLOADER_PLACED_TABLES: bool = false;
    pub fn get_hhdm_offset() -> u64 { 0 }
    pub unsafe fn set_hhdm_offset(offset: u64) {}
    pub fn read_page_table_base() -> u64 { 0 }               // TTBR0_EL1
    pub unsafe fn write_page_table_base(base: u64) {}
    pub unsafe fn invalidate_tlb_page(addr: u64) {}          // TLBI VAE1
    pub unsafe fn map_in_active_tables(virt: u64, phys: u64, flags: u64) -> Result<(), MapError> { unimplemented!() }
    pub fn entry_for_va(virt: u64) -> Option<u64> { None }
    pub fn unmap_4k_strided(base: u64, stride: u64, count: usize) {}
    pub fn harden_hhdm_nx() {}
    pub unsafe fn reclaim_user_frames(cr3: u64) -> usize { 0 }
}

// ---------------------------------------------------------------------------
pub mod syscall_entry {
    #[repr(C)]
    pub struct PerCoreSyscallData { pub user_rsp: u64, pub kernel_rsp: u64 }

    pub const USER_END: u64 = 0x0000_8000_0000_0000;
    pub fn syscall_slot(core_id: usize) -> *mut PerCoreSyscallData { core::ptr::null_mut() }
    pub fn init_percore_syscall_arena(n: usize) {}
    pub fn init_percore_arenas(n: usize) {}
    pub fn validate_user_ptr(ptr: u64, len: usize) -> bool { false }
    pub fn read_user_bytes(ptr: u64, len: usize) -> Option<&'static [u8]> { None }
    pub fn copy_user_to_kernel(_src: u64, _dst: *mut u8, _len: usize) -> bool { false }
    pub fn write_user_bytes(dst: u64, src: &[u8]) -> bool { false }
    pub fn read_cycle_counter() -> u64 { 0 }                 // CNTPCT_EL0
}

// ---------------------------------------------------------------------------
/// Stop QUEUEING serial output; from here writes go straight to the wire.
///
/// A panic halts every core, so a line handed to a ring may never be drained by anyone - the last
/// thing the machine says would be the thing that never arrives. An arch whose serial path does not
/// queue has nothing to switch off and says so with an empty body, which is an ANSWER: `main.rs`
/// called this under `#[cfg(all(target_arch = "aarch64", feature = "pi4"))]` and again under
/// `#[cfg(target_arch = "arm")]`, so a fifth port would have panicked into a buffer nobody drains
/// and nothing would have told it.
pub fn serial_enter_panic_mode() {}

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
    pub const SOC_NIC_VECTORS: &[u8] = &[];
    pub const EHCI_MSI_VECTOR: u8 = 0x29;
    pub fn enable_interrupts() {}                            // msr daifclr
    pub fn disable_interrupts() {}                           // msr daifset
    pub fn local_irq_save() -> bool { false }                // mrs DAIF
    pub fn local_irq_restore(was_enabled: bool) {}
    pub fn wait_for_interrupt() {}                           // wfi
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
/// ARM says NO, and this is the reason the guard is a question rather than a rule: both ARM ports do
/// real work inside `wait_for_interrupt` (draining the UART so a keystroke can wake a blocked shell,
/// watching hub ports so a replug is noticed) and that work REQUIRES interrupts enabled - their own
/// comments say masking there would freeze the machine for the ~100 ms an enumeration takes. Masking
/// them to fix an x86 race would be importing our answer into their design (26.14). They keep the
/// narrower window; it is recorded here rather than silently left (26.7). **Since 2026-09-30 only the
/// Pi 2 (`arch/arm`) answers NO:** the Pi 4 (`arch/aarch64`) masks, `wfi`s and unmasks, its USB stack and
/// terminal being services now.
    pub fn idle_mask_before_halt() -> bool { false }

    pub fn idle_can_halt() -> bool { false }
    pub fn send_eoi() {}                                     // GIC EOIR
    pub fn fire_test_irq(irq: u8) -> bool { false }
}

// ---------------------------------------------------------------------------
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
    pub fn read_datetime() -> u64 { 0 }
    pub fn now_epoch_monotonic() -> i64 { 0 }
}

// ---------------------------------------------------------------------------
/// The PCI device the kernel keeps for its serial console: none, it is on no bus here.
pub fn serial_console_bdf() -> Option<u32> { None }
/// A file this machine was started from. The boot firmware here does not say where it put any.
pub fn boot_file(_which: usize) -> &'static [u8] { &[] }

/// Is there an ethernet controller SOLDERED TO THE SOC - one on no bus the kernel can walk?
/// See the x86 original for why this is not a second source for `pci::nic()`.
pub fn soc_nic() -> u32 { crate::task::soc_nic::NONE }
/// Which system-on-chip this is (`task::soc`): none this stub knows.
pub fn soc() -> u32 { crate::task::soc::NONE }
/// Is a device of this fixed kind (`task::kind`) on this board? None here: the arch answers by KIND,
/// never by the name of a service (`docs/audio.md`, "No service names in the kernel").
pub fn fixed_device_present(_kind: u32) -> bool { false }

pub mod pci {
    use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32};
    use portable_atomic::AtomicU64;

    /// No PCI on this port - see the x86 originals. `None` is the honest answer, and the callers all
    /// treat it as "this machine has no PCI ethernet controller", which is true.
    pub fn ehci() -> Option<PciDevice> { None }
    /// Scaffold: no USB of any kind yet.
    /// Not a scan result: there is no bus to scan for an on-SoC part, which is why
    /// `HwClass::found` asked `cfg!(target_arch = "arm")` here before this existed.
    pub fn dwc2_present() -> bool { false }

    /// Take the EHCI controller off the firmware, if this arch's firmware ever held it.
    ///
    /// A no-op where there is no BIOS to hand off from. `task/mod.rs` called it under
    /// `#[cfg(target_arch = "x86_64")]`, which is a fact about firmware written into a neutral file.
    pub fn ehci_bios_handoff(_bdf: u32) {}

    pub fn xhci() -> Option<PciDevice> { None }
    pub fn nic() -> Option<PciDevice> { None }
    /// The xHCI soldered to this board's SoC, offered as a window; `None`: none here (backlog/fixed/130).
    pub fn xhci_on_soc() -> Option<PciDevice> { None }
    /// The ethernet MAC soldered to this board's SoC, offered as a window; `None`: none here, or a fixed block the
    /// arch maps by kind instead (backlog/fixed/130).
    pub fn nic_on_soc() -> Option<PciDevice> { None }
    /// The length of memory BAR `ix`, or 0 when it is not measured - the case on this port: the spawn
    /// then maps the fixed 64 KiB window it always has, and says so (x86's `pci::bar_len` sizes it;
    /// backlog/fixed/80 K1).
    pub fn bar_len(_d: &PciDevice, _ix: usize) -> u64 { 0 }
    pub fn first_memory_bar(_d: &PciDevice) -> u64 { 0 }
    pub fn init() {}
    pub fn clear_bus_master(bdf: u32) {}
    pub fn set_bus_master(bdf: u32) {}
    pub fn set_power_d0(bdf: u32) {}
    pub fn xhci_bios_handoff() {}
    pub fn ehci_flr_probe() {}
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
pub mod ioapic {
    pub fn init() {}
    pub fn mask_vector(vector: u8) {}
    pub fn unmask_vector(vector: u8) {}
}

// ---------------------------------------------------------------------------
pub mod ap_boot {
    pub unsafe fn start_all_aps(boot_info: &super::BootInfo) -> u32 { 0 }
}

// Storage primitives the neutral kernel calls unconditionally (`syscall/dispatch.rs`). s390x has no
// USB or SD/EMMC backend, so each reports "no device" rather than being absent - a missing primitive
// does not fail this arch loudly, it simply stops the neutral kernel compiling for it, which is how
// the gap went unnoticed (CI builds x86_64 only, and the arch-boundary check tests for named-arch
// references, not surface completeness).
pub fn emmc_base_clock_hz() -> u32 { 0 }
/// No board mailbox on this architecture: the driver uses whatever the chip holds. See query 23.
pub fn board_mac_packed() -> Option<u64> { None }
/// Counter ticks a core may make NO forward progress before the liveness watchdog panics. `0` = this
/// arch cannot say (no calibrated counter rate yet), so the check stays off - see the x86 and arm
/// implementations for what a real answer looks like.
pub fn liveness_deadline_cycles() -> u64 { 0 }

