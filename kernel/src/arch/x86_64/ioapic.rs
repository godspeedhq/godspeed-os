// SPDX-License-Identifier: GPL-2.0-only
//! I/O APIC - routing legacy (pin-based, INTx) device interrupts to the local APIC (§12).
//!
//! MSI-capable devices (the xHCI) deliver their interrupt straight to the LAPIC, so they
//! need no IOAPIC. Legacy-INTx-only devices (the EHCI on the T630) assert a *level-triggered*
//! PCI interrupt pin; the IOAPIC translates that pin (a Global System Interrupt) into a
//! local-APIC vector. This module programs one redirection-table entry per such device and
//! provides mask/unmask - the kernel masks a level entry while a userspace driver handles it
//! (so it doesn't re-fire / storm) and the driver unmasks after clearing the device's source.
//!
//! v1 assumes the IOAPIC at the architectural default `0xFEC00000` (true on essentially all
//! PCs incl. the T630/QEMU) and a single IOAPIC; a multi-IOAPIC machine would parse the ACPI
//! MADT for the base + GSI ranges. Uncached MMIO mapping mirrors the IOMMU/MSI-X pattern.

use core::sync::atomic::{AtomicU8, Ordering};
use portable_atomic::AtomicU64;

/// Architectural default IOAPIC physical base (all standard PCs).
const IOAPIC_PHYS_DEFAULT: u64 = 0xFEC0_0000;

/// Kernel virtual address the IOAPIC MMIO is mapped at (HHDM alias, uncached). 0 until init.
static IOAPIC_VA: AtomicU64 = AtomicU64::new(0);

/// IOAPIC register window: IOREGSEL (index) at +0x00, IOWIN (data) at +0x10.
const IOREGSEL: u64 = 0x00;
const IOWIN: u64 = 0x10;

/// Read IOAPIC register `reg` (indirect: write the index to IOREGSEL, read IOWIN).
///
/// # Safety
/// `init` must have mapped the MMIO.
unsafe fn read(va: u64, reg: u32) -> u32 {
    // SAFETY: IOREGSEL/IOWIN are in the mapped uncached IOAPIC MMIO page.
    unsafe {
        core::ptr::write_volatile((va + IOREGSEL) as *mut u32, reg);
        core::ptr::read_volatile((va + IOWIN) as *const u32)
    }
}

/// Write IOAPIC register `reg`.
///
/// # Safety
/// `init` must have mapped the MMIO.
unsafe fn write(va: u64, reg: u32, val: u32) {
    // SAFETY: IOREGSEL/IOWIN are in the mapped uncached IOAPIC MMIO page.
    unsafe {
        core::ptr::write_volatile((va + IOREGSEL) as *mut u32, reg);
        core::ptr::write_volatile((va + IOWIN) as *mut u32, val);
    }
}

/// Map the IOAPIC MMIO (uncached). Idempotent; safe to call once on the BSP at boot.
pub fn init() {
    if IOAPIC_VA.load(Ordering::Relaxed) != 0 {
        return;
    }
    // A9-1: prove the large-page guard before this function exercises the mapping path. Sited here
    // rather than in `kernel_main` because neutral code may not name a specific arch (the
    // arch-boundary guard), and because this is the subsystem the A9 findings concern. By now the
    // frame allocator is up, which the selftest needs.
    #[cfg(feature = "mmio-map-fault-test")]
    let _ = crate::arch::x86_64::page_tables::selftest_large_page_guard();
    let phys = IOAPIC_PHYS_DEFAULT;
    let hhdm = crate::arch::x86_64::page_tables::get_hhdm_offset();
    let va = hhdm.wrapping_add(phys);
    {
        use crate::arch::x86_64::page_tables::{map_in_active_tables, PageFlags};
        let flags = PageFlags::PRESENT.bits()
            | PageFlags::WRITABLE.bits()
            | PageFlags::NO_EXEC.bits()
            | PageFlags::PWT.bits()
            | PageFlags::PCD.bits();
        // SAFETY: page-aligned MMIO page (the IOAPIC register window), uncached.
        #[cfg(not(feature = "mmio-map-fault-test"))]
        let mapped = unsafe { map_in_active_tables(va, phys, flags) };
        // Fault injection: pretend the allocator could not supply a page-table frame, so the recovery
        // below is exercised on a machine where it would otherwise never run.
        #[cfg(feature = "mmio-map-fault-test")]
        let mapped: Result<(), crate::arch::x86_64::page_tables::MapError> =
            Err(crate::arch::x86_64::page_tables::MapError::FrameAllocFailed);
        // CHECK the verdict. This used to be `let _ =`, and the register read below went ahead anyway
        // under a SAFETY comment asserting the page was "just mapped" - an assertion whose evidence
        // this code had discarded (kernel-audit A9-2). `map_in_active_tables` really can fail
        // (`FrameAllocFailed`), and reading an unmapped VA here is a ring-0 page fault at boot.
        if let Err(e) = mapped {
            // Distinguish "not mapped" from "already mapped by someone else": `AlreadyMapped` means the
            // address is usable but our uncached flags were not applied, which is worth saying out loud
            // for MMIO but is not a reason to give up interrupt routing.
            if crate::arch::x86_64::page_tables::entry_for_va(va).is_none() {
                crate::kprintln!(
                    "ioapic: MMIO map FAILED ({:?}) for {:#x} - no interrupt routing on this machine",
                    e, phys
                );
                return; // IOAPIC_VA stays 0, so `set_redir` no-ops rather than touching a bad address
            }
            crate::kprintln!(
                "ioapic: {:#x} was already mapped ({:?}); using it, but the requested uncached \
                 (PCD|PWT) flags were NOT applied",
                phys, e
            );
        }
    }
    IOAPIC_VA.store(va, Ordering::Relaxed);
    // IOAPIC Version register (0x01) bits[23:16] = max redirection entry (table size - 1).
    // SAFETY: the mapping above was checked - either we established it, or `entry_for_va` confirmed
    // the address is already mapped. Both paths reach here only with `va` mapped.
    let ver = unsafe { read(va, 0x01) };
    crate::kprintln!(
        "ioapic: mapped at {:#x} (ver={:#04x}, {} redirection entries)",
        phys, ver & 0xFF, ((ver >> 16) & 0xFF) + 1
    );
}

