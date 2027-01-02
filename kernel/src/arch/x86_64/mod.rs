// SPDX-License-Identifier: GPL-2.0-only
//! x86_64 architecture layer - the unsafe boundary (§18.1).
//!
//! All `unsafe` code in the kernel that touches hardware directly lives in
//! this module or in `memory/`, `capability/`, `smp/`. Nowhere else.

pub mod acpi;
pub mod ap_boot;
pub mod boot;
pub mod context_switch;
pub mod device_port;
pub mod fb;
/// The one primitive the kernel's boot/panic console floor (`crate::bootcon`) calls through
/// `arch::imp`: publish a written rectangle. See `crate::bootcon`'s module header for its contract.
pub use fb::fb_commit;
pub mod iommu;
pub mod ioapic;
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

/// Page flags this arch wants ADDED when mapping a framebuffer: the bit that, with the neutral `PCD`, selects the
/// write-combining entry of the page attribute table (`fb::enable_write_combining`).
///
/// Adding `PWT` instead would select strong uncacheable, and a 1920x1080 repaint measured 596 ms that way. arm32 reads
/// `PCD` and `PWT` in the OPPOSITE sense, which is why this is per-arch rather than a constant (26.14).
pub fn fb_extra_page_flags() -> page_tables::PageFlags {
    page_tables::PageFlags::from_bits_retain(fb::PAT_BIT)
}

pub mod interrupts;
pub mod page_tables;
pub mod pci;
pub mod rtc;
pub mod speed;
pub mod syscall_entry;

use limine::request::{
    ExecutableAddressRequest, FramebufferRequest, HhdmRequest, MemmapRequest, MpRequest,
    RsdpRequest,
};
use limine::{BaseRevision, RequestsEndMarker, RequestsStartMarker};

// Kernel virtual extent from the linker script (kernel.ld).
// Used to compute the physical range to exclude from the frame allocator.
extern "C" {
    // SAFETY: linker symbol; valid virtual address marking the end of .bss.
    static __bss_end: u8;
}

// ---------------------------------------------------------------------------
// Limine protocol - requests must survive to link time via #[used] + KEEP().
// ---------------------------------------------------------------------------

#[used]
#[link_section = ".requests_start"]
static _REQUESTS_START: RequestsStartMarker = RequestsStartMarker::new();

#[used]
#[link_section = ".requests"]
static BASE_REVISION: BaseRevision = BaseRevision::new();

#[used]
#[link_section = ".requests"]
static MEMMAP_REQUEST: MemmapRequest = MemmapRequest::new();

#[used]
#[link_section = ".requests"]
static BOOT_FILE_REQUEST: limine::request::ExecutableFileRequest = limine::request::ExecutableFileRequest::new();

#[used]
#[link_section = ".requests"]
static BOOT_MODULES_REQUEST: limine::request::ModulesRequest = limine::request::ModulesRequest::new();

/// A file this machine was started from, whole, as the boot loader read it: 0 is the system itself, and the rest are what the loader's menu names
/// beside it, in its order. They lie in memory the loader marks as its own or as theirs, which the frame allocator never hands out (it gives only
/// `Usable` memory), so they stay as they were. Empty for one there is not.
pub fn boot_file(which: usize) -> &'static [u8] {
    match which.checked_sub(1) {
        None => BOOT_FILE_REQUEST.response().map(|r| r.executable_file()),
        Some(n) => BOOT_MODULES_REQUEST.response().and_then(|r| r.modules().get(n).copied()),
    }.map_or(&[], |f| f.data())
}

#[used]
#[link_section = ".requests"]
static HHDM_REQUEST: HhdmRequest = HhdmRequest::new();

/// The HHDM offset straight from Limine, for the few callers that run BEFORE `memory::init` has had a
/// chance to publish it via `set_hhdm_offset`.
///
/// `page_tables::get_hhdm_offset()` returns **0** until then - its own doc says so - and a subtraction
/// against zero is a silent no-op, not an error. `fb_init` ran early and did exactly that: it stored
/// the framebuffer's HIGHER-HALF address as if it were physical, the console's page tables were built
/// from it, and the service took a reserved-bit page fault on its first write to the screen. The
/// response is available from the moment the request is honoured, so there is no reason to wait.
pub(crate) fn hhdm_offset_from_limine() -> u64 {
    HHDM_REQUEST.response().map(|r| r.offset).unwrap_or(0)
}

#[used]
#[link_section = ".requests"]
static SMP_REQUEST: MpRequest = MpRequest::new(0);

#[used]
#[link_section = ".requests"]
static KERNEL_ADDRESS_REQUEST: ExecutableAddressRequest = ExecutableAddressRequest::new();

#[used]
#[link_section = ".requests"]
static FRAMEBUFFER_REQUEST: FramebufferRequest = FramebufferRequest::new();

// ACPI RSDP pointer - entry point to the ACPI table tree. Needed to locate the
// IVRS table that describes the AMD-Vi IOMMU (H1: DMA confinement, §12).
#[used]
#[link_section = ".requests"]
static RSDP_REQUEST: RsdpRequest = RsdpRequest::new();

#[used]
#[link_section = ".requests_end"]
static _REQUESTS_END: RequestsEndMarker = RequestsEndMarker::new();

// ---------------------------------------------------------------------------
// Kernel entry point (called by Limine on the BSP).
// ---------------------------------------------------------------------------

/// Raw entry point called by the Limine bootloader.
///
/// # Safety
/// Called exactly once by Limine on the BSP after paging and long-mode are
/// already set up. We initialise serial first so all subsequent kprintln!
/// calls produce output, then build BootInfo and hand off to kernel_main.
#[no_mangle]
extern "C" fn _start() -> ! {
    // SAFETY: called once at boot; no concurrent serial access yet.
    unsafe { serial_init() };

    assert!(BASE_REVISION.is_supported(), "unsupported Limine protocol revision");

    // Bring up the framebuffer console before the first kprintln so all boot
    // output mirrors to the display (§11.4). The framebuffer Limine mapped is in
    // the higher half and stays valid for the system lifetime.
    if let Some(resp) = FRAMEBUFFER_REQUEST.response() {
        if let Some(&fb) = resp.framebuffers().first() {
            fb::fb_init(fb);
        }
    }
    serial_report();

    let boot_info = collect_boot_info();

    // _start never returns (kernel_main is -> !), so boot_info on this stack
    // frame is valid for the entire kernel lifetime.
    crate::kernel_main(&boot_info as *const _)
}

fn collect_boot_info() -> BootInfo {
    // Static buffer: memory map entries are written here once and referenced
    // for the kernel's lifetime.  64 slots is far more than any real system
    // returns (typical count is 10-20).
    const MAX_REGIONS: usize = 64;
    static mut MAP_BUF: [MemoryRegion; MAX_REGIONS] = [MemoryRegion {
        base: 0,
        len: 0,
        kind: MemoryKind::Reserved,
    }; MAX_REGIONS];

    let mut count = 0usize;

    if let Some(resp) = MEMMAP_REQUEST.response() {
        for entry in resp.entries().iter().take(MAX_REGIONS) {
            let kind = match entry.type_ {
                limine::memmap::MEMMAP_USABLE             => MemoryKind::Usable,
                limine::memmap::MEMMAP_ACPI_RECLAIMABLE   => MemoryKind::AcpiReclaimable,
                limine::memmap::MEMMAP_EXECUTABLE_AND_MODULES => MemoryKind::KernelImage,
                limine::memmap::MEMMAP_BOOTLOADER_RECLAIMABLE => MemoryKind::BootloaderReclaimable,
                _ => MemoryKind::Reserved,
            };
            // SAFETY: single-threaded boot path; no concurrent access.
            unsafe {
                MAP_BUF[count] = MemoryRegion { base: entry.base, len: entry.length, kind };
            }
            count += 1;
        }
    }

    let hhdm_offset = hhdm_offset_from_limine();

    // ACPI RSDP pointer (0 if firmware/Limine did not supply one). On Limine
    // base revision 6 this is a virtual (HHDM) address; iommu::detect normalises
    // it defensively in case a physical address is ever handed over.
    let rsdp_addr = RSDP_REQUEST
        .response()
        .map(|r| r.address as u64)
        .unwrap_or(0);

    // Record the BSP local-APIC id so legacy-INTx (EHCI) routes target the right LAPIC. The AP list
    // itself is NOT staged into a fixed buffer here (that used to cap cores at a compile-time ceiling):
    // `start_all_aps` walks Limine's live `cpus()` slice directly, and `ap_count()` counts it on demand,
    // so the machine's real core count - whatever it is - is the only bound (§26.6.1; no MAX_CORES).
    if let Some(mp) = SMP_REQUEST.response() {
        crate::arch::x86_64::ioapic::set_bsp_lapic_id(mp.bsp_lapic_id as u8);
    }

    // Compute the physical range of the kernel image so the frame allocator
    // can exclude it. BSS (including KSTACK_STORAGE) lives past the file-backed
    // sections; we use __bss_end to cover the full loaded extent.
    let (kernel_phys_start, kernel_phys_end) = KERNEL_ADDRESS_REQUEST
        .response()
        .map(|r| {
            let phys_base = r.physical_base;
            let virt_base = r.virtual_base;
            // __bss_end is a linker symbol; its address is the first virtual
            // byte past the kernel's .bss section. addr_of! does not deref.
            let virt_end = core::ptr::addr_of!(__bss_end) as u64;
            let kernel_size = virt_end.saturating_sub(virt_base);
            // Round up to the next page boundary.
            let phys_end = phys_base
                .saturating_add(kernel_size)
                .saturating_add(0xFFF) & !0xFFF_u64;
            (phys_base, phys_end)
        })
        .unwrap_or((0, 0));

    BootInfo {
        // SAFETY: MAP_BUF written above in single-threaded boot; slice is valid for kernel lifetime.
        memory_map: unsafe { &MAP_BUF[..count] },
        kernel_phys_start,
        kernel_phys_end,
        hhdm_offset,
        rsdp_addr,
    }
}

