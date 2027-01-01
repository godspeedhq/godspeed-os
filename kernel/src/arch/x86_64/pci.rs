// SPDX-License-Identifier: GPL-2.0-only
//! Minimal PCI enumeration and configuration (§12). It began as Stage 1 of the USB stack.
//!
//! Uses legacy PCI configuration mechanism #1 (port `0xCF8` address / `0xCFC`
//! data) to scan the bus into a generic device table (class code, BARs, IRQ
//! line - see "THE GENERIC DEVICE TABLE" below), from which the kernel mints a
//! driver's MMIO and interrupt grants at spawn (§12.3). It also does the config
//! work the kernel keeps: BIOS handoff, bus-master enable/clear, D0, MSI/MSI-X
//! and INTx routing, and the gated `PciCfgRead`. The driver owns the controller;
//! the kernel only routes its interrupt and grants register access.
//!
//! Port I/O is hardware access, so this lives in the arch layer (§18.1).

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use portable_atomic::AtomicU64;
use crate::smp::SpinLock;

/// C8-1: how long the firmware gets to release a controller it still owns. A DURATION, not a read
/// count. Both handoff waits were `for _ in 0..1_000_000u32`, and a million config reads is a
/// different wall-clock wait on every machine - the same code gives the BIOS milliseconds on one board
/// and seconds on another, with neither number chosen against the spec. The truth remains the
/// ownership bit clearing; the clock only bounds how long we keep asking for it.
const BIOS_HANDOFF_CYCLES: u64 = 2_000_000_000;

/// Read the timestamp counter.
///
/// One documented `unsafe` instead of four inline ones: the C8-1 handoff waits need a clock in two
/// places, each testing it twice, and repeating the block would have grown the audited unsafe surface
/// four times over for one idea (§18.4).
/// Shared with `iommu.rs`, whose command waits are bounded by the same clock for the same reason.
#[inline]
pub(super) fn rdtsc() -> u64 {
    // SAFETY: `_rdtsc` reads a CPU counter. No memory is touched, no state is changed, and it is
    // available on every x86_64 target this kernel builds for.
    unsafe { core::arch::x86_64::_rdtsc() }
}

const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;

/// Serializes PCI config access. The 0xCF8 (address) / 0xCFC (data) pair is a single global register
/// pair: an access is "latch address, then read/write data". Boot access is single-threaded, but the
/// runtime kill path now clears bus-mastering on a dying DMA driver while another core may be
/// re-initialising a respawned one - an unserialized interleave would latch one core's address and then
/// read/write it with the other core's data, hitting the WRONG register. The lock makes each access (and
/// `clear_bus_master`'s read-modify-write) atomic.
static PCI_CONFIG_LOCK: SpinLock<()> = SpinLock::new(());

// USB host controllers are PCI class 0x0C (serial-bus controller), subclass 0x03 (USB); the
// programming interface (0x20 EHCI, 0x30 xHCI) is only named in the scan's log line now.
const CLASS_SERIAL_BUS: u8 = 0x0C;
const SUBCLASS_USB: u8 = 0x03;

// ---------------------------------------------------------------------------
// THE GENERIC DEVICE TABLE (step D1) - what is on the bus, with NO opinion about it.
//
// The per-class statics this replaced each named a device CLASS the kernel was taught: XHCI_FOUND,
// EHCI_BDF, NIC_BDF (all gone now; `xhci()`, `ehci()` and `nic()` below look the table up by class
// code). That is what forced a KERNEL REBUILD to add a driver for a device nobody taught it about,
// and driver porting is the roadmap - so the kernel stops interpreting and starts reporting.
//
// The set shrank one class at a time, and is now empty: `AHCI_*` went first (D3c), because
// `block-driver` names the class code 0x010601 like any other device and nothing asked the kernel for
// "the AHCI controller" any more. An example list that names a static which no longer exists is the
// same defect as a counter nobody increments - it reads as fact and is not.
//
// A device is identified by its PCI CLASS CODE - the 24-bit (class, subclass, prog-if) triple that
// is an INDUSTRY STANDARD: 0x0C0330 IS "xHCI", everywhere, forever. The kernel never has to be told
// what that means, which is exactly the property the per-class statics lack.
//
// Bounded and flat (§26.6): a fixed array, no heap, filled once during the boot scan. 32 is well
// above what any board here presents (the Wyse, the busiest, enumerates 16).
pub const MAX_DEVICES: usize = 32;

/// One device as the bus reports it. No interpretation: the class code is the device's own claim
/// about what it is, and the BAR/BDF are read straight from config space.
#[derive(Clone, Copy)]
pub struct PciDevice {
    /// Slot in the scan table. Stable for the life of the boot, which is what makes it usable as the
    /// index of a PERMANENT per-device DMA reservation (§12) - the thing a class name used to key.
    pub index: usize,
    /// (bus << 8) | (dev << 3) | func - the same packing `*_BDF` uses.
    pub bdf: u32,
    /// (class << 16) | (subclass << 8) | prog_if.
    pub class_code: u32,
    /// ALL SIX BARs, 64-bit-combined and masked. 0 = absent, or the high half of a 64-bit pair.
    ///
    /// Six, not one, because WHICH BAR holds a device's registers is a property of the DEVICE:
    /// xHCI and the NICs use BAR0, AHCI uses BAR5 (ABAR). Recording only BAR0 was the first version
    /// of this table, and the boot-time cross-check below caught it at once - AHCI read back 0
    /// against a static that said 0xfebd9000. The kernel still knows nothing about which is which:
    /// the driver's own row names the index, and an index is not an address.
    pub bar: [u64; 6],
    /// The interrupt LINE from config space (0x3C). Not the vector we route - see `hw_irqs_for`.
    pub irq_line: u8,
    pub vendor: u16,
    pub device: u16,
}

static DEV_BDF:   [AtomicU32; MAX_DEVICES] = [const { AtomicU32::new(0xFFFF) }; MAX_DEVICES];
static DEV_CLASS: [AtomicU32; MAX_DEVICES] = [const { AtomicU32::new(0) }; MAX_DEVICES];
/// Flattened [device][bar] - DEV_BARS[d * 6 + b].
static DEV_BARS:  [AtomicU64; MAX_DEVICES * 6] = [const { AtomicU64::new(0) }; MAX_DEVICES * 6];
static DEV_IRQ:   [AtomicU8;  MAX_DEVICES] = [const { AtomicU8::new(0) }; MAX_DEVICES];
static DEV_VEN:   [AtomicU32; MAX_DEVICES] = [const { AtomicU32::new(0) }; MAX_DEVICES];
pub static DEVICE_COUNT: AtomicU32 = AtomicU32::new(0);

/// Record one device during the scan. Loud when full rather than silently dropping the tail: a
/// device that is present but unreported reads later as "no such hardware" (invariant 12).
fn record_device(bdf: u32, class_code: u32, bars: [u64; 6], irq_line: u8, vendor: u16, device: u16) {
    let n = DEVICE_COUNT.load(Ordering::Relaxed) as usize;
    if n >= MAX_DEVICES {
        crate::kprintln!("pci: device table full ({}) - {:#06x} class {:#08x} NOT recorded",
                         MAX_DEVICES, bdf, class_code);
        return;
    }
    DEV_BDF[n].store(bdf, Ordering::Relaxed);
    DEV_CLASS[n].store(class_code, Ordering::Relaxed);
    for (i, b) in bars.iter().enumerate() { DEV_BARS[n * 6 + i].store(*b, Ordering::Relaxed); }
    DEV_IRQ[n].store(irq_line, Ordering::Relaxed);
    DEV_VEN[n].store(((vendor as u32) << 16) | device as u32, Ordering::Relaxed);
    DEVICE_COUNT.store(n as u32 + 1, Ordering::Relaxed);
}

