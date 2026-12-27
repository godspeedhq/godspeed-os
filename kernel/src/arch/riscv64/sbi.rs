// SPDX-License-Identifier: GPL-2.0-only
//! SBI - the Supervisor Binary Interface, this kernel's calls into the firmware beneath it.
//!
//! GodspeedOS runs in S-MODE on RISC-V, which is a genuinely different posture from its other
//! ports: on x86 it owns ring 0, on the Pi it owns EL1 with nothing above it, but here OpenSBI sits
//! in M-mode underneath and owns the timer, inter-hart interrupts and hart start/stop. Those are not
//! hardware pokes on this ISA, they are calls - which is a fact about the machine that the seam has
//! to absorb so nothing above `arch::imp` learns it.
//!
//! An `ecall` from S-mode traps to M-mode with the extension id in `a7`, the function id in `a6`,
//! arguments from `a0`, and a two-word return: an error code in `a0` and a value in `a1`.
//!
//! CAPABILITIES ARE PROBED, NEVER ASSUMED. The two machines this port runs on disagree about what
//! their firmware offers - QEMU carries OpenSBI v1.8 and advertises `sstc`, the JH7110 carries v1.2
//! and reports no ISA extensions at all - so an extension is asked about before it is used, and a
//! missing one is reported rather than called into.

/// Base extension: always present, and how everything else is discovered.
const EXT_BASE: u64 = 0x10;
const FID_GET_SPEC_VERSION: u64 = 0;
const FID_PROBE_EXTENSION: u64 = 3;

/// Timer extension ("TIME"), the one this kernel needs for a scheduler tick.
pub const EXT_TIME: u64 = 0x5449_4D45;
const FID_SET_TIMER: u64 = 0;

/// Hart State Management ("HSM"), which is how a secondary hart is STARTED on RISC-V.
///
/// There is no trampoline to write and no INIT/SIPI dance to time. OpenSBI parks every hart but the
/// boot one, and this asks it to release a named hart at a named address - one firmware call, the
/// RISC-V counterpart of x86's `ap_boot.rs` handing each AP to Limine's `bootstrap` (which is what
/// spares x86 its real-mode trampoline). What the firmware will NOT do
/// is set up that hart's stack, page table or trap vector; those arrive in the same state the boot
/// hart did, which is why the AP entry has to repeat the work `_start` does.
pub const EXT_HSM: u64 = 0x0048_534D;
const FID_HART_START: u64 = 0;

/// Inter-processor interrupts ("sPI").
///
/// **The IPI carries no vector**, unlike an APIC's, so it says only "someone poked you". The vector
/// has to travel out of band, which is what the per-core pending mask in `arch/riscv64/mod.rs` is
/// for. Named here because it is the difference that shapes the receiving side.
pub const EXT_IPI: u64 = 0x0073_5049;

/// System Reset ("SRST"). The ONLY way this ISA can restart the board.
///
/// x86 has three mechanisms ending in a guaranteed triple fault, and both ARM ports write the
/// SoC's own watchdog registers. RISC-V has neither: there is no architectural instruction that
/// resets a machine, and the reset controller is a SoC detail S-mode does not own. Restarting is a
/// request to firmware, and if the firmware does not implement it there is nothing else to try -
/// which is why `hardware_reset` below says so out loud rather than pretending.
pub const EXT_SRST: u64 = 0x5352_5354;
/// `sbi_system_reset(reset_type, reset_reason)` - SRST function 0, its only function.
pub const FID_SYSTEM_RESET: u64 = 0;
/// Reset types. BOTH reboots restart the machine and run firmware again; the difference is the
/// POWER. A cold reboot power-cycles the platform, a warm one does not.
///
/// An earlier version of this comment said a warm reboot "is not what an operator typing `reboot`
/// is asking for", and that was wrong. An operator asking for `reboot` wants the machine to come
/// back, and both do that - which matters here because the power half is exactly what fails on the
/// VisionFive 2 (see `system_reset` below).
pub const RESET_TYPE_SHUTDOWN: u64 = 0x0000_0000;
pub const RESET_TYPE_COLD_REBOOT: u64 = 0x0000_0001;
pub const RESET_TYPE_WARM_REBOOT: u64 = 0x0000_0002;
/// Reset reasons. `NONE` is an ordinary, requested reset - not a fault.
pub const RESET_REASON_NONE: u64 = 0x0000_0000;
const FID_SEND_IPI: u64 = 0;

