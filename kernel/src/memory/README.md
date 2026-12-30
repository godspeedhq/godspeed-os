# kernel/src/memory/

Physical memory (CLAUDE.md 10): the bitmap frame allocator (`allocator.rs`), sized at boot to the
machine's RAM and carved from it, a bounded arena rather than a heap (26.6.1); the typed `Frame`,
`PhysAddr` and `Page`; and `UnstartedSpace`, which returns the address space of a spawn that fails before
its task runs. `attach.rs` holds the bytes of a call's attachment (8.5), touched only under a `Claim` that `ipc/attach.rs` made. A permitted `unsafe` layer (18.1). `bitmap.rs` is a host-test model only.

Per-task limits come from the spawn request (13.6) and are charged in `task/scheduler.rs`; going over
returns `AllocDenied` and the task runs on (10.4).

## Before changing it

- **Every entry point takes `ALLOC_LOCKED` with interrupts masked** (`smp::without_interrupts`): the
  allocator is also entered from interrupt context.
- **`Frame` is `Copy` with no `Drop`.** A frame not passed to `free_frame` leaks.
- **Zero before userspace sees it.** `alloc_frame` does not zero; a frame handed to a task goes through
  `zero_frame` or `alloc_zeroed_placed` first (SEC-21).
- **DMA arenas (`alloc_dma_arena`) never return to the pool**, so a stray device DMA cannot land in a
  frame later reused as a page table. It stays bounded because the spawn path allocates one arena per
  driver and reuses it across that driver's respawns.
- **Free only after quiescence (10.5).** The kill path frees a task's frames once no core is running or
  leaving it; see `kernel/src/task/README.md`.

Testing: `bitmap.rs` under `cargo test -p kernel --lib`; in QEMU, property test P4 and stress test S7
(CLAUDE.md 22.2).
