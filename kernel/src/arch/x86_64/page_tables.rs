// SPDX-License-Identifier: GPL-2.0-only
//! x86_64 four-level page table management - §10.
//!
//! Each task gets its own CR3.  The kernel region (PML4 entries 256-511) is
//! copied from the Limine-set-up PML4 into every new address space so that
//! syscall entry/exit never needs a CR3 switch.
//!
//! Physical frames are accessed via Limine's higher-half direct map (HHDM):
//!   virtual = HHDM_OFFSET + physical
//! `set_hhdm_offset` must be called during memory::init before any PageTable
//! is created.

use crate::memory::allocator::alloc_frame;
use crate::memory::frame::{Frame, PhysAddr};

pub const PAGE_SIZE: usize = 4096;

// ---------------------------------------------------------------------------
// HHDM offset - set once during memory::init, read-only after.
// ---------------------------------------------------------------------------

static mut HHDM_OFFSET: u64 = 0;

/// True if physical RAM is directly addressable (VA == PA), so a zero HHDM offset is VALID
/// rather than "unset". x86 reaches frames through Limine's higher-half direct map, so this is false.
pub const PHYS_IS_IDENTITY: bool = false;

/// The lowest physical address the frame allocator may hand out: 1 MiB. Below it is the PC's legacy
/// low memory (the real-mode vector table at 0, the BIOS data area, the EBDA, option ROM scratch), which
/// firmware still writes behind the OS's back: SMM handlers, legacy-USB emulation, and any device
/// programmed with a null DMA address all land there. Firmware can report it as usable regardless. On the
/// Dell Wyse 5070 the per-core table that held the cores' ready flags was carved at physical 0, and in
/// `chaos` two of those flags were cleared by no kernel store; a core that lost its flag ran as core 0
/// and the machine double-faulted (backlog/fixed/134). Linux reserves the first 1 MiB on x86 for the same
/// reason (`arch/x86/kernel/setup.c`, "always reserve the first 1M of RAM"); this is that fact about the
/// platform, not that system's design.
pub const FIRST_ALLOCATABLE_PHYS: u64 = 0x10_0000;

/// The BOOTLOADER placed this kernel's page tables in RAM the allocator would otherwise hand out, so
/// `protect_kernel_page_table_frames` must walk them and mark those frames used. True here: Limine
/// builds the initial tables and leaves them in bootloader-reclaimable memory.
pub const BOOTLOADER_PLACED_TABLES: bool = true;


/// Read the HHDM offset set during memory init.
///
/// Returns 0 if called before `set_hhdm_offset`.
#[inline]
pub fn get_hhdm_offset() -> u64 {
    // SAFETY: written once before any caller can observe it; read-only after.
    unsafe { HHDM_OFFSET }
}

/// Store the HHDM base address provided by Limine.
///
/// # Safety
/// Must be called exactly once, by the BSP, before any `PageTable` is created.
pub unsafe fn set_hhdm_offset(offset: u64) {
    // SAFETY: single-threaded init; no concurrent readers yet.
    unsafe { HHDM_OFFSET = offset };
}

/// Convert a physical address to a kernel-accessible virtual pointer.
///
/// # Safety
/// `phys` must be within the physical address range covered by the HHDM.
#[inline]
unsafe fn phys_to_virt(phys: u64) -> *mut u64 {
    // SAFETY: HHDM_OFFSET set during init; caller validates phys.
    (unsafe { HHDM_OFFSET } + phys) as *mut u64
}

// ---------------------------------------------------------------------------
// Page-table entry helpers.
// ---------------------------------------------------------------------------

/// Extract the physical address stored in a non-zero page-table entry.
#[inline]
fn entry_phys(entry: u64) -> u64 {
    entry & 0x000F_FFFF_FFFF_F000
}

#[inline]
fn entry_present(entry: u64) -> bool {
    entry & PageFlags::PRESENT.bits() != 0
}

/// Read the entry at `index` from the table whose root is at `table_phys`.
///
/// # Safety
/// `table_phys` must point to a valid, HHDM-accessible page-table page.
#[inline]
unsafe fn read_entry(table_phys: u64, index: usize) -> u64 {
    // SAFETY: caller guarantees table_phys is valid.
    unsafe { phys_to_virt(table_phys).add(index).read_volatile() }
}

/// Write `value` to `index` in the table at `table_phys`.
///
/// # Safety
/// `table_phys` must point to a valid, HHDM-accessible page-table page.
#[inline]
unsafe fn write_entry(table_phys: u64, index: usize, value: u64) {
    // SAFETY: caller guarantees table_phys is valid.
    unsafe { phys_to_virt(table_phys).add(index).write_volatile(value) }
}

// ---------------------------------------------------------------------------
// Virtual address index extraction.
// ---------------------------------------------------------------------------

