# kernel/src/capability/

The capability system (CLAUDE.md 7): `Capability` and `Rights`, generations, the per-task `CapTable`, the
kernel-wide `GlobalResourceTable`, and the delegated-resource band behind file-as-capability (7.10). A
permitted `unsafe` layer (18.1) that holds none; its global state sits behind `smp::SpinLock`.

Every syscall reaches it through the gates in `kernel/src/syscall/README.md`.

## Before changing it

- **Validate before acting (7.5).** The live check is `CapTable::get(slot, right)`: held, generation
  current, record alive, right present. Invalidation is lazy: a generation bump deletes no cap; each
  stale cap fails on its next use.
- **`holds_resource` skips the generation check.** It is sound only for the stable resource ids below 100
  (`mod.rs`), which are never revoked; `bump_generation` asserts this in release builds (SEC-11). A new
  stable id must also be registered in `init`, or `mint_cap` panics on it.
- **An ended record takes a generation the counter never issues again** (`ended_generation`), so a cap
  from a dead incarnation cannot validate against the next one.
- **Rights never widen (7.3).** Transfer moves the cap whole; `DeriveCap` may add only `ONCE` (8.2).
- **One lock (7.8).** `GLOBAL_RESOURCES` is a single `SpinLock`, taken with `lock_irq` for reads and
  writes alike. A `CapTable` takes none: only its own task's core writes it, and other cores
  (`TaskCaps`, `assert_cap_table_consistent`) read it as a best-effort snapshot.

## Testing

`cargo test -p kernel --lib`. `tests/kani`, `tests/creusot` and `tests/host-ipc` compile these files by
path, so a change here must keep them building.
