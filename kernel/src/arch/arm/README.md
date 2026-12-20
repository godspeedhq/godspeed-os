# kernel/src/arch/arm/ (ARMv7-A, Raspberry Pi 2)

The 32-bit ARM implementation of `arch::imp`. A separate port from `aarch64/`, sharing no code with it:
processor modes and CP15 rather than exception levels, a short-descriptor MMU, and `LDREXD`, so
`portable_atomic::AtomicU64` is native here. State, build and run commands and known issues are in
`docs/arm32-status.md`; the cross-arch obligations are in `kernel/src/arch/README.md`.

## The syscall ABI

Userspace issues `svc #0`; the SDK's `raw_syscall` (`sdk/rust/src/syscall.rs`) and the kernel's
`arm_svc_dispatch` (`syscall.rs`) agree on `r0` = number, `r1`..`r3` = arg0..arg2, and the `i64`
result back in `r0:r1` (low:high, sign-extended).

**Each argument is one 32-bit register.** Pointers, handles and lengths fit. A value that can exceed
32 bits must be clamped by its SDK wrapper, as `abi_timeout` (`sdk/rust/src/ipc.rs`) does for a
receive timeout, or split across two registers. A new syscall that passes a wider value is truncated
silently otherwise.

## Boot

`_start` drops from HYP to SVC if the firmware entered in HYP (it does whenever a device tree is
loaded; QEMU `raspi2b` enters in SVC, so emulation never runs that branch), then calls
`arm_boot_main` in `mod.rs`. The timer rate is measured against the BCM2835 System Timer, never read
from `CNTFRQ`. One boot path is chosen by cargo feature: `arm-supervisor` is the real OS (always on in
`scripts/arm_build.py`); `arm-sched-demo` and `arm-sched-ipc` are bring-up demos.

**Every boot path masks IRQs before `NEUTRAL_SCHED` is set**, or a timer preempting before
`scheduler::run(0)` seeds TTBR0 leaves a context with TTBR0 = 0 and the core wedges.

## Before you change it

- **Drivers are services** (CLAUDE.md 12). A new Pi driver gets a device kind and a
  `map_fixed_device` entry that grants its window to whichever spawn request names that kind, never
  by service name. Interrupts reach it through a vector in `irq.rs` (`USB_VECTOR` for `services/dwc2`).
- **SEC-28: the Cortex-A7's DMA is not coherent**, so `DMA_ARENA_UNCACHED = true` and the SDK's `Dma`
  wrapper needs no cache maintenance here. There is no IOMMU, so a DMA driver is in the TCB
  (CLAUDE.md 6.4).
- **TLB:** `switch_context` flushes (`TLBIALL`) when TTBR0 changes; `write_page_table_base` does not.
  `invalidate_tlb_page` is local (`TLBIMVA`). New user text is published to the other cores by
  `publish_user_pages_to_other_cores`.
- **Build in `--release`:** debug frames overflow the user stack.
- No RTC: the wall clock reads zero until `time` sets it over SNTP. Serial is 115200 8N1 on the PL011.
  Do not reprogram the PL011's baud divisors; the reference clock differs under QEMU.