/// The `n`th device the scan found, or `None`.
pub fn device_at(n: usize) -> Option<PciDevice> {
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

/// The FIRST device whose class code matches, or `None`.
///
/// First rather than best: a machine with two devices of one class (the Wyse has several USB
/// controllers) gets its lowest-numbered one, which is the same device the per-class statics chose.
/// A driver that must have a SPECIFIC instance names a BDF, not a class - that is what `device_at`
/// and the table are for.
pub fn find_by_class(class_code: u32) -> Option<PciDevice> {
    let n = DEVICE_COUNT.load(Ordering::Relaxed) as usize;
    (0..n.min(MAX_DEVICES)).find_map(|i| match device_at(i) {
        Some(d) if d.class_code == class_code => Some(d),
        _ => None,
    })
}

/// The first memory BAR a device exposes - the `BAR_AUTO` rule, in one place.
///
/// WHICH BAR holds a device's registers is a property of the device, not of its class: the e1000 puts
/// them in BAR0, the RTL8168 in BAR2 with I/O ports in BAR0. The scan stores 0 for an I/O BAR
/// deliberately, so "the first non-zero BAR" is the register window on both without the kernel being
/// told which card it is looking at.
pub fn first_memory_bar(d: &PciDevice) -> u64 {
    d.bar.iter().copied().find(|&b| b != 0).unwrap_or(0)
}

/// The EHCI controller on this machine, from the generic table - `None` if there is none.
///
/// Replaces `EHCI_FOUND`/`EHCI_MMIO_BASE`/`EHCI_IRQ`/`EHCI_BDF`. This one has more kernel-side callers
/// than the others - BIOS handoff, an FLR probe, MSI programming and INTx routing - and every one of
/// them is legitimate kernel work that needs to know WHICH device. That is the distinction the
/// 2026-09-04 amendment draws: the kernel keeps the facts it needs to program hardware, and gives up
/// being TAUGHT that "EHCI" is a thing to hold four variables for. 0x0C0320 is the device's own claim.
pub fn ehci() -> Option<PciDevice> { find_by_class(0x0C_03_20) }

/// The EHCI at `bdf`, if there is one there: the device a spawn named (backlog/fixed/129). `ehci()` above is for
/// questions about the bus (is there one; which controller a fault came from), never for which to drive.
fn ehci_at(bdf: u32) -> Option<PciDevice> {
    let n = DEVICE_COUNT.load(Ordering::Relaxed) as usize;
    (0..n.min(MAX_DEVICES)).filter_map(device_at).find(|d| d.bdf == bdf && d.class_code == 0x0C_03_20)
}

/// No PC has a DWC2.
/// Not a scan result: there is no bus to scan for an on-SoC part, which is why
/// `HwClass::found` asked `cfg!(target_arch = "arm")` here before this existed.
pub fn dwc2_present() -> bool { false }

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

/// The ethernet controller on this machine, from the generic table - `None` if there is none.
///
/// This replaces four per-class statics (`NIC_FOUND`, `NIC_MMIO_BASE`, `NIC_BDF`,
/// `NIC_VENDOR_DEVICE`) that the boot scan filled in for the first device of class 0x020000 it saw.
/// The facts are identical; where they LIVE is the point. A per-class static is the kernel having been
/// taught that "NIC" is a thing it should hold a variable for, and adding a driver for a class nobody
/// taught it about meant adding four more. A lookup by class code needs teaching nothing: 0x020000 is
/// the device's own claim about what it is, and the table records claims.
pub fn nic() -> Option<PciDevice> { find_by_class(0x02_00_00) }

/// The xHCI soldered to this board's SoC, offered as a window; `None`: none here (backlog/fixed/130).
pub fn xhci_on_soc() -> Option<PciDevice> { None }
/// The ethernet MAC soldered to this board's SoC, offered as a window; `None`: none here, or a fixed block the
/// arch maps by kind instead (backlog/fixed/130).
pub fn nic_on_soc() -> Option<PciDevice> { None }





// Network controller (PCI class 0x02) - the NIC. Networking Phase 0 (docs/networking.md) began as pure
// identification; the userspace `nic-driver` now receives its MMIO BAR and IRQ at spawn from the
// generic table (`nic()`), as `block-driver` gets the AHCI ABAR.
const CLASS_NETWORK: u8 = 0x02;

/// Write a 32-bit value to an I/O port.
///
/// # Safety
/// Port I/O is ring-0 only; the caller must target a valid port.
#[inline]
unsafe fn outl(port: u16, val: u32) {
    // SAFETY: `out dx, eax` - standard 32-bit port write.
    unsafe {
        core::arch::asm!("out dx, eax", in("dx") port, in("eax") val,
            options(nomem, nostack, preserves_flags));
    }
}

/// Read a 32-bit value from an I/O port.
///
/// # Safety
/// Port I/O is ring-0 only; the caller must target a valid port.
#[inline]
unsafe fn inl(port: u16) -> u32 {
    let val: u32;
    // SAFETY: `in eax, dx` - standard 32-bit port read.
    unsafe {
        core::arch::asm!("in eax, dx", out("eax") val, in("dx") port,
            options(nomem, nostack, preserves_flags));
    }
    val
}

/// Read one 32-bit dword from PCI config space (mechanism #1). `offset` is
/// dword-aligned (low two bits ignored).
fn config_read32(bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
    let addr = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC);
    // Lock held across the address+data pair (§ PCI_CONFIG_LOCK). SAFETY: mechanism #1; ring-0 port I/O.
    let _g = PCI_CONFIG_LOCK.lock();
    unsafe {
        outl(CONFIG_ADDRESS, addr);
        inl(CONFIG_DATA)
    }
}

/// One complete config read for a holder of `PCI_CFG` - select and fetch, indivisibly.
///
/// ATOMIC BY CONSTRUCTION, and that is the point. Exposing "write the address port" and "read the
/// data port" as two separate operations would let a caller be descheduled between them, or two
/// callers interleave - and each would then read whichever register the OTHER selected. Worse, the
/// KERNEL uses this same pair at runtime (`program_msi`, `set_bus_master` on the spawn and kill
/// paths), so a split pair races the kernel's own accesses and can land a kernel WRITE on a device
/// the service selected. `PCI_CONFIG_LOCK` above already exists to stop exactly that between cores;
/// a two-syscall interface simply could not be held inside it, because the caller might never issue
/// the second half and the kernel would wait on a service (which nothing above the kernel may make
/// it do). One operation under one lock removes the window entirely.
///
/// The address is FORCED WELL-FORMED - enable bit set, reserved bits 30:24 cleared, offset
/// dword-aligned - so a caller cannot ask for a malformed configuration cycle. What the kernel does
/// NOT do is interpret the selector any further: which bus, device and function `sel` names is the
/// caller's knowledge, not a device the kernel vouches for.
///
/// `offset` is folded into the address the way mechanism #1 requires; the data port is read whole.
pub(super) fn cfg_read_gated(sel: u32, offset: u16) -> Option<u32> {
    let addr = 0x8000_0000u32 | (sel & 0x00FF_FF00) | ((offset as u32) & 0xFC);
    // Lock held across the address+data pair - see `PCI_CONFIG_LOCK`.
    let _g = PCI_CONFIG_LOCK.lock();
    // SAFETY: mechanism #1 on the two fixed configuration ports, exactly as `config_read32` above.
    // The address is masked well-formed immediately above, so no other port and no malformed cycle
    // is reachable through here. A config read has no effect on memory and cannot fault.
    Some(unsafe {
        outl(CONFIG_ADDRESS, addr);
        inl(CONFIG_DATA)
    })
}

/// Read a device's first memory BAR and its IRQ line STRAIGHT FROM CONFIG SPACE, given only its BDF.
///
/// This is the primitive step D3 turns on. Under D the kernel stops scanning the bus and stops
/// deciding which device is "the NIC" - that is semantics, and it belongs in `hw-enumerator` (§26.10).
/// What it must NOT stop doing is deriving AUTHORITY from hardware: the address a driver's MMIO
/// capability covers, and the vector its interrupt capability routes.
///
/// The distinction is the one already settled for addresses: **a service may identify a device; it may
/// not thereby acquire authority over that device.** So the supervisor names a BDF - an identifier -
/// and the kernel reads that device's own registers to learn what the BDF is worth. A reported BAR
/// would be a value the kernel had to trust; a reported BDF is a question the kernel answers itself.
///
/// It needs no new mechanism. Config reads already exist here (the kernel performs every
/// `PciCfgRead` on a service's behalf), MSI programming already exists (`program_msi`), and interrupt
/// routing is one of the six kernel responsibilities by name (§4.3). What leaves under D3 is the
/// SCAN - the bus walk and the class matching - not the register access.
///
/// "First memory BAR" is the BAR_AUTO rule the spawn path uses, and it is a rule rather than an index
/// because WHICH BAR holds a device's registers is a property of the device: the e1000 uses BAR0, the
/// RTL8168 puts I/O ports there and its registers in BAR2. I/O BARs are skipped (bit 0 set), and a
/// 64-bit BAR (bits[2:1] = 10) takes its high half from the next slot.
pub fn bar_and_irq_from_bdf(bdf: u32) -> (u64, u8) {
    let bus  = ((bdf >> 8) & 0xFF) as u8;
    let dev  = ((bdf >> 3) & 0x1F) as u8;
    let func = (bdf & 0x7) as u8;

    let mut bi = 0usize;
    let mut bar = 0u64;
    while bi < 6 {
        let lo = config_read32(bus, dev, func, 0x10 + (bi as u8) * 4);
        if lo == 0 { bi += 1; continue; }
        if lo & 0x1 != 0 { bi += 1; continue; }
        if lo & 0x6 == 0x4 && bi + 1 < 6 {
            let hi = config_read32(bus, dev, func, 0x10 + ((bi + 1) as u8) * 4);
            bar = ((hi as u64) << 32) | ((lo & 0xFFFF_FFF0) as u64);
        } else {
            bar = (lo & 0xFFFF_FFF0) as u64;
        }
        break;
    }
    let irq = (config_read32(bus, dev, func, 0x3C) & 0xFF) as u8;
    (bar, irq)
}

/// Write one 32-bit dword to PCI config space (mechanism #1). `offset` is
/// dword-aligned (low two bits ignored).
fn config_write32(bus: u8, dev: u8, func: u8, offset: u8, val: u32) {
    let addr = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC);
    // Lock held across the address+data pair (§ PCI_CONFIG_LOCK). SAFETY: mechanism #1; ring-0 port I/O.
    let _g = PCI_CONFIG_LOCK.lock();
    unsafe {
        outl(CONFIG_ADDRESS, addr);
        outl(CONFIG_DATA, val);
    }
}

/// The root complex of AMD's family 15h, models 60h to 6fh (vendor in the low half), at 00:00.0.
const ROOT_FAMILY_15H_60: u32 = 0x1576_1022;
/// The register a processor of that family says its temperature in (Linux's `k10temp` reads the same one).
const REPORTED_TEMPERATURE: u32 = 0xD820_0CA4;

/// Can this machine's processor be asked how hot it is, the way [`reported_temperature`] asks?
pub(super) fn reports_temperature() -> bool { config_read32(0, 0, 0, 0) == ROOT_FAMILY_15H_60 }

/// The processor's temperature register, whole. The root complex answers for registers that are in no other space: a number is written to its
/// 0xB8 and the value read from its 0xBC. Many things are behind that pair, so the number is fixed here and no caller names one.
/// The caller has asked [`reports_temperature`]: elsewhere 0xB8 is another device's.
pub(super) fn reported_temperature() -> u32 {
    const ROOT: u32 = 0x8000_0000;
    // One lock across all four, so that no other core's access lands between the number and its value.
    let _g = PCI_CONFIG_LOCK.lock();
    // SAFETY: mechanism #1; ring-0 port I/O. The one write sets which register the pair shows, and changes nothing behind it.
    unsafe {
        outl(CONFIG_ADDRESS, ROOT | 0xB8);
        outl(CONFIG_DATA, REPORTED_TEMPERATURE);
        outl(CONFIG_ADDRESS, ROOT | 0xBC);
        inl(CONFIG_DATA)
    }
}

/// Sized BAR lengths, [device][bar] by scan index; 0 = not sized yet. A BAR's size is fixed by the
/// device, so it is measured once - on the first grant - and reused by every respawn.
static DEV_BAR_LEN: [AtomicU64; MAX_DEVICES * 6] = [const { AtomicU64::new(0) }; MAX_DEVICES * 6];

