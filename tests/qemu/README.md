# tests/qemu/

Guides and committed baselines for the QEMU suites. No test source lives here: the suites are
`TestSpec` tables in `osdev/src/validator.rs` (CLAUDE.md 22.2, 22.3). They boot the whole OS, so they
are integration tests, not unit tests. `tests/README.md` lists the suites and how to run them.

| Path | Holds |
|------|-------|
| `identity/` | Map from each CLAUDE.md 22 Test to its case or subcommand |
| `harness/` | Guide to the harness (`osdev/src/qemu.rs`, `osdev/src/validator.rs`) |
| `perf/` | `baseline.json`, rewritten by `osdev test perf` |
| `12_PERFORMANCE_BRUTAL/` | An old committed brutal-perf baseline; runs write their own under `build/tests/` |
| `4_STRESS/`, `5_PERFORMANCE/`, `6_ADVERSARIAL/`, `14_CHAOS_BRUTAL/` | Empty placeholders; runs log to `build/tests/` under the same names |
| `post_v1/` | READMEs for static analysis, mutation testing and the kernel's host property tests |

Each case boots with `-smp 4` (the chaos cases that degrade the machine use fewer) and is judged from its serial log. A case failing for a compile error or
a harness bug is a test failure, not a kernel failure (CLAUDE.md 22.4).

Under TCG (no `/dev/kvm`: Windows, nested VMs) every timeout is scaled by `timeout_scale()` in
`osdev/src/qemu.rs`, overridable with `GODSPEED_TIMEOUT_SCALE=<n>`. The GitHub workflows that run
these suites are `workflow_dispatch`-only: nothing runs them on a push.
