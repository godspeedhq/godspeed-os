// SPDX-License-Identifier: GPL-2.0-only
#![no_std]
#![no_main]

mod arch;
mod capability;
mod clock;
mod elf_flags;
mod bootcon;
mod interrupt;
mod invariants;
mod ipc;
mod loader;
mod log;
mod memory;
mod smp;
mod syscall;
mod task;

use core::panic::PanicInfo;

// ---------------------------------------------------------------------------
// Capability enforcement tests - Milestone 4 (synchronous, pre-scheduler).
// ---------------------------------------------------------------------------

#[cfg(feature = "kernel-selftest")]
fn test_cap_enforcement() {
    use capability::{
        CapError, Rights, LOG_WRITE_RESOURCE,
        mint_cap, mark_dead_resource, revoke_resource, register_resource, ResourceId,
    };
    use capability::table::CapTable;

    kprintln!("cap-test: starting capability enforcement tests");

    let mut tbl = CapTable::empty();
    let cap = mint_cap(LOG_WRITE_RESOURCE, Rights::WRITE);
    let slot = tbl.insert(cap).expect("insert");

    match tbl.get(slot, Rights::WRITE) {
        Ok(c) => {
            assert_eq!(c.resource_id, LOG_WRITE_RESOURCE);
            kprintln!("cap-test: 2A pass - held cap validates OK");
        }
        Err(e) => panic!("cap-test: 2A FAIL - expected Ok, got {:?}", e),
    }

    let empty = CapTable::empty();
    match empty.get(0, Rights::WRITE) {
        Err(CapError::CapNotHeld) =>
            kprintln!("cap-test: 2B pass - no cap returns CapNotHeld"),
        other =>
            panic!("cap-test: 2B FAIL - expected CapNotHeld, got {:?}", other),
    }

    let read_only_cap = mint_cap(LOG_WRITE_RESOURCE, Rights::READ);
    let mut tbl2 = CapTable::empty();
    let slot2 = tbl2.insert(read_only_cap).expect("insert");
    match tbl2.get(slot2, Rights::WRITE) {
        Err(CapError::CapInsufficientRights) =>
            kprintln!("cap-test: 2C pass - wrong right returns CapInsufficientRights"),
        other =>
            panic!("cap-test: 2C FAIL - expected CapInsufficientRights, got {:?}", other),
    }

    let tmp_res = ResourceId(0xDEAD);
    register_resource(tmp_res);
    let tmp_cap = mint_cap(tmp_res, Rights::WRITE);
    let mut tbl3 = CapTable::empty();
    let slot3 = tbl3.insert(tmp_cap).expect("insert");
    assert!(tbl3.get(slot3, Rights::WRITE).is_ok(), "pre-bump should succeed");
    revoke_resource(tmp_res);
    match tbl3.get(slot3, Rights::WRITE) {
        Err(CapError::CapRevoked) =>
            kprintln!("cap-test: revoke pass - stale cap returns CapRevoked"),
        other =>
            panic!("cap-test: revoke FAIL - expected CapRevoked, got {:?}", other),
    }

    let dead_res = ResourceId(0xDEAF);
    register_resource(dead_res);
    let dead_cap = mint_cap(dead_res, Rights::SEND);
    let mut tbl4 = CapTable::empty();
    let slot4 = tbl4.insert(dead_cap).expect("insert");
    mark_dead_resource(dead_res);
    match tbl4.get(slot4, Rights::SEND) {
        Err(CapError::EndpointDead) =>
            kprintln!("cap-test: endpoint-dead pass - dead endpoint returns EndpointDead"),
        other =>
            panic!("cap-test: endpoint-dead FAIL - expected EndpointDead, got {:?}", other),
    }

    let grant_res = ResourceId(0xABCD);
    register_resource(grant_res);
    let grantable = mint_cap(grant_res, Rights::READ | Rights::GRANT);
    let mut sender = CapTable::empty();
    let s_slot = sender.insert(grantable).expect("insert");
    let transferred = sender.remove(s_slot).expect("remove");
    assert_eq!(sender.get(s_slot, Rights::READ), Err(CapError::CapNotHeld),
               "cap must be gone from sender after transfer");
    let mut receiver = CapTable::empty();
    let r_slot = receiver.insert(transferred).expect("insert into receiver");
    assert!(receiver.get(r_slot, Rights::READ).is_ok(),
            "cap must be valid in receiver after transfer");
    kprintln!("cap-test: grant pass - cap moved exactly once, sender empty");

    kprintln!("cap-test: all tests passed");
}

