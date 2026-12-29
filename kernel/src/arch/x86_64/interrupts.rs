// SPDX-License-Identifier: GPL-2.0-only
//! IDT entries and IRQ dispatch stubs - §12.
//!
//! The kernel IDT has two classes of entries:
//!   - CPU exceptions (vectors 0-31): handled entirely in kernel.
//!   - Hardware IRQs (vectors 32+): dispatched to `interrupt::route` which
//!     forwards them to the registered driver service via IPC.
//!
//! SAFETY boundary: raw interrupt frames are manipulated here and in `boot.rs`'s exception stubs
//! (`exception_halt`, `exc_stub_*`, `gpf_stub`, `pf_stub`, the IPI stubs), and nowhere else.

/// CPU exception frame pushed by the processor on entry to an ISR.
#[repr(C)]
pub struct ExceptionFrame {
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

// ---------------------------------------------------------------------------
// Timer ISR (vector 32) - §9.1 preemption quantum.
// ---------------------------------------------------------------------------

/// Naked ISR stub for the APIC timer (vector 32).
///
/// Saves all caller-saved registers, calls `timer_tick_from_irq`, restores,
/// then returns from interrupt.  The scheduler's `switch_context` may change
/// RSP inside `timer_tick_from_irq`; that is intentional - see §9.1.
///
/// GS invariant (§8.2): ring-0 code always runs with GS.base = kernel ptr. An
/// interrupt from ring-3 must `swapgs` before any `gs:`-relative access and undo it
/// before `iretq`; interrupts from ring-0 need no swap. (Both GS MSRs hold the same
/// per-core pointer - `syscall_entry::init_per_core_syscall` - so ring-3's GS.base is
/// that pointer, not 0; the swap keeps parity rather than changing the value.)
///
/// After a context switch inside `timer_tick_from_irq`, the interrupt frame
/// at RSP belongs to the newly scheduled task; its CS tells us whether to
/// swapgs before that task resumes.
#[no_mangle]
#[unsafe(naked)]
pub unsafe extern "C" fn timer_isr_stub() {
    // SAFETY: raw interrupt entry; all register saves are explicit.
    // CPU-pushed interrupt frame: [rsp]=RIP, [rsp+8]=CS, [rsp+16]=RFLAGS
    // (+RSP, SS if from ring-3).  CS low 2 bits = CPL.
    core::arch::naked_asm!(
        "cld", // DF=0 for the Rust it calls (the ABI); entry does not clear it, iretq restores the user's (backlog/fixed/134)
        // If CPL == 0 the interrupt came from ring-0; GS already holds kernel ptr.
        "test byte ptr [rsp + 8], 3",
        "jz 1f",
        "swapgs",           // ring-3 → ring-0: load kernel ptr into GS.base
        "1:",
        "push rax",
        "push rcx",
        "push rdx",
        "push rdi",
        "push rsi",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        // Pass interrupted RIP ([RSP+72]), CS ([RSP+80]), and user RSP ([RSP+96])
        // as arguments to timer_tick_from_irq(rdi=rip, rsi=cs, rdx=user_rsp).
        // The hardware interrupt frame (from ring-3) lays out as:
        //   [RSP+72]=RIP  [RSP+80]=CS  [RSP+88]=RFLAGS  [RSP+96]=RSP  [RSP+104]=SS
        // The saved values of rdi, rsi, rdx are on the stack at [RSP+24],[RSP+32],
        // [RSP+16]; they are restored after the call, so overwriting them here is safe.
        // 9 pushes × 8 bytes = 72 bytes between current RSP and the interrupt frame.
        "mov rdi, [rsp + 72]",
        "mov rsi, [rsp + 80]",
        "mov rdx, [rsp + 96]",
        "call timer_tick_from_irq",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rsi",
        "pop rdi",
        "pop rdx",
        "pop rcx",
        "pop rax",
        // RSP is back at the interrupt frame (possibly the new task's after a switch).
        "test byte ptr [rsp + 8], 3",
        "jz 2f",
        "swapgs",           // returning to ring-3: restore user GS (0)
        "2:",
        "iretq",
    )
}

// ---------------------------------------------------------------------------
// UART RX ISR (vector 36 = PIC offset 32 + IRQ 4) - COM1 console input.
// ---------------------------------------------------------------------------

/// Naked ISR stub for COM1 UART RX (IRQ 4, vector 36).
///
/// Structure mirrors `timer_isr_stub`: conditional swapgs, save caller-saved
/// registers, call handler, restore, conditional swapgs, iretq.
/// No context switch occurs here - we just drain the FIFO, push to the ring
/// buffer, and optionally wake a blocked ConsoleRead syscall.
#[no_mangle]
#[unsafe(naked)]
pub unsafe extern "C" fn uart_rx_isr_stub() {
    // SAFETY: raw interrupt entry; all register saves are explicit.
    core::arch::naked_asm!(
        "cld", // DF=0 for the Rust it calls (the ABI); entry does not clear it, iretq restores the user's (backlog/fixed/134)
        "test byte ptr [rsp + 8], 3",
        "jz 1f",
        "swapgs",
        "1:",
        "push rax",
        "push rcx",
        "push rdx",
        "push rdi",
        "push rsi",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "call uart_rx_irq_handler",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rsi",
        "pop rdi",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "test byte ptr [rsp + 8], 3",
        "jz 2f",
        "swapgs",
        "2:",
        "iretq",
    )
}

/// COM1 UART RX IRQ handler - drains FIFO, wakes blocked ConsoleRead task.
///
/// # Safety
/// Called from raw interrupt context (IF=0).
#[no_mangle]
unsafe extern "C" fn uart_rx_irq_handler() {
    use core::sync::atomic::Ordering;
    // SAFETY: called from ISR with IF=0; uart_rx_drain_fifo reads COM1 FIFO.
    unsafe { crate::arch::x86_64::uart_rx_drain_fifo(); }

    // Wake any task blocked on ConsoleRead.
    let waiter = crate::arch::x86_64::CONSOLE_READ_WAITER.load(Ordering::Acquire);
    if waiter != u32::MAX {
        crate::task::scheduler::wake_by_slot(waiter as usize, 0);
    }

    // EOI to local APIC.
    send_eoi();
}

// ---------------------------------------------------------------------------
// xHCI MSI ISR (vector = irq 0x28) - USB host-controller interrupt (§12).
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// THE MSI VECTOR POOL (step D1b)
//
// `XHCI_MSI_VECTOR` and `EHCI_MSI_VECTOR` below are vectors the kernel was TAUGHT: one constant per
// device class it knows, each with its own stub. A driver for a device nobody taught it about could
// therefore get MMIO, DMA and its BDF from the generic device table - and no interrupt, because
// there was no vector to give it. That is the last thing forcing a kernel rebuild to port an
// interrupt-driven driver.
//
// The pool is eight anonymous vectors with identical stubs, handed out to devices as they are
// spawned. Nothing here knows what any of them is FOR: a vector is allocated to a device, written
// into that device's MSI message-data register, and delivered to whichever endpoint registered the
// route (§12.2) - exactly what the two named vectors do, minus the name.
//
// EIGHT, and bounded on purpose (§26.6): every board here presents fewer interrupt-driven devices
// than that (the Wyse, the busiest, has three), and exhaustion is reported rather than silently
// leaving a driver without interrupts.
//
// The range is clear of everything the IDT already installs: 0-31 CPU exceptions, 32 timer, 33 the
// FireIrq test vector, 36 COM1, 0x28/0x29 the two named MSIs, 0x2C the keyboard controller, 0xF0-0xF2 IPIs, 0xFF.
pub const MSI_POOL_BASE: u8 = 0x30;
pub const MSI_POOL_LEN:  usize = 8;

/// Generate one pool vector: a naked stub that saves the caller-saved registers, calls its handler,
/// restores and `iretq`s - byte-for-byte the shape `xhci_msi_isr_stub` uses, which is the one that
/// has run on four machines.
///
/// `sym` rather than a literal symbol name in the asm: the existing stubs call
/// `"call xhci_msi_handler"` and rely on `#[no_mangle]` to make that resolve, which works but ties
/// correctness to a name that nothing checks. `sym` makes the linker prove it.
macro_rules! msi_pool_vector {
    ($stub:ident, $handler:ident, $vec:expr) => {
        /// # Safety
        /// Called from raw interrupt context (IF=0).
        unsafe extern "C" fn $handler() {
            // SAFETY: called from the IDT stub with IF=0. `deliver` routes to the registered
            // endpoint and EOIs; with no route registered it discards and still EOIs.
            unsafe { dispatch_irq($vec); }
        }

        #[unsafe(naked)]
        pub unsafe extern "C" fn $stub() {
            // SAFETY: raw interrupt entry; all register saves are explicit.
            core::arch::naked_asm!(
                "cld", // DF=0 for the Rust it calls (the ABI); entry does not clear it, iretq restores the user's (backlog/fixed/134)
                "test byte ptr [rsp + 8], 3",
                "jz 1f",
                "swapgs",
                "1:",
                "push rax",
                "push rcx",
                "push rdx",
                "push rdi",
                "push rsi",
                "push r8",
                "push r9",
                "push r10",
                "push r11",
                "call {handler}",
                "pop r11",
                "pop r10",
                "pop r9",
                "pop r8",
                "pop rsi",
                "pop rdi",
                "pop rdx",
                "pop rcx",
                "pop rax",
                "test byte ptr [rsp + 8], 3",
                "jz 2f",
                "swapgs",
                "2:",
                "iretq",
                handler = sym $handler,
            )
        }
    };
}

msi_pool_vector!(msi_pool_isr_0, msi_pool_handler_0, MSI_POOL_BASE);
msi_pool_vector!(msi_pool_isr_1, msi_pool_handler_1, MSI_POOL_BASE + 1);
msi_pool_vector!(msi_pool_isr_2, msi_pool_handler_2, MSI_POOL_BASE + 2);
msi_pool_vector!(msi_pool_isr_3, msi_pool_handler_3, MSI_POOL_BASE + 3);
msi_pool_vector!(msi_pool_isr_4, msi_pool_handler_4, MSI_POOL_BASE + 4);
msi_pool_vector!(msi_pool_isr_5, msi_pool_handler_5, MSI_POOL_BASE + 5);
msi_pool_vector!(msi_pool_isr_6, msi_pool_handler_6, MSI_POOL_BASE + 6);
msi_pool_vector!(msi_pool_isr_7, msi_pool_handler_7, MSI_POOL_BASE + 7);

/// Entry-point address of pool stub `i`, for the IDT install in `boot.rs`.
pub fn msi_pool_stub(i: usize) -> u64 {
    (match i {
        0 => msi_pool_isr_0 as *const (),
        1 => msi_pool_isr_1 as *const (),
        2 => msi_pool_isr_2 as *const (),
        3 => msi_pool_isr_3 as *const (),
        4 => msi_pool_isr_4 as *const (),
        5 => msi_pool_isr_5 as *const (),
        6 => msi_pool_isr_6 as *const (),
        _ => msi_pool_isr_7 as *const (),
    }) as u64
}

pub use crate::task::scheduler::Armed;
/// This arch has no sub-tick one-shot wired up, so every request falls through to the tick path -
/// which is what every port but arm32 did anyway, previously by not being compiled at all.
/// `Full` is the ANSWER, not a stub: it says "no capacity", which is a state arm32 also reports.
pub fn hires_arm(_slot: u32, _us: u32) -> Armed { Armed::Full }
pub fn hires_release(_slot: u32) {}
/// Nothing is ever armed here, so nothing is pending.
pub fn hires_pending(_slot: u32) -> bool { false }

/// IDT vector AND `IRQ_TABLE` index for the xHCI controller's MSI. MSI lets us pick the
/// vector freely (it is written into the device's message-data register), so vector and
/// the route's pseudo-irq are the same number - no PCI interrupt-line / IOAPIC GSI mapping.
/// Chosen clear of the timer (32), COM1 (36), and the IPIs (0xF0-0xF2).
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
pub const SOC_NIC_VECTORS: &[u8] = &[];
/// The keyboard controller's one vector, for its two lines (`device_port::route`).
pub const KEYBOARD_VECTORS: &[u8] = &[KEYBOARD_VECTOR];
pub const KEYBOARD_VECTOR: u8 = 0x2C;

/// Naked ISR stub for the xHCI MSI. Mirrors `uart_rx_isr_stub`: save caller-saved regs,
/// call the handler, restore, iretq. No context switch - the handler just routes the IRQ
/// to the driver as an IPC and EOIs the APIC.
#[no_mangle]
#[unsafe(naked)]
pub unsafe extern "C" fn xhci_msi_isr_stub() {
    // SAFETY: raw interrupt entry; all register saves are explicit.
    core::arch::naked_asm!(
        "cld", // DF=0 for the Rust it calls (the ABI); entry does not clear it, iretq restores the user's (backlog/fixed/134)
        "test byte ptr [rsp + 8], 3",
        "jz 1f",
        "swapgs",
        "1:",
        "push rax",
        "push rcx",
        "push rdx",
        "push rdi",
        "push rsi",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "call xhci_msi_handler",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rsi",
        "pop rdi",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "test byte ptr [rsp + 8], 3",
        "jz 2f",
        "swapgs",
        "2:",
        "iretq",
    )
}

/// xHCI MSI handler - routes the interrupt to the registered driver endpoint (§12.2) and
/// EOIs the local APIC (`route::deliver` does the EOI). If no driver has registered the
/// route yet (e.g. before the xHCI driver spawns), `deliver` discards it and still EOIs.
///
/// # Safety
/// Called from raw interrupt context (IF=0).
#[no_mangle]
unsafe extern "C" fn xhci_msi_handler() {
    // SAFETY: called from the IDT stub with IF=0.
    unsafe { dispatch_irq(XHCI_MSI_VECTOR); }
}

/// IDT vector / route pseudo-irq for the EHCI controller's MSI (§12). Used only if the EHCI
/// exposes MSI/MSI-X; a legacy-INTx EHCI routes through the IOAPIC instead (different path).
pub const EHCI_MSI_VECTOR: u8 = 0x29;

/// Naked ISR stub for the EHCI MSI. Identical shape to `xhci_msi_isr_stub`.
#[no_mangle]
#[unsafe(naked)]
pub unsafe extern "C" fn ehci_msi_isr_stub() {
    // SAFETY: raw interrupt entry; all register saves are explicit.
    core::arch::naked_asm!(
        "cld", // DF=0 for the Rust it calls (the ABI); entry does not clear it, iretq restores the user's (backlog/fixed/134)
        "test byte ptr [rsp + 8], 3",
        "jz 1f",
        "swapgs",
        "1:",
        "push rax", "push rcx", "push rdx", "push rdi", "push rsi",
        "push r8", "push r9", "push r10", "push r11",
        "call ehci_msi_handler",
        "pop r11", "pop r10", "pop r9", "pop r8",
        "pop rsi", "pop rdi", "pop rdx", "pop rcx", "pop rax",
        "test byte ptr [rsp + 8], 3",
        "jz 2f",
        "swapgs",
        "2:",
        "iretq",
    )
}

/// EHCI MSI handler - routes to the registered driver endpoint (§12.2) and EOIs.
///
/// # Safety
/// Called from raw interrupt context (IF=0).
#[no_mangle]
unsafe extern "C" fn ehci_msi_handler() {
    // SAFETY: called from the IDT stub with IF=0.
    unsafe { dispatch_irq(EHCI_MSI_VECTOR); }
}

/// Naked ISR stub for the keyboard controller's two lines. Identical shape to `xhci_msi_isr_stub`.
#[no_mangle]
#[unsafe(naked)]
pub unsafe extern "C" fn keyboard_isr_stub() {
    // SAFETY: raw interrupt entry; all register saves are explicit.
    core::arch::naked_asm!(
        "cld", // DF=0 for the Rust it calls (the ABI); entry does not clear it, iretq restores the user's (backlog/fixed/134)
        "test byte ptr [rsp + 8], 3",
        "jz 1f",
        "swapgs",
        "1:",
        "push rax", "push rcx", "push rdx", "push rdi", "push rsi",
        "push r8", "push r9", "push r10", "push r11",
        "call keyboard_irq_handler",
        "pop r11", "pop r10", "pop r9", "pop r8",
        "pop rsi", "pop rdi", "pop rdx", "pop rcx", "pop rax",
        "test byte ptr [rsp + 8], 3",
        "jz 2f",
        "swapgs",
        "2:",
        "iretq",
    )
}

/// Routes the keyboard controller's interrupt to the registered driver endpoint (§12.2) and EOIs. It reads nothing from
/// the controller: which line it was, and what was pressed, are the driver's.
///
/// # Safety
/// Called from raw interrupt context (IF=0).
#[no_mangle]
unsafe extern "C" fn keyboard_irq_handler() {
    // SAFETY: called from the IDT stub with IF=0.
    unsafe { dispatch_irq(KEYBOARD_VECTOR); }
}

// ---------------------------------------------------------------------------
// Dispatch helpers.
// ---------------------------------------------------------------------------

/// Dispatch a hardware IRQ to the userspace driver registered for it (§12.2).
///
/// # Safety
/// Called from raw interrupt context with interrupts disabled.
pub unsafe fn dispatch_irq(irq: u8) {
    // SAFETY: called only from the IDT stub with IF=0.
    crate::interrupt::route::deliver(irq);
}

/// Enable hardware interrupts on the current core.
#[inline]
pub fn enable_interrupts() {
    // SAFETY: STI is always safe to execute in ring-0; caller controls timing.
    unsafe { core::arch::asm!("sti", options(nostack)) }
}

/// Disable hardware interrupts on the current core.
#[inline]
pub fn disable_interrupts() {
    // NOT `nomem`, on purpose: masking interrupts is what protects the memory a critical section touches,
    // so the compiler must not move those accesses across it (backlog/90 D28). It has no memory effect
    // of its own; the option would have told the compiler more than that.
    // SAFETY: CLI is always safe to execute in ring-0.
    unsafe { core::arch::asm!("cli", options(nostack)) }
}

/// Disable interrupts on the local core and return whether they were previously enabled - the portable
/// IRQ-save half of a critical section (the arch seam: x86 reads RFLAGS.IF; RISC-V would read+clear
/// sstatus.SIE, AArch64 DAIF.I). The returned bool is an opaque "were they on" token for `local_irq_restore`.
#[inline(always)]
pub fn local_irq_save() -> bool {
    let rflags: u64;
    // SAFETY: reading RFLAGS + CLI are local-core operations with no memory effects. The CLI is still a
    // compiler barrier (no `nomem`): see `disable_interrupts`.
    unsafe {
        core::arch::asm!("pushfq; pop {}", out(reg) rflags, options(nostack));
        core::arch::asm!("cli", options(nostack));
    }
    (rflags & (1 << 9)) != 0
}

/// Restore interrupts to the state a matching `local_irq_save` captured: re-enable iff they were on.
/// Nests correctly - an inner save observes IF=0, so only the outermost restore re-enables.
#[inline(always)]
pub fn local_irq_restore(was_enabled: bool) {
    if was_enabled {
        enable_interrupts();
    }
}

/// True when idle cores may safely `hlt` - set by each core at boot (see `init_local_apic`). Halting is
/// safe only if a halted core is GUARANTEED to wake, i.e. the APIC will not be power-gated: either the
/// package C-state limit was applied (Intel; or AMD, which has no such gate), OR ARAT
/// (CPUID.06H:EAX[2], "Always Running APIC Timer") keeps the periodic LAPIC timer ticking through
/// C-states - and that only helps in periodic mode, not TSC-Deadline. On the Wyse 5070 (Goldmont+) the
/// C-state MSR is BIOS-locked (limit can't be applied) and it runs TSC-Deadline, so neither holds and we
/// keep the sti-only spin - halting there let the firmware power-gate the APIC and drop the wake,
/// freezing the core silently under load.
static IDLE_CAN_HALT: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Record whether idle cores may halt. Called by every core from `init_local_apic` into one global
/// flag. See `IDLE_CAN_HALT`.
pub fn set_idle_can_halt(v: bool) {
    IDLE_CAN_HALT.store(v, core::sync::atomic::Ordering::Relaxed);
}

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
pub fn idle_mask_before_halt() -> bool { idle_can_halt() }

/// Whether idle cores halt (true) or spin (false). See `IDLE_CAN_HALT`.
pub fn idle_can_halt() -> bool {
    IDLE_CAN_HALT.load(core::sync::atomic::Ordering::Relaxed)
}

/// Enable interrupts and wait for one, in the idle loop. Two behaviours, chosen by `IDLE_CAN_HALT`:
/// `sti; hlt` where a halted core is guaranteed to wake, and `sti` alone (a busy spin with no C-state
/// hint) where it is not - on Goldmont+ (Apollo Lake / Gemini Lake) both `hlt` and `pause` let firmware
/// C-state promotion power-gate the local APIC, silencing timer ticks and cross-core IPIs. The outer
/// scheduler loop re-reads task state each iteration, so wakeups from other cores are not missed.
#[inline]
pub fn wait_for_interrupt() {
    if IDLE_CAN_HALT.load(core::sync::atomic::Ordering::Relaxed) {
        // ARAT present: halting is safe - the LAPIC timer survives the C-state,
        // so the next tick/IPI/IRQ wakes the core. Draws near-zero power, so an
        // idle core runs cool instead of spinning. `sti; hlt` is atomic w.r.t.
        // interrupt delivery (an interrupt cannot fire in the 1-instruction
        // window after STI), so there is no lost-wakeup race.
        // SAFETY: STI then HLT in ring-0; HLT wakes on any interrupt.
        unsafe { core::arch::asm!("sti; hlt", options(nostack)) }
    } else {
        // No ARAT: HLT/PAUSE let firmware power-gate the LAPIC, dropping timer
        // ticks and IPIs (observed on Goldmont+). Spin with STI only - keeps the
        // core hot but the scheduler correct.
        // SAFETY: STI is always safe in ring-0; no other instructions follow.
        unsafe { core::arch::asm!("sti", options(nostack)) }
    }
}

/// Signal End-Of-Interrupt to the local APIC so the interrupt line is re-armed.
///
/// Must be called at the end of every hardware IRQ handler (timer, device IRQs,
/// IPIs). Calling it while interrupts are enabled is safe - it only writes
/// the APIC EOI register, which has no effect on the current interrupt state.
#[inline]
pub fn send_eoi() {
    // SAFETY: apic_send_eoi writes only the local APIC EOI register, which is
    // idempotent and has no memory-safety implications; APIC is mapped before
    // any IRQ fires.
    unsafe { crate::arch::x86_64::boot::apic_send_eoi() }
}

/// Fire a test IRQ synchronously.
///
/// Disables interrupts, calls `deliver(irq)` (which requires IF=0), then restores
/// the caller's IF. Only caller: the `FireIrq` syscall, which the userspace `control`
/// service issues for its `FIRE_IRQ` COM2 command (§22 Tests IR1A/IR1B). EOI inside `deliver` is idempotent when no real
/// hardware interrupt is pending.
#[inline]
pub fn fire_test_irq(irq: u8) -> bool {
    // SEC-15: preserve the caller's IF. An unconditional enable_interrupts() here would set IF=1
    // inside any IF=0 caller and open re-entrancy on the ISR stack; local_irq_save/restore keep the
    // caller's state (re-enabling only if they were on), so an idle-loop caller is unaffected and an
    // ISR caller is not force-enabled.
    //
    // The reachable-at-IF=0 path this was written for was `control::process_pending` in the core-0
    // timer ISR. That function no longer exists (the COM2 control channel is a userspace service),
    // and today the only caller is the `FireIrq` syscall. The guard STAYS: it costs nothing, and it
    // is what makes this function safe to call from anywhere rather than safe-by-current-callers -
    // the property SEC-15 was actually after.
    let was = local_irq_save();
    // SAFETY: local_irq_save left IF=0, satisfying deliver's calling convention. EOI to the APIC is
    // safe outside a real IRQ - the write is idempotent and the APIC ignores spurious EOIs.
    unsafe { crate::interrupt::route::deliver(irq); }
    local_irq_restore(was);
    true
}

