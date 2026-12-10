# tests/kani

Bounded model checking of the kernel's capability code with [Kani](https://github.com/model-checking/kani): layer C
of `verification/README.md`. It checks the real files, not a model: `src/capability/mod.rs` and `src/smp/mod.rs`
include `kernel/src/capability/{cap,generation,rights,table}.rs` and `kernel/src/smp/spinlock.rs` by `#[path]`,
behind the same thin seam `kernel/src/lib.rs` gives the host tests.

The harnesses are in `src/harnesses.rs`; each proves its property for every value of its symbolic inputs, within
the bound it names. They cover rights narrowing (CLAUDE.md 7.3), `validate` and its error order (7.7), generation
bumps and their ceiling (7.5), stripping GRANT, and the capability table's slots and lazy invalidation after a
revoke or a death. What none of them establishes: that a syscall validates before it acts
(`scripts/syscall_gate_check.py` does) or acts on what it validated. `verification/invariants/registry.md` records
what checks each invariant, and how strongly.

## Running

Linux only; on Windows use WSL (Ubuntu 24.04, as CI does).

```bash
cargo install --locked kani-verifier && cargo kani setup   # once
cd tests/kani
CARGO_TARGET_DIR=$HOME/kani-target cargo kani              # every harness
cargo kani --harness cap_validate_is_exact                 # one
```

Keep the target directory on the Linux side under WSL; building into `/mnt/c` is several times slower.

This crate has its own `[workspace]`, so the root build never sees it and nothing depends on Kani being installed.
CI runs it in `.github/workflows/verify.yml` on a pull request touching `kernel/` or this crate.

**Keep table indices concrete.** A symbolic index into the 8192-entry `GLOBAL_RESOURCES` makes CBMC model the whole
array and can take 15 GB; that is why the revoke-or-death harness exists three times, at three concrete ids. Run
harnesses one at a time locally.