/// Remote fences. Only the halt dump asks for one, to learn whether a silent hart still runs firmware.
const EXT_RFENCE: u64 = 0x5246_4E43;
const FID_REMOTE_FENCE_I: u64 = 0;
const FID_REMOTE_SFENCE_VMA: u64 = 1;

/// Remote fences ("RFNC"), which is how one hart reaches another hart's caches and TLBs - and which
/// this kernel deliberately does NOT use.
///
/// **Kept as a note, not as code.** The wrapper that lived here broadcast `fence.i` so a spawn could
/// publish freshly written text to every hart. The guarantee was right and the mechanism was wrong:
/// a broadcast waits for every target to acknowledge, and it was issued from inside a spawn, which
/// runs with interrupts off. That is the same hazard `task/scheduler.rs` documents for TLB
/// shootdowns, and it hung the machine on the fourth supervisor respawn of a chaos run - the log
/// stopping between "respawning" and "spawned OK", with no panic, because nothing had failed.
///
/// The publication now happens locally, on the hart about to execute the code, in
/// `context_switch::user_entry_trampoline`. Recorded here so the next person who needs a cross-hart
/// fence knows the extension exists, that it is the obvious reach, and why reaching for it from a
/// critical section is not free.
///
/// **RISC-V has no broadcast maintenance instruction.** `fence.i` and `sfence.vma` act on the hart
/// that executes them and on no other; there is no equivalent of ARM's inner-shareable `ICIALLUIS`
/// or of x86 simply not needing one. Reaching a sibling hart is therefore a call: the firmware
/// raises an inter-hart interrupt and each target runs the fence on itself. That is a property of
/// the ISA rather than of this particular firmware, which is why it is absorbed here and nothing
/// above the seam learns it.


/// Result of an SBI call: a firmware error code and a value.
pub struct SbiRet {
    pub error: i64,
    pub value: i64,
}

/// Make an SBI call.
///
/// # Safety
/// Always safe in the memory sense - `ecall` traps to firmware and returns - but marked `unsafe`
/// because WHAT the firmware does depends entirely on the extension and function asked for, and a
/// wrong pair can reset the machine (the legacy shutdown extension is one number away from several
/// harmless ones).
pub unsafe fn call(eid: u64, fid: u64, a0: u64, a1: u64) -> SbiRet {
    let (err, val): (i64, i64);
    // SAFETY: contract delegated to the caller above. `ecall` clobbers nothing this function relies
    // on, and the register assignment is the SBI calling convention.
    unsafe {
        core::arch::asm!(
            "ecall",
            inlateout("a0") a0 as i64 => err,
            inlateout("a1") a1 as i64 => val,
            in("a6") fid,
            in("a7") eid,
            options(nostack)
        );
    }
    SbiRet { error: err, value: val }
}

/// Why a cold reboot did not happen. There is no success variant: SRST does not return when it
/// works, so every value this can hold is a refusal.
pub enum ResetRefusal {
    /// The firmware implements no SRST extension at all.
    NoExtension,
    /// It implements it and declined BOTH reboot types, with these SBI error codes.
    Both { warm: i64, cold: i64 },
}

