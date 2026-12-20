# kernel/src/arch/

The architecture layer: the kernel's hardware boundary, where `unsafe` and inline `asm!` belong
(CLAUDE.md 18.1), one directory per ISA. `x86_64/`, `arm/` (ARMv7, Pi 2), `aarch64/` (Pi 4) and
`riscv64/` (QEMU `virt`, VisionFive 2 Lite) are complete ports; `riscv32/`, `loongarch64/` and
`s390x/` are stubs that boot and print, kept as templates. The law is CLAUDE.md 4.1: a port is bounded
to `arch/<isa>/`, and neutral code never names an ISA. `docs/porting.md` is the porter's map,
`docs/multi-arch.md` the evidence.

## The seam: `arch::imp`

`mod.rs` is the whole seam: it `#[cfg(target_arch)]`-selects one module and re-exports it as `imp`.
Neutral code names `crate::arch::imp::...`, never `crate::arch::x86_64::...`. The surface a port owes
is whatever neutral code calls, discovered by `scripts/arch_seam_check.py`.

**Adding an ISA, the five-place checklist:** the new `arch/<isa>/` (start from the nearest stub), two
lines in `mod.rs`, a `kernel/kernel-<isa>.ld` plus its block in `kernel/build.rs` (and `is_<isa>` in
`use_placeholder`), a `[target.<triple>]` block in `.cargo/config.toml`, and the triple in
`rust-toolchain.toml`. `docs/porting.md` has the detail. Then `cargo check -p kernel --target <triple>`:
an error outside `arch/<isa>/` is a boundary leak, fixed with a new `arch::imp` member, never at the
call site. `scripts/scaffold_check.py` and `scripts/port_scope_check.py` watch the bound.

**Two rules the boundary is built on**, both enforced on neutral code by `scripts/arch_boundary_check.py`:
no inline asm, `arch::<specific>::` or `core::arch::<specific>::` outside `arch/`; and never
`core::sync::atomic::AtomicU64` (or `AtomicI64`), always `portable_atomic::AtomicU64` (RV32 has no
64-bit atomic).

**The documented leak.** Some neutral names are x86-flavoured: `TaskContext`'s `cr3` field is the
address-space handle on every port, and the `PageFlags` bits neutral code names include
`PCD`/`PWT`. A port maps them onto its own
meaning rather than renaming them; renaming is a neutral change, deferred until a port needs it.

**Bring-up traps** found by booting (AArch64's `CPACR_EL1.FPEN` and 16-byte SP, ARMv7's HYP entry,
soft-float targets, s390x's SCLP console) are in `docs/multi-arch.md`, "Per-arch bring-up notes".

**A framebuffer** needs `fb_commit` and an init that hands `crate::bootcon` an `FbParams`
(`x86_64/fb.rs`, `arm/bootcon.rs`). Map it the way the `console` service maps it (ARM makes mismatched
attributes UNPREDICTABLE; Device memory makes repaints crawl), and reserve it with `reserve_no_free`
so the kill-path reclaim never frees it into the RAM pool.

## The SMP-port contract (SEC-25..28)

x86-64 is TSO with coherent DMA; a weak-ordered port must earn each of these
(`audits/security-audit.md`). Every `arch::imp` primitive owes a documented semantic, not only a
signature (SEC-27).

1. **Task-slot publication (SEC-25).** The neutral scheduler publishes with Release and reads with
   Acquire. A port inherits it.
2. **An address-space switch must drop the outgoing task's TLB entries (SEC-26/27).** The kill path
   sends no shootdown (CLAUDE.md 10.5); it relies on each core's switch. x86 gets it from the CR3
   write and riscv64 from `sfence.vma` on every switch; on arm and aarch64 `write_page_table_base`
   flushes nothing and `switch_context` does it. No neutral code may treat `write_page_table_base`
   as a flush. Where an idle core keeps a dead root installed (aarch64), `free_page_table_root`
   invalidates on every core first.
3. **DMA coherence (SEC-28).** The SDK's `Dma` wrapper does no cache maintenance; the arch answers
   with `DMA_ARENA_UNCACHED` (`true` on arm and aarch64). A non-coherent port maps the arena
   non-cacheable.

## How an arch implementation HALTS THE MACHINE

A mistake here kills the machine, usually silently. Each rule below was learned on a real port.

1. **A fault report that can fault.** A fault report needs a re-entrancy guard, and the second report
   must say the LEAST it can, through a lock-free writer, then halt. `riscv64/trap.rs`'s
   `report_fault` is the example.
2. **A wait with no bound.** Every hardware wait is bounded, and every bound returns a result the
   caller reads (`#[must_use]`). A count is not a duration: bound on the arch's time source.
3. **Code published as data without an I-cache sync.** Every core that could run a task must see its
   new text first. arm does it in `publish_user_pages_to_other_cores`, riscv64 with a local `fence.i`
   in `user_entry_trampoline`. Symptom: only respawns fail, at the same PC.
4. **A watchdog armed with a stubbed zero.** `liveness_deadline_cycles` returning `0` disables wedge
   detection; a stub says in a comment whether zero means "disabled" or "unlimited", and a real port
   returns a real deadline.
5. **A panic that stops one core.** `halt_all_cores` must reach every core (CLAUDE.md 6.2). If a port
   cannot signal them yet, the stub says so.

Bring-up order: the UART and a lock-free writer, the guarded trap handler, a real watchdog deadline,
a `halt_all_cores` that reaches the other cores, I-cache publication. Then `chaos max-carnage`.

## Porting a driver: the method

CLAUDE.md 26.14: the C driver tells us what the silicon wants, and we implement that want as a small
capability service, discarding how Linux talks to its own kernel. Read the reference as an executable
datasheet; reimplement, never translate (the kernel is GPL-2.0-only and driver services are Apache-2.0
over a `MIT OR Apache-2.0` SDK, so cite behaviour, never paste code); prefer the simplest working reference (BSD, u-boot) for the
sequence and Linux for quirks; scope to the chips we run. QEMU is not silicon.

**Never assemble a register value out of bit names. Copy the one the reference writes**, for the
transport and command in use: which bits go together is itself a hardware fact (the Pi 4 radio spent
six boots, and ruled out five wrong explanations, on one guessed clock-request value, `docs/wifi.md`
section 20). Make per-part values a table, read every written register back, and when the reference
and your value differ, the reference wins unless a recorded deviation says why.

The method step by step, with what each step cost when it was skipped and every driver in the tree as an
example, is `docs/driver-porting.md`.