#[inline] fn pml4_idx(va: u64) -> usize { ((va >> 39) & 0x1FF) as usize }
#[inline] fn pdpt_idx(va: u64) -> usize { ((va >> 30) & 0x1FF) as usize }
#[inline] fn pd_idx  (va: u64) -> usize { ((va >> 21) & 0x1FF) as usize }
#[inline] fn pt_idx  (va: u64) -> usize { ((va >> 12) & 0x1FF) as usize }

// ---------------------------------------------------------------------------
// PageTable.
// ---------------------------------------------------------------------------

/// A physical address holding the PML4 root of one address space.
pub struct PageTable {
    root: Frame,
}

impl PageTable {
    /// Allocate a new page table and copy the kernel region from the current
    /// address space so that kernel code remains reachable after a CR3 load.
    pub fn new() -> Result<Self, MapError> {
        let root = alloc_frame().ok_or(MapError::FrameAllocFailed)?;
        let root_phys = root.phys_addr().0;

        // Zero the PML4.
        // SAFETY: root_phys from allocator → valid frame; HHDM initialised.
        unsafe {
            let ptr = phys_to_virt(root_phys);
            for i in 0..512 {
                ptr.add(i).write_volatile(0);
            }
        }

        // Copy the kernel half (entries 256-511) from the active PML4 so the
        // new address space can run kernel code immediately.
        // SAFETY: CR3 always valid after boot; HHDM covers the active PML4.
        unsafe {
            let cr3: u64;
            core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nostack, nomem));
            let current_pml4 = cr3 & !0xFFF;

            for i in 256..512 {
                let entry = read_entry(current_pml4, i);
                write_entry(root_phys, i, entry);
            }
        }

        Ok(Self { root })
    }

    /// Map the 4 KiB page at `virt` to the physical frame at `phys`.
    pub fn map(&mut self, virt: VirtAddr, phys: PhysAddr, flags: PageFlags) -> Result<(), MapError> {
        let va = virt.0;
        let root_phys = self.root.phys_addr().0;

        // Walk/allocate each level, returning the physical address of the next
        // table.  Intermediate entries are P+W (user flag set if VA is user).
        let user_bit = if va < (1u64 << 47) { PageFlags::USER.bits() } else { 0 };
        let inter_flags = PageFlags::PRESENT.bits() | PageFlags::WRITABLE.bits() | user_bit;

        let pdpt_phys = walk_or_alloc(root_phys, pml4_idx(va), inter_flags)?;
        let pd_phys   = walk_or_alloc(pdpt_phys, pdpt_idx(va), inter_flags)?;
        let pt_phys   = walk_or_alloc(pd_phys,   pd_idx(va),   inter_flags)?;

        let idx = pt_idx(va);
        // SAFETY: pt_phys from allocator/walk → valid; HHDM covers it.
        let existing = unsafe { read_entry(pt_phys, idx) };
        if entry_present(existing) {
            return Err(MapError::AlreadyMapped);
        }

        let pte = (phys.0 & !0xFFF) | flags.bits();
        // SAFETY: pt_phys valid, idx in 0..512.
        unsafe { write_entry(pt_phys, idx, pte) };
        Ok(())
    }

    /// Unmap the page at `virt` and return the physical frame it pointed to.
    /// Invalidates nothing. Only selftests call it; a caller that unmaps a page another core may have
    /// cached owes that core an invalidate before the frame is reused (§10.5), and the kernel has no
    /// cross-core mechanism for that today because nothing unmaps a live mapping (`backlog/fixed/80` K20).
    pub fn unmap(&mut self, virt: VirtAddr) -> Result<Frame, MapError> {
        let va = virt.0;
        let root_phys = self.root.phys_addr().0;

        let pdpt_phys = walk(root_phys, pml4_idx(va)).ok_or(MapError::NotMapped)?;
        let pd_phys   = walk(pdpt_phys, pdpt_idx(va)).ok_or(MapError::NotMapped)?;
        let pt_phys   = walk(pd_phys,   pd_idx(va))  .ok_or(MapError::NotMapped)?;

        let idx = pt_idx(va);
        // SAFETY: pt_phys valid, idx in 0..512.
        let pte = unsafe { read_entry(pt_phys, idx) };
        if !entry_present(pte) {
            return Err(MapError::NotMapped);
        }

        // SAFETY: clearing present bit; the caller owns invalidating any TLB that cached it.
        unsafe { write_entry(pt_phys, idx, 0) };

        let frame_phys = PhysAddr(entry_phys(pte));
        // SAFETY: frame was mapped → previously allocated from the allocator.
        Ok(unsafe { Frame::from_phys(frame_phys) })
    }

    /// Physical address of PML4 root for loading into CR3.
    pub fn cr3_value(&self) -> u64 {
        self.root.phys_addr().0
    }

    /// Consume this `PageTable` and return its raw CR3 value.
    ///
    /// The caller takes ownership of all allocated page-table frames and is
    /// responsible for freeing them at task death (§10.5).  `Frame` has no
    /// `Drop` impl, so the frames remain allocated after this call.
    pub fn into_cr3(self) -> u64 {
        let cr3 = self.root.phys_addr().0;
        // SAFETY: PageTable has no Drop impl and Frame has no Drop impl, so
        // forgetting self is a no-op at the allocator level.  The frames
        // remain allocated and are now owned by whoever loaded them into CR3.
        core::mem::forget(self);
        cr3
    }
}