// ---------------------------------------------------------------------------
// IPC routing tests - Milestone 5 (synchronous, pre-scheduler).
// ---------------------------------------------------------------------------

#[cfg(feature = "kernel-selftest")]
fn test_ipc_routing() {
    use ipc::endpoint::EndpointId;
    use ipc::message::IpcError;
    use capability::generation::Generation;

    kprintln!("ipc-test: starting routing table tests");

    let ep = EndpointId(999);
    ipc::routing::register(ep, 0, Generation::INITIAL);

    let msg = ipc::Message::new(b"hello").expect("msg");
    match ipc::routing::enqueue(ep, &msg, Generation::INITIAL, None) {
        Ok(None) => kprintln!("ipc-test: enqueue ok - message queued"),
        other    => panic!("ipc-test: enqueue unexpected: {:?}", other),
    }

    let mut m = ipc::Message::empty();
    match ipc::routing::dequeue(ep, Generation::INITIAL, None, &mut m) {
        Ok(None) => {
            assert_eq!(m.payload_bytes(), b"hello", "payload mismatch");
            kprintln!("ipc-test: dequeue ok - received 'hello'");
        }
        other => panic!("ipc-test: dequeue unexpected: {:?}", other),
    }

    match ipc::routing::dequeue(ep, Generation::INITIAL, None, &mut m) {
        Err(IpcError::QueueEmpty) => kprintln!("ipc-test: queue-empty ok"),
        other => panic!("ipc-test: expected QueueEmpty, got: {:?}", other),
    }

    for i in 0u8..16 {
        let m = ipc::Message::new(&[i]).expect("fill");
        ipc::routing::enqueue(ep, &m, Generation::INITIAL, None).expect("fill enqueue");
    }
    let overflow = ipc::Message::new(b"overflow").expect("overflow");
    match ipc::routing::enqueue(ep, &overflow, Generation::INITIAL, None) {
        Err(IpcError::QueueFull) =>
            kprintln!("ipc-test: queue-full ok - QueueFull after 16 msgs"),
        other => panic!("ipc-test: expected QueueFull, got: {:?}", other),
    }

    let ep2 = EndpointId(998);
    ipc::routing::register(ep2, 0, Generation::INITIAL);
    ipc::routing::kill_endpoint(ep2);
    let m2 = ipc::Message::new(b"dead").expect("m2");
    match ipc::routing::enqueue(ep2, &m2, Generation::INITIAL, None) {
        Err(IpcError::EndpointDead) =>
            kprintln!("ipc-test: endpoint-dead ok - EndpointDead after kill"),
        other => panic!("ipc-test: expected EndpointDead, got: {:?}", other),
    }

    kprintln!("ipc-test: all routing tests passed");
}

/// Report the Phase 2a idle-tick configuration (`docs/power.md` §14), so the running machine states
/// which case it is instead of leaving it a hidden assumption (§26.7).
///
/// `#[inline(never)]` is load-bearing, not style. `kernel_main`'s stack frame is allocated **upfront**
/// and is already near the 512 KiB `BSP_BOOT_STACK` ceiling (the pre-scheduler tests pass 4 KiB
/// `Message`s by value - see the stack comment below). Inlining this log's format temporaries into
/// that frame pushed a later, deeper call (PCI enumeration) off the end of the stack and into a guard
/// page, producing a page-fault loop at boot (a flood of the pf-handler's raw 'P'). Keeping the log in
/// its own small frame costs nothing and keeps `kernel_main` off the ceiling.
#[inline(never)]
fn log_idle_tick_config() {
    kprintln!(
        "idle-tick: APs slow their idle timer = {} ({} mode; BSP keeps the normal period)",
        arch::imp::interrupts::idle_can_halt(),
        if arch::imp::boot::TSC_DEADLINE_MODE.load(core::sync::atomic::Ordering::Relaxed) {
            "tsc-deadline"
        } else {
            "periodic"
        }
    );
}

// ---------------------------------------------------------------------------
// Kernel entry point.
// ---------------------------------------------------------------------------