/// Program redirection entry `gsi` to deliver to local-APIC `vector` on `dest_apic`, as a
/// **level-triggered, active-low** interrupt (the PCI INTx convention), masked per `masked`.
/// Fixed delivery, physical destination. No-op if `init` has not mapped the IOAPIC.
pub fn set_redir(gsi: u8, vector: u8, dest_apic: u8, masked: bool) {
    set_line(gsi, vector, dest_apic, masked, true, true);
}

/// As `set_redir`, for a line whose trigger and polarity are not PCI's: an ISA line is an active-high edge unless the
/// firmware says otherwise (`acpi::isa_line`).
pub fn set_line(gsi: u8, vector: u8, dest_apic: u8, masked: bool, level: bool, active_low: bool) {
    let va = IOAPIC_VA.load(Ordering::Relaxed);
    if va == 0 {
        return;
    }
    // Low dword: vector[7:0], delivery=fixed(000), destmode=physical(0), polarity (bit13, 1 is active-low),
    // trigger (bit15, 1 is level), mask (bit16). High dword: dest APIC id in [31:24].
    let low = (vector as u32)
        | ((active_low as u32) << 13)
        | ((level as u32) << 15)
        | ((masked as u32) << 16);
    let high = (dest_apic as u32) << 24;
    let idx = 0x10 + 2 * gsi as u32;
    // SAFETY: IOAPIC mapped; write high first then low (Intel-recommended: program the masked
    // entry's data before clearing the mask isn't needed here since we set both atomically
    // per-dword and the entry is consistent before any unmask).
    unsafe {
        write(va, idx + 1, high);
        write(va, idx, low);
    }
}

/// Mask (`true`) or unmask (`false`) redirection entry `gsi` by toggling bit 16. Used to
/// gate a level interrupt while a userspace driver handles it (§12).
pub fn set_mask(gsi: u8, masked: bool) {
    let va = IOAPIC_VA.load(Ordering::Relaxed);
    if va == 0 {
        return;
    }
    let idx = 0x10 + 2 * gsi as u32;
    // SAFETY: IOAPIC mapped; read-modify-write the low dword's mask bit.
    unsafe {
        let low = read(va, idx);
        let new = if masked { low | (1 << 16) } else { low & !(1 << 16) };
        write(va, idx, new);
    }
}

/// Re-aim redirection entry `gsi` at local APIC `dest_apic`, leaving its vector, trigger, polarity
/// and MASK exactly as they are: only the high dword, which holds nothing but the destination, is
/// written. Used to follow a driver to the core it was spawned on (`pci::program_ehci_msi`,
/// backlog/fixed/80 K17). Its caller runs at spawn, when the dead instance's line is already masked
/// (`interrupt::route::unregister_endpoint`), so no interrupt is in flight to the old destination.
pub fn set_dest(gsi: u8, dest_apic: u8) {
    let va = IOAPIC_VA.load(Ordering::Relaxed);
    if va == 0 {
        return;
    }
    let idx = 0x10 + 2 * gsi as u32;
    // SAFETY: IOAPIC mapped; the high dword of a redirection entry is the destination field and
    // nothing else, so writing it changes where the entry delivers and no other property of it.
    unsafe { write(va, idx + 1, (dest_apic as u32) << 24) };
}

/// BSP local-APIC id - the destination for level INTx routes. Captured at boot from the
/// Limine SMP response (`mod.rs`). `0xFF` until set; `bsp_lapic_id()` then falls back to 0 - the
/// BSP id on QEMU, but NOT on every machine (the T630's BSP is LAPIC id 16).
static BSP_LAPIC_ID: AtomicU8 = AtomicU8::new(0xFF);