/// Add a single 4 KiB mapping to the CURRENTLY ACTIVE page table (i.e. the
/// one pointed to by CR3), walking or allocating intermediate levels as needed.
///
/// Designed for boot-time kernel MMIO mappings (e.g. APIC) that must exist
/// in Limine's tables before our per-task `PageTable`s are created.  Because
/// `PageTable::new()` copies PML4 entries 256-511, any mapping added here at
/// a kernel virtual address automatically propagates to future address spaces.
///
/// If the target PTE is already present this is a no-op (returns `Ok`, and the requested flags are
/// NOT applied). If a large page already covers `virt`, returns `Err(AlreadyMapped)` (A9-1).
///
/// `flags` - raw PTE flag bits (e.g. PRESENT | WRITABLE | PCD | PWT for MMIO).
///
/// # Safety
/// Must be called after `set_hhdm_offset`; `virt` and `phys` must be
/// page-aligned; no TLB flush is issued (caller must invalidate if needed).
pub unsafe fn map_in_active_tables(virt: u64, phys: u64, flags: u64) -> Result<(), MapError> {
    let cr3: u64;
    // SAFETY: reading CR3 is always valid in ring 0.
    unsafe { core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nostack, nomem)) };
    let pml4 = cr3 & !0xFFF;

    let user_bit = if virt < (1u64 << 47) { PageFlags::USER.bits() } else { 0 };
    let inter    = PageFlags::PRESENT.bits() | PageFlags::WRITABLE.bits() | user_bit;

    // SAFETY: pml4 is the live CR3-referenced table; HHDM lets us write entries.
    unsafe {
        let pdpt = walk_or_alloc(pml4,  pml4_idx(virt), inter)?;
        let pd   = walk_or_alloc(pdpt,  pdpt_idx(virt), inter)?;
        let pt   = walk_or_alloc(pd,    pd_idx(virt),   inter)?;
        let idx  = pt_idx(virt);

        let existing = read_entry(pt, idx);
        if !entry_present(existing) {
            write_entry(pt, idx, (phys & !0xFFF) | flags);
        }
        Ok(())
    }
}

/// Page-size bit (PS) in a PDPT/PD entry: set ⇒ the entry maps a large page
/// (1 GiB at PDPT level, 2 MiB at PD level) and the walk stops there.
const PAGE_SIZE_BIT: u64 = 1 << 7;

/// Read the page-table base register - the physical address of the active root table, low bits included
/// (caller masks). The arch seam for the MMU base: x86 CR3; RISC-V satp.PPN, AArch64 TTBR0_EL1.
#[inline(always)]
pub fn read_page_table_base() -> u64 {
    let v: u64;
    // SAFETY: reading CR3 is a local-core register read with no memory effects.
    unsafe { core::arch::asm!("mov {}, cr3", out(reg) v, options(nostack, nomem)); }
    v
}

/// Write the page-table base register, switching the active address space (an x86 CR3 reload also flushes
/// non-global TLB entries on this core). The arch seam: RISC-V satp write + sfence, AArch64 TTBR0_EL1.
///
/// # Safety
/// `base` must be a valid root-table physical address for this core's intended address space.
#[inline(always)]
pub unsafe fn write_page_table_base(base: u64) {
    // SAFETY: caller guarantees `base` is a valid root-table physical address.
    unsafe { core::arch::asm!("mov cr3, {}", in(reg) base, options(nostack, nomem)); }
}

/// Finalize a freshly-built service page table (neutral spawn hook). On x86 the kernel is shared into
/// every address space via the higher-half PML4 entries, so nothing extra is needed - a no-op. (ARM
/// clones the kernel identity into the table and cleans the D-cache here.)
///
/// # Safety
/// `_cr3` is a service page-table root; this hook does nothing on x86.
pub unsafe fn finalize_service_address_space(_cr3: u64) {}

/// Free a dying task's page-table ROOT (its PML4). On x86 the root is an ordinary general-allocator
/// frame, so this is exactly `free_frame` - the behaviour the neutral kill path had inline before it
/// was made arch-neutral (ARM's root is an arena slot, freed differently; see `arch/arm/page_tables`).
///
/// # Safety
/// `root` is a Dead task's PML4 physical address; no core will load this CR3 again (the neutral kill
/// path defers this for the self-kill case via `CORE_PENDING_PML4`).
pub unsafe fn free_page_table_root(root: u64) {
    crate::memory::allocator::free_frame(crate::memory::frame::Frame::from_phys(
        crate::memory::frame::PhysAddr(root),
    ));
}