// 512 KiB BSP kernel stack - Limine's boot stack is one page (4 KiB), which
// overflows when pre-scheduler tests pass 4 KiB Message objects by value.
// The linker places this in .bss, so it costs nothing in the image.
static mut BSP_BOOT_STACK: [u8; 512 * 1024] = [0u8; 512 * 1024];

/// Which image, and which MACHINE - the first thing every boot log says about itself.
///
/// It used to be printed by `bootcon::init`, where it was the genuinely first line - but
/// `bootcon::init` only runs on a machine that HAS a framebuffer, so a headless boot printed no
/// identity at all. An identity line missing from exactly the logs read over a serial cable is the
/// wrong way round. So it lives here instead, and each boot path calls it once serial is up and the
/// framebuffer floor (if the machine has one) is already mirroring: `kernel_main` on x86, the two ARM
/// `*_boot_main`s, and the RISC-V S-mode entry - none of the last three reach `kernel_main`. FOUR call
/// sites because there are four boot paths - not because the line is conditional on anything.
///
/// The CPU line exists because an ARCH is not a MACHINE. Five boards run this system and two of them
/// report `x86_64`: an AMD GX-420GI and an Intel Gemini Lake, which have already diverged in ways that
/// mattered (the AMD box needs IOMMU passthrough for a firmware DMA quirk; the Intel one has a device
/// with no function 0). Having to ASK which machine produced a serial log is how a fact about one
/// board becomes a claim about the port - the exact mistake this project has made before.
fn banner() {
    // The art is decoration and the lines under it are evidence, so the art goes FIRST and nothing
    // below it changes. A bug report needs the version, the arch, the build sha and the CPU; those
    // stay exactly where they were and in the same order, because logs get grepped.
    //
    // NO SLOGAN HERE, deliberately. "Small enough to understand. Rigorous enough to trust." lives in
    // `about`, where a human typed a command asking what this system is. A boot log is read by
    // someone whose machine just did something unexpected, and a value claim printed unprompted into
    // that is the one line that would make it read as marketing. The art is a firmware convention
    // (OpenSBI and U-Boot both do it, and on the VisionFive ours prints directly beneath theirs);
    // a mission statement is not.
    //
    // Plain ASCII on purpose. The kernel's framebuffer floor (`bootcon`) draws printable ASCII and
    // DISCARDS escape sequences - no colour, no cursor positioning - so anything cleverer would
    // render as garbage on a machine with no serial port, which is exactly where a boot banner
    // matters most. 71 columns, chosen to fit an 80-column line with margin: the floor wraps rather
    // than scrolling sideways.
    // ONE SOURCE FOR THE ART. The shell's `help` shows the same banner, and a second copy of eight
    // lines of ASCII is a second copy that drifts - this session has already spent a day on numbers
    // that rotted because nobody re-took them. Both crates `include_str!` the same file.
    crate::kprintln!("{}", include_str!("../../assets/godspeed-banner.txt"));
    crate::kprintln!("GodspeedOS {} {} ({}) - kernel", env!("CARGO_PKG_VERSION"),
                     env!("GODSPEED_TARGET_ARCH"), env!("GODSPEED_GIT_SHA"));
    // Bounded, on the stack, no heap (§26.6.1). 64 covers the x86 brand string (48 bytes) with room
    // for the ARM form; anything longer is truncated rather than allowed to grow a buffer.
    let mut cpu = [0u8; 64];
    let n = arch::imp::cpu_identity(&mut cpu);
    match core::str::from_utf8(&cpu[..n]) {
        // A CPU that names itself in something other than ASCII is not a case worth code; say the
        // read produced nothing usable rather than printing mojibake or, worse, nothing at all.
        Ok(name) if !name.is_empty() => crate::kprintln!("cpu: {}", name),
        _ => crate::kprintln!("cpu: unidentified"),
    }
}

