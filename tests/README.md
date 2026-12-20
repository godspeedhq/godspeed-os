# tests/

Guides, baselines and verification crates. The QEMU suites themselves are not here: each category of
CLAUDE.md 22.2 is a set of `TestSpec` tables in `osdev/src/validator.rs`, with scenario functions in
`osdev/src/main.rs` and `osdev/src/shell_test.rs`, and the in-OS half of most cases is a mode of the
`probe` service (`services/probe`). `verification/` explains how all the layers fit together.

| Path | Holds |
|------|-------|
| `qemu/` | Guides for the QEMU suites and the committed perf baseline |
| `hardware/x86_64/` | Hand-run results on real x86_64, one file per category |
| `host-ipc/` | The real kernel routing, queue and naming code on the host; run by `scripts/host_test_check.py` |
| `kani/` | Bounded model checking of the real capability files |
| `creusot/` | Deductive proofs of contracts on production kernel functions (`prove.sh`) |
| `conformance/` | `GALLERY.md` and `ui/*.case`: the diagnostics `osdev conform --selftest` checks |
| `SUMMARY.md` | A snapshot of the suite at the v1 milestone, not its current shape |

## Running

```bash
osdev test identity          # CLAUDE.md 22 Tests 1-11 and 15, IR1A/IR1B
osdev test iommu             # Test 12
osdev test fs-restart        # Test 13
osdev test file-cap          # Test 14
osdev test property          # also: fuzz, stress, perf, adv, chaos
```

Most suites have a brutal variant (`identity-brutal`, `perf-brutal`, ...). The full list is the
`match suite` in `cmd_test` (`osdev/src/main.rs`). Every `osdev test` runs the commandment checkers
first, so a gate failure stops a suite before it boots. Logs land in `build/tests/<N_NAME>/`, pass or
fail, and are not committed.

## Rules

- A new case is a `TestSpec` in its suite's table in `osdev/src/validator.rs`; its in-OS half, if
  any, is a new `probe` mode.
- Identity first: do not build on other categories while an identity case fails (CLAUDE.md 22.2).
- No FAIL, no BLOCKED with a vague reason, in every category (CLAUDE.md 22.2). A failure is a real
  bug: fix it and add a regression case to the suite whose surface it exercises.
