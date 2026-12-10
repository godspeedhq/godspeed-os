# kernel/src/arch/x86_64/

The x86-64 implementation of `arch::imp`, and the reference port a new one is measured against
(`kernel/src/arch/README.md`). Booted by Limine (CLAUDE.md 11, Appendix A); runs on the HP T630, the
Dell Wyse 5070 and QEMU q35. Besides the CPU it owns the I/O APIC, PCI configuration access, AMD-Vi
DMA confinement (`iommu.rs`, CLAUDE.md 6.4, `docs/iommu.md`), the CMOS clock, and ACPI soft-off
(`acpi.rs`, `docs/shutdown.md`).

## Boot

Limine fills the request statics in `mod.rs` (memory map, HHDM, AP LAPIC IDs, framebuffer, kernel
address, RSDP) before jumping to `_start`, which builds `BootInfo` and calls `kernel_main`. `init()`
runs once on the BSP before any other subsystem; `ap_init(core_id)` runs once per AP from `ap_main`.

## Before you change it

- **Use the safe wrappers** (`disable_interrupts`, `wait_for_interrupt`, `validate_user_ptr`,
  `read_user_bytes`, `write_user_bytes`, `read_cycle_counter`, ...) rather than a new `unsafe` block
  elsewhere.
- **Never halt without a freshly armed wake.** In TSC-Deadline mode (the Wyse) the timer is one-shot,
  so the scheduler's idle path arms one before `wait_for_interrupt`: an AP `rearm_idle_timer`, the BSP
  `rearm_quantum_timer`, because it drives the tick. In periodic mode (QEMU, the T630) every write of
  the initial count restarts the countdown, so `TIMER_MODE` in `boot.rs` keeps re-arms from doing it
  needlessly. Whether a core may `hlt` at all is decided at boot (`IDLE_CAN_HALT`): on Goldmont+ it
  spins, because firmware can power-gate the LAPIC and drop ticks.
- **Serial.** COM1 is written only by `serial_write_byte`, `serial_write_bytes_lockfree` (what
  `log.rs` uses) and the `_nolck` fault writers in `boot.rs`. COM2 is the operator channel: configured by `com2_init` and read
  only by the `control` service, a byte at a time, through `com2_try_read_byte`.
- **`switch_context` is naked.** The scheduler disables interrupts around it and never passes the same
  pointer twice. Its CR3 write is the TLB flush the kill path relies on (the SMP-port contract in
  `kernel/src/arch/README.md`); nothing unmaps a live mapping (CLAUDE.md 10.5).
- **`PageTable::unmap` invalidates nothing.** It returns the frame; a caller unmapping a page another
  core may have cached owns the flush, and there is no cross-core mechanism for it.