/// Invalidate a single TLB entry for `addr` on the local core (x86 invlpg; RISC-V sfence.vma, AArch64 TLBI).
///
/// # Safety
/// Local-core TLB maintenance for a mapping the caller is changing.
#[inline(always)]
pub unsafe fn invalidate_tlb_page(addr: u64) {
    // SAFETY: local-core TLB invalidation, no memory effects beyond the TLB.
    unsafe { core::arch::asm!("invlpg [{a}]", a = in(reg) addr, options(nostack)); }
}

/// Return the raw PTE (or large-page entry) currently mapping `virt` in the active
/// page tables, or `None` if `virt` is unmapped. Walks PML4→PDPT→PD→PT and stops
/// early at a large-page entry. Read-only - it does not modify any table. Used to
/// audit mapping permissions (the NX / W^X check in `boot::audit_wx`) and by
/// `ioapic::init` to tell "not mapped" from "already mapped".
pub fn entry_for_va(virt: u64) -> Option<u64> {
    let cr3: u64;
    // SAFETY: reading CR3 is always valid in ring 0.
    unsafe { core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nostack, nomem)) };
    let pml4 = cr3 & !0xFFF;

    // PML4 entries never map pages directly - always point to a PDPT.
    let pdpt = walk(pml4, pml4_idx(virt))?;
    // SAFETY: pdpt is the phys of a present PML4 entry's child table.
    let pdpt_e = unsafe { read_entry(pdpt, pdpt_idx(virt)) };
    if !entry_present(pdpt_e) { return None; }
    if pdpt_e & PAGE_SIZE_BIT != 0 { return Some(pdpt_e); } // 1 GiB page

    let pd = entry_phys(pdpt_e);
    // SAFETY: pd is the phys of a present PDPT entry's child table.
    let pd_e = unsafe { read_entry(pd, pd_idx(virt)) };
    if !entry_present(pd_e) { return None; }
    if pd_e & PAGE_SIZE_BIT != 0 { return Some(pd_e); } // 2 MiB page

    let pt = entry_phys(pd_e);
    // SAFETY: pt is the phys of a present PD entry's child table.
    let pt_e = unsafe { read_entry(pt, pt_idx(virt)) };
    if entry_present(pt_e) { Some(pt_e) } else { None }
}

/// Mark the 4 KiB page mapping `virt` non-present in the active page tables, used
/// to install kstack guard pages (hardening). Clears the PTE and invalidates the
/// local TLB entry. The frame is NOT returned to the allocator - kstack guard
/// pages belong to the kernel image's BSS, not the frame allocator. No-op if
/// `virt` is unmapped or mapped by a large page (the kstack BSS is 4 KiB-mapped,
/// verified at boot).
///
/// # Safety
/// Caller ensures `virt` is a 4 KiB-mapped page safe to unmap (no live access).
/// Run on the BSP before APs start, or follow with a TLB shootdown.
pub unsafe fn unmap_active_4k(virt: u64) {
    let cr3: u64;
    // SAFETY: reading CR3 is always valid in ring 0.
    unsafe { core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nostack, nomem)) };
    let pml4 = cr3 & !0xFFF;
    let pdpt = match walk(pml4, pml4_idx(virt)) {
        Some(p) => p,
        None => return,
    };
    // SAFETY: tables reached via present entries in the live PML4.
    unsafe {
        let pdpt_e = read_entry(pdpt, pdpt_idx(virt));
        if !entry_present(pdpt_e) || pdpt_e & (1 << 7) != 0 {
            return; // absent, or 1 GiB page (not a kstack mapping)
        }
        let pd = entry_phys(pdpt_e);
        let pd_e = read_entry(pd, pd_idx(virt));
        if !entry_present(pd_e) || pd_e & (1 << 7) != 0 {
            return; // absent, or 2 MiB page
        }
        let pt = entry_phys(pd_e);
        write_entry(pt, pt_idx(virt), 0); // non-present
        core::arch::asm!("invlpg [{}]", in(reg) virt, options(nostack, preserves_flags));
    }
}

/// Unmap the low 4 KiB page of each of `count` slots laid out at `base + i*stride`
/// - the kernel-stack guard pages (§ kstack hardening H4). Page-table manipulation
/// is arch-layer work (§18.1), so the per-page unmap `unsafe` is contained here
/// rather than leaking into `task/`. Safe `fn` - a **boot-ordering** contract (BSP,
/// before APs and before any kstack alloc), the same shape as the surrounding init.
pub fn unmap_4k_strided(base: u64, stride: u64, count: usize) {
    for i in 0..count {
        let guard = base + i as u64 * stride;
        // SAFETY: each `guard` is the unused low page of a kstack slot (nothing
        // accesses it); `unmap_active_4k` touches only the active BSP page table and
        // runs before any AP starts, so no shootdown is needed (boot contract).
        unsafe { unmap_active_4k(guard) };
    }
}