/// Ask firmware to restart the platform, and return only if it did not.
///
/// A safe wrapper that probes first, exactly as `hart_start` and `send_ipi` do and for the same
/// reason: an unimplemented extension answers with a silent nothing, and "firmware refused" and
/// "firmware never had the feature" need different words in front of an operator.
///
/// This is the ONLY way a RISC-V machine restarts itself. There is no architectural instruction
/// that resets a board - x86 has a triple fault to fall back on and both ARM ports write the SoC's
/// own watchdog block, while the JH7110's reset controller belongs to M-mode. So when this returns,
/// the caller has genuinely run out of mechanisms and should say so rather than spin (`mod.rs`).
///
/// **WARM IS TRIED FIRST, and the board is the reason.** On the VisionFive 2 Lite a cold reboot
/// reaches OpenSBI v1.2's `pm-reset` driver and dies inside it:
///
///     reboot: hardware reset
///     pmic_ops: cannot read pmic power register        <- OpenSBI, not this kernel
///
/// and the board goes dark without restarting. That message is about POWER: a cold reboot
/// power-cycles the platform through the PMIC, and reading the PMIC is what failed. A warm reboot
/// restarts without cutting power, so it need not touch that register at all.
///
/// Trying it costs nothing. The SBI specification requires an unsupported `reset_type` to be
/// REFUSED with an error rather than acted on, so firmware that has no warm reboot answers and we
/// fall through to cold - which is exactly today's behaviour, unchanged. QEMU's `virt` uses
/// `syscon-reboot` and honours both, which is why this failure could only ever be found on the
/// board (the QEMU run restarted cleanly, twice).
pub fn system_reset() -> ResetRefusal {
    if !probe(EXT_SRST) {
        return ResetRefusal::NoExtension;
    }
    // SAFETY: SRST function 0 with specification-defined types and reason. Neither call returns on
    // success; on failure each answers with an error code like any other SBI call, and neither
    // touches memory this kernel owns.
    // ONE block for both, because they are one operation asked two ways and share every word of
    // the argument above. Tuple elements evaluate left to right, so warm is attempted first and
    // cold is only reached if it came back - which it does not, on success.
    let (warm, cold) = unsafe {
        (call(EXT_SRST, FID_SYSTEM_RESET, RESET_TYPE_WARM_REBOOT, RESET_REASON_NONE),
         call(EXT_SRST, FID_SYSTEM_RESET, RESET_TYPE_COLD_REBOOT, RESET_REASON_NONE))
    };
    ResetRefusal::Both { warm: warm.error, cold: cold.error }
}

/// Ask firmware to turn the platform off (`PowerOff`), and return only if it did not: `None` when it has no
/// SRST extension, else the SBI error it answered with. On the JH7110 OpenSBI powers the AXP15060 PMIC off
/// for this, where its device tree lets it find the PMIC (`docs/shutdown.md` 5).
pub fn system_shutdown() -> Option<i64> {
    if !probe(EXT_SRST) {
        return None;
    }
    // SAFETY: SRST function 0 with the specification's shutdown type and the no-reason reason. It does not
    // return on success; on failure it answers with an error like any other SBI call, touching no memory
    // this kernel owns.
    let r = unsafe { call(EXT_SRST, FID_SYSTEM_RESET, RESET_TYPE_SHUTDOWN, RESET_REASON_NONE) };
    Some(r.error)
}

/// The SBI specification version the firmware implements, as (major, minor).
pub fn spec_version() -> (u64, u64) {
    // SAFETY: the Base extension is mandatory in every SBI version, and this function has no
    // side effects.
    let r = unsafe { call(EXT_BASE, FID_GET_SPEC_VERSION, 0, 0) };
    let v = r.value as u64;
    ((v >> 24) & 0x7f, v & 0xff_ffff)
}

/// Is `eid` implemented? Asked rather than assumed - see the module comment.
pub fn probe(eid: u64) -> bool {
    // SAFETY: probing is defined for any id and has no side effects.
    let r = unsafe { call(EXT_BASE, FID_PROBE_EXTENSION, eid, 0) };
    r.error == 0 && r.value != 0
}

/// Schedule the next timer interrupt for absolute time `when`, on the `time` counter's scale.
///
/// Also the way to CANCEL one: the specification defines an absolute time far in the future as
/// "no timer", which is why this takes an absolute value rather than a delay.
pub fn set_timer(when: u64) -> bool {
    // SAFETY: the TIME extension's only function; the caller has probed for it.
    let r = unsafe { call(EXT_TIME, FID_SET_TIMER, when, 0) };
    r.error == 0
}