/// The length of memory BAR `ix` of `d`, in bytes, or 0 when it cannot be told (an I/O or absent BAR).
///
/// The standard probe: with the device's memory decode off, write all ones to the BAR and read back
/// the mask of the address bits it implements, then put the BAR and the decode back. The whole sequence
/// runs under `PCI_CONFIG_LOCK`, so a reader on another core (`hw-enumerator`, `hardware ... debug`)
/// never sees the BAR holding the mask. Only the command half of the command/status dword is written:
/// the status half is write-1-to-clear, and writing back what was read would clear it.
///
/// Called at GRANT time, for the device being granted - never at the boot scan, where it would turn off
/// decode on a display controller whose BAR the boot console is drawing into. This is what sizes a
/// driver's register window to its device rather than a fixed 64 KiB, which on the T630 reached from the
/// audio controller into the HDMI audio, `xhci`, EHCI and AHCI registers (backlog/fixed/80 K1).
pub fn bar_len(d: &PciDevice, ix: usize) -> u64 {
    if ix >= 6 || d.index >= MAX_DEVICES || d.bar[ix] == 0 { return 0; }
    let slot = &DEV_BAR_LEN[d.index * 6 + ix];
    let known = slot.load(Ordering::Relaxed);
    if known != 0 { return known; }
    let base = 0x8000_0000u32
        | (((d.bdf >> 8) & 0xFF) << 16)
        | (((d.bdf >> 3) & 0x1F) << 11)
        | ((d.bdf & 0x07) << 8);
    let off = 0x10 + ix as u32 * 4;
    let (lo_mask, hi_mask, is64) = {
        let _g = PCI_CONFIG_LOCK.lock();
        // SAFETY: mechanism #1 port I/O in ring 0, every address/data pair under PCI_CONFIG_LOCK; the
        // offsets are the command register and this device's BAR `ix` (and `ix + 1`, its high half,
        // only for a 64-bit BAR below the last slot). Every value written is restored before the lock
        // is released, so no other access ever observes the probe.
        unsafe {
            outl(CONFIG_ADDRESS, base | 0x04);
            let cmd = inl(CONFIG_DATA) & 0xFFFF;
            outl(CONFIG_ADDRESS, base | 0x04);
            outl(CONFIG_DATA, cmd & !0x2); // memory decode off while the BAR holds a mask
            outl(CONFIG_ADDRESS, base | off);
            let lo = inl(CONFIG_DATA);
            outl(CONFIG_ADDRESS, base | off);
            outl(CONFIG_DATA, 0xFFFF_FFFF);
            outl(CONFIG_ADDRESS, base | off);
            let lo_mask = inl(CONFIG_DATA);
            outl(CONFIG_ADDRESS, base | off);
            outl(CONFIG_DATA, lo);
            let is64 = lo & 0x6 == 0x4 && ix < 5;
            let mut hi_mask = 0xFFFF_FFFF;
            if is64 {
                outl(CONFIG_ADDRESS, base | (off + 4));
                let hi = inl(CONFIG_DATA);
                outl(CONFIG_ADDRESS, base | (off + 4));
                outl(CONFIG_DATA, 0xFFFF_FFFF);
                outl(CONFIG_ADDRESS, base | (off + 4));
                hi_mask = inl(CONFIG_DATA);
                outl(CONFIG_ADDRESS, base | (off + 4));
                outl(CONFIG_DATA, hi);
            }
            outl(CONFIG_ADDRESS, base | 0x04);
            outl(CONFIG_DATA, cmd);
            (lo_mask, hi_mask, is64)
        }
    };
    if lo_mask & 0x1 != 0 { return 0; } // an I/O BAR: not a memory window
    let mask = ((hi_mask as u64) << 32) | (lo_mask & 0xFFFF_FFF0) as u64;
    if lo_mask & 0xFFFF_FFF0 == 0 && (!is64 || hi_mask == 0) { return 0; }
    let len = (!mask).wrapping_add(1);
    slot.store(len, Ordering::Relaxed);
    len
}

/// Clear PCI Bus Master Enable (Command register bit 2) for `bdf` - stop the device issuing ANY DMA.
/// Called on a DMA-capable driver's death BEFORE its frames are reclaimed: a controller whose DMA frames
/// are about to be freed + reused (e.g. as a page table) would otherwise scribble a stale/in-flight DMA
/// into them - the chaos `max-carnage` page-table corruption (a freed DMA frame realloc'd as a page table,
/// written by EHCI's still-running periodic schedule or an in-flight AHCI command). On the T630 ehci +
/// block-driver run in IOMMU PASSTHROUGH, so nothing else stops the stray write. The respawned driver
/// re-enables bus-mastering during init. Device-agnostic (any PCI DMA device). `bdf == 0xFFFF` = no-op.
pub fn clear_bus_master(bdf: u32) {
    if bdf == 0xFFFF { return; }
    let addr = 0x8000_0000u32
        | (((bdf >> 8) & 0xFF) << 16)  // bus
        | (((bdf >> 3) & 0x1F) << 11)  // device
        | ((bdf & 0x07) << 8)          // function
        | 0x04;                        // Command register
    // Hold the lock across the whole read-modify-write so it is atomic vs a concurrent respawn's
    // bus-master ENABLE on another core. SAFETY: ring-0 port I/O, PCI mechanism #1.
    let changed = {
        let _g = PCI_CONFIG_LOCK.lock();
        unsafe {
            outl(CONFIG_ADDRESS, addr);
            let cmd = inl(CONFIG_DATA);
            let new = cmd & !(1u32 << 2); // clear Bus Master Enable (bit 2)
            if new != cmd {
                outl(CONFIG_ADDRESS, addr);
                outl(CONFIG_DATA, new);
                true
            } else {
                false
            }
        }
    };
    if changed {
        crate::kprintln!("pci: BDF {:#06x} bus-master DISABLED on driver death (DMA quiesced)", bdf & 0xFFFF);
    }
}

/// Give an Intel sound controller's streams the same way to memory as its command rings, before its driver runs.
///
/// Two settings of its configuration space, which no driver can write, decide it, and firmware leaves them as its own
/// use wanted. The traffic class select (0x44, bits 2:0) is the class the STREAMS' reads carry, while the command rings
/// always carry class 0: on a ThinkPad X201 it was 1, a class nothing set up a channel for, so commands worked and a
/// stream never fetched a byte (`backlog/194`). `Enable No Snoop` (the PCI Express Device Control register, bit 11)
/// lets the controller read memory past the processor's caches, and a driver's arena is cached. Linux's `azx_init_pci`
/// sets both the same way. Facts of the device, not choices: what is played, and how, stays the driver's.
fn ready_intel_sound(bdf: u32) {
    let (bus, dev, func) = (((bdf >> 8) & 0xFF) as u8, ((bdf >> 3) & 0x1F) as u8, (bdf & 0x07) as u8);
    if config_read32(bus, dev, func, 0x00) & 0xFFFF != 0x8086 || config_read32(bus, dev, func, 0x08) >> 16 != 0x0403 {
        return;
    }
    let class = config_read32(bus, dev, func, 0x44);
    if class & 0x7 != 0 {
        config_write32(bus, dev, func, 0x44, class & !0x7);
        crate::kprintln!("pci: BDF {:#06x} sound streams moved from traffic class {} to 0", bdf & 0xFFFF, class & 0x7);
    }
    if config_read32(bus, dev, func, 0x04) & (1 << 20) == 0 { return; }
    let mut cap = (config_read32(bus, dev, func, 0x34) & 0xFC) as u8;
    let mut guard = 0;
    while cap != 0 && guard < 48 {
        let dw = config_read32(bus, dev, func, cap);
        if (dw & 0xFF) as u8 == 0x10 {
            // Device Control is the low half; the high half is Device Status, whose bits a written 1 clears.
            let at = cap.wrapping_add(8);
            let control = config_read32(bus, dev, func, at) & 0xFFFF;
            if control & (1 << 11) != 0 {
                config_write32(bus, dev, func, at, control & !(1 << 11));
                crate::kprintln!("pci: BDF {:#06x} reads memory through the caches from here on (no-snoop off)", bdf & 0xFFFF);
            }
            return;
        }
        cap = ((dw >> 8) & 0xFC) as u8;
        guard += 1;
    }
}

/// Set PCI Bus Master Enable (Command bit 2) for `bdf` - allow the device to issue DMA. The counterpart to
/// `clear_bus_master`: the kill path clears it, so a DMA driver's spawn/respawn re-enables it here.
/// Firmware sets it once at boot, but a respawned driver would otherwise have it cleared + its DMA would
/// silently never start. Idempotent (no-op if already set). `bdf == 0xFFFF` = no-op.
pub fn set_bus_master(bdf: u32) {
    if bdf == 0xFFFF { return; }
    ready_intel_sound(bdf);
    let addr = 0x8000_0000u32
        | (((bdf >> 8) & 0xFF) << 16)  // bus
        | (((bdf >> 3) & 0x1F) << 11)  // device
        | ((bdf & 0x07) << 8)          // function
        | 0x04;                        // Command register
    let changed = {
        let _g = PCI_CONFIG_LOCK.lock();
        unsafe {
            outl(CONFIG_ADDRESS, addr);
            let cmd = inl(CONFIG_DATA);
            // Enable Memory Space (bit 1) AND Bus Master (bit 2). A real chipset IGNORES MMIO to a
            // device's memory BAR unless Memory Space is set - QEMU is lenient (so the e1000 worked
            // without it), but on the T630 the RTL8168 returned 0xff for every register read, so its
            // reset bit looked permanently set and the driver spun forever. Setting bit 1 fixes it.
            let new = cmd | (1u32 << 2) | (1u32 << 1);
            if new != cmd {
                outl(CONFIG_ADDRESS, addr);
                outl(CONFIG_DATA, new);
                true
            } else {
                false
            }
        }
    };
    if changed {
        crate::kprintln!("pci: BDF {:#06x} bus-master + memory-space ENABLED for DMA driver spawn", bdf & 0xFFFF);
    }
}