/// Set the NX (no-execute) bit on every present mapping in the HHDM, closing the
/// RWX-direct-map hole (hardening H4b). Limine maps the higher-half direct map
/// **W+X**, so every physical RAM page has an executable alias - a kernel-wide W^X
/// bypass. The kernel only ever uses the HHDM for *data* (the page-table walks
/// above, the allocator, copying service ELFs into fresh frames); nothing executes
/// from it (the kernel runs from its own `.text`, services from the loader's RX
/// mappings; there is no AP trampoline of our own - Limine starts the APs). So forcing the
/// whole HHDM `NO_EXEC` removes the executable alias without touching any code path.
///
/// Walks the single PML4 entry that roots the HHDM (one entry covers 512 GiB -
/// always enough for v1) and ORs NX into each present PDPT / PD / PT entry,
/// handling 1 GiB and 2 MiB large pages, then reloads CR3 to flush.
///
/// **Boot-ordering contract** (not a memory-safety one, so this is a safe `fn`):
/// run on the BSP after `set_hhdm_offset` and **after `smp::init`** - Limine's AP
/// long-mode bring-up executes through the HHDM, so flipping it NX earlier wedges
/// AP boot (a liveness bug, not UB). The genuinely-unsafe CR3 read and PTE writes
/// stay in `unsafe {}` blocks inside.
pub fn harden_hhdm_nx() {
    const NX: u64 = 1 << 63;
    const PS: u64 = 1 << 7; // page-size bit ⇒ large page at this level
    let hhdm = get_hhdm_offset();
    if hhdm == 0 {
        return;
    }
    let cr3: u64;
    // SAFETY: reading CR3 is always valid in ring 0.
    unsafe { core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nostack, nomem)) };
    let pml4 = cr3 & !0xFFF;
    let pdpt = match walk(pml4, pml4_idx(hhdm)) {
        Some(p) => p,
        None => return,
    };

    // SAFETY: pdpt/pd/pt come from a chain of present entries rooted at the live
    // PML4; HHDM lets us read/write the tables. NX only restricts instruction
    // fetch, which the HHDM never serves.
    unsafe {
        for i in 0..512 {
            let e = read_entry(pdpt, i);
            if !entry_present(e) {
                continue;
            }
            if e & PS != 0 {
                write_entry(pdpt, i, e | NX); // 1 GiB page
                continue;
            }
            let pd = entry_phys(e);
            for j in 0..512 {
                let e2 = read_entry(pd, j);
                if !entry_present(e2) {
                    continue;
                }
                if e2 & PS != 0 {
                    write_entry(pd, j, e2 | NX); // 2 MiB page
                    continue;
                }
                let pt = entry_phys(e2);
                for k in 0..512 {
                    let e3 = read_entry(pt, k);
                    if entry_present(e3) {
                        write_entry(pt, k, e3 | NX); // 4 KiB page
                    }
                }
            }
        }
        // Flush this core's TLB by reloading CR3. The other cores are not flushed
        // explicitly, and they do not need to be: nothing was ever *executed* from
        // the HHDM, so no core holds an instruction-TLB entry for it - any future
        // execute attempt misses the I-TLB and walks the now-NX tables, faulting.
        // (Each core also flushes naturally on its next CR3-switching context
        // switch.) The data-TLB staleness this leaves is irrelevant to NX, which
        // only gates instruction fetch.
        core::arch::asm!("mov cr3, {}", in(reg) cr3, options(nostack, nomem));
    }
}

/// Follow an existing entry in `table_phys` at `idx`.
/// Returns `Some(child_phys)` if present, `None` if absent.
fn walk(table_phys: u64, idx: usize) -> Option<u64> {
    // A page-table entry must point at real RAM. A corrupted/stale entry - or a bad cr3 - naming a frame
    // OUTSIDE RAM would be dereferenced here via the HHDM and FAULT the kernel: this is the chaos
    // `max-carnage` KERNEL PF (reclaim_user_frames followed an entry to phys ~68 GB on an 8 GB box, round
    // 4286). Refuse to read an out-of-RAM table, and refuse to return an out-of-RAM child; log loudly
    // (§26.7) and treat it as absent so the walk SKIPS the corrupt subtree instead of dying. free_frame
    // already rejects the phantom FREE - this is the missing read-side guard.
    if !crate::memory::allocator::phys_in_ram(table_phys) {
        crate::kprintln!("page_tables: walk on out-of-RAM table {:#x}[{}] - skipped (corrupt parent entry or cr3)", table_phys, idx);
        return None;
    }
    // SAFETY: table_phys validated to be RAM the HHDM covers; the walk only ever recurses into validated children.
    let entry = unsafe { read_entry(table_phys, idx) };
    if !entry_present(entry) { return None; }
    let child = entry_phys(entry);
    if !crate::memory::allocator::phys_in_ram(child) {
        crate::kprintln!("page_tables: corrupt entry {:#x}[{}]={:#x} -> phys {:#x} outside RAM - skipped", table_phys, idx, entry, child);
        return None;
    }
    Some(child)
}