// These two attributes are `kernel_main`'s. A doc comment and `banner` were once inserted between
// them and it, so they applied to `banner` until 2026-10-10 (`backlog/fixed/80` K13). `kernel_main` is
// reached as a Rust path from x86's `_start` (`arch/x86_64/mod.rs`), so it built either way.
#[no_mangle]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "C" fn kernel_main(boot_info_ptr: *const arch::imp::BootInfo) -> ! {
    // Switch from Limine's tiny boot stack to our own 512 KiB stack before
    // any locals are allocated.  boot_info_ptr is in RDI (a register) so it
    // survives the RSP change.
    //
    // SAFETY: BSP_BOOT_STACK is a static 512 KiB buffer; top pointer is
    // 16-byte aligned.  boot_info_ptr remains valid - it points to data in
    // Limine's boot-time memory, not on the old stack.
    unsafe {
        let top = (core::ptr::addr_of_mut!(BSP_BOOT_STACK) as *mut u8).add(512 * 1024);
        let top_aligned = (top as usize & !15) as u64;
        arch::imp::switch_to_boot_stack(top_aligned);
    }

    // SAFETY: bootloader guarantees boot_info_ptr is valid and aligned.
    let boot_info = unsafe { &*boot_info_ptr };

    arch::imp::init(boot_info);

    banner();

    // Record the boot wall-clock time (RTC is raw port I/O - available immediately). `uptime`
    // reads it via InspectKernel query 12 and reports now − boot. Captured here, as early as
    // possible, so uptime measures from true boot rather than first query.
    arch::imp::rtc::capture_boot_time();

    memory::init(boot_info);

    // Size the per-core arenas (§26.6.1) to the cores Limine reported, now that the frame allocator
    // is up - before anything per-core (the supervisor spawn, the APs) can touch them. Every per-core
    // structure is a boot arena sized to the machine's real core count; there is no fixed ceiling.
    smp::percpu_init(boot_info);
    // Task-layer per-core arenas (scheduler contexts + the deferred kstack-free list), sized to the
    // same N. Kept here (not inside percpu_init) so smp/ does not up-call into task/.
    task::scheduler::init_arenas(smp::percpu::num_cores());
    // Per-AP GDT/TSS arenas (the BSP already runs on its static bootstrap). Sized to the same N; the
    // APs load these in ap_init, which runs after this point.
    arch::imp::boot::init_gdt_arenas(smp::percpu::num_cores());

    // Hardening: unmap a guard page below each kernel-stack slot so an overflow
    // faults loudly instead of corrupting the neighbouring stack. Done here - BSP
    // only, before APs and before any kstack is allocated, so no TLB shootdown is
    // needed and the first stack handed out (the supervisor's) already carries its guard. (Safe fn - boot-ordering
    // contract, not UB; the page-unmap unsafe lives in the arch layer.)
    task::install_kstack_guards();

    // The kernel's PCI scan (§12): records the controllers it finds (xHCI, EHCI, AHCI, NIC, ...)
    // so a driver's spawn request can name a device CLASS and be granted that device's window.
    arch::imp::pci::init();

    // EHCI INTx routing needs the IOAPIC mapped; map it now (CPU MMIO, AP-independent).
    arch::imp::ioapic::init();

    // EHCI interrupt path (§12): program it HERE - before the firmware USB handoff + IOMMU
    // below - which is where it worked in the E2 build; deferring it past the handoff stopped
    // the legacy INTx from delivering on the T630. The EHCI routes to the BSP (available now,
    // pre-smp::init). An MSI is re-aimed at the driver's own core when the driver is spawned
    // (`task::spawn_from_image`, backlog/fixed/80 K27); here it can only reach the BSP. Interrupters stay
    // off until each userspace driver enables them, so nothing fires yet.
    //
    // EVERY EHCI on the bus, alike: which one a driver drives is the supervisor's to name at its spawn, and
    // that spawn re-aims the named one (backlog/fixed/129). Setting up only the first was a choice made here.
    for d in (0..arch::imp::pci::MAX_DEVICES).filter_map(arch::imp::pci::device_at).filter(|d| d.class_code == 0x0C_03_20) {
        if !arch::imp::pci::program_ehci_msi(0, d.bdf) {
            arch::imp::pci::route_ehci_intx(d.bdf);
        }
    }

    // Take a USB controller from the firmware (BIOS→OS handoff) before the IOMMU
    // confines it - otherwise the firmware SMM keeps running its DMA out of
    // firmware memory, which faults under confinement and breaks the keyboard.
    //
    // Handoff is only needed for a controller we confine (otherwise firmware SMM
    // keeps running its DMA out of firmware memory, which faults under
    // confinement). It is gated on the same master switch as confinement,
    // `task::CONFINE_USB_DRIVERS`, which is ON (xHCI handed off + confined, xHCI only).
    // With it off, NO handoff runs and firmware keeps co-owning both controllers
    // exactly as before the H1 branch.
    if task::CONFINE_USB_DRIVERS {
        arch::imp::pci::xhci_bios_handoff();
    }
    // Report whether the EHCI controller supports a PCI Function-Level Reset - the
    // candidate for scrubbing its stale firmware-era internal state (which HCRESET
    // doesn't clear) so it can run firmware-independent. Detection only.
    arch::imp::pci::ehci_flr_probe();

    // H1 Phase 0: probe ACPI for an AMD-Vi IOMMU (IVRS). Detection only - reports
    // whether this machine can confine DMA-capable drivers to their granted
    // arena (the prerequisite for dropping xhci/ehci from the TCB).
    arch::imp::iommu::detect(boot_info.rsdp_addr, boot_info.hhdm_offset);
    // H1 Phase 1a: if an IOMMU was found, map its MMIO and read capabilities.
    arch::imp::iommu::bringup(boot_info.hhdm_offset);

    arch::imp::init_timer();
    arch::imp::com2_init();
    // COM1 RX is polled from the core-0 timer ISR (uart_rx_poll every 10 ms).
    // IRQ-driven reception was abandoned because the kernel masks all PIC IRQs
    // globally (APIC-only kernel): on real hardware unmasking PIC IRQ 4 without
    // proper PIC EOI in the handler jams the PIC ISR and locks up the interrupt
    // controller before boot. (The RX-enable function that did it was deleted
    // 2026-10-10, `backlog/fixed/80` K20.)

    capability::init();
    ipc::init();

    // Synchronous correctness tests (§22 Tests 2 and 3), BEHIND A FEATURE.
    //
    // These ran unconditionally, in every shipping kernel, and did three things a test in ring 0
    // must never do:
    //
    //   - they can HALT THE MACHINE. Every branch is `panic!("cap-test: 2A FAIL ...")`, so a test
    //     assertion takes down a production boot - the kernel panicking over its own scaffolding.
    //   - they PERMANENTLY POLLUTE LIVE KERNEL STATE. `ResourceId(0xDEAD/0xDEAF/0xABCD)` go into the
    //     real resource table and `EndpointId(999)`/`(998)` into the real routing table, with 999
    //     left holding 16 queued messages forever. `NEXT_ENDPOINT_ID` starts at 100 and climbs, so a
    //     long-lived system that allocates that far collides with a stale boot-test registration -
    //     the reused-id hazard the scheduler has code to prevent.
    //   - they have ALREADY COST A BUG: the `#[inline(never)]` on `log_idle_tick_config` is
    //     load-bearing because these tests pass 4 KiB `Message`s by value in `kernel_main`'s frame,
    //     against a 512 KiB boot stack, and the overflow was a page-fault loop at boot.
    //
    // §4.4 forbids developer tooling in the kernel by name. They stay available - `osdev test
    // identity` still needs them - but a shipping boot no longer runs them.
    #[cfg(feature = "kernel-selftest")]
    {
        test_cap_enforcement();
        test_ipc_routing();
    }

    // ELF-loader fuzz mode (§22 Fuzz F3): run 77 malformed-ELF inputs and halt.
    // Never reaches the normal boot path when this feature is enabled.
    #[cfg(feature = "test-bad-elf")]
    loader::run_elf_fuzz();

    // ELF-loader brutal fuzz (§22 Fuzz BF3): 263 inputs (13 specific + 200 random
    // single-byte + 50 multi-byte mutations). Never reaches normal boot.
    #[cfg(feature = "test-bad-elf-brutal")]
    loader::run_elf_fuzz_brutal();

    // Normal boot: spawn the supervisor (Path C / Phase 5 - no init), bring up APs, enter the
    // per-core scheduler (never returns).
    #[cfg(not(any(feature = "test-bad-elf", feature = "test-bad-elf-brutal")))]
    {
        task::spawn_supervisor();
        smp::init(boot_info);

        // Hardening H4b: Limine maps the HHDM W+X (RWX direct map of all RAM - a
        // kernel-wide W^X bypass). Force it NO_EXEC now that all APs are up: Limine's
        // AP long-mode bring-up runs through the executable direct map, so this must
        // come AFTER smp::init. From here nothing executes from the HHDM (the kernel
        // runs from its own .text), so the direct map is data-only for the rest of
        // runtime. audit_wx then confirms the HHDM reads NX=1.
        // Safe fn - boot-ordering contract (must follow smp::init), not UB; the
        // CR3/PTE unsafe lives in the arch layer.
        arch::imp::page_tables::harden_hhdm_nx();
        arch::imp::boot::audit_wx();

        smp::core::report_cores_ready();
        kprintln!(
            "idle: cores may halt = {} (cool when idle if true)",
            arch::imp::interrupts::idle_can_halt()
        );
        log_idle_tick_config();

        // The xHCI's MSI used to be programmed HERE, with the kernel's own `XHCI_MSI_VECTOR`
        // constant. It is not any more: the driver names its device by PCI class code and asks for
        // an interrupt, so the kernel allocates a pool vector and programs it AT SPAWN
        // (`task::pci_msi_vector`, step D1b) - which happens after this point, and overwrote
        // whatever was set here.
        //
        // The write is deleted rather than left as a harmless duplicate, because it is not
        // harmless: a dead write to a device register that a later write always replaces would
        // keep working if the pool path were ever removed, hiding the regression instead of
        // failing loudly (invariant 12). One writer, at the point the vector is decided.
        //
        // The EHCI is still on the named path (it names `HwClass::Ehci`) and is programmed earlier,
        // before the firmware handoff, routed to the BSP; see above.

        task::scheduler::run(0)
    }
}