/// Record the BSP's local APIC id. FIRST WRITER WINS, which is what makes this correct to call from
/// the per-core APIC init: the BSP runs it before it starts any AP, so the first caller IS the BSP and
/// a later AP cannot overwrite it with its own id. Today the first caller is `collect_boot_info` in
/// `_start` (Limine's `bsp_lapic_id`); `init_local_apic` and `publish_bsp_lapic_id` also call it.
///
/// This once had NO CALLERS. `BSP_LAPIC_ID` therefore sat at its 0xFF sentinel forever and `bsp_lapic_id()`
/// returned the 0 fallback unconditionally - a hard-coded constant wearing the shape of a lookup, which
/// is worse than the constant because it reads as though it were measured.
///
/// What it broke: `usb_irq_dest_lapic` aims a device's MSI at the driver's core, falling back to the
/// BSP when that core is not running. On a multi-core boot the fallback is rarely taken, so the real id
/// came from Limine and the bug stayed hidden. On a SINGLE-CORE boot the contracted core never exists,
/// so the fallback is always taken and every MSI was addressed to APIC id 0 whether or not that is this
/// machine's BSP. An MSI aimed at an APIC id nothing answers to is delivered nowhere and reported by
/// no one, which is the T630's `0 MSI` exactly.
pub fn set_bsp_lapic_id(id: u8) {
    let _ = BSP_LAPIC_ID.compare_exchange(0xFF, id, Ordering::Relaxed, Ordering::Relaxed);
}

/// The BSP local-APIC id to route level interrupts to (0 if not captured).
pub fn bsp_lapic_id() -> u8 {
    let id = BSP_LAPIC_ID.load(Ordering::Relaxed);
    if id == 0xFF { 0 } else { id }
}

// Level-triggered (INTx) route table: each entry binds an IDT `vector` to an IOAPIC `gsi`,
// so the generic IRQ dispatch (`route::deliver`) can mask the source while the driver handles
// it and the driver can unmask after acking. A *single* vector may have *several* GSI entries
// - on a machine with no ACPI _PRT parser we route a legacy-INTx device to a candidate set of
// GSIs (the real one plus the platform's PCI-INTx range) and mask/unmask the whole set, since
// only one such device exists and the spurious entries never fire. Empty slots hold vector
// `0xFF`. Edge MSI vectors (the xHCI's) are never registered here, so they are never masked.
const MAX_LEVEL_ROUTES: usize = 16;
static LEVEL_ROUTE_VEC: [AtomicU8; MAX_LEVEL_ROUTES] =
    [const { AtomicU8::new(0xFF) }; MAX_LEVEL_ROUTES];
static LEVEL_ROUTE_GSI: [AtomicU8; MAX_LEVEL_ROUTES] =
    [const { AtomicU8::new(0xFF) }; MAX_LEVEL_ROUTES];

/// Record that IDT `vector` is a level-triggered IOAPIC route on `gsi` (enables mask/unmask).
/// May be called several times for one vector to register a candidate GSI set.
///
/// A route already recorded is not recorded twice: a driver that respawns registers its routes again,
/// and each respawn used to take a fresh slot. A route that finds the table full is SAID, not dropped:
/// without its slot the line is never masked while the driver handles it, nor unmasked after
/// (`backlog/fixed/80` K12, 2026-10-10).
pub fn set_level_route(vector: u8, gsi: u8) {
    for i in 0..MAX_LEVEL_ROUTES {
        if LEVEL_ROUTE_VEC[i].load(Ordering::Relaxed) == vector
            && LEVEL_ROUTE_GSI[i].load(Ordering::Relaxed) == gsi
        {
            return;
        }
    }
    for i in 0..MAX_LEVEL_ROUTES {
        if LEVEL_ROUTE_VEC[i].load(Ordering::Relaxed) == 0xFF {
            LEVEL_ROUTE_GSI[i].store(gsi, Ordering::Relaxed);
            LEVEL_ROUTE_VEC[i].store(vector, Ordering::Relaxed);
            return;
        }
    }
    crate::kprintln!(
        "ioapic: level route vector {:#04x} GSI {} NOT recorded - all {} level-route slots are in use, so this line is never masked or unmasked",
        vector, gsi, MAX_LEVEL_ROUTES);
}

/// Mask the IOAPIC source(s) for `vector` if it has level route(s) (no-op for edge/MSI vectors).
/// Called from interrupt dispatch so a level INTx doesn't re-fire while the driver handles it.
pub fn mask_vector(vector: u8) {
    for i in 0..MAX_LEVEL_ROUTES {
        if LEVEL_ROUTE_VEC[i].load(Ordering::Relaxed) == vector {
            set_mask(LEVEL_ROUTE_GSI[i].load(Ordering::Relaxed), true);
        }
    }
}

/// Unmask the IOAPIC source(s) for `vector` if it has level route(s) - the driver calls this
/// (via a syscall) after clearing the device's interrupt source. No-op for edge/MSI vectors.
pub fn unmask_vector(vector: u8) {
    for i in 0..MAX_LEVEL_ROUTES {
        if LEVEL_ROUTE_VEC[i].load(Ordering::Relaxed) == vector {
            set_mask(LEVEL_ROUTE_GSI[i].load(Ordering::Relaxed), false);
        }
    }
}
