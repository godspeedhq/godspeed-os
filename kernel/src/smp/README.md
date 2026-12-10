# kernel/src/smp/

Multi-core coordination (CLAUDE.md 9, 11) and the kernel's lock. `SpinLock` lets code outside the
permitted `unsafe` layers hold mutable global state without `unsafe`; `PerCore` / `PerCoreMut` are
per-core arrays carved once at boot; `core.rs` tracks which cores are ready; `ipi.rs` sends the wake and
tick IPIs; `names.rs` holds task and peer names readable from any core. A permitted `unsafe` layer
(18.1). Interrupt-controller registers are in `arch::imp`, and placement is in `kernel/src/task/`.

```rust
static FOO: SpinLock<[T; N]> = SpinLock::new([...]);
let mut guard = FOO.lock_irq();   // released on drop
```

## Before changing it, or using it

- **Use `lock_irq` on every acquisition of a lock that is also taken in interrupt context.** A plain
  `lock` lets the interrupt fire on the same core and spin on its own lock. `without_interrupts(f)` masks
  around any other critical section.
- **`SpinLock::ZEROED`** puts a large table in `.bss`; use it only where all-zeroes is a valid `T`.
- **Waiting is bounded.** A waiter that sees one holder keep a lock for a whole watchdog window panics
  with `WEDGE` and the lock's address.
- **Ready core ids need not be contiguous.** Ask `is_ready` or `nth_ready`; never treat
  `0..ready_count()` as the ids. The count is fixed at boot, with no hotplug (9.5).
- **There is no cross-core TLB shootdown**, by design; CLAUDE.md 10.5 states the guarantee instead. A
  feature that unmaps a live mapping brings its own.

Testing: `cargo test -p kernel --lib` runs `Wait`'s tests; `tests/kani` and `tests/host-ipc` compile
`spinlock.rs` by path, so keep them building.