/// Bring a device to power state D0 (fully on). Firmware may leave a non-boot device (e.g. the T630's
/// RTL8168) in D3hot, where its memory-mapped registers are INACCESSIBLE - MMIO reads return 0xff and a
/// driver hangs (its reset bit looks permanently set). Walk the PCI capability list for the Power
/// Management cap (ID 0x01) and clear PMCSR's PowerState field to D0. Idempotent. `bdf == 0xFFFF` = no-op.
pub fn set_power_d0(bdf: u32) {
    if bdf == 0xFFFF { return; }
    let bus  = ((bdf >> 8) & 0xFF) as u8;
    let dev  = ((bdf >> 3) & 0x1F) as u8;
    let func = (bdf & 0x07) as u8;
    // Status register bit 4 (= bit 20 of the 0x04 dword) = capability list present.
    if config_read32(bus, dev, func, 0x04) & (1 << 20) == 0 { return; }
    let mut cap = (config_read32(bus, dev, func, 0x34) & 0xFC) as u8;
    let mut guard = 0;
    while cap != 0 && guard < 48 {
        let dw = config_read32(bus, dev, func, cap);
        if (dw & 0xFF) as u8 == 0x01 {
            // Power Management cap: PMCSR is at cap+4, PowerState = bits 1:0.
            let pm = config_read32(bus, dev, func, cap + 4);
            if pm & 0x3 != 0 {
                config_write32(bus, dev, func, cap + 4, pm & !0x3); // -> D0
                crate::kprintln!("pci: BDF {:#06x} power D{} -> D0", bdf & 0xFFFF, pm & 0x3);
            }
            return;
        }
        cap = ((dw >> 8) & 0xFC) as u8; // next cap pointer
        guard += 1;
    }
}

/// Take ownership of the EHCI controller from the firmware (BIOS→OS handoff).
///
/// EHCI's HCCPARAMS register (MMIO capability offset 0x08) carries the EHCI
/// Extended Capabilities Pointer (EECP) - an offset into *PCI config space*
/// (not MMIO) where a capability list lives. The USB Legacy Support capability
/// (ID 0x01) has a BIOS-Owned and an OS-Owned semaphore. Until the OS sets
/// OS-Owned and the firmware clears BIOS-Owned, the firmware (SMM) keeps poking
/// the controller and running its own periodic schedule out of firmware memory.
///
/// Without an IOMMU that firmware DMA was invisible. With H1 confinement it
/// faults (the firmware buffers are outside the driver's arena) and breaks the
/// back-port keyboard. This handoff makes the firmware release the controller -
/// standard OS behaviour at init. EECP lives in PCI config space, which the
/// userspace `ehci` driver cannot reach, so the kernel must do it. Idempotent;
/// no-op if no EHCI, no extended caps, or no USB Legacy Support capability.
///
/// CALLED at the EHCI MMIO grant (`task::spawn_service_with_image`), before the driver runs.
///
/// It was retained-but-uncalled for a while, on the reasoning that EHCI is left in IOMMU
/// passthrough and firmware co-ownership was "the configuration the back-port keyboard works in".
/// That held until a SINGLE-CORE machine tried it: co-ownership means the driver's HCRESET resets a
/// controller the firmware is actively using, the firmware takes an SMI, and an SMI is serviced on
/// the core that raised it. With four cores the OS survives on the others; with one there is
/// nowhere else to run and the platform resets. The co-ownership was never safe - it was survivable.
///
/// And it is not needed: the `ehci` SERVICE drives that keyboard itself (HID decode, key repeat,
/// Ctrl+Alt+Del), so nothing depends on the firmware continuing to poll it.
pub fn ehci_bios_handoff(bdf: u32) {
    let Some(dev) = ehci_at(bdf) else { return };
    let mmio = dev.bar[0];
    let bdf = dev.bdf;
    if mmio == 0 || bdf == 0xFFFF {
        return;
    }
    let bus = ((bdf >> 8) & 0xff) as u8;
    let dev = ((bdf >> 3) & 0x1f) as u8;
    let func = (bdf & 0x7) as u8;

    // Read HCCPARAMS (MMIO cap offset 0x08) to extract the EECP. Map the MMIO
    // page uncached (PCD|PWT), like the APIC/IOMMU, since the HHDM covers RAM
    // but not MMIO.
    let hhdm = crate::arch::x86_64::page_tables::get_hhdm_offset();
    let va = hhdm + (mmio & !0xFFF);
    {
        use crate::arch::x86_64::page_tables::{map_in_active_tables, PageFlags};
        let flags = PageFlags::PRESENT.bits()
            | PageFlags::WRITABLE.bits()
            | PageFlags::NO_EXEC.bits()
            | PageFlags::PWT.bits()
            | PageFlags::PCD.bits();
        // SAFETY: called after set_hhdm_offset; mapping the EHCI MMIO page
        // (page-aligned). Already-present is a no-op.
        if unsafe { map_in_active_tables(va, mmio & !0xFFF, flags) }.is_err() {
            crate::kprintln!("ehci-handoff: WARN could not map MMIO {:#x}", mmio);
            return;
        }
    }
    let hccparams_va = hhdm + mmio + 0x08;
    // SAFETY: HCCPARAMS is within the mapped MMIO page; aligned 32-bit read.
    let hccparams = unsafe { core::ptr::read_volatile(hccparams_va as *const u32) };
    let eecp = ((hccparams >> 8) & 0xFF) as u8;
    if eecp < 0x40 {
        crate::kprintln!("ehci-handoff: no extended capabilities (eecp={:#x})", eecp);
        return;
    }

    // Walk the PCI-config extended-capability list for USB Legacy Support (ID 1).
    let mut ptr = eecp;
    let mut guard = 16; // cap lists are short; bound the walk
    while ptr >= 0x40 && guard > 0 {
        guard -= 1;
        let cap = config_read32(bus, dev, func, ptr);
        let cap_id = cap & 0xFF;
        if cap_id == 0x01 {
            // USBLEGSUP at `ptr`: bit16 = HC BIOS Owned, bit24 = HC OS Owned.
            //
            // SILENCE THE FIRMWARE FIRST, THEN NEGOTIATE. Claiming OS ownership is how the protocol
            // NOTIFIES the firmware to let go - by raising an SMI. On a machine with cores to spare
            // that is invisible: the SMM handler runs and the OS carries on elsewhere. On a SINGLE
            // core it is fatal, and it was measured being fatal here: step logging through this
            // function on a single-core T630 printed
            //
            //     ehci-handoff: [E] USBLEGSUP@0xa0=0x00010001; about to WRITE OS-owned
            //
            // and never reached the next line. Bit 16 set says the BIOS owns the controller; the
            // write that tells it so is where the machine stopped, then sat until a hardware
            // watchdog reset it ~13 s later. Every earlier symptom in this hunt - the reboot loop,
            // the varying death points - was that hang plus that watchdog.
            //
            // USBLEGCTLSTS (ptr+4) is the firmware's SMI ENABLE set for this controller. Zeroing it
            // first means the ownership handshake cannot raise one, so the negotiation below is safe
            // on a machine with nowhere to run an SMI. It is also simply correct: an OS taking a
            // controller has no use for the firmware's SMIs on it either way.
            config_write32(bus, dev, func, ptr + 4, 0);

            if cap & (1 << 16) != 0 {
                // Claim OS ownership and wait for the firmware to release.
                config_write32(bus, dev, func, ptr, cap | (1 << 24));
                let mut ok = false;
                // C8-1: was `for _ in 0..1_000_000u32`. A million config reads is a different wait on
                // every machine. The truth is the firmware clearing its ownership bit; the clock only
                // bounds how long we keep asking.
                let t0 = rdtsc();
                while rdtsc().wrapping_sub(t0) < BIOS_HANDOFF_CYCLES {
                    let v = config_read32(bus, dev, func, ptr);
                    if v & (1 << 16) == 0 {
                        ok = true;
                        break;
                    }
                    core::hint::spin_loop();
                }
                // TAKE IT ANYWAY if the firmware did not answer. With its SMIs already disabled
                // above, the firmware may never notice the request - so waiting for a courteous
                // release can time out on a machine that is otherwise fine. Clearing bit 16
                // ourselves is what a host OS does at this point; the alternative is handing the
                // controller to a driver while something else still believes it owns it, which is
                // the co-ownership this whole change exists to end.
                if !ok {
                    let v = config_read32(bus, dev, func, ptr);
                    config_write32(bus, dev, func, ptr, (v & !(1 << 16)) | (1 << 24));
                }
                crate::kprintln!(
                    "ehci-handoff: USBLEGSUP@{:#x} OS-owned, BIOS released={} (was {:#010x}){}",
                    ptr, ok as u8, cap,
                    if ok { "" } else { " - FORCED after timeout" }
                );
            } else {
                crate::kprintln!("ehci-handoff: already OS-owned (USBLEGSUP={:#010x})", cap);
            }
            // Re-assert the SMI disable. Cheap, and the firmware may have rewritten it while it
            // still believed it owned the controller.
            config_write32(bus, dev, func, ptr + 4, 0);
            return;
        }
        let next = ((cap >> 8) & 0xFF) as u8;
        if next == 0 {
            break;
        }
        ptr = next;
    }
    crate::kprintln!("ehci-handoff: no USB Legacy Support capability found");
}