// ---------------------------------------------------------------------------
// BootInfo - populated by collect_boot_info(), consumed by kernel_main.
// ---------------------------------------------------------------------------

/// The highest local-APIC ID the kernel's **xAPIC** IPI path can address: the ICR destination field is
/// 8 bits (`(lapic_id & 0xFF) << 24`). A core whose Limine LAPIC id exceeds this cannot receive a
/// TARGETED IPI (cross-core wake, scheduler tick), so it is excluded - loudly (§26.7) - rather than
/// silently mis-addressed. This is a genuine hardware-addressing limit (lifted only by x2APIC's 32-bit
/// addressing, a future arch change), NOT a software array bound: the per-core arenas are themselves
/// unbounded and size to whatever count survives this filter (§26.6.1).
pub const XAPIC_MAX_LAPIC_ID: u32 = 0xFF;

/// The number of Application Processors (non-BSP cores) Limine reports that the kernel can actually
/// address, counted live from its `cpus()` slice - no fixed ceiling beyond the xAPIC addressing limit
/// above. Valid for the kernel lifetime (Limine's SMP response lives in bootloader-reclaimable RAM,
/// which the allocator never opens). `start_all_aps` applies the SAME filter, so `num_cores` and the
/// cores actually started agree.
pub fn ap_count() -> usize {
    match SMP_REQUEST.response() {
        Some(mp) => {
            let bsp = mp.bsp_lapic_id;
            mp.cpus()
                .iter()
                .filter(|c| c.lapic_id != bsp && c.lapic_id <= XAPIC_MAX_LAPIC_ID)
                .count()
        }
        None => 0,
    }
}

/// Boot information passed from the bootloader to `kernel_main`.
#[repr(C)]
pub struct BootInfo {
    pub memory_map: &'static [MemoryRegion],
    pub kernel_phys_start: u64,
    pub kernel_phys_end: u64,
    /// Base virtual address of Limine's higher-half direct map (HHDM).
    /// Physical address P is accessible at virtual address `hhdm_offset + P`.
    pub hhdm_offset: u64,
    /// ACPI RSDP pointer supplied by Limine (0 if unavailable). Entry point for
    /// locating the IVRS table (AMD-Vi IOMMU description). See `iommu.rs`.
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
    Usable          = 1,
    Reserved        = 2,
    AcpiReclaimable = 3,
    KernelImage     = 4,
    /// RAM the bootloader used (Limine's own structures + the kernel's INITIAL page tables).
    /// Reclaimable, but it IS RAM the HHDM covers, and it sits ABOVE usable RAM - so a legit
    /// page table can live here and `phys_in_ram` must accept it (else the walk guard floods).
    BootloaderReclaimable = 5,
}

// ---------------------------------------------------------------------------
// Architecture initialisation.
// ---------------------------------------------------------------------------

/// Full BSP hardware initialisation (§11.1 step 1).
pub fn init(boot_info: &BootInfo) {
    // SAFETY: called once by kernel_main before any other subsystem.
    unsafe { boot::init_bsp(boot_info) };
    fb::enable_write_combining();
}

/// Program the local APIC timer on the calling core (§9.1).
/// Must be called after `memory::init` so the HHDM offset is available.
pub fn init_timer() {
    // SAFETY: called after memory::init; HHDM offset is set.
    unsafe { boot::init_local_apic() };
}

/// Per-AP hardware initialisation called from `ap_main`.
pub fn ap_init(core_id: u32) {
    fb::enable_write_combining();
    // SAFETY: called once per AP from ap_main after long-mode entry.
    unsafe {
        boot::init_gdt(core_id);
        boot::init_idt();
        boot::init_local_apic();
        boot::init_syscall(core_id);
    }
}

pub use interrupts::{disable_interrupts, enable_interrupts, wait_for_interrupt, local_irq_save, local_irq_restore};
pub use page_tables::{read_page_table_base, write_page_table_base, invalidate_tlb_page};
pub use syscall_entry::{read_cycle_counter, read_user_bytes, validate_user_ptr, write_user_bytes, copy_user_to_kernel};

/// Where a PC's security chip (a TPM) has its registers: the address the PC Client platform specification fixes, the same on every machine that
/// has one of this kind. Five pages, one for each level a caller may speak at (a locality), and a driver is given the first alone:
/// the others are for software that starts the machine in a measured way.
const SECURITY_CHIP_REGISTERS: u64 = 0xFED4_0000;

/// Map a device at a fixed address for its driver, uncached, and say where. Nearly every x86 device is found on the PCI bus and mapped
/// from there (`HwClass::mmio_bar`); the security chip is on no bus.
pub fn map_fixed_device(pt: &mut page_tables::PageTable, kind: u32, _param: u32) -> Option<(u64, u64)> {
    use crate::memory::frame::PhysAddr;
    use page_tables::{PageFlags, VirtAddr};
    if kind != crate::task::kind::SECURITY_CHIP || !fixed_device_present(kind) { return None; }
    let flags = PageFlags::PRESENT | PageFlags::USER | PageFlags::WRITABLE | PageFlags::NO_EXEC | PageFlags::PCD | PageFlags::PWT;
    let va = crate::task::XHCI_MMIO_VA;
    pt.map(VirtAddr(va), PhysAddr(SECURITY_CHIP_REGISTERS), flags).ok()?;
    Some((va, crate::memory::frame::FRAME_SIZE))
}

/// One 32-bit word from the CPU's RDRAND, or `None` where there is none (CPUID.01H:ECX[30] clear) or it
/// did not deliver in ten tries, the bound Intel documents for a transient underflow (Digital Random
/// Number Generator guide, 5.2.1). Both PCs here have it, the T630's AMD GX-420GI and the Wyse 5070's
/// Intel J5005 (the shell's `random`, 2026-10-16); on any other machine `random` says.
///
/// **An all-ones word is refused and asked for again.** Several AMD parts have shipped an RDRAND that
/// reports success while returning 0xFFFFFFFF every time (after a resume, or under a microcode bug), and
/// Linux refuses it for that reason (`arch/x86/kernel/cpu/rdrand.c`). A working generator produces that
/// word once in 2^32, so dropping it costs nothing measurable; a broken one then answers `None` after ten
/// tries rather than handing a caller a constant it would use as a key.
pub fn hw_random() -> Option<u32> {
    // CPUID leaf 1 exists on every x86_64 CPU; `__cpuid` is a safe function, so no `unsafe` here.
    let ecx = core::arch::x86_64::__cpuid(1).ecx;
    if ecx & (1 << 30) == 0 {
        return None;
    }
    for _ in 0..10 {
        let mut word: u32 = 0;
        // SAFETY: RDRAND is present (checked just above). It writes one register and the carry flag and
        // touches no memory but `word`, a local it is given a unique reference to.
        if unsafe { core::arch::x86_64::_rdrand32_step(&mut word) } == 1 && word != u32::MAX {
            return Some(word);
        }
    }
    None
}

/// Device power behind a fixed peripheral window (`DevicePower`, syscall 54): none on this port. The
/// boards with it are the Pi 4 (`arch/aarch64`, WL_ON), whose radio returns to power-on only when WL_ON
/// is cut, and the VisionFive 2 Lite (`arch/riscv64`, the radio's power pin). `false` is the honest answer; the syscall reports it as "no control over it".
pub fn device_power_control(_kind: u32) -> bool { false }
pub fn device_power(_kind: u32, _on: bool) -> bool { false }

/// The processor's clock (`CpuClock`, syscall 55): its own slowest or fastest, on the processors `speed` knows. `None` on any other, which the
/// syscall reports as "no control over its clock".
pub fn cpu_clock(max: bool) -> Option<u32> { speed::set(max) }