/// Follow an existing entry or allocate a new child table.
fn walk_or_alloc(table_phys: u64, idx: usize, flags: u64) -> Result<u64, MapError> {
    // SAFETY: table_phys valid (caller chain guarantees it).
    let entry = unsafe { read_entry(table_phys, idx) };
    if entry_present(entry) {
        // A large-page entry (PS=1) maps DATA directly - it is NOT a pointer to a child table.
        //
        // Without this check the walk took the mapped frame's address as if it were a page table and
        // `read_entry`/`write_entry` at the next index then read and wrote 8 bytes **into whatever
        // occupies that frame**: silent memory corruption, reported as success. The read-only walk
        // (`entry_for_va`) has always made this distinction; this path never did (kernel-audit A9-1).
        //
        // It has not fired to date only because every caller targets an MMIO hole, and Limine's HHDM
        // covers RAM but not MMIO - so the entry is absent and a fresh table gets allocated. That made
        // the code correct by accident. `AlreadyMapped` makes it correct by construction, and says
        // something true besides: the address IS mapped, just not by us and not with our flags.
        if entry & PAGE_SIZE_BIT != 0 {
            return Err(MapError::AlreadyMapped);
        }
        return Ok(entry_phys(entry));
    }

    let child = alloc_frame().ok_or(MapError::FrameAllocFailed)?;
    let child_phys = child.phys_addr().0;

    // Zero the new child table.
    // SAFETY: child_phys fresh from allocator; HHDM covers it.
    unsafe {
        let ptr = phys_to_virt(child_phys);
        for i in 0..512 {
            ptr.add(i).write_volatile(0);
        }
    }

    // Write the entry into the parent table.
    // SAFETY: table_phys valid, idx in 0..512.
    unsafe { write_entry(table_phys, idx, child_phys | flags) };

    // The frame is intentionally not returned to the allocator here - page
    // table frames are owned by the PageTable and freed when the whole table
    // is torn down (Milestone 5). `Frame` is `Copy`/no-Drop, so simply not
    // freeing it is the leak; an explicit `forget` would be a no-op.
    Ok(child_phys)
}

// ---------------------------------------------------------------------------
// Supporting types.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct VirtAddr(pub u64);

bitflags::bitflags! {
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub struct PageFlags: u64 {
        const PRESENT   = 1 << 0;
        const WRITABLE  = 1 << 1;
        const USER      = 1 << 2;
        const PWT       = 1 << 3; // page write-through - for uncached MMIO (§12)
        const PCD       = 1 << 4; // page cache-disable - for uncached MMIO (§12)
        // A framebuffer, not device registers: RAM the display controller scans out. Each arch
        // picks the weakest type that is still coherent without cache maintenance - on AArch64
        // Normal Non-cacheable, which gathers and buffers writes where Device-nGnRnE cannot. An
        // arch that has nothing better may ignore it and keep its uncached-MMIO type.
        const WRITE_COMBINE = 1 << 5;
        const NO_EXEC   = 1 << 63;
    }
}

#[derive(Debug)]
pub enum MapError {
    FrameAllocFailed,
    AlreadyMapped,
    NotMapped,
}

// ---------------------------------------------------------------------------
// Frame reclaim - used at task death (§10.5).
// ---------------------------------------------------------------------------

/// Free one physical frame back to the allocator, by physical address. Used during task-death
/// teardown to free leaf data frames and page-table structure frames.
///
/// # Safety
/// `phys` must be a frame owned by a task already marked Dead, after the kill path's wait - no core
/// running or still leaving the task, so each has written a different CR3 - i.e. no
/// core's page-walker can still reach it. Freeing a still-reachable frame is a use-after-free.
#[inline]
unsafe fn free_phys_frame(phys: u64) {
    let frame = crate::memory::frame::Frame::from_phys(crate::memory::frame::PhysAddr(phys));
    // SAFETY: per the contract above - the frame is dead-task-owned and unreachable.
    unsafe { crate::memory::allocator::free_frame(frame); }
}