#[no_mangle]
pub extern "C" fn ap_main(core_id: u32) -> ! {
    arch::imp::ap_init(core_id);
    smp::core::mark_ready(core_id);
    task::scheduler::run(core_id)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    // TAKE THE SCREEN BACK FIRST, before printing anything.
    //
    // If the `console` service was rendering, the framebuffer belongs to it and every kernel write to
    // the display is a no-op (`bootcon::release`). That service is about to be halted along with every
    // other core, so it will never draw the reason - and on a machine whose only output is a display,
    // the panic would be invisible: a frozen screen with no explanation, which is the exact silent
    // failure invariant 12 exists to forbid.
    //
    // This must come BEFORE the `kprintln` below, because that is the line it exists to make visible.
    //
    // It is also the whole justification for `bootcon` living in the kernel at all (CLAUDE.md 11.4
    // amendment): a panic cannot ask a service to report it. The mechanism was written and documented
    // and then simply never called here - the guarantee was in the constitution and absent from the
    // code, and the first real panic on hardware showed a black screen and said nothing.
    bootcon::reclaim_for_panic();
    // And never wait for the log ring: a panic on a core whose interrupted code held it, or with another
    // core halted holding it, would spin here and say nothing (backlog/90 D28).
    log::enter_panic();
    // STOP QUEUEING SERIAL OUTPUT. Runtime log lines are handed to a ring and put on the wire by
    // whichever core finds it free - which is what keeps four cores from shredding each other's lines
    // without any of them waiting. A panic halts every core, so a queued line may never be drained by
    // anyone: the last thing the machine says would be the thing that never arrives. From here writes
    // go straight to the UART. They can interleave; that is a fair price for output that exists.
    //
    // Asked of EVERY arch. This was two calls to the same function under two `#[cfg]`s - one for
    // aarch64-with-pi4, one for arm - so a fifth port would have panicked into a buffer nobody
    // drains, silently. An arch whose serial path does not queue answers with an empty body, which
    // is a statement rather than an omission.
    crate::arch::imp::serial_enter_panic_mode();
    kprintln!("KERNEL PANIC: {}", info);
    // FLUSH THE CONSOLE RING BEFORE HALTING. Console writes are queued and drained by the timer tick
    // (arm32), and after this function no tick will ever run again - so without an explicit flush the
    // panic message, the single most important output the kernel ever produces, would sit in a buffer
    // and never reach the wire. Blocking is correct here and nowhere else: there is nothing left to
    // starve.
    arch::imp::tx_ring_flush_blocking();
    arch::imp::halt_all_cores();
}