/// The SD/EMMC controller's base clock in Hz, or 0 where the platform does not report one
/// (the block driver then refuses to guess a divider). Only the Pi's ARM port learns this,
/// from the VideoCore mailbox at boot.
pub fn emmc_base_clock_hz() -> u32 { 0 }
/// No board mailbox on this architecture: the driver uses whatever the chip holds. See query 23.
pub fn board_mac_packed() -> Option<u64> { None }

/// Per-core interrupt evidence for the liveness watchdog: how many timer interrupts a core has
/// TAKEN, and the vector of the last one.
///
/// # Why this stopped being a stub
///
/// It returned `(0, 0)`, and the watchdog prints that as "it has taken 0 interrupts, last source
/// 0x00000000" - which reads as hard evidence that a wedged core stopped being interrupted, when it
/// was a hardcoded zero that could not distinguish anything. The comment at the panic site says this
/// clause is exactly what tells a reader WHICH wedge they have ("a frozen count means the core is not
/// taking interrupts at all, a climbing one means it is and the tick inside the handler is being
/// skipped") - so on x86 the one field separating the two causes was the field that was invented. A
/// wedge on the T630 is what surfaced it.
///
/// ARM has counted since its watchdog was written (`arch/arm/irq.rs`); x86 was the inconsistent one.
///
/// SCOPE, stated rather than implied: this counts the TIMER path only, because x86 has no single
/// funnel every interrupt passes through - each vector has its own stub. That is the interrupt the
/// watchdog hunts (a core whose timer stopped IS the wedge), but it is not "all interrupts", and a
/// reader comparing this with ARM's number should know the difference.
///
/// A `PerCore` arena, one slot per core the machine has (backlog/fixed/128; a fixed 64-slot array until
/// 2026-12-14, which did not count a core numbered 64 or more). It is stamped from an interrupt that can
/// fire before the arena is allocated, so it is read only once `initialised()`: the boot core's first
/// ticks, before `percpu_init`, are not counted. That costs nothing the liveness panic reads, which
/// fires seconds later; touching an unallocated arena inside an ISR would cost the machine.
struct IrqDebug {
    count: core::sync::atomic::AtomicU32,
    last_vec: core::sync::atomic::AtomicU32,
}
static IRQ_DEBUG: crate::smp::percpu::PerCore<IrqDebug> = crate::smp::percpu::PerCore::new();

/// Allocate the IRQ diagnostic arena for `n` cores. Once, at boot, from `syscall_entry::init_percore_arenas`.
pub fn init_irq_debug_arena(n: usize) {
    speed::init(n);
    IRQ_DEBUG.init_with(n, |_| IrqDebug {
        count: core::sync::atomic::AtomicU32::new(0),
        last_vec: core::sync::atomic::AtomicU32::new(0),
    });
}

fn irq_debug_slot(core: usize) -> Option<&'static IrqDebug> {
    (IRQ_DEBUG.initialised() && core < crate::smp::percpu::num_cores()).then(|| IRQ_DEBUG.get(core))
}

/// Record that this core TOOK an interrupt. Stamped BEFORE any handling, so the count proves the
/// interrupt arrived rather than that its handler finished - a handler that hangs is precisely the
/// case this exists to tell apart.
#[inline]
pub fn note_irq(vector: u32) {
    use core::sync::atomic::Ordering;
    let cid = crate::task::scheduler::current_core_id();
    if let Some(d) = irq_debug_slot(cid) {
        d.count.fetch_add(1, Ordering::Relaxed);
        d.last_vec.store(vector, Ordering::Relaxed);
    }
    // The timer path is the only caller; it says when this core's timer last fired, which the idle
    // path's re-arm reads so it never restarts a countdown that is starving (`boot::TIMER`).
    if vector == 32 {
        boot::note_timer_fired(cid);
        speed::on_tick();
        // The core table's write watch, armed on this core's first tick once it is ready (backlog/fixed/134).
        boot::arm_core_state_watch(cid);
        // And who writes physical page 0, where the Wyse carved that table (backlog/fixed/134).
        if cid == 0 {
            boot::check_low_memory();
        }
    }
}

/// Publish this core's identity for interrupt-destination programming, once, at `smp::init`.
///
/// Part of the `arch::imp` seam because the neutral scheduler needs it done BEFORE the branch that
/// decides whether to start APs - on x86 the work used to live inside AP startup, so a single-core
/// build skipped it and every fallback MSI was addressed to core 0's unwritten id.
pub fn publish_bsp_lapic_id() {
    ap_boot::publish_bsp_lapic_id();
}

/// `(timer interrupts taken, last vector)` for `core`, for the liveness panic. See `IRQ_DEBUG`
/// above for what is counted and why.
pub fn core_irq_debug(core: u32) -> (u32, u32) {
    use core::sync::atomic::Ordering;
    irq_debug_slot(core as usize).map_or((0, 0), |d| (d.count.load(Ordering::Relaxed), d.last_vec.load(Ordering::Relaxed)))
}

/// Counter ticks (in `read_cycle_counter` units) a core may make NO forward progress before the
/// liveness watchdog declares it wedged and panics. `0` = this arch cannot say, so the check is off.
///
/// x86: unchanged from when this lived in the scheduler - 300 quanta of ~10 ms is ~3 s, and it is `0`
/// only if TSC calibration failed (`boot::calibrate_tsc_ticks_per_10ms`). It calibrates on every
/// machine now, QEMU included, so the watchdog is on there too.
/// A normal critical section is milliseconds, so ~3 s cannot false-fire.
pub fn liveness_deadline_cycles() -> u64 {
    boot::tsc_ticks_per_quantum().saturating_mul(300)
}



// No GPIO on this arch (the ARM `gpio` shell command is Pi-only).
pub fn gpio_op(_op: u32, _pin: u32) -> i64 { -1 }

/// Switch the local core to a new stack top (boot only). Used once at kernel entry to move off the
/// bootloader's tiny stack onto the kernel's own before any locals are allocated. `#[inline(always)]`
/// is REQUIRED: it must inline into the caller so there is no function epilogue trying to `ret` off the
/// just-switched stack. The arch seam for the stack pointer: x86 RSP; RISC-V/AArch64 `sp`.
///
/// # Safety
/// `top` must point at (one past) a valid, sufficiently large, aligned stack region that stays live for
/// the caller's remaining execution, and no live local may reside on the old stack across the switch.
#[inline(always)]
pub unsafe fn switch_to_boot_stack(top: u64) {
    // SAFETY: caller guarantees `top` is a valid aligned stack top; nothing live is on the old stack.
    unsafe { core::arch::asm!("mov rsp, {0}", in(reg) top, options(nostack)); }
}

/// The ELF `e_machine` and `EI_CLASS` this arch's service binaries carry (x86-64, ELFCLASS64).
/// The neutral loader checks a candidate ELF against these, so it can parse a 32-bit ARM
/// service ELF or a 64-bit one without any arch-specific code in the loader itself.
pub const ELF_MACHINE: u16 = 62;
pub const ELF_CLASS: u8 = 2; // 1 = ELFCLASS32, 2 = ELFCLASS64

/// A11-1 hook: parity with the aarch64 port, where a panic is published as a flag every core checks
/// on its tick. x86 does not need it - `halt_all_cores` broadcasts an NMI (SEC-18, hardware-verified
/// on the T630), so every core is already stopped by the time a tick could run. Kept as a no-op so
/// the neutral scheduler has one call, not a cfg.
pub fn panic_halt_check() {}

/// Halt EVERY core, permanently. The panic path calls this, so a panic on one core must stop the whole
/// machine, not just the caller (§6.2, §19): otherwise the survivors keep running on the shared state
/// whose corruption triggered the panic, and a lock the panicking core held live-wedges them.
///
/// SEC-18: broadcast an NMI to the other cores first (it reaches them even while spinning IF=0 on a
/// lock; `idt[2]` routes it to `exception_halt`, which halts the receiving core), then halt this one.
pub fn halt_all_cores() -> ! {
    // SAFETY: panic path - stop all execution permanently. The APIC is mapped by boot; a bare ICR write
    // is sound. If we panicked before the APIC came up the broadcast is a best-effort no-op and this
    // core still halts below.
    unsafe { boot::broadcast_nmi_all_but_self() };
    // SAFETY: panic path - we want to stop all execution permanently.
    unsafe { core::arch::asm!("cli", options(nostack)) };
    loop {
        // SAFETY: hlt with IF=0 is safe; we never exit this loop.
        unsafe { core::arch::asm!("hlt", options(nostack, nomem)) };
    }
}

/// Turn the machine off (`PowerOff`, syscall 56): ACPI S5, the soft-off state (`acpi.rs`). Returns only if the
/// machine is still running afterwards, with the reason - the caller then halts every core.
///
/// It also marks the halt that follows as ASKED FOR: the other cores then halt on their NMI without each printing a
/// fault report, which on a panic says where every core was and on a requested halt was three reports run together
/// after the line saying it is safe to switch off (the T630, 2026-10-14).
pub fn power_off() -> &'static str {
    let why = acpi::power_off();
    boot::HALT_ASKED.store(true, core::sync::atomic::Ordering::SeqCst);
    why
}

