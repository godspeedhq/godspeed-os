# kernel/src/arch/riscv64/ (RV64GC, S-mode)

The RISC-V 64 implementation of `arch::imp`, for QEMU `virt` and the StarFive VisionFive 2 Lite
(JH7110). OpenSBI enters the kernel in S-mode on the boot hart (`a0` = hart id, `a1` = device tree);
the other harts are started through SBI HSM (`sbi::hart_start`). Paging is Sv39 (`sv39.rs`). The
memory model is RVWMO, so every item of the SMP-port contract in `kernel/src/arch/README.md` applies.

## Build and run

```
python scripts/riscv_build.py --release [--visionfive] [--features riscv-single-hart]
python scripts/riscv_run.py --release --smp 4 [--net] [--cmd "..."] [--settle N] [--after N]
```

`riscv-single-hart` clamps discovery to one hart: a bug that survives it is not a race. On the board
the image is a flat binary with a RISC-V Image header (its head jump sits under `.option norvc`, or
a compressed `j` shifts every field behind it); deployment is `scripts/deploy_visionfive.ps1`
and the card layout `boot/visionfive/README.md`. `riscv_run.py` stops capturing `--settle` seconds
(default 8) after each typed command; use `--after` for a longer run such as a chaos storm.

## The two machines differ where it bites

The VisionFive links at `0x4020_0000` (the `visionfive` feature), QEMU at `0x8020_0000`, and both
builds share one `target/`: **the last build wins, and booting the other machine's kernel prints
nothing after the OpenSBI banner.** The board's usable harts are `1..4` (hart 0 is the S7 monitor core, disabled in the device tree),
so never assume hart 0. QEMU has a walkable generic PCI host and an e1000; the board has `dwmac` on the
SoC, a platform xHCI with no BDF, and PCIe behind a bridge this port does not read (`ECAM_BASE == 0`
means "no generic host found", not "no PCI").

## Before you change it

- **`fence.i` is hart-local.** New service text is made fetchable in
  `context_switch::user_entry_trampoline`, on the hart about to run it.
- **`tp` is both the kernel's hart id and the user thread pointer.** The trap prologue reloads the
  kernel's copy only on the user path; reloading it always corrupts a kernel-mode `tp`.
- **`sscratch` is the kernel-stack latch** (this hart's kernel stack while U-mode runs, its
  `TrapArea` while the kernel runs); `trap.rs` uses it to catch a guard-page hit on an emergency stack.
- **Guard pages live in shared tables.** Every task gets the kernel's split tables by reference
  (`sv39::clone_kernel_map`), never a copy; reclaim and `map_page` must not write through them.
- **The kernel image is W^X** (`sv39::protect_kernel_page`, `sv39::strip_kernel_exec`); a boot that
  cannot apply it says `kernel W^X NOT applied`.
- **`satp` and `sfence.vma` on every switch into a task**, with no same-root shortcut: a recycled root
  can belong to another task.
- **DMA coherence is per master on the JH7110**, and the part has no `Svpbmt` or `Zicbom`, so no page
  can be mapped uncached. Driver arenas are coherent (`DMA_ARENA_UNCACHED` is `false`); the display is
  not, so the kernel flushes the framebuffer for the `console` service from the tick
  (`publish_framebuffer_on_tick`).
- **Killing `xhci` does not stop its controller here**: the quiesce clears PCI bus mastering and this
  xHCI has no BDF, so `services/xhci` halts the controller before resetting it.