/// Take ownership of the xHCI controller from the firmware (BIOS→OS handoff).
///
/// Unlike EHCI (whose handoff register is in PCI config space), xHCI's extended
/// capabilities - including USB Legacy Support - live in MMIO, reached via the
/// xECP field of HCCPARAMS1 (MMIO cap offset 0x10). We could put this in the
/// userspace driver, but doing it here keeps both controllers handed off
/// uniformly before the IOMMU confines them: otherwise the firmware SMM keeps
/// poking the controller (running DMA out of firmware memory, which faults under
/// confinement) and the device that was leaning on firmware support breaks.
/// Idempotent; no-op if no xHCI, no extended caps, or no Legacy Support cap.
pub fn xhci_bios_handoff() {
    let Some(dev) = xhci() else { return };
    let mmio = dev.bar[0];
    if mmio == 0 {
        return;
    }
    let hhdm = crate::arch::x86_64::page_tables::get_hhdm_offset();
    let base = mmio & !0xFFF;
    {
        use crate::arch::x86_64::page_tables::{map_in_active_tables, PageFlags};
        let flags = PageFlags::PRESENT.bits()
            | PageFlags::WRITABLE.bits()
            | PageFlags::NO_EXEC.bits()
            | PageFlags::PWT.bits()
            | PageFlags::PCD.bits();
        // Map 16 pages (64 KiB) - enough to reach the extended-capability list.
        for i in 0..16u64 {
            let off = i * 0x1000;
            // SAFETY: called after set_hhdm_offset; mapping the xHCI MMIO pages
            // (page-aligned) uncached. Already-present is a no-op.
            if unsafe { map_in_active_tables(hhdm + base + off, base + off, flags) }.is_err() {
                crate::kprintln!("xhci-handoff: WARN could not map MMIO {:#x}", base + off);
                return;
            }
        }
    }
    let va = hhdm + mmio;
    // HCCPARAMS1 (cap offset 0x10): xECP = bits [31:16], a dword offset from base.
    // SAFETY: within the mapped MMIO; aligned 32-bit read.
    let hccparams1 = unsafe { core::ptr::read_volatile((va + 0x10) as *const u32) };
    let xecp = (hccparams1 >> 16) & 0xFFFF;
    if xecp == 0 {
        crate::kprintln!("xhci-handoff: no extended capabilities");
        return;
    }
    // Walk the MMIO extended-capability list for USB Legacy Support (ID 1).
    let mut off = (xecp as u64) * 4;
    let mut guard = 64;
    while off != 0 && off < 0x10000 && guard > 0 {
        guard -= 1;
        let cap_va = va + off;
        // SAFETY: off bounded < 0x10000, within the mapped 64 KiB; aligned read.
        let cap = unsafe { core::ptr::read_volatile(cap_va as *const u32) };
        let cap_id = cap & 0xFF;
        if cap_id == 0x01 {
            // USBLEGSUP at `off`: bit16 = BIOS Owned, bit24 = OS Owned.
            if cap & (1 << 16) != 0 {
                // SAFETY: claim OS ownership.
                unsafe { core::ptr::write_volatile(cap_va as *mut u32, cap | (1 << 24)) };
                // C8-1: bounded by the clock, not by a read count - the MMIO twin of the config-space
                // handoff above.
                let mut ok = false;
                let t0 = rdtsc();
                while rdtsc().wrapping_sub(t0) < BIOS_HANDOFF_CYCLES {
                    // SAFETY: poll the same register for BIOS release.
                    if unsafe { core::ptr::read_volatile(cap_va as *const u32) } & (1 << 16) == 0 {
                        ok = true;
                        break;
                    }
                    core::hint::spin_loop();
                }
                crate::kprintln!(
                    "xhci-handoff: USBLEGSUP@{:#x} OS-owned, BIOS released={} (was {:#010x})",
                    off, ok as u8, cap
                );
            } else {
                crate::kprintln!("xhci-handoff: already OS-owned (USBLEGSUP={:#010x})", cap);
            }
            // USBLEGCTLSTS (off+4): disable all BIOS SMIs, clear SMI events (RW1C).
            // Masks per the xHCI spec / Linux quirk_usb_handoff_xhci.
            const DISABLE_SMI: u32 = (0x7 << 1) | (0xff << 5) | (0x7 << 17);
            const SMI_EVENTS: u32 = 0x7 << 29;
            // SAFETY: ctlsts is the dword after USBLEGSUP, within the mapping.
            let ctl = unsafe { core::ptr::read_volatile((cap_va + 4) as *const u32) };
            unsafe {
                core::ptr::write_volatile(
                    (cap_va + 4) as *mut u32,
                    (ctl & !DISABLE_SMI) | SMI_EVENTS,
                )
            };
            return;
        }
        let next = (cap >> 8) & 0xFF; // next pointer, in dwords
        if next == 0 {
            break;
        }
        off += (next as u64) * 4;
    }
    crate::kprintln!("xhci-handoff: no USB Legacy Support capability found");
}

/// Report whether the EHCI controller supports a PCI Function-Level Reset (FLR),
/// and dump its PCI capability list. FLR is a bit in the PCI Express capability's
/// Device Capabilities register (bit 28); performing it (Device Control bit 15)
/// resets the function far more thoroughly than the EHCI `HCRESET`, which on this
/// machine does not scrub the controller's stale firmware-era internal DMA state.
/// Detection only - does not perform the reset. No-op if no EHCI.
pub fn ehci_flr_probe() {
    // Every EHCI on the bus: a report about the bus, so none is chosen.
    let n = DEVICE_COUNT.load(Ordering::Relaxed) as usize;
    for d in (0..n.min(MAX_DEVICES)).filter_map(device_at).filter(|d| d.class_code == 0x0C_03_20) {
        ehci_flr_probe_one(d);
    }
}

fn ehci_flr_probe_one(dev: PciDevice) {
    let bdf = dev.bdf;
    if bdf == 0xFFFF {
        return;
    }
    let bus = ((bdf >> 8) & 0xff) as u8;
    let dev = ((bdf >> 3) & 0x1f) as u8;
    let func = (bdf & 0x7) as u8;

    // Status register (offset 0x06) bit 4 = capabilities list present.
    let status = (config_read32(bus, dev, func, 0x04) >> 16) as u16;
    if status & (1 << 4) == 0 {
        crate::kprintln!("ehci-flr: no PCI capability list -> no PCIe cap -> no FLR");
        return;
    }
    // Walk the capability list from the Capabilities Pointer (offset 0x34, low byte).
    let mut cap = (config_read32(bus, dev, func, 0x34) & 0xFC) as u8;
    let mut guard = 48;
    let mut found_pcie = false;
    while cap >= 0x40 && guard > 0 {
        guard -= 1;
        let hdr = config_read32(bus, dev, func, cap);
        let cap_id = (hdr & 0xFF) as u8;
        let next = ((hdr >> 8) & 0xFF) as u8;
        crate::kprintln!("ehci-flr: cap@{:#04x} id={:#04x}", cap, cap_id);
        if cap_id == 0x10 {
            // PCI Express capability. Device Capabilities at cap+0x04; FLR = bit 28.
            found_pcie = true;
            let dev_cap = config_read32(bus, dev, func, cap + 0x04);
            let flr = (dev_cap >> 28) & 1;
            crate::kprintln!(
                "ehci-flr: PCIe cap@{:#04x} DevCap={:#010x} FLR_supported={}",
                cap, dev_cap, flr
            );
        }
        if next == 0 {
            break;
        }
        cap = next;
    }
    if !found_pcie {
        crate::kprintln!("ehci-flr: no PCI Express capability (legacy-PCI function) -> no FLR");
    }
}

/// Program a device's MSI capability to deliver interrupts to local-APIC `vector` on
/// `dest_apic`, then enable MSI. Returns `true` if an MSI capability (id 0x05) was found and
/// programmed. Edge-triggered, fixed delivery, a single message vector.
///
/// MSI is the kernel's device-interrupt path (§12): the device writes the message -
/// address `0xFEE00000 | dest_apic << 12` and data = `vector` - straight to the local APIC,
/// so no IOAPIC or ACPI `_PRT` routing is needed. The caller must have installed an IDT
/// handler for `vector` (→ `interrupt::route::deliver`) before the device starts raising it.
///
/// Note: only legacy MSI (cap 0x05) here, not MSI-X (cap 0x11, a separate MMIO table). USB
/// controllers expose MSI; if a device is MSI-X-only this returns false and every caller then
/// tries `program_msix`.
pub fn program_msi(bdf: u32, vector: u8, dest_apic: u8) -> bool {
    let bus = ((bdf >> 8) & 0xff) as u8;
    let dev = ((bdf >> 3) & 0x1f) as u8;
    let func = (bdf & 0x7) as u8;

    // Capabilities list present? Status register (0x06) bit 4.
    let status = (config_read32(bus, dev, func, 0x04) >> 16) as u16;
    if status & (1 << 4) == 0 {
        return false;
    }
    // Walk the capability list from the Capabilities Pointer (0x34, low byte).
    let mut cap = (config_read32(bus, dev, func, 0x34) & 0xFC) as u8;
    let mut guard = 48;
    while cap >= 0x40 && guard > 0 {
        guard -= 1;
        let hdr = config_read32(bus, dev, func, cap);
        let cap_id = (hdr & 0xFF) as u8;
        let next = ((hdr >> 8) & 0xFF) as u8;
        if cap_id == 0x05 {
            // MSI capability. Message Control = hdr[31:16]; bit 7 = 64-bit address capable.
            let ctrl = (hdr >> 16) as u16;
            let is_64 = ctrl & (1 << 7) != 0;
            // Message Address (low) at cap+0x04 = 0xFEE00000 | (dest_apic << 12).
            config_write32(bus, dev, func, cap + 0x04, 0xFEE0_0000 | ((dest_apic as u32) << 12));
            if is_64 {
                config_write32(bus, dev, func, cap + 0x08, 0);                 // addr high
                config_write32(bus, dev, func, cap + 0x0C, vector as u32);      // data (edge/fixed)
            } else {
                config_write32(bus, dev, func, cap + 0x08, vector as u32);      // data
            }
            // UNMASK THE VECTOR. Message Control bit 8 says the function implements per-vector
            // masking, and when it does, the Mask Bits register gates delivery INDEPENDENTLY of the
            // enable bit: a masked vector is programmed, enabled, and silently undeliverable.
            //
            // The register was never written here, so whatever state firmware left it in was
            // inherited. That is not a safe thing to inherit on this class of device - the BIOS owns
            // the USB controllers for legacy keyboard emulation and hands them over mid-flight (see
            // `ehci_bios_handoff`), so it is entirely entitled to have masked the vector on its way
            // out. The T630's xHCI is the machine's only MSI device and reports `0 MSI` across ten
            // thousand driver passes while every stage of the setup claims success; a mask bit left
            // set produces precisely that, and nothing in the log could have shown it.
            //
            // Offsets shift with the address width: data is at +0x0C (64-bit) or +0x08 (32-bit), and
            // Mask Bits is the dword after it.
            let pvm = ctrl & (1 << 8) != 0;
            let mask_off = if is_64 { cap + 0x10 } else { cap + 0x0C };
            let mask_before = if pvm { config_read32(bus, dev, func, mask_off) } else { 0 };
            if pvm {
                config_write32(bus, dev, func, mask_off, 0);
            }
            // Enable MSI (ctrl bit 0); Multiple Message Enable = 0 (bits[6:4]) → 1 vector.
            let new_ctrl = (ctrl & !(0x7u16 << 4)) | 1;
            let new_hdr = (hdr & 0x0000_FFFF) | ((new_ctrl as u32) << 16);
            config_write32(bus, dev, func, cap, new_hdr);
            // READ BACK, and say what the hardware actually holds - not what we asked it to hold.
            // The previous version of this line reported the WRITE and stopped there, so a device
            // that accepted the write and delivered nothing looked identical to one that worked. A
            // whole boot was spent unable to tell whether a fix had even landed; that is the gap this
            // closes, and it is worth more than the fix above if the fix turns out to be wrong.
            let ctrl_after = (config_read32(bus, dev, func, cap) >> 16) as u16;
            let mask_after = if pvm { config_read32(bus, dev, func, mask_off) } else { 0 };
            crate::kprintln!(
                "pci: MSI enabled on {:02x}:{:02x}.{} vector={:#x} ({}-bit addr) ctrl={:#06x}->{:#06x} pvm={} mask={:#x}->{:#x} dest_apic={}",
                bus, dev, func, vector, if is_64 { 64 } else { 32 },
                ctrl, ctrl_after, if pvm { "yes" } else { "no" }, mask_before, mask_after, dest_apic
            );
            return true;
        }
        if next == 0 {
            break;
        }
        cap = next;
    }
    crate::kprintln!("pci: no MSI capability (id 0x05) on {:02x}:{:02x}.{}", bus, dev, func);
    false
}