/// Issue an x86 hardware reset. Used by the Reboot syscall (18). Does not return.
///
/// Tries, in order, the reset methods that between them cover modern and legacy x86:
///  1. the PCH/FCH **reset control register** at I/O port `0xCF9` - the method that
///     works on USB-only machines with no PS/2 8042 (the Goldmont+ Wyse). Writing
///     `0xFE` to `0x64` alone was a *no-op* there, so the reset never fired and the
///     calling core spun in `cli`+`hlt` until the liveness watchdog panicked;
///  2. the legacy 8042 keyboard-controller CPU reset line (`0x64 <- 0xFE`) for older
///     boxes (the T630), kept so nothing regresses where it already worked;
///  3. a **triple fault** - a zero-length IDT plus an exception - which resets the
///     platform unconditionally if both port writes were ignored. This makes reboot
///     always terminate in a reset, never in a wedge (invariant 12: loud, and here,
///     final).
/// Each method resets the whole platform, so no need to stop the other cores first.
pub fn hardware_reset() -> ! {
    // A short, self-contained I/O settle between port writes (no dependence on port 0x80).
    #[inline(always)]
    fn io_delay() {
        for _ in 0..10_000 {
            core::hint::spin_loop();
        }
    }

    // SAFETY: CLI so no ISR interferes with the reset port writes on this core.
    unsafe { core::arch::asm!("cli", options(nostack)) };

    // SAFETY: all of these are architectural reset mechanisms; each either resets the
    // platform (ending execution) or is harmless if the platform ignores it.
    unsafe {
        // 1) 0xCF9 reset control register. bit1 SYS_RST (reset type), bit2 RST_CPU
        //    (trigger), bit3 FULL_RST (cold vs warm). Arm the type, then trigger.
        outb(0xCF9, 0x02); // select reset type
        io_delay();
        outb(0xCF9, 0x06); // RST_CPU | SYS_RST -> warm reset
        io_delay();
        outb(0xCF9, 0x0E); // + FULL_RST -> cold reset, if warm was ignored
        io_delay();

        // 2) Legacy 8042 KBC pulse. Bounded wait for the input buffer, then pulse
        //    CPURST# via 0xFE; if the KBC is absent/wedged this is simply a no-op.
        let mut spins = 0u32;
        while inb(0x64) & 0x02 != 0 {
            core::hint::spin_loop();
            spins += 1;
            if spins >= 1_000_000 { break; }
        }
        outb(0x64, 0xFE);
        io_delay();

        // 3) Triple fault: load a zero-length IDT (limit 0, base 0), then raise an
        //    exception. With no valid handler - and none for the resulting #GP/#DF -
        //    the CPU shuts down and the platform resets. Guaranteed on real x86.
        let idtr: [u8; 10] = [0; 10]; // 2-byte limit (0) + 8-byte base (0)
        core::arch::asm!(
            "lidt [{ptr}]",
            "int3",
            ptr = in(reg) &idtr,
            options(nostack),
        );
    }

    // Unreachable in practice (one method above resets the platform); the hlt-spin is
    // the type-level backstop for the `-> !` return.
    loop {
        unsafe { core::arch::asm!("hlt", options(nostack, nomem)) };
    }
}

// ---------------------------------------------------------------------------
// Serial (COM1) - used by log::write_fmt for all kprintln! output.
// ---------------------------------------------------------------------------

const COM1: u16 = 0x3F8;

/// Where the serial console is. COM1, unless this machine has none and has a serial port on PCI
/// (`serial_init`): on a laptop with Intel AMT that is Serial-over-LAN, its only serial port.
static SERIAL_BASE: core::sync::atomic::AtomicU16 = core::sync::atomic::AtomicU16::new(COM1);

/// The PCI function that port is on, packed as `pci::PciDevice::bdf` is; all ones while it is COM1, which is on no bus.
static SERIAL_BDF: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);

/// The PCI device the kernel keeps for its own serial console, if that is where it is.
pub fn serial_console_bdf() -> Option<u32> {
    Some(SERIAL_BDF.load(core::sync::atomic::Ordering::Relaxed)).filter(|b| *b != u32::MAX)
}

/// The serial console's first I/O port.
#[inline]
pub(super) fn serial_base() -> u16 {
    SERIAL_BASE.load(core::sync::atomic::Ordering::Relaxed)
}

// Spinlock protecting all COM1 port I/O. Prevents concurrent UART access
// from multiple cores from corrupting the THRE poll / TX FIFO state.
static SERIAL_LOCK: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Initialise the serial console at 115200 baud, 8N1: COM1, or the first serial port on PCI when there is no
/// COM1 (`serial_base`). It runs before the first log line, so a machine with only the PCI one still logs its
/// whole boot. `serial_report` says which it was.
///
/// # Safety
/// Must be called once before `serial_write_byte`. Not reentrant.
pub unsafe fn serial_init() {
    let mut base = COM1;
    for _ in 0..2 {
        // SAFETY: `base` is COM1 or the I/O window of a PCI function whose class says it is a serial port;
        // standard 16550 layout, before anything else uses it.
        let status = unsafe {
            outb(base + 1, 0x00); // Disable UART interrupts
            outb(base + 3, 0x80); // Enable DLAB to set baud divisor
            outb(base + 0, 0x01); // Divisor lo: 1 → 115200 baud
            outb(base + 1, 0x00); // Divisor hi
            outb(base + 3, 0x03); // 8 data bits, no parity, 1 stop bit
            outb(base + 2, 0xC7); // Enable FIFO, clear Tx/Rx, 14-byte threshold
            outb(base + 4, 0x0B); // RTS + DTR set, OUT2 enabled (needed for IRQs)
            inb(base + 5)
        };
        if base != COM1 || status != NO_UART { return; }
        match pci::serial_port() {
            Some((found, bdf)) => {
                base = found;
                SERIAL_BDF.store(bdf, core::sync::atomic::Ordering::Relaxed);
            }
            None => return,
        }
        SERIAL_BASE.store(base, core::sync::atomic::Ordering::Relaxed);
    }
}

/// Say where the serial console is, when it is not COM1 as on every other PC.
fn serial_report() {
    let base = serial_base();
    // SAFETY: reads the line status of the port `serial_init` chose; at worst it clears an error bit.
    let absent = unsafe { inb(base + 5) } == NO_UART;
    if base != COM1 {
        crate::kprintln!("serial: no COM1 on this machine; using the serial port on PCI at {:#06x}{}", base,
            if absent { ", which does not answer" } else { "" });
    } else if absent {
        crate::kprintln!("serial: no COM1 on this machine and no serial port on PCI - the display is the only output");
    }
}

/// Hook called by the neutral `commit_task` when it commits a user task. On x86 the ring is tracked by
/// the scheduler's `TASK_IS_USER` and the SYSRET machinery, so nothing arch-local is needed here - a
/// no-op. (ARM uses this to record the slot for its atomic-syscall timer check.)
pub fn note_user_task(_slot: usize) {}

/// Write one byte to COM1. Polls (bounded, `THRE_SPIN_CAP`) until the transmit holding register is
/// empty, and drops the byte if it never is.
///
/// Serialized through `SERIAL_LOCK` so concurrent calls from multiple cores cannot interleave THRE
/// polls with TX writes; the lock wait is bounded too, and on expiry the byte is written unlocked.
///
/// Precondition (not `unsafe`): `serial_init` must have been called before the first call.
pub fn serial_write_byte(b: u8) {
    use core::sync::atomic::Ordering;
    // Bounded best-effort lock acquire: a wedged SERIAL_LOCK must never spin a
    // core forever with IF=0 (see backlog/fixed/96-a-cross-core-reply-to-the-bsp-never-reaches-its-receiver.md).
    let mut got = false;
    let mut t = 0u32;
    while t < SERIAL_LOCK_SPIN_CAP {
        if SERIAL_LOCK
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            got = true;
            break;
        }
        core::hint::spin_loop();
        t += 1;
    }
    // SAFETY: port I/O to COM1; initialised before first use in _start.
    unsafe {
        // Bounded THRE poll: drop the byte rather than spin forever if the UART
        // never reports THR-empty (the unbounded poll was a real IF=0 wedge).
        if serial_thre_wait() {
            outb(serial_base(), b);
        }
    }
    if got {
        SERIAL_LOCK.store(false, Ordering::Release);
    }
    // Log stream → COM1. During boot it is ALSO mirrored to the framebuffer so the
    // user sees the init sequence on the TV; the shell ends this once boot output
    // settles (console_boot_complete). After that, logs are serial-only and only
    // the console path reaches the TV (Stage 1; docs/console-service.md).
    if boot_log_to_fb() {
        crate::bootcon::put_bytes(&[b]);
    }
}

