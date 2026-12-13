# verification/

How the MISCIS kernel is checked, and what a result means (`backlog/90`, "The programme from here"). Nothing here
is built into an image: the kernel is checked from outside the running system.

**Start with [`invariants/registry.md`](invariants/registry.md).** It is the authoritative list: each invariant, the
production code that keeps it, what checks it, how strongly, and what is not established.

## The layers, and how to run each

| Layer | What runs | Command | Runs on its own |
|---|---|---|---|
| A. Architectural checks | `scripts/commandments.py`, `scripts/syscall_gate_check.py`, the boundary, seam, scope and unsafe checkers | `cargo run -p osdev --release -- build`, or `py scripts/build_gates.py` | every `osdev build` |
| B. Host tests over the real kernel files | `cargo test -p kernel --lib` (unit and `proptest` property tests); `tests/host-ipc` (the real `routing.rs`, `queue.rs`, `names.rs`), whose `#[ignore]`d scenarios must still fail | `py scripts/host_test_check.py` | every `osdev build` |
| C. Bounded model checking | `tests/kani`, over the real capability files | in WSL or Linux: `cd tests/kani && cargo kani` | `.github/workflows/verify.yml`, on a pull request touching `kernel/` |
| C. Deductive proof | `tests/creusot`, against contracts on production functions (rights, `Generation::bump`, copying and deriving a capability, the IPC queue) | in WSL or Linux: `tests/creusot/prove.sh` | by hand, or in the container |
| D. QEMU suites | the CLAUDE.md 22 suites (identity, property, adversarial, chaos, ...) | `cargo run -p osdev --release -- test <suite>` | by hand; x86 QEMU only |
| E. Hardware | the five-board cards recorded beside each fix in `backlog/90` | by hand | none |

The kernel's property tests take more cases with `PROPTEST_CASES=10000 cargo test -p kernel --lib`. The mutation run
of the host tests (about 50 minutes) and Miri (`cargo miri test -p kernel --lib`, Linux or WSL only) run only when
their workflows are dispatched. By hand, mutation is
`cargo mutants --package kernel --config kernel/mutants.toml -- --lib` (without `--config` every mutant runs), then
`py scripts/mutants_check.py mutants.out`, which fails on a new survivor or on a baseline survivor now caught
(`kernel/mutants-survivors.txt` only shrinks).

## Reading a result

Every result in the registry is one of five words, defined at its top: PROVED WITHIN STATED BOUNDS, TESTED - NO
VIOLATION OBSERVED, COUNTEREXAMPLE FOUND, PROOF GAP, NOT EXAMINED. A proof is bounded by what its harness states; a
test is never a proof; an emulator result says nothing about a board. A change that touches an invariant no check
exercises is a coverage gap, and the registry row is where it is written down.

## A failing check

- **A gate** prints what it found and the rule it enforces; fix the code, never the baseline (CLAUDE.md 21).
- **A host test** names the scenario; the `t<N>` files in `tests/host-ipc/tests` say which defect each pins.
- **A proptest failure** prints the shrunk minimal input that breaks the property.
- **A Kani harness** prints a counterexample trace.
  `cargo kani -Z concrete-playback --concrete-playback=print --harness <name>` turns it into a unit test.

`verification/Containerfile` pins the same Ubuntu, Rust toolchain, Kani and Creusot, so a failing proof reruns
exactly; its first lines say how to build and run it.

**The supervisor's policy** is a separate layer, not yet started: [`supervisor/discovery.md`](supervisor/discovery.md) lists what there is to prove and three findings.
