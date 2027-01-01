// SPDX-License-Identifier: GPL-2.0-only
//! The processor's speed on a PC (`CpuClock`, syscall 55; `docs/power.md` 15.8).
//!
//! The caller chooses between two ends, and the PROCESSOR says what they are: an Intel one its lowest and highest ratio, an AMD one the first and
//! last of the states its firmware listed. No other speed can be asked for, no voltage is named, and the lists themselves are never written. The
//! processor still keeps itself inside its own limits of heat and power, whatever it was asked.
//!
//! Registers and fields are Linux 6.12's: `intel_pstate.c` (`core_get_min_pstate`, `core_get_turbo_pstate`, `core_get_val`) and
//! `tools/power/cpupower/utils/helpers/amd.c` (`decode_pstates`, `get_cof`).
//!
//! Each core has a setting of its own. The core that is asked writes its own at once, and every other on its next timer tick (`on_tick`), so no
//! core is interrupted for it. One that is asleep has no speed to speak of until it wakes.

use core::sync::atomic::{AtomicU8, Ordering};

const PLATFORM_INFO: u32 = 0xCE; // ratios: 15:8 the highest without turbo, 47:40 the lowest
const PERF_STATUS: u32 = 0x198; // the ratio now
const PERF_CTL: u32 = 0x199; // the ratio asked for
const MISC_ENABLE: u32 = 0x1A0;
const TURBO_RATIO_LIMIT: u32 = 0x1AD; // 7:0 the highest with one core busy
const SPEEDSTEP_ON: u64 = 1 << 16;
const TURBO_OFF: u64 = 1 << 38;

const AMD_LIMIT: u32 = 0xC001_0061; // 2:0 the fastest state allowed now, 6:4 the slowest there is
const AMD_CTL: u32 = 0xC001_0062;
const AMD_STATUS: u32 = 0xC001_0063;
const AMD_STATE: u32 = 0xC001_0064; // the first of eight

/// What is asked of every core: 0 nothing yet, 1 its slowest, 2 its fastest.
static ASKED: AtomicU8 = AtomicU8::new(0);
/// What each core has last written for itself.
static DONE: crate::smp::percpu::PerCore<AtomicU8> = crate::smp::percpu::PerCore::new();

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Where the ratio is in the two registers: bit 0 on the X201's generation (the table coreboot's `model_2065x/acpi.c` gives an OS), bit 8 on
    /// those after it.
    Intel(u32),
    Amd,
}

/// How this processor is asked, or why it cannot be: it is not one this has been checked against, or its firmware left it unable to change. Its counter must also keep one rate at every speed
/// (CPUID 0x80000007, EDX bit 8): the kernel tells the time by it.
fn kind() -> Result<Kind, &'static str> {
    use core::arch::x86_64::__cpuid;
    let name = __cpuid(0);
    if __cpuid(0x8000_0000).eax < 0x8000_0007 { return Err("the processor does not say what its counter does"); }
    let power = __cpuid(0x8000_0007).edx;
    if power & 1 << 8 == 0 { return Err("the processor's counter would change with its speed"); }
    let one = __cpuid(1);
    let family = (one.eax >> 8 & 0xF) + (one.eax >> 20 & 0xFF);
    let model = (one.eax >> 4 & 0xF) | (one.eax >> 16 & 0xF) << 4;
    match (&name.ebx.to_le_bytes(), family) {
        // The ThinkPad X201 (Arrandale) and the Wyse 5070 (Gemini Lake).
        (b"Genu", 6) if matches!(model, 0x25 | 0x7A) => {
            if one.ecx & 1 << 7 == 0 { return Err("SpeedStep is switched off in the firmware's set-up"); }
            if __cpuid(6).eax & 1 << 7 != 0 { return Err("the processor runs its own speed"); }
            if read(MISC_ENABLE) & SPEEDSTEP_ON == 0 { return Err("the firmware did not enable SpeedStep"); }
            Ok(Kind::Intel(if model == 0x25 { 0 } else { 8 }))
        }
        // The T630 (GX-420GI), with its states in the processor: bit 7.
        (b"Auth", 0x15) if (0x60..=0x6F).contains(&model) =>
            if power & 1 << 7 != 0 { Ok(Kind::Amd) } else { Err("the processor lists no speeds") },
        _ => Err("not a processor this kernel knows how to ask"),
    }
}