/// Times a fault diagnostic had to be written UNLOCKED, and so may have spliced another line.
static SERIAL_UNLOCKED_EMITS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// How many fault diagnostics were written without the lock, and so may appear spliced into another
/// line. Zero means every diagnostic in this boot was emitted cleanly.
pub fn serial_unlocked_emit_count() -> u64 {
    SERIAL_UNLOCKED_EMITS.load(core::sync::atomic::Ordering::Relaxed)
}

/// Take `SERIAL_LOCK` around a fault diagnostic, if it can be taken SAFELY and QUICKLY.
///
/// The fault handlers print with the `_nolck` writers because they may have interrupted a `kprintln`
/// on this very core that holds the lock; blocking on it would deadlock. That reasoning is sound for
/// that case and ONLY that case. Bypassing the lock unconditionally also bypasses it when another
/// core is mid-line, and the two lines then interleave byte by byte - the corruption recorded in
/// `audits/kernel-audit.md` Audit 10, which produced both false FAILures and a false PASS in §22.
///
/// So it spins BRIEFLY and takes the lock if it comes free, and writes unlocked otherwise - which
/// covers both cases with one rule and no bookkeeping. When the holder is THIS core the spin simply
/// expires and we write unlocked, exactly as before; that costs a few microseconds on a path that is
/// already reporting a fault.
///
/// It deliberately does NOT identify the lock's owner to skip that spin. The first version did, and
/// the owner had to be recorded by the ordinary writers - which meant an APIC MMIO read
/// (`current_core_id`) on EVERY serial write, on a path that also runs during early boot BEFORE the
/// APIC is initialised, violating that function's stated precondition. It made A8/A9/A10 fail
/// reproducibly. A cheap rule that is always correct beats an optimisation that has to be maintained
/// by the hot path (§26.13).
///
/// Returns whether the lock is held and must be released.
pub fn serial_fault_lock_acquire() -> bool {
    use core::sync::atomic::Ordering;
    let mut t = 0u32;
    while t < SERIAL_FAULT_SPIN_CAP {
        if SERIAL_LOCK
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            return true;
        }
        core::hint::spin_loop();
        t += 1;
    }
    SERIAL_UNLOCKED_EMITS.fetch_add(1, Ordering::Relaxed);
    false
}

/// Release what `serial_fault_lock_acquire` took. A no-op when it did not take it.
pub fn serial_fault_lock_release(held: bool) {
    use core::sync::atomic::Ordering;
    if held {
        SERIAL_LOCK.store(false, Ordering::Release);
    }
}

/// Spin budget for the FAULT path, deliberately expressed in ITERATIONS rather than as a duration.
///
/// **A COUNT IS NOT A DURATION** (Commandment VIII), and an earlier version of this comment claimed
/// "microseconds, not milliseconds" - a claim about time made by a bound on iterations, which means
/// something different on every machine and was measured on none of them. Elsewhere on this path that
/// would be a defect: aarch64's `claim_serial` bounds its wait with `read_cycle_counter` for exactly that reason.
///
/// Here the count is the right primitive, and the reason is the path it runs on. This spins inside a
/// FAULT HANDLER, and a clock is a thing that can be part of what is broken - a wedged or
/// mis-calibrated timer would turn a bounded retry into an unbounded one at the worst possible moment.
/// An iteration count cannot fail that way. What the bound has to guarantee is only "briefly, then
/// give up", and the fallback (write unlocked, exactly as before) is always available, so being wrong
/// about the duration costs a slightly longer or shorter spin and nothing else.
///
/// So: no promise about wall time is made or needed. Small enough that the same-core case - where the
/// spin can never succeed - costs little on any machine this runs on.
const SERIAL_FAULT_SPIN_CAP: u32 = 2_000;

/// Spin cap for best-effort `SERIAL_LOCK` acquisition. An iteration count, not a duration: its wall
/// time differs per machine and has not been measured.
const SERIAL_LOCK_SPIN_CAP: u32 = 5_000_000;
/// Spin cap for the COM1 THRE (transmit-holding-register-empty) poll.
const THRE_SPIN_CAP: u32 = 1_000_000;

/// Poll COM1 LSR bit 5 (THR empty) up to `THRE_SPIN_CAP` times.
/// Returns `true` if the transmit register became empty, `false` on timeout.
///
/// # Safety
/// COM1 must be initialised; performs port I/O.
#[inline]
unsafe fn serial_thre_wait() -> bool {
    let mut k = 0u32;
    while k < THRE_SPIN_CAP {
        // SAFETY: reading the COM1 line-status register.
        if unsafe { inb(serial_base() + 5) } & 0x20 != 0 {
            return true;
        }
        core::hint::spin_loop();
        k += 1;
    }
    false
}

/// Write bytes to COM1, serializing the whole sequence through `SERIAL_LOCK`.
///
/// Best-effort lock: if `SERIAL_LOCK` can't be acquired within the spin cap it
/// proceeds anyway (so it still works during a hang where another core holds the
/// lock), but normally it serializes with `serial_write_byte` so concurrent
/// writers can't corrupt each other's THRE poll / TX FIFO state.  Every THRE
/// poll is bounded (drop the byte on timeout) so a stuck UART can't wedge a core
/// with IF=0.  (Formerly bypassed the lock with an unbounded poll - a real bug.)
pub fn serial_write_bytes_lockfree(s: &[u8]) {
    use core::sync::atomic::Ordering;
    let mut got = false;
    let mut t = 0u32;
    while t < SERIAL_LOCK_SPIN_CAP {
        if SERIAL_LOCK
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            got = true;
            break;
        }
        core::hint::spin_loop();
        t += 1;
    }
    for &b in s {
        // SAFETY: port I/O to COM1; bounded THRE poll, drop the byte on timeout.
        unsafe {
            if serial_thre_wait() {
                outb(serial_base(), b);
            }
        }
    }
    if got {
        SERIAL_LOCK.store(false, Ordering::Release);
    }
    // Log stream → COM1, mirrored to the framebuffer during boot. See
    // `serial_write_byte`.
    if boot_log_to_fb() {
        for &b in s {
            crate::bootcon::put_bytes(&[b]);
        }
    }
}

/// Write one byte to the **interactive console** - COM1 *and* the framebuffer
/// (TV). This is the CONSOLE path (the shell prompt, `observe`, keystroke echo);
/// kept separate from the log path so logs don't smear the TV. See
/// `docs/console-service.md` (Stage 1).
pub fn console_write_byte(b: u8) {
    serial_write_byte(b);
    // During boot, `serial_write_byte` already mirrored to the framebuffer; adding
    // it again here would double-render every console glyph. After boot-complete,
    // the log mirror is off, so the console path is what puts console output on the
    // TV.
    if !boot_log_to_fb() {
        crate::bootcon::put_bytes(&[b]);
    }
}

/// Write bytes to the interactive console - COM1 (serialised) and the framebuffer.
pub fn console_write_bytes(s: &[u8]) {
    console_write_bytes_gated(s, true);
}

/// As `console_write_bytes`, but `to_fb` controls whether the FRAMEBUFFER is written (serial always
/// is). The console foreground gate passes `false` for a backgrounded task while a TUI app (e.g.
/// `chaos`, syscall 40) owns the screen, so a muted task's output reaches serial only and never smears
/// the foreground app's display - the owner owns the screen for output as well as input.
pub fn console_write_bytes_gated(s: &[u8], to_fb: bool) {
    serial_write_bytes_lockfree(s);
    if to_fb && !boot_log_to_fb() {
        // One lock + one WC flush for the whole string, so it is atomic against
        // another core's console output (no interleaving mid-string).
        crate::bootcon::put_bytes(s);
    }
}

// ---------------------------------------------------------------------------
// Serial (COM2) - control channel for `osdev restart` (§17).
// ---------------------------------------------------------------------------

const COM2: u16 = 0x2F8;