/// The machine's monotonic counter, at the rate the device tree calls `timebase-frequency`.
///
/// Readable from S-mode only if the firmware allows it (`mcounteren`). If it does not, this traps
/// as an illegal instruction - which the trap vector installed before this point reports by name,
/// rather than the machine simply stopping.
pub fn time() -> u64 {
    let t: u64;
    // SAFETY: a CSR read with no side effects. Whether it is PERMITTED is a firmware policy, and
    // the trap vector reports the answer if it is not.
    unsafe { core::arch::asm!("csrr {}, time", out(reg) t, options(nomem, nostack)) };
    t
}

/// Ask the firmware to start `hartid` at `start_addr`, with `opaque` handed to it in `a1`.
///
/// Returns false on any firmware error - hart already started, invalid address, extension absent -
/// rather than assuming success, because a hart that never starts is otherwise indistinguishable
/// from one that started and hung, and those have opposite fixes.
///
/// `start_addr` is a PHYSICAL address: the hart begins with `satp` zero, exactly as the boot hart
/// did, so it is not running under the kernel's page table until it installs it itself.
pub fn hart_start(hartid: u64, start_addr: u64, opaque: u64) -> bool {
    if !probe(EXT_HSM) {
        return false;
    }
    // SAFETY: HSM function 0 (HART_START) with a real hart id and a physical entry address in this
    // kernel's image. It cannot affect the calling hart.
    let r = unsafe { call3(EXT_HSM, FID_HART_START, hartid, start_addr, opaque) };
    r.error == 0
}

/// Send an interrupt to every hart selected by `mask`, based at `mask_base`.
///
/// Returns false if the firmware refuses or the extension is absent, so a lost wake is reported
/// rather than assumed delivered.
pub fn send_ipi(mask: u64, mask_base: u64) -> bool {
    if !probe(EXT_IPI) {
        return false;
    }
    // SAFETY: IPI function 0 (SEND_IPI). It raises a supervisor software interrupt on the selected
    // harts and does nothing else.
    let r = unsafe { call(EXT_IPI, FID_SEND_IPI, mask, mask_base) };
    r.error == 0
}

/// Have the firmware run a fence on `hart` and wait for it. `false` if it cannot be asked.
///
/// **It may never return**: the firmware waits for that hart, and a hart stopped below the kernel does not
/// answer. That is what the halt dump asks it for, last, with nothing left to lose. Nothing else may.
///
/// `translations`: throw away the hart's cached address translations, all of them, and not its instructions.
pub fn hart_answers(hart: u64, translations: bool) -> bool {
    if !probe(EXT_RFENCE) {
        return false;
    }
    let fid = if translations { FID_REMOTE_SFENCE_VMA } else { FID_REMOTE_FENCE_I };
    let err: i64;
    // SAFETY: RFENCE functions 0 and 1 flush the named hart's instruction cache or its translations, which
    // are both only ever copies, and touch no memory. `a2` and `a3` zero is every address.
    unsafe {
        core::arch::asm!(
            "ecall",
            inlateout("a0") 1i64 => err,
            inlateout("a1") hart => _,
            in("a2") 0,
            in("a3") 0,
            in("a6") fid,
            in("a7") EXT_RFENCE,
            options(nostack)
        );
    }
    err == 0
}

/// Three-argument SBI call, for the one extension that needs a third.
///
/// # Safety
/// Same contract as `call`: the firmware routine invoked is decided entirely by `eid`/`fid`.
pub unsafe fn call3(eid: u64, fid: u64, a0: u64, a1: u64, a2: u64) -> SbiRet {
    let (err, val): (i64, i64);
    // SAFETY: contract delegated to the caller above; the register assignment is the SBI calling
    // convention, which passes arguments in a0.. and returns (error, value) in a0/a1.
    unsafe {
        core::arch::asm!(
            "ecall",
            inlateout("a0") a0 as i64 => err,
            inlateout("a1") a1 as i64 => val,
            in("a2") a2,
            in("a6") fid,
            in("a7") eid,
            options(nostack)
        );
    }
    SbiRet { error: err, value: val }
}
