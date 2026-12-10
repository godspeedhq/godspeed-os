# tests/kani

Bounded model checking of the kernel's capability code, and of how it reads a spawn request, with
[Kani](https://github.com/model-checking/kani): layer C of `verification/README.md`. It checks the real files, not
a model: `src/capability/mod.rs`, `src/smp/mod.rs`, `src/syscall/mod.rs` and `src/task/mod.rs` include
`kernel/src/capability/{cap,generation,rights,table}.rs`, `kernel/src/smp/spinlock.rs`,
`kernel/src/syscall/spawn_request.rs` and `kernel/src/task/limits.rs` by `#[path]`, behind the same thin seam
`kernel/src/lib.rs` gives the host tests.

The harnesses are in `src/harnesses.rs`; each proves its property for every value of its symbolic inputs, within
the bound it names. They cover rights narrowing (CLAUDE.md 7.3), `validate` and its error order (7.7), generation
bumps and their ceiling (7.5), stripping GRANT, and the capability table's slots and lazy invalidation after a
revoke or a death. `src/spawn.rs` proves that decoding a `SpawnImage` request never panics, for any bytes the
supervisor sends: each field at its offset, a name of every admitted length fits its buffer (the D30 panic), and the
peer and install lists stay within their bounds (MISCIS-Lean's LIF-L3). `src/budget.rs` checks `AllocMem`'s
arithmetic (`kernel/src/task/budget.rs`): a granted claim keeps the task within its limit, is whole pages covering
the request, and only a claim past the limit is refused - for any limit below `u64::MAX`, the one the supervisor
never sends (backlog/90 D43). What none of them establishes: that a syscall validates before it acts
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