/// Walk the user half (PML4 entries 0-255) of the address space rooted at
/// `cr3` and FREE every physical frame it maps - leaf data frames AND intermediate page-table
/// frames - back to the allocator, INLINE (no collection buffer). Returns the count freed.
///
/// The kernel half (entries 256-511) is shared across all address spaces and
/// is NOT collected.
///
/// The frames are freed DURING the walk, so before calling, the caller must ensure no core can
/// still translate through this address space (§10.5). The kill path does that without any
/// broadcast: it waits until no other core is running or still leaving the task
/// (`core_still_using`, `task/scheduler.rs`), and each such core's switch away wrote a different
/// CR3, which flushes its non-global entries.
///
/// # Safety
/// - `cr3` must be the root PML4 of a task already marked Dead.
/// - HHDM must be initialised.
pub unsafe fn reclaim_user_frames(cr3: u64) -> usize {
    let pml4_phys = cr3 & !0xFFFu64;
    let mut freed = 0usize;
    // Device MMIO is mapped UNCACHED (PCD|PWT, §12) - a driver's register BAR is NOT an allocator RAM
    // frame. The walk MUST skip those leaves: freeing one injects a device MMIO page into the RAM pool,
    // which the next driver kill frees again - the chaos double-free (a driver's BAR freed on every
    // kill, e.g. phys 0xFEB6C000 seen repeating in the T630 log). The DMA arena is cacheable (x86 DMA
    // is cache-coherent), so it has neither bit and is reclaimed normally below.
    //
    // AMENDED 2026-08-29: the test is `PCD`, not `PCD && PWT`, and requiring BOTH was a real hole.
    // The framebuffer grant is mapped PCD **without** PWT on x86 - deliberately, because strong-UC
    // (PCD|PWT) cost 596 ms per console scroll on the Wyse and UC- (PCD alone) lets the firmware's
    // write-combining MTRR apply. So a PERFORMANCE fix silently disarmed this guard, and the
    // `console` service's 31.6 MiB framebuffer was freed into the RAM pool on every one of its deaths.
    // Measured on the Wyse after `chaos max-carnage`: 315392 double-frees, all in
    // 0x90000000..0x91f97000 (exactly 3840x2160x4), and `free_frames` 6666 ABOVE `total_frames`.
    //
    // The deeper lesson is why the two-bit form was wrong in the first place: cache bits are a PROXY
    // for "this is device memory", and a proxy can be changed by someone optimising something else,
    // who has no reason to know a safety check reads it. Any uncached leaf is not an allocator RAM
    // frame here (the DMA arena is cacheable on x86 and is reclaimed normally, as below), so keying
    // on PCD alone is both correct and harder to break by accident. The allocator now ALSO refuses
    // these frames outright - see `allocator::reserve_no_free` - because a guard on the walker is a
    // guard in one place, and the resource itself is where this belongs.
    const UNCACHED: u64 = 1 << 4; // PCD (PageFlags) - any uncached leaf, not just strong-UC

    // Free INLINE during the walk - no fixed-size collection buffer. The old `ReclaimBuffer`
    // (capacity 512) SILENTLY DROPPED every frame past 512, so any task mapping more than ~2 MiB
    // leaked the excess at death (the §10.5 / §26.7 hole `chaos mem-pressure` surfaced: a 32 MiB
    // `alloc_mem` task leaked ~30 MiB on every kill). Inline freeing scales to any address space.
    for pml4_i in 0..256usize {
        let pdpt_phys = match walk(pml4_phys, pml4_i) { Some(p) => p, None => continue };
        for pdpt_i in 0..512usize {
            let pd_phys = match walk(pdpt_phys, pdpt_i) { Some(p) => p, None => continue };
            for pd_i in 0..512usize {
                let pt_phys = match walk(pd_phys, pd_i) { Some(p) => p, None => continue };
                for pt_i in 0..512usize {
                    // SAFETY: pt_phys is a valid page-table frame; HHDM covers it.
                    let pte = unsafe { read_entry(pt_phys, pt_i) };
                    if entry_present(pte) {
                        // Skip device MMIO (uncached BAR) - not an allocator frame, must not be freed.
                        if pte & UNCACHED != 0 { continue; }
                        // SAFETY: leaf data frame of this dead task, after the kill path's wait; not read again.
                        unsafe { free_phys_frame(entry_phys(pte)); }
                        freed += 1;
                    }
                }
                // SAFETY: PT frame fully processed above; the walk never reads it again.
                unsafe { free_phys_frame(pt_phys); }
                freed += 1;
            }
            // SAFETY: PD frame fully processed above.
            unsafe { free_phys_frame(pd_phys); }
            freed += 1;
        }
        // SAFETY: PDPT frame fully processed above.
        unsafe { free_phys_frame(pdpt_phys); }
        freed += 1;
    }
    // The PML4 root frame is NOT freed here - the caller defers it (self-kill: the dying CR3 still
    // points to it, §10.5 / CORE_PENDING_PML4) or frees it directly.
    freed
}

// ---------------------------------------------------------------------------
// A9-1 selftest: the large-page guard in `walk_or_alloc` (feature-gated).
// ---------------------------------------------------------------------------

