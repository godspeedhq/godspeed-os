# tests/creusot

Deductive proofs of kernel functions with [Creusot](https://github.com/creusot-rs/creusot): layer C of
`verification/README.md`. Kani (`tests/kani`) searches every input within a bound; Creusot proves a function
against its contract for every input, with no bound.

## What is proved

The contracts are written on the production functions themselves, as `#[cfg_attr(creusot, ...)]` attributes in
`kernel/src/capability/{cap,generation,rights}.rs` and `kernel/src/ipc/{message,queue}.rs`. Creusot sets
`cfg(creusot)` and the kernel build never does, so the kernel carries them inert and does not depend on
`creusot-std`. This crate includes those files by `#[path]` (`src/capability/mod.rs`, `src/ipc/mod.rs`).

Proved: `Rights::contains`, `narrow` (including how it keeps `ONCE`), `without` and `union`;
`Capability::narrow_for_grant` and `without_grant`, which keep the resource, the generation and a reply cap's call
number and never widen (MISCIS-Lean's `ReplyTag.move`); `Capability::derived`, `DeriveCap`'s rule (refused exactly
for a `ONCE` cap, `ONCE` added exactly when asked, nothing else changed: MISCIS-Lean's `Step.derive`); `Generation::bump` below the ceiling (at `u32::MAX` it panics, which Kani shows); `MessageQueue::is_full`, `is_empty`, `enqueue` and
`dequeue`, keeping head and length in range, and keeping the CONTENTS in order: through the logic function
`MessageQueue::at` (the message `i` places from the head, round the ring), `enqueue` keeps every message and puts the
new one last, and `dequeue` returns the first and moves the rest up by one (MISCIS-Lean's `Ipc.q`, a list appended
at the back and taken from the front). And through `MessageQueue::filled` (every place within the length holds
a sound message, one whose length it can hold), both keep a filled queue filled. A message is copied by its length, so what
is proved of a copy is `Message::same`: every field, and every payload byte within the length. `Message::copy_from`,
which makes every such copy, is proved to give the same message and never one longer than it can hold. The contract on each function says exactly what is claimed.
The proofs are not vacuous: with `narrow` changed to drop `ONCE`, `enqueue` to move the head or to write one slot
past the tail, `dequeue` to take the slot after the head, `narrow_for_grant` to drop the call number, or `derived`
to copy a `ONCE` cap, the proof failed; so it did with `copy_from` changed to leave the call number behind, to copy one
byte too few, or to take the length unchecked.

**Not proved:** every other function in those files, including `dequeue_matching` (a loop that would need
invariants) and `Message::new`; `next_generation`, which Creusot cannot translate (a `static`) and is left to the
kernel's unit tests; that `dequeue_matching` and `reset` keep a queue `filled` (only `enqueue` and `dequeue` are
shown to, and `filled` is a contract on those two, not a type invariant every function must keep); and, as for
every result here,
that the kernel's target build is the same code as this host build.

## Running

Linux only: WSL (Ubuntu 24.04) or `verification/Containerfile`. From this directory:

```bash
./prove.sh
```

The provers are named in `why3find.json`: Alt-Ergo, CVC5 and CVC4 (Z3 is installed but why3find could not
calibrate it, and nothing needs it).

**After a run in the container**, `verif/` and `.why3find/` are owned by root, and a later WSL run stops with
`Permission denied` on a `proof.json`. Remove both (they are generated and ignored by git) and clear the build's
target directory, or Cargo finds the build current and writes no `.coma` files.