/// Program a device's MSI-X capability (id 0x11): point table entry 0 at local-APIC
/// `vector` on `dest_apic`, unmask it, and enable MSI-X. Returns `true` if MSI-X was found and
/// programmed. Most modern controllers (incl. `qemu-xhci`) expose MSI-X rather than MSI.
///
/// MSI-X's message table lives in **MMIO** (inside a BAR), not config space, so this maps
/// the table's page uncached at its HHDM alias (the same pattern the IOMMU MMIO uses) and
/// writes entry 0. The device must also be a bus master (Command bit 2) to issue the
/// upstream MSI memory write. The caller installs the IDT handler for `vector` first.
/// **Why MSI is tried before MSI-X, when the usual advice says the opposite.**
///
/// The stock guidance is that an OS should prefer MSI-X: it offers many vectors and per-vector
/// masking, where MSI gives you (at best) a small power-of-two block sharing one mask. That guidance
/// is written for kernels that want **a vector per queue per core** - one interrupt per NIC receive
/// ring, per NVMe submission queue, per xHCI interrupter - so the work spreads across cores without
/// the vectors contending.
///
/// **We want none of that, and taking it would cost us something real.** Every caller here asks for a
/// single fixed vector per controller (`XHCI_MSI_VECTOR`, `EHCI_MSI_VECTOR`), delivered to the one core
/// its driver is pinned to (§9.2 - services never migrate). `program_msix` accordingly programs table
/// entry 0 and nothing else, and never even reads the Table Size field. So at one vector the two
/// mechanisms are *functionally identical*, and the cost is not:
///
/// - **MSI** is config-space writes. Nothing else.
/// - **MSI-X** means locating the BAR, computing the table's physical address, **mapping an MMIO page
///   into the active page tables**, and writing the table entry through it.
///
/// That extra machinery is exactly the code kernel-audit A9-1 and A9-2 were about: the page-table walk
/// that could write into a large page's data frame, and the mapping verdicts that were discarded under
/// SAFETY comments asserting what the code had not established. Preferring MSI means the common case
/// never touches any of it. That is Commandment X (complexity in the layer that needs it) and §26.2
/// (features are pulled into existence by a requirement, not adopted because other systems have them).
///
/// So the fallback is not a compromise - it is the point. Use the mechanism that needs no page tables;
/// reach for the one that does only when the device leaves no choice (`qemu-xhci` exposes MSI-X and no
/// MSI, which is what keeps that path exercised at all).
///
/// **Why multiple interrupters are further off than "we do not need them yet".** The obvious rebuttal
/// is that MSI-X is simply the better mechanism, so we should take it. But the thing that makes it
/// better does not currently compose with this architecture:
///
/// - A service is **one task**, single-threaded. A second vector for the same device is delivered to
///   the same task, on the same core, as another IPC message. No parallelism is gained.
/// - Services are **pinned and never migrate** (§9.2), so nothing would spread the load even if the
///   vectors existed.
/// - Getting real benefit needs either several driver tasks sharing device state - which Invariant 2
///   and Commandment VI forbid - or a multi-threaded service, which a task cannot be.
///
/// So this is not a driver deciding it would like more vectors; it is an architectural change that runs
/// into invariants rather than merely unwritten code.
///
/// **The one benefit that survives single-threading**, named so the case is not overstated: distinct
/// vectors let a driver know *why* it was interrupted (error vs completion) without an uncached MMIO
/// status read, which is genuinely slow. It is modest here because the interrupt reaches a userspace
/// driver as an IPC message and the round-trip dominates any saved register read, and §20 requires a
/// benchmark before a performance argument drives a design change. The kernel's interrupt router would
/// also have to encode which vector fired, which it does not.
///
/// **When this should change**, concretely: a device here whose MSI is erratum-broken while its MSI-X
/// works (a per-device quirk, not a default change); a *measured* case where distinguishing interrupt
/// cause without an MMIO read moves a benchmark; or an architecture that grows a way to consume
/// multiple vectors at all. Until one of those is true, flipping the order buys nothing we can use and
/// re-introduces the mapping path for it.
///
/// *Recorded because it reads as an oversight and is not.* During kernel-audit Audit 9 this was
/// mistaken for a backwards default on exactly the "most OSes prefer MSI-X" reasoning above, before
/// checking whether the premise held here. It does not.
pub mod msi_ordering {}

pub fn program_msix(bdf: u32, vector: u8, dest_apic: u8) -> bool {
    let bus = ((bdf >> 8) & 0xff) as u8;
    let dev = ((bdf >> 3) & 0x1f) as u8;
    let func = (bdf & 0x7) as u8;

    let status = (config_read32(bus, dev, func, 0x04) >> 16) as u16;
    if status & (1 << 4) == 0 {
        return false;
    }
    let mut cap = (config_read32(bus, dev, func, 0x34) & 0xFC) as u8;
    let mut guard = 48u8;
    while cap >= 0x40 && guard > 0 {
        guard -= 1;
        let hdr = config_read32(bus, dev, func, cap);
        let cap_id = (hdr & 0xFF) as u8;
        let next = ((hdr >> 8) & 0xFF) as u8;
        if cap_id == 0x11 {
            // Table Offset/BIR (cap+0x04): bits[2:0] = BAR index, bits[31:3] = byte offset.
            let tbl = config_read32(bus, dev, func, cap + 0x04);
            let bir = (tbl & 0x7) as u8;
            let tbl_off = (tbl & !0x7u32) as u64;
            // Physical base of BAR[bir] (handle a 64-bit memory BAR).
            let bar_off = 0x10u8 + bir * 4;
            let bar = config_read32(bus, dev, func, bar_off);
            let bar_phys = if bar & 0x6 == 0x4 {
                let bar_hi = config_read32(bus, dev, func, bar_off + 4);
                ((bar_hi as u64) << 32) | ((bar & 0xFFFF_FFF0) as u64)
            } else {
                (bar & 0xFFFF_FFF0) as u64
            };
            let tbl_phys = bar_phys + tbl_off;

            // Map the table's page uncached at its HHDM alias (Limine's HHDM covers RAM but
            // not MMIO, so add the page to the active tables ourselves - like the IOMMU).
            let hhdm = crate::arch::x86_64::page_tables::get_hhdm_offset();
            let page_phys = tbl_phys & !0xFFFu64;
            let va_page = hhdm.wrapping_add(page_phys);
            {
                use crate::arch::x86_64::page_tables::{map_in_active_tables, PageFlags};
                let flags = PageFlags::PRESENT.bits()
                    | PageFlags::WRITABLE.bits()
                    | PageFlags::NO_EXEC.bits()
                    | PageFlags::PWT.bits()
                    | PageFlags::PCD.bits();
                // SAFETY: page-aligned MMIO page (the device's MSI-X table BAR), uncached;
                // already-present is a no-op.
                #[cfg(not(feature = "mmio-map-fault-test"))]
                let mapped = unsafe { map_in_active_tables(va_page, page_phys, flags) };
                // Fault injection - see `ioapic::init` and the feature's note in Cargo.toml.
                #[cfg(feature = "mmio-map-fault-test")]
                let mapped: Result<(), crate::arch::x86_64::page_tables::MapError> =
                    Err(crate::arch::x86_64::page_tables::MapError::FrameAllocFailed);
                // CHECK the verdict. This used to be `let _ =`, and the MSI-X table writes below went
                // ahead regardless (kernel-audit A9-2). `map_in_active_tables` can fail with
                // `FrameAllocFailed`, and writing an unmapped VA is a ring-0 page fault. Declining
                // leaves the caller to fall back to legacy INTx, which is a working outcome; faulting
                // is not.
                if let Err(e) = mapped {
                    if crate::arch::x86_64::page_tables::entry_for_va(va_page).is_none() {
                        crate::kprintln!(
                            "pci: MSI-X table map FAILED ({:?}) for {:#x} - declining MSI-X, \
                             caller should fall back to INTx",
                            e, page_phys
                        );
                        return false;
                    }
                    crate::kprintln!(
                        "pci: MSI-X table page {:#x} was already mapped ({:?}); using it, but the \
                         requested uncached (PCD|PWT) flags were NOT applied",
                        page_phys, e
                    );
                }
            }
            let entry = hhdm.wrapping_add(tbl_phys); // table entry 0 (16 bytes)
            // SAFETY: `entry` addresses MSI-X table entry 0 in the just-mapped MMIO page.
            unsafe {
                core::ptr::write_volatile((entry + 0x00) as *mut u32,
                    0xFEE0_0000 | ((dest_apic as u32) << 12));                        // addr lo (LAPIC dest)
                core::ptr::write_volatile((entry + 0x04) as *mut u32, 0);           // addr hi
                core::ptr::write_volatile((entry + 0x08) as *mut u32, vector as u32);// data (edge/fixed)
                core::ptr::write_volatile((entry + 0x0C) as *mut u32, 0);           // vector control: unmask
            }

            // Bus master enable (Command bit 2) so the device can issue the MSI write.
            let cmd = config_read32(bus, dev, func, 0x04);
            config_write32(bus, dev, func, 0x04, cmd | (1 << 2));

            // Enable MSI-X (Message Control bit 15), clear the function mask (bit 14).
            let ctrl = (hdr >> 16) as u16;
            let new_ctrl = (ctrl & !(1u16 << 14)) | (1u16 << 15);
            let new_hdr = (hdr & 0x0000_FFFF) | ((new_ctrl as u32) << 16);
            config_write32(bus, dev, func, cap, new_hdr);

            crate::kprintln!(
                "pci: MSI-X enabled on {:02x}:{:02x}.{} vector={:#x} bir={} tbl@{:#x}",
                bus, dev, func, vector, bir, tbl_phys
            );
            return true;
        }
        if next == 0 {
            break;
        }
        cap = next;
    }
    false
}