/// Read a model-specific register. Private: every number given to it is one of the constants above, on a processor `kind` found to have it.
fn read(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: RDMSR in ring 0 of a register this processor has (see above). It touches no memory.
    unsafe { core::arch::asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nostack, nomem, preserves_flags)) };
    (hi as u64) << 32 | lo as u64
}

/// Ask for a speed on THIS core: one of the two registers that do that and nothing else.
fn ask(kind: Kind, val: u32) {
    let msr = match kind { Kind::Intel(_) => PERF_CTL, Kind::Amd => AMD_CTL };
    // SAFETY: WRMSR in ring 0 of the register `kind` found this processor to have. `val` is a ratio or a state the processor itself listed
    // (`apply`), so it is one it can run at, and it is the processor that sets the voltage for it. No memory is touched.
    unsafe { core::arch::asm!("wrmsr", in("ecx") msr, in("eax") val, in("edx") 0u32, options(nostack, nomem, preserves_flags)) };
}

/// Ask this core for its fastest or its slowest.
fn apply(kind: Kind, max: bool) {
    let val = match kind {
        Kind::Intel(at) => {
            let info = read(PLATFORM_INFO);
            let base = (info >> 8 & 0xFF) as u32;
            let turbo = if read(MISC_ENABLE) & TURBO_OFF == 0 { (read(TURBO_RATIO_LIMIT) & 0xFF) as u32 } else { 0 };
            // Turbo on the X201's generation is asked for as one step over the base, which is what its firmware left there; the highest ratio it
            // lists ran no faster than the base (`docs/power.md` 15.8).
            let turbo = if at == 0 && turbo > base { base + 1 } else { turbo };
            let ratio = if max { base.max(turbo) } else { (info >> 40 & 0xFF) as u32 };
            if ratio == 0 { return; } // it did not say: leave it where it is
            ratio << at
        }
        Kind::Amd => {
            let limit = read(AMD_LIMIT);
            let state = (if max { limit } else { limit >> 4 }) as u32 & 7;
            if read(AMD_STATE + state) >> 63 == 0 { return; } // not a state of this one
            state
        }
    };
    ask(kind, val);
}

/// What this core runs at, in Hz.
fn now(kind: Kind) -> Option<u32> {
    let hz = match kind {
        Kind::Intel(at) => {
            // The counter runs at the highest ratio without turbo, so one step of the ratio is this much.
            let step = (crate::arch::x86_64::boot::tsc_ticks_per_quantum() * 100).checked_div(read(PLATFORM_INFO) >> 8 & 0xFF)?;
            step * (read(PERF_STATUS) >> at & 0xFF)
        }
        Kind::Amd => {
            let state = read(AMD_STATE + (read(AMD_STATUS) as u32 & 7));
            (100_000_000 * ((state & 0x3F) + 0x10)) >> (state >> 6 & 7)
        }
    };
    (hz != 0).then_some(hz.min(u32::MAX as u64) as u32)
}

/// Ask every core for its fastest or slowest, and say what THIS one then reads. `None` where there is no control.
pub fn set(max: bool) -> Option<u32> {
    let kind = kind().ok()?;
    ASKED.store(1 + max as u8, Ordering::Release);
    on_tick();
    // The change takes microseconds; a few are given to it, so the answer is of after and not before.
    let from = crate::arch::imp::read_cycle_counter();
    while crate::arch::imp::read_cycle_counter().wrapping_sub(from) < crate::arch::x86_64::boot::tsc_ticks_per_quantum() / 100 {
        core::hint::spin_loop();
    }
    now(kind)
}

/// Each core's timer tick, and the asked core's own call: write what is asked if this core has not yet.
#[inline]
pub fn on_tick() {
    let asked = ASKED.load(Ordering::Acquire);
    let core = crate::task::scheduler::current_core_id();
    if asked == 0 || !DONE.initialised() || core >= crate::smp::percpu::num_cores() { return; }
    let done = DONE.get(core);
    if done.load(Ordering::Relaxed) == asked { return; }
    done.store(asked, Ordering::Relaxed);
    if let Ok(kind) = kind() { apply(kind, asked == 2); }
}

/// Room for each core's record, once the number of cores is known, and the log is told whether this processor's speed can be set.
pub fn init(cores: usize) {
    DONE.init_with(cores, |_| AtomicU8::new(0));
    match kind() {
        Ok(_) => crate::kprintln!("cpu: its speed can be set (the power service does)"),
        Err(why) => crate::kprintln!("cpu: its speed cannot be set here: {}", why),
    }
}