/// Prove the large-page guard by building the exact condition it exists for, and checking the thing
/// that actually mattered: that **no bytes are written into the mapped frame**.
///
/// A9-1 could not be reached by testing real hardware. Both `map_in_active_tables` call sites target
/// MMIO whose HHDM alias is mapped at 4 KiB granularity, so the walk never meets a `PS=1` entry - the
/// fault-injection pass proved the alias is mapped, but with a normal page table, not a large page. No
/// machine available produces the trigger, so the trigger is manufactured here.
///
/// This deliberately does NOT mock the return value. It installs a real 2 MiB large-page entry over an
/// unused VA and calls the real `map_in_active_tables`, so the guard's own detection
/// (`entry & PAGE_SIZE_BIT != 0`) is what is under test. Before the fix the walk would have taken the
/// entry's frame address as a page table and written 8 bytes at `pt_idx * 8` into it; the sentinel
/// check below is exactly that byte range, so a regression fails loudly rather than silently.
///
/// Returns true if the guard held. Feature-gated: it mutates page tables, which is not something an
/// ordinary boot should do for a test.
#[cfg(feature = "mmio-map-fault-test")]
pub fn selftest_large_page_guard() -> bool {
    // A canonical VA far above both the HHDM (which starts at Limine's offset and spans physical RAM)
    // and the kernel image at -2 GiB. 2 MiB aligned, as a large-page mapping requires.
    const TEST_VA: u64 = 0xFFFF_9000_0000_0000;
    // MUST be even. `map_in_active_tables` only writes a PT entry when the existing one reads as
    // not-present (bit 0 clear), so an odd sentinel would be mistaken for a live entry and the
    // corrupting write would be skipped - making the test pass for the wrong reason. Found by removing
    // the guard and watching the test report "walk did not refuse" with the frame intact.
    const SENTINEL: u64 = 0xA5A5_5A5A_DEAD_BEEE;

    // Refuse to run if anything already lives here - never disturb a live mapping for a test.
    if entry_for_va(TEST_VA).is_some() || entry_for_va(TEST_VA + 0x1000).is_some() {
        crate::kprintln!("pt-selftest: SKIP - {:#x} is already mapped", TEST_VA);
        return false;
    }

    let frame = match crate::memory::allocator::alloc_frame() {
        Some(f) => f,
        None => {
            crate::kprintln!("pt-selftest: SKIP - no frame available");
            return false;
        }
    };
    let frame_phys = frame.phys_addr().0;

    let cr3: u64;
    // SAFETY: reading CR3 in ring 0 has no memory effect.
    unsafe { core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nostack, nomem)) };
    let pml4 = cr3 & !0xFFF;
    let inter = PageFlags::PRESENT.bits() | PageFlags::WRITABLE.bits();

    // SAFETY: TEST_VA is confirmed unmapped above, so the tables built here are fresh and touch no
    // live mapping. Every write below is to a page-table frame this function owns for its duration,
    // or to `frame`, which the allocator just handed us exclusively.
    let held = unsafe {
        // Fill the frame with a sentinel. Index 1 (byte offset 8) is where a regressed walk would
        // write, because pt_idx(TEST_VA + 0x1000) == 1.
        let f = phys_to_virt(frame_phys);
        for i in 0..8 {
            f.add(i).write_volatile(SENTINEL);
        }

        // Build PML4 -> PDPT -> PD, then install a real 2 MiB large page at the PD level.
        let pdpt = match walk_or_alloc(pml4, pml4_idx(TEST_VA), inter) { Ok(t) => t, Err(_) => return false };
        let pd   = match walk_or_alloc(pdpt, pdpt_idx(TEST_VA), inter) { Ok(t) => t, Err(_) => return false };
        write_entry(pd, pd_idx(TEST_VA), frame_phys | inter | PAGE_SIZE_BIT);

        // THE TEST: map a 4 KiB page inside the large page's range. The walk must refuse.
        let verdict = map_in_active_tables(TEST_VA + 0x1000, frame_phys, inter);
        let refused = matches!(verdict, Err(MapError::AlreadyMapped));

        // THE POINT: the frame must be untouched. A regressed walk writes at index 1.
        let mut intact = true;
        for i in 0..8 {
            if f.add(i).read_volatile() != SENTINEL {
                intact = false;
                crate::kprintln!("pt-selftest: CORRUPTION at u64 index {} - the guard did not hold", i);
            }
        }

        // Tear the large page down before anything can walk it, then flush it from this core's TLB.
        write_entry(pd, pd_idx(TEST_VA), 0);
        core::arch::asm!("invlpg [{}]", in(reg) TEST_VA, options(nostack, preserves_flags));

        if !refused {
            crate::kprintln!("pt-selftest: FAIL - walk did not refuse the large page ({:?})", verdict);
        }
        refused && intact
    };

    // SAFETY: the large-page entry is cleared and the TLB entry flushed above, so no page-walker can
    // reach this frame any more. The two intermediate tables are intentionally left in place (a
    // bounded, test-only cost of two frames on a feature-gated build).
    unsafe { free_phys_frame(frame_phys) };

    crate::kprintln!(
        "pt-selftest: large-page guard {} (A9-1: walk refused, mapped frame untouched)",
        if held { "PASS" } else { "FAIL" }
    );
    held
}