/// The LAPIC id an allocated pool vector should be delivered to. Same rule as the named USB
/// vectors: the core the owning driver is pinned to, so a device event wakes that core directly.
pub fn msi_dest_lapic(core_id: u32) -> u8 { usb_irq_dest_lapic(core_id) }

/// LAPIC id to deliver a USB controller's interrupt to: the core `driver_core` the owning driver is
/// is pinned to (the core it was spawned on). Delivering the IRQ to
/// the driver's OWN core means a device event (a keypress) wakes that core directly out of its idle
/// `hlt` and the wake stays core-local - no cross-core IPI or BSP scan, which an idle AP on this
/// hardware (ARAT `hlt` idle) does not service promptly (§12). Falls back to the BSP if that core is not
/// ready (single-core), where the driver runs on the BSP anyway. Previously hardcoded core 1, which had
/// drifted away from the drivers' actual cores (2/3) - the co-location is now real (docs/power.md).
fn usb_irq_dest_lapic(driver_core: u32) -> u8 {
    if crate::smp::core::is_ready(driver_core) {
        crate::smp::core::core_lapic_id(driver_core) as u8
    } else {
        crate::arch::x86_64::ioapic::bsp_lapic_id()
    }
}

/// Try to program the EHCI controller's MSI/MSI-X (interrupt-driven USB, §12). Returns true
/// if MSI or MSI-X was found and programmed (→ the easy path, like xHCI). Logs the outcome.
/// Classic Intel-ICH EHCI exposes neither (legacy INTx only - would need IOAPIC routing);
/// other EHCIs (e.g. AMD) may have MSI. This both does P1 (when MSI exists) AND tells us at
/// boot which interrupt path the running machine's EHCI needs.
///
/// Delivered to `core_id`'s LAPIC. Called twice over a boot's life: once at boot, before any AP is
/// up, where every destination falls back to the BSP; and again at every spawn of the `ehci` driver,
/// with the core THAT instance landed on (backlog/fixed/80 K27). The second call is what makes the
/// co-location real: the destination used to be a kernel constant (3) that the
/// supervisor's spawn row restated by hand, and at boot it resolved to the BSP regardless. Now the
/// destination is the spawned task's own core, so there is one statement of where the driver runs -
/// the supervisor's row - and a restart that lands elsewhere is followed.
///
/// A controller found at boot to have neither MSI nor MSI-X is remembered as INTx, and a later call
/// returns false without repeating the boot line - but it does not leave the interrupt where boot put
/// it. Boot routes the INTx candidates to the BSP (`route_ehci_intx`), because no AP is up yet; a
/// later call re-aims every candidate's IOAPIC entry at `core_id`, as the MSI is re-aimed above
/// (backlog/fixed/80 K17). Recorded rather than assumed: an earlier note in `route_ehci_intx` says routing
/// INTx to an AP's LAPIC id dropped it on the T630. That was a boot-time route, before the APs were
/// up; whether a route made after they are delivers is what the T630 card for K17 must show.
pub fn program_ehci_msi(core_id: u32, bdf: u32) -> bool {
    let Some(dev) = ehci_at(bdf) else { return false };
    let on_intx = dev.index < 32 && EHCI_INTX.load(Ordering::Relaxed) & (1 << dev.index) != 0;
    if on_intx {
        let dest = usb_irq_dest_lapic(core_id);
        for gsi in ehci_intx_candidates(dev.irq_line) {
            crate::arch::x86_64::ioapic::set_dest(gsi, dest);
        }
        crate::kprintln!("ehci: legacy INTx candidates re-aimed at core {} (dest_apic={})", core_id, dest);
        return false;
    }
    let bdf = dev.bdf;
    let vector = crate::arch::x86_64::interrupts::EHCI_MSI_VECTOR;
    let dest = usb_irq_dest_lapic(core_id);
    // MSI first, MSI-X only as a fallback - see `msi_ordering`.
    let ok = program_msi(bdf, vector, dest) || program_msix(bdf, vector, dest);
    if !ok {
        if dev.index < 32 { EHCI_INTX.fetch_or(1 << dev.index, Ordering::Relaxed); }
        crate::kprintln!(
            "ehci: no MSI/MSI-X capability - controller uses legacy INTx (IOAPIC routing needed)"
        );
    }
    ok
}

/// One bit per EHCI (its index in the scan table) that `program_ehci_msi` found to have no MSI or MSI-X, so the
/// spawn-time re-aim knows that controller is on INTx and leaves it there. Written at boot, before any spawn.
/// Per device since 2026-12-14, when the boot path began setting up every EHCI rather than the first (backlog/fixed/129).
static EHCI_INTX: AtomicU32 = AtomicU32::new(0);

/// Route the EHCI's legacy INTx pin through the IOAPIC to the kernel's EHCI vector (§12), for
/// a controller with no MSI.
///
/// We have no ACPI `_PRT` parser, so the exact GSI the EHCI's INTx pin maps to is unknown: the
/// PCI interrupt-line register holds the legacy 8259 IRQ (usually 11), but an AMD FCH routes PCI
/// INTx to a *higher* GSI in the 16-23 range. Rather than gamble on one, we program a **candidate
/// set** - the legacy line plus the platform PCI-INTx range - all to the same EHCI vector,
/// level-triggered + active-low (PCI INTx), destination = the real BSP local-APIC id. Only the
/// EHCI uses INTx (AHCI polls, xHCI is MSI), so the spurious candidates never fire; the one that
/// matches the hardware delivers. Each is registered as a level route so dispatch masks - and the
/// driver unmasks - the whole set together. No-op if no EHCI. Call after `ioapic::init()`.
pub fn route_ehci_intx(bdf: u32) {
    let Some(dev_pci) = ehci_at(bdf) else { return };
    let vector = crate::arch::x86_64::interrupts::EHCI_MSI_VECTOR;
    // Deliver to the BSP (core 0) - a legacy PCI INTx pin routes through the IOAPIC only to the
    // BSP on this hardware (unlike an MSI, which can target any core). Verified on the T630: INTx
    // delivers to the BSP; routing it to an AP's LAPIC id silently dropped it.
    // (2026-10-09: this used to say the EHCI driver is pinned to core 0 to match. The supervisor
    // places it on core 3, so on a multi-core machine deliver() runs on core 0 and the wake to the
    // driver crosses cores - the case the MSI path's co-location exists to avoid. `backlog/fixed/80` K17.)
    let dest = crate::arch::x86_64::ioapic::bsp_lapic_id();
    let legacy = dev_pci.irq_line;

    // Legacy INTx only asserts the device's INTx# pin when PCI Command bit 10 (Interrupt
    // Disable) is CLEAR. If firmware left it set (common after MSI-style init elsewhere), even
    // a correct IOAPIC route delivers nothing. Clear it (and keep bus-master for the EHCI's DMA).
    {
        let bdf = dev_pci.bdf;
        let bus = ((bdf >> 8) & 0xFF) as u8;
        let dev = ((bdf >> 3) & 0x1F) as u8;
        let func = (bdf & 0x07) as u8;
        let cmd = config_read32(bus, dev, func, 0x04);
        // bit10 = Interrupt Disable (clear), bit2 = Bus Master (set), bit1 = Memory Space (set).
        let new = (cmd & !(1 << 10)) | (1 << 2) | (1 << 1);
        if new != cmd {
            config_write32(bus, dev, func, 0x04, new);
            crate::kprintln!("ehci: PCI command {:#06x} -> {:#06x} (INTx-disable cleared)",
                cmd & 0xFFFF, new & 0xFFFF);
        }
    }
    for gsi in ehci_intx_candidates(legacy) {
        crate::arch::x86_64::ioapic::set_redir(gsi, vector, dest, false);
        crate::arch::x86_64::ioapic::set_level_route(vector, gsi);
    }
    crate::kprintln!(
        "ehci: legacy INTx routed via IOAPIC candidates [{} ,16..=23] -> vector={:#x} dest_apic={}",
        legacy, vector, dest
    );
}

/// The GSIs an EHCI's INTx pin may arrive on: the legacy interrupt-line value (usually 11) plus the
/// AMD FCH PCI-INTx range, without the legacy line twice when it already falls in 16..=23. One list,
/// so the boot route and the spawn-time re-aim cannot disagree about which entries are the EHCI's.
fn ehci_intx_candidates(legacy: u8) -> impl Iterator<Item = u8> {
    let candidates: [u8; 9] = [legacy, 16, 17, 18, 19, 20, 21, 22, 23];
    (0..candidates.len()).filter_map(move |i| {
        let gsi = candidates[i];
        if candidates[..i].contains(&gsi) { None } else { Some(gsi) }
    })
}