/// Is there actually a UART at COM2 on this machine?
///
/// `false` until probed, and on a board with no second serial port it STAYS false - which is the
/// whole point. An absent ISA port reads back 0xFF on every register, and the receive path checks the
/// Line Status Register's Data Ready bit. All-ones means that bit is SET, so an absent port reports
/// "a byte is waiting" forever, and hands out 0xFF forever.
///
/// That is not a cosmetic wart. `control` polls this port and only sleeps when it comes up empty, so
/// on a machine with no COM2 it never sleeps: measured at 93-100% of core 1, which is the core `fs`
/// and `block-driver` are placed on. The storage path was being starved by a service draining a port
/// that does not exist. The user spotted it in `observe` before any test did.
static COM2_PRESENT: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Probe for a real UART at COM2 using its scratch register (the standard test, and the one Linux
/// uses): write a byte, read it back. RAM that remembers is a UART; an absent port returns 0xFF
/// whatever you wrote. Two different values, so a bus that happens to float to one of them cannot
/// pass by luck. Restores the register afterwards.
///
/// This is a property of the device, borrowed as such (26.14) - the scratch register exists for
/// exactly this, and nothing about how the answer is stored or reported is imported with it.
fn com2_probe() -> bool {
    // SAFETY: COM2 I/O ports; the scratch register (offset 7) is defined by the 16550 as general
    // storage with no side effects, so writing and restoring it cannot disturb the port.
    unsafe {
        let saved = inb(COM2 + 7);
        outb(COM2 + 7, 0xA5);
        let a = inb(COM2 + 7);
        outb(COM2 + 7, 0x5A);
        let b = inb(COM2 + 7);
        outb(COM2 + 7, saved);
        a == 0xA5 && b == 0x5A
    }
}

/// Initialise COM2 at 115200 baud, 8N1. Receive-only (no TX interrupts).
///
/// Idempotent: re-initialising reinitialises the port to the same settings.
pub fn com2_init() {
    // SAFETY: COM2 I/O ports; standard UART register layout; ring-0 port I/O is always permitted.
    unsafe {
        outb(COM2 + 1, 0x00); // Disable UART interrupts
        outb(COM2 + 3, 0x80); // DLAB on
        outb(COM2 + 0, 0x01); // 115200 baud divisor lo
        outb(COM2 + 1, 0x00); // divisor hi
        outb(COM2 + 3, 0x03); // 8N1
        outb(COM2 + 2, 0xC7); // FIFO on, clear
        outb(COM2 + 4, 0x0B); // RTS + DTR
    }
    // Probe AFTER configuring, and say which machine this is - invariant 12: the difference between
    // "there is an operator channel" and "there is not" is a printed fact, never a silent assumption.
    let present = com2_probe();
    COM2_PRESENT.store(present, core::sync::atomic::Ordering::Relaxed);
    if present {
        crate::kprintln!("com2: UART present at {:#06x} - operator control channel available", COM2);
    } else {
        crate::kprintln!(
            "com2: NO UART at {:#06x} - operator control channel unavailable (reads suppressed)",
            COM2);
    }
}

/// Read one byte from COM2 if the receive data register is non-empty.
pub fn com2_try_read_byte() -> Option<u8> {
    // No port, no bytes. Without this an absent UART's 0xFF Line Status Register reads as
    // "data ready" on every call and feeds `control` an infinite stream of 0xFF - see `COM2_PRESENT`.
    if !COM2_PRESENT.load(core::sync::atomic::Ordering::Relaxed) { return None; }
    // SAFETY: COM2 port reads; initialised before first use.
    unsafe {
        if inb(COM2 + 5) & 0x01 != 0 {
            Some(inb(COM2))
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// COM1 UART RX - interrupt-driven ring buffer for the shell service.
// ---------------------------------------------------------------------------

/// Bytes the console input ring holds.
///
/// SIZED TO ONE FULL COMMAND LINE (the shell's `MAX_LINE`, 256), and that derivation is the point:
/// the reader is a line-oriented shell, so the ring must survive the reader being busy for exactly
/// as long as one command takes. At 64 it did not - a line longer than 64 bytes typed or pasted
/// while the shell was still finishing the previous command lost its tail, including the CARRIAGE
/// RETURN, so the next command silently joined the mangled line. That is what `osdev test files`
/// was failing on: 40 checks red from ONE dropped byte.
///
/// aarch64 has been 256 since its ring was written (`arch/aarch64/uart_rx.rs`); x86 was the
/// inconsistent one, exactly as it was for the drop COUNTER a few commits ago. Same file, same
/// lesson twice: a bound must be derived from what the reader consumes, not picked.
///
/// The bound is still a bound (26.6) - 256 bytes of .bss, fixed, and an overflow beyond it is still
/// counted and reported below (invariant 12). A busier reader can still lose a byte; it can no
/// longer lose one to a single ordinary command line.
const COM1_RX_BUF_SIZE: usize = 256;

/// Single-producer (IRQ handler) / single-consumer (ConsoleRead syscall) ring buffer.
/// head = read index (consumer advances), tail = write index (producer advances).
/// Buffer is full when (tail - head) == COM1_RX_BUF_SIZE.
// SAFETY: Access is synchronised by the SPSC protocol: the producer (IRQ handler)
// only writes to indices [tail, next_tail) and the consumer only reads from [head, head+1).
// The atomic head/tail ensure visibility across cores via Release/Acquire ordering.
static mut COM1_RX_BUF: [u8; COM1_RX_BUF_SIZE] = [0u8; COM1_RX_BUF_SIZE];

/// Keystrokes discarded because the ring was full. Counted so a dropped key is a reportable
/// fact rather than a silence the user has to describe as "it trips sometimes".
static RX_DROPPED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// How many keystrokes the input ring has dropped since boot. 0 is the only good answer.
pub fn console_input_dropped() -> u32 { RX_DROPPED.load(core::sync::atomic::Ordering::Relaxed) }
static COM1_RX_HEAD: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
static COM1_RX_TAIL: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);

/// Task slot waiting for a console byte (u32::MAX = nobody blocked).
pub static CONSOLE_READ_WAITER: core::sync::atomic::AtomicU32 =
    core::sync::atomic::AtomicU32::new(u32::MAX);

/// Whether `console_push_byte` echoes keystrokes to the console (serial + TV).
/// Normally true. A foreground full-screen app (e.g. live `observe`) sets it
/// false while it owns the screen, so raw keystrokes (its `q`-to-quit poll) do
/// not smear its frame; the app paints the display itself. Restored on exit.
pub static CONSOLE_ECHO_ENABLED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(true);

/// Set keystroke echo on/off. Called from the `ConsoleEcho` syscall by a service
/// holding the CONSOLE_READ cap (the shell, or a foreground app).
pub fn set_console_echo(on: bool) -> bool {
    CONSOLE_ECHO_ENABLED.store(on, core::sync::atomic::Ordering::Release);
    true
}

/// The task slot that currently owns console input (keyboard) **exclusively**, or
/// `u32::MAX` for "unclaimed" - the normal state, in which any task holding the
/// CONSOLE_READ cap may read (today's behaviour, no regression). A full-screen
/// foreground app (e.g. the chaos runner) claims it for the duration of a run so
/// that input goes to exactly one task: while it is claimed, a console read from
/// any OTHER task returns empty. This is the kernel half of console foreground
/// ownership - the reusable primitive behind chaos's q-to-quit (the shell becomes
/// a chaos target without stealing the runner's keystrokes) and, later, a TUI
/// switcher. Echo suppression (CONSOLE_ECHO_ENABLED) already exists for the
/// paint-yourself half; this adds the missing exclusivity.
pub static CONSOLE_FOREGROUND: core::sync::atomic::AtomicU32 =
    core::sync::atomic::AtomicU32::new(u32::MAX);

/// Claim exclusive console input for `task_slot`. After this, only that task's
/// console reads return bytes; every other task reads empty. Gated upstream by the
/// CONSOLE_READ cap (the `ConsoleForeground` syscall).
pub fn claim_console_foreground(task_slot: u32) -> bool {
    CONSOLE_FOREGROUND.store(task_slot, core::sync::atomic::Ordering::Release);
    true
}

/// Release exclusive console input back to the unclaimed state (any CONSOLE_READ
/// holder may read again). Idempotent; the runner calls it on finish or `q`,
/// after it has ensured a live shell exists to hand control back to. Wakes any task
/// parked in a muted blocking read so it resumes at once.
pub fn release_console_foreground() -> bool {
    CONSOLE_FOREGROUND.store(u32::MAX, core::sync::atomic::Ordering::Release);
    wake_console_waiter();
    true
}

/// Release the console foreground IF `task_slot` is the current owner. A dying owner must release so a
/// dead TUI app (e.g. a killed or crashed `chaos`) cannot leave the system muted forever; a dying
/// NON-owner must not clobber a live owner's claim (the compare-exchange guards that). Wakes a parked
/// muted reader on success. Called from the task-kill path for every death - a cheap no-op for the
/// common case of a non-owner.
pub fn release_console_foreground_if_owner(task_slot: u32) {
    use core::sync::atomic::Ordering;
    if CONSOLE_FOREGROUND
        .compare_exchange(task_slot, u32::MAX, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        wake_console_waiter();
    }
}

/// Wake any task parked in a muted blocking `ConsoleRead` (it stops popping bytes while backgrounded,
/// so a foreground app's keystrokes reach the app) so it re-checks the foreground and resumes. result =
/// 0: its read loop simply re-runs and pops normally. No-op if nobody is parked.
fn wake_console_waiter() {
    let waiter = CONSOLE_READ_WAITER.load(core::sync::atomic::Ordering::Acquire);
    if waiter != u32::MAX {
        crate::task::scheduler::wake_by_slot(waiter as usize, 0);
    }
}

/// Whether `task_slot` may currently read console input: true if foreground is
/// unclaimed (normal) or this task is the claimant; false if another task holds it.
/// The single gate consulted by both console-read syscalls and the is-foreground
/// query.
pub fn console_foreground_allows(task_slot: u32) -> bool {
    let owner = CONSOLE_FOREGROUND.load(core::sync::atomic::Ordering::Acquire);
    owner == u32::MAX || owner == task_slot
}

/// Whether boot-time **log** output is also mirrored to the framebuffer (TV).
/// True during boot so the user sees the init sequence on the display; the shell
/// flips it false on the first keystroke and clears the screen, leaving a clean
/// interactive console (after that, only console output reaches the TV - Stage 1).
pub static BOOT_LOG_TO_FB: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(true);

#[inline]
fn boot_log_to_fb() -> bool {
    BOOT_LOG_TO_FB.load(core::sync::atomic::Ordering::Acquire)
}

/// Set once the boot screen has been dismissed (first `console_boot_complete`), so a respawned shell's
/// repeat call is a no-op and cannot wipe the screen. See console_boot_complete.
static BOOT_DISMISSED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// End boot-log mirroring to the framebuffer and clear the screen. Called from the `ConsoleBootComplete`
/// syscall once boot output has settled - the boot jargon has served its purpose; hand over a clean
/// console. IDEMPOTENT: only the FIRST call (cold boot, first shell) clears. A respawned shell - e.g. after
/// a `chaos max-carnage` sweep that kills the shell every round - calls this again on startup, but there is
/// no boot screen to dismiss then, and re-clearing would wipe whatever is on screen (the operator's chaos
/// panel). So every later call is a no-op: the screen is left exactly as it is.
pub fn console_boot_complete() -> bool {
    if BOOT_DISMISSED.swap(true, core::sync::atomic::Ordering::AcqRel) { return true; }
    BOOT_LOG_TO_FB.store(false, core::sync::atomic::Ordering::Release);
    crate::bootcon::clear_and_home();
    true
}

/// Set true by the USB keyboard driver (xHCI) once it has finished its setup -
/// in every terminal path: keyboard enumerated, no keyboard found, or no
/// controller/DMA. This is the deterministic end-of-boot signal: the input driver
/// is the last thing to come up, so when it reports in, the boot sequence is done.
/// The shell waits on this to auto-clear the boot screen - no timer, no heuristic.
pub static INPUT_READY: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Mark input-subsystem setup complete (from the `SignalInputReady` syscall, called
/// by the xHCI driver). The end-of-boot signal the shell watches.
pub fn set_input_ready() {
    INPUT_READY.store(true, core::sync::atomic::Ordering::Release);
}

/// Whether the input driver has reported in (exposed via `InspectKernel` query 10).
pub fn input_ready() -> bool {
    INPUT_READY.load(core::sync::atomic::Ordering::Acquire)
}

/// Serialises the console input ring's PRODUCERS. There are two, on different cores and in
/// different contexts: `uart_rx_drain_fifo` from the core-0 timer tick (or `uart_rx_drain_now`), and
/// `console_push_byte` from a USB driver's syscall on any core. Unserialised, two of them could read
/// the same tail and one byte be lost or both land in one slot (`backlog/fixed/80` K10). Taken with
/// `lock_irq`, so a syscall holding it on core 0 cannot be interrupted by the timer tick that would
/// then spin on it; the tick's own acquire nests (IF is already 0 there).
static COM1_RX_PRODUCER: crate::smp::SpinLock<()> = crate::smp::SpinLock::new(());

/// Push a byte into the COM1 RX ring buffer.
///
/// # Safety
/// The callers are `uart_rx_drain_fifo` (timer ISR, or `uart_rx_drain_now` under `cli`) and
/// `console_push_byte` (a syscall). Producers are serialised by `COM1_RX_PRODUCER`; the one consumer,
/// `uart_rx_pop`, needs no lock against them (head and tail are each written by one side).
pub unsafe fn uart_rx_push(b: u8) {
    let _producer = COM1_RX_PRODUCER.lock_irq();
    use core::sync::atomic::Ordering;
    let tail = COM1_RX_TAIL.load(Ordering::Relaxed);
    let head = COM1_RX_HEAD.load(Ordering::Acquire);
    let next_tail = (tail + 1) % COM1_RX_BUF_SIZE;
    if next_tail == head {
        // A DROPPED KEYSTROKE IS A FAILURE, so say so (invariant 12).
        //
        // This used to `return` and nothing more. The byte vanished with no counter and no log, so a
        // full ring looked exactly like a flaky keyboard - "it trips sometimes when you bash it" -
        // and left nothing in a 15000-line serial capture to find. AArch64 has counted and reported
        // this since its ring was written (`arch/aarch64/uart_rx.rs`); x86 was the inconsistent one.
        //
        // Reported on the FIRST drop only. This runs in the IRQ handler, so it must not turn a full
        // ring into a flood of logging that keeps the ring full; the running total is available to
        // whoever wants the magnitude.
        if RX_DROPPED.fetch_add(1, Ordering::Relaxed) == 0 {
            crate::kprintln!(
                "x86_64: console input ring FULL - a keystroke was dropped (nothing is draining it)"
            );
        }
        return;
    }
    // SAFETY: tail index is within COM1_RX_BUF bounds; `COM1_RX_PRODUCER` is held, so this is the
    // only producer writing it.
    unsafe { COM1_RX_BUF[tail] = b; }
    COM1_RX_TAIL.store(next_tail, Ordering::Release);
}

/// Pop one byte from the COM1 RX ring buffer (called from ConsoleRead syscall).
///
/// Returns `None` if the buffer is empty.
pub fn uart_rx_pop() -> Option<u8> {
    use core::sync::atomic::Ordering;
    let head = COM1_RX_HEAD.load(Ordering::Relaxed);
    let tail = COM1_RX_TAIL.load(Ordering::Acquire);
    if head == tail {
        return None;
    }
    // SAFETY: head index is within COM1_RX_BUF bounds; only the consumer reads here.
    let b = unsafe { COM1_RX_BUF[head] };
    COM1_RX_HEAD.store((head + 1) % COM1_RX_BUF_SIZE, Ordering::Release);
    Some(b)
}

/// Poll COM1 RX and wake any task blocked in ConsoleRead.
///
/// Called from the core-0 timer ISR every 10 ms.
/// Replaces IRQ-driven reception - the legacy PIC (IRQ 4) is fully masked;
/// APIC-only kernels must poll the UART LSR instead.
pub fn uart_rx_poll() {
    use core::sync::atomic::Ordering;
    // SAFETY: called from timer ISR with IF=0, so no re-entrancy; the ring's other producer,
    // `console_push_byte`, is serialised against this one by `COM1_RX_PRODUCER` (uart_rx_isr_stub is
    // dead code since IRQ 4 is masked).
    unsafe { uart_rx_drain_fifo(); }
    let head = COM1_RX_HEAD.load(Ordering::Acquire);
    let tail = COM1_RX_TAIL.load(Ordering::Acquire);
    if head != tail {
        let waiter = CONSOLE_READ_WAITER.load(Ordering::Acquire);
        if waiter != u32::MAX {
            crate::task::scheduler::wake_by_slot(waiter as usize, 0);
        }
    }
}

/// Drain the COM1 UART FIFO into the input ring RIGHT NOW, independent of the timer-ISR poll.
/// `chaos max-carnage` starves the core-0 timer ISR (long IF=0 kernel work + slow tick), so
/// `uart_rx_poll` stops running and the serial `q`-to-abort sits undrained in the UART FIFO -
/// leaving the operator no way to stop the storm (the USB `q` path is dead too: its drivers are
/// storm victims). A console reader (the chaos `q`-poll, syscall 24) calls this before popping the
/// ring, so input capture never hinges on the ISR. IF-guarded: `cli` around the drain so it does
/// not race the timer ISR on the single-producer ring tail; IF is restored to its prior value
/// (the syscall path is IF=1, but restore exactly rather than assume). Safe to call from a syscall.
pub fn uart_rx_drain_now() {
    // SAFETY: pushfq reads RFLAGS to restore IF exactly; cli makes uart_rx_drain_fifo (the documented
    // FIFO->ring drain, normally ISR-only) atomic vs the timer ISR's own drain of the same ring.
    unsafe {
        let flags: u64;
        core::arch::asm!("pushfq; pop {f}; cli", f = out(reg) flags);
        uart_rx_drain_fifo();
        if flags & 0x200 != 0 {
            enable_interrupts();
        }
    }
}

/// Inject one byte into the console input ring from a userspace input driver
/// (the USB keyboard, §12), then wake any blocked ConsoleRead. Mirrors the COM1
/// poll path's push + wake, so USB keystrokes reach the shell exactly like
/// serial bytes would. The COM1 poll is the ring's other producer; the two are serialised by
/// `COM1_RX_PRODUCER` (until 2026-10-10 they were not, which is `backlog/fixed/80` K10).
pub fn console_push_byte(b: u8) {
    use core::sync::atomic::Ordering;
    // Capture the byte into the input ring + wake any reader FIRST, before the echo.
    // The echo writes to the framebuffer (a slow, locked scroll); if a foreground
    // command is ALSO scrolling heavily (e.g. `ping` printing a line a second), the
    // echo stalls on that contention - and with the ring push AFTER it, the keystroke
    // would never become readable, so `q` could not quit the command. Ring-first makes
    // input capture independent of the display: the byte is readable immediately and
    // the echo (display only) happens after and may block harmlessly.
    // SAFETY: `uart_rx_push` takes the producer lock itself (see note above).
    unsafe { uart_rx_push(b) };
    let waiter = CONSOLE_READ_WAITER.load(Ordering::Acquire);
    if waiter != u32::MAX {
        crate::task::scheduler::wake_by_slot(waiter as usize, 0);
    }
    // Echo the keystroke to the console (serial + framebuffer) so the user sees their
    // input inline - the framebuffer has no terminal-side local echo, so without this
    // typing is invisible on a display. (On a serial terminal, turn local echo OFF so
    // characters are not doubled.) Enter advances a line. Suppressed while a foreground
    // full-screen app owns the screen (it paints the display itself; its raw key polls
    // must not smear its frame).
    if CONSOLE_ECHO_ENABLED.load(Ordering::Acquire) {
        match b {
            b'\n' | b'\r' => console_write_bytes(b"\r\n"),
            // Backspace is NOT echoed here: a destructive erase (BS, space, BS) would
            // chew past the prompt when the line is empty. Line editing is the reader's
            // policy - the shell echoes the erase only when it has a character to delete.
            0x20..=0x7e   => console_write_byte(b),
            _             => {}
        }
    }
}

/// The line status of a port with no UART behind it: every bit set, which includes "a byte is ready". A
/// laptop has no COM1, and the drain below, believing that bit, never returned from the first timer tick
/// (`backlog/fixed/175`; `COM2_PRESENT` is the same fact about the other port). A real 16550 cannot hold this
/// value: reading the register clears its error bits, so one that ever showed it is drained next tick.
const NO_UART: u8 = 0xFF;

/// The most one drain takes, which is the ring's own size: more could only be dropped. What is left waits
/// for the next tick, so a port that never runs dry cannot hold core 0 with interrupts off.
const COM1_DRAIN_MAX: usize = COM1_RX_BUF_SIZE;

/// Drain the available COM1 RX bytes into the ring buffer, at most `COM1_DRAIN_MAX` of them.
///
/// # Safety
/// Must be called with IF=0: from the core-0 timer tick (`uart_rx_poll`) or `uart_rx_drain_now`,
/// which clears IF around it. (There is no COM1 IRQ: the PIC stays masked.)
pub unsafe fn uart_rx_drain_fifo() {
    // SAFETY: port I/O to COM1; called from ISR with interrupts disabled.
    unsafe {
        for _ in 0..COM1_DRAIN_MAX {
            let status = inb(serial_base() + 5);
            if status == NO_UART || status & 0x01 == 0 {
                return;
            }
            let b = inb(serial_base());
            uart_rx_push(b);
        }
    }
}

// ---------------------------------------------------------------------------
// Port I/O helpers.
// ---------------------------------------------------------------------------

/// One complete PCI configuration read, for a holder of `PCI_CFG`.
///
/// The work is in `pci`, beside the `PCI_CONFIG_LOCK` it must be serialized against. This is the
/// arch's entry point for the syscall and nothing more.
pub fn pci_cfg_read32(sel: u32, off: u16) -> Option<u32> {
    pci::cfg_read_gated(sel, off)
}

/// Is there an ethernet controller SOLDERED TO THE SOC - one that is on no bus the kernel can walk?
///
/// The Pi 4's GENET is memory-mapped at a fixed address and appears in no PCI table, so "is there a
/// NIC" cannot be answered by a bus scan on that port. This is deliberately NOT a second source for
/// the same fact: `pci::nic()` answers "is there a PCI ethernet controller", this answers "is there an
/// SoC one", and a machine has whichever it has. Merging them into one static was what put a
/// non-PCI device's presence into a variable called `pci::NIC_FOUND`.
///
/// It answers WHICH one (`task::soc_nic`), not only whether, because a driver for an SoC MAC has no
/// other way to know which silicon it was granted: there is no vendor/device pair to read
/// (`backlog/fixed/21`). None on this port.
pub fn soc_nic() -> u32 { crate::task::soc_nic::NONE }
/// Which system-on-chip this is (`task::soc`): a PC has none this kernel names.
pub fn soc() -> u32 { crate::task::soc::NONE }
/// Is a device of this fixed kind (`task::kind`) on this board? None here: the arch answers by KIND,
/// never by the name of a service (`docs/audio.md`, "No service names in the kernel").
pub fn fixed_device_present(kind: u32) -> bool {
    if kind == crate::task::kind::SECURITY_CHIP { acpi::has_security_chip() } else { device_port::present(kind) }
}

/// Who made this CPU, and which one - written into a caller-supplied buffer, returning its length.
///
/// **A log has to say which MACHINE it came from.** The boot banner reports the ARCH
/// (`GodspeedOS 0.12.0 x86_64`), and "x86_64" is two very different boards here: an AMD GX-420GI and
/// an Intel Gemini Lake, which have already diverged in ways that mattered - the AMD box needs IOMMU
/// passthrough for a firmware DMA quirk, the Intel one has a device with no function 0 and a NIC
/// behind a bridge. Reading a serial log and having to ASK which machine produced it is how a fact
/// about one board gets generalised into a claim about the port.
///
/// The BRAND string is preferred over the vendor id because it names the exact part, not just who
/// made it. It lives in CPUID leaves 0x80000002-4 as 48 bytes of ASCII; leaf 0x80000000 reports the
/// highest extended leaf, and a CPU that does not reach 0x80000004 falls back to the 12-byte vendor
/// id from leaf 0 (`GenuineIntel`, `AuthenticAMD`), which every x86_64 CPU has.
pub fn cpu_identity(buf: &mut [u8]) -> usize {
    let mut n = 0usize;
    let mut push = |b: u8, n: &mut usize| {
        if *n < buf.len() { buf[*n] = b; *n += 1; }
    };
    // `__cpuid` is a safe function: CPUID is unprivileged and on every x86_64 CPU. Leaf 0x80000000
    // reports the highest extended leaf supported, which is the documented way to ask before using 2..4.
    let ext = core::arch::x86_64::__cpuid(0x8000_0000).eax;
    if ext >= 0x8000_0004 {
        for leaf in 0x8000_0002u32..=0x8000_0004 {
            // Present: guarded by the `ext` check immediately above.
            let r = core::arch::x86_64::__cpuid(leaf);
            for word in [r.eax, r.ebx, r.ecx, r.edx] {
                for b in word.to_le_bytes() {
                    // The brand string is NUL-padded and often leading-space padded; keep it printable
                    // and stop at the terminator so the banner is one tidy line.
                    if b == 0 { return trim_len(buf, n); }
                    push(b, &mut n);
                }
            }
        }
        return trim_len(buf, n);
    }
    // Leaf 0 is present on every x86_64 CPU.
    let r = core::arch::x86_64::__cpuid(0);
    for word in [r.ebx, r.edx, r.ecx] {
        for b in word.to_le_bytes() { push(b, &mut n); }
    }
    trim_len(buf, n)
}

/// Drop trailing spaces so a brand string padded to 48 bytes does not pad the log line too.
fn trim_len(buf: &[u8], mut n: usize) -> usize {
    while n > 0 && (buf[n - 1] == b' ' || buf[n - 1] == 0) { n -= 1; }
    n
}

unsafe fn outb(port: u16, val: u8) {
    // SAFETY: caller is responsible for port validity and timing.
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") port,
            in("al") val,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[inline]
unsafe fn inb(port: u16) -> u8 {
    // SAFETY: caller is responsible for port validity.
    let val: u8;
    unsafe {
        core::arch::asm!(
            "in al, dx",
            out("al") val,
            in("dx") port,
            options(nomem, nostack, preserves_flags)
        );
    }
    val
}

/// Must a driver's DMA arena be mapped UNCACHED on this architecture?
///
/// x86 DMA is cache-coherent: the arena stays cacheable and needs no maintenance.
pub const DMA_ARENA_UNCACHED: bool = false;
/// Make a driver's DMA arena, just zeroed through the kernel's own mapping, what the driver and its device read
/// (`task::spawn_service_with_image`). Nothing to do here: x86 DMA is cache-coherent and the arena is cacheable.
pub fn publish_dma_arena(_phys: u64, _len: usize) {}

/// Where a driver's DMA arena is mapped in ITS address space.
///
/// Per-arch because it is an ADDRESS, and an address is only meaningful in an address space that can
/// hold it. The shared constant was `0x2_0000_0000`, an x86_64 value: on ARMv7 that is above the 32-bit
/// ceiling, and the mapper truncated it to 0, laying the arena over the kernel's low megabyte.
pub const DRIVER_DMA_VA: u64 = 0x2_0000_0000;