/// The I/O port and the BDF of the first serial port on PCI (class 07h, subclass 00h, registers in I/O space), with its I/O
/// decoding switched on. For the kernel's own console on a machine without COM1, so it runs before anything
/// is logged and says nothing itself (`serial_report` in `mod.rs` does).
pub(super) fn serial_port() -> Option<(u16, u32)> {
    for bus in 0u8..=255 {
        for dev in 0u8..32 {
            for func in 0u8..8 {
                if config_read32(bus, dev, func, 0x00) & 0xFFFF == 0xFFFF {
                    if func == 0 { break; } // a device always has a function 0
                    continue;
                }
                if config_read32(bus, dev, func, 0x08) >> 16 != 0x0700 { continue; }
                let bar = config_read32(bus, dev, func, 0x10);
                let base = bar & 0xFFFC;
                if bar & 1 == 0 || base == 0 { continue; } // not in I/O space, or never given an address
                let cmd = config_read32(bus, dev, func, 0x04);
                if cmd & 1 == 0 {
                    // The upper half is the status register, whose bits are cleared by writing them: write 0s.
                    config_write32(bus, dev, func, 0x04, (cmd & 0xFFFF) | 1);
                }
                return Some((base as u16, (bus as u32) << 8 | (dev as u32) << 3 | func as u32));
            }
        }
    }
    None
}

/// Scan every bus/device/function and record each present function in the generic device table
/// (class code, all six BARs, IRQ line, vendor/device); log every USB host controller and NIC, then
/// cross-check the table against a fresh read by BDF. Called once on the BSP during boot.
pub fn init() {
    for bus in 0u16..256 {
        for dev in 0u8..32 {
            for func in 0u8..8 {
                let vendor = (config_read32(bus as u8, dev, func, 0x00) & 0xFFFF) as u16;
                if vendor == 0xFFFF {
                    continue; // no device/function present
                }
                let class_reg = config_read32(bus as u8, dev, func, 0x08);
                let class = (class_reg >> 24) as u8;
                let subclass = (class_reg >> 16) as u8;
                let progif = (class_reg >> 8) as u8;

                // RECORD IT, whatever it is, BEFORE any per-class branch below cares what it is.
                // This is the whole of step D1 on the scan side: the table is what the kernel knows,
                // and it knows nothing about what any of it MEANS. (The per-class statics that were
                // once a derived view of this table are gone; the branches below only log.)
                {
                    let device_id = ((config_read32(bus as u8, dev, func, 0x00) >> 16) & 0xFFFF) as u16;
                    // All six BARs (0x10..0x24). A 64-bit memory BAR (bits[2:1] = 10) consumes
                    // the NEXT slot as its high half, which is then left 0 rather than read as a
                    // BAR of its own - reading it as one would invent a window out of an address.
                    let mut bars = [0u64; 6];
                    let mut bi = 0usize;
                    while bi < 6 {
                        let off = 0x10u8 + (bi as u8) * 4;
                        let lo = config_read32(bus as u8, dev, func, off);
                        if lo & 0x1 != 0 { bi += 1; continue; }   // I/O-space BAR, not memory
                        if lo & 0x6 == 0x4 && bi + 1 < 6 {
                            let hi = config_read32(bus as u8, dev, func, off + 4);
                            bars[bi] = ((hi as u64) << 32) | ((lo & 0xFFFF_FFF0) as u64);
                            bi += 2;
                        } else {
                            bars[bi] = (lo & 0xFFFF_FFF0) as u64;
                            bi += 1;
                        }
                    }
                    record_device(
                        ((bus as u32) << 8) | ((dev as u32) << 3) | func as u32,
                        ((class as u32) << 16) | ((subclass as u32) << 8) | progif as u32,
                        bars,
                        (config_read32(bus as u8, dev, func, 0x3C) & 0xFF) as u8,
                        vendor,
                        device_id,
                    );
                }
                // Log EVERY USB host controller (subclass 0x03), of any kind, so
                // we can see the full USB topology - devices may live on a second
                // xHCI or an EHCI/OHCI the boot-port controller doesn't cover.
                if class == CLASS_SERIAL_BUS && subclass == SUBCLASS_USB {
                    // BAR0 (offset 0x10). 64-bit memory BAR if bits[2:1]=10.
                    let bar0 = config_read32(bus as u8, dev, func, 0x10);
                    let mmio_base = if bar0 & 0x6 == 0x4 {
                        let bar1 = config_read32(bus as u8, dev, func, 0x14);
                        ((bar1 as u64) << 32) | ((bar0 & 0xFFFF_FFF0) as u64)
                    } else {
                        (bar0 & 0xFFFF_FFF0) as u64
                    };
                    let irq = (config_read32(bus as u8, dev, func, 0x3C) & 0xFF) as u8;
                    let kind = match progif {
                        0x00 => "UHCI",
                        0x10 => "OHCI",
                        0x20 => "EHCI",
                        0x30 => "xHCI",
                        _ => "USB?",
                    };
                    crate::kprintln!(
                        "pci: {} at {:02x}:{:02x}.{} vendor={:#06x} MMIO={:#x} IRQ={}",
                        kind, bus, dev, func, vendor, mmio_base, irq
                    );
                }
                // Network controller (PCI class 0x02) - networking Phase 0 (docs/networking.md):
                // identify what NIC is present. Log EVERY one (recording is the generic table's job).
                if class == CLASS_NETWORK {
                    // The NIC's register space = its first MEMORY BAR. The e1000's is BAR0; the
                    // RTL8168's BAR0 is an I/O port and its MMIO lives in BAR2 - so SCAN the BARs for
                    // the first mapped memory BAR rather than assuming BAR0 (networking Phase 4).
                    let mut mmio_base = 0u64;
                    let mut off = 0x10u8;
                    while off <= 0x24 {
                        let bar = config_read32(bus as u8, dev, func, off);
                        let is_64 = bar & 0x6 == 0x4;
                        if bar & 0x1 == 0 && bar & 0xFFFF_FFF0 != 0 {
                            // a mapped 32- or 64-bit memory BAR
                            mmio_base = if is_64 {
                                let hi = config_read32(bus as u8, dev, func, off + 4);
                                ((hi as u64) << 32) | ((bar & 0xFFFF_FFF0) as u64)
                            } else {
                                (bar & 0xFFFF_FFF0) as u64
                            };
                            break;
                        }
                        off += if is_64 { 8 } else { 4 };
                    }
                    let irq    = (config_read32(bus as u8, dev, func, 0x3C) & 0xFF) as u8;
                    let vd     = config_read32(bus as u8, dev, func, 0x00);
                    let device = (vd >> 16) as u16;
                    crate::kprintln!(
                        "pci: NIC (network ctrl, subclass {:#04x}) at {:02x}:{:02x}.{} vendor={:#06x} device={:#06x} MMIO={:#x} IRQ={}",
                        subclass, bus, dev, func, vendor, device, mmio_base, irq
                    );
                }
            }
        }
    }
    // CROSS-CHECK: the generic table against a fresh read of config space by BDF (the check against
    // the per-class statics it replaced is gone with them - see the end of this function).
    //
    // Two independent views of one truth must agree. Printed once at boot, so the agreement is evidence in the log rather than an assumption in a
    // commit message - and the day they disagree, the log says which device and which fact.
    let n = DEVICE_COUNT.load(Ordering::Relaxed);
    crate::kprintln!("pci: device table - {} device(s) recorded (generic, no class knowledge)", n);

    // ONE LINE PER DEVICE, in the same shape `hw-enumerator` prints, so the two walks can be DIFFED
    // rather than compared by count.
    //
    // The count alone is what a hardware run actually gave: the Wyse reported 15 here against the
    // userspace walk's 14, which says a device is missing without saying WHICH - and "which" is the
    // whole question, because the answer decides whether the userspace walk needs to probe more slots,
    // more buses, or more functions. Retiring this scanner (the point of step D) is gated on the two
    // walks agreeing on real hardware, and an agreement that can only be checked by counting is not
    // one anybody can trust.
    // Each line also CROSS-CHECKS the derive-from-BDF path against the scan that produced the entry.
    //
    // `bar_and_irq_from_bdf` is what D3 switches to: the supervisor will name a device and the kernel
    // will read that device's registers rather than scan for it. Proving the two agree, on every
    // device of every machine, is what "record, cross-check, and only then switch over" asks for -
    // and it costs a few config reads per device, once, at boot.
    let mut derive_ok = true;
    for i in 0..n {
        if let Some(d) = device_at(i as usize) {
            let scan_bar = d.bar.iter().copied().find(|&b| b != 0).unwrap_or(0);
            let (derived_bar, derived_irq) = bar_and_irq_from_bdf(d.bdf);
            let agree = derived_bar == scan_bar && derived_irq == d.irq_line;
            if !agree { derive_ok = false; }
            crate::kprintln!("pci:   {:02x}:{:02x}.{} class {:#08x} bar {:#x} irq {}{}",
                             (d.bdf >> 8) & 0xFF, (d.bdf >> 3) & 0x1F, d.bdf & 0x7,
                             d.class_code, scan_bar, d.irq_line,
                             if agree { "" } else { " <- DERIVE-FROM-BDF DISAGREES" });
            if !agree {
                crate::kprintln!("pci:     scan says bar {:#x} irq {}, reading the BDF says bar {:#x} irq {}",
                                 scan_bar, d.irq_line, derived_bar, derived_irq);
            }
        }
    }
    crate::kprintln!("pci: derive-from-BDF vs scan: {}",
                     if derive_ok { "AGREES on every device" } else { "DISAGREES - see above" });
    // THE STATIC-VS-TABLE CROSS-CHECK IS GONE, because there are no statics left to check.
    //
    // It compared four per-class statics - xHCI, EHCI, AHCI, NIC - against the generic table that was
    // going to replace them, and printed AGREES on every machine on every boot for weeks. That is
    // what made deleting them a mechanical step rather than a leap: by the time each one went, its
    // replacement had already been proven equal to it on four machines, in the log, repeatedly.
    //
    // What remains above is the OTHER cross-check and it stays: the scan's recorded table against a
    // fresh read of config space by BDF. Those are still two independent views of one truth, and the
    // day they disagree the log says which device and which fact.
}
