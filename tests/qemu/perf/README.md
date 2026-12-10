# tests/qemu/perf/

The committed performance baseline, `baseline.json`. The benchmarks are B1-B10 of CLAUDE.md 22.2 and
the brutal BP1-BP10: `PERF_TESTS` and `BRUTAL_PERF_TESTS` in `osdev/src/validator.rs`, measured by the
`probe` service in perf modes. CLAUDE.md 20 and 21 are the rules they serve: no performance claim without
a benchmark, and no change to the IPC fast path without one.

```bash
osdev test perf              # B1-B10
osdev test perf:B7           # one benchmark
osdev test perf-brutal       # BP1-BP10
```

Each benchmark prints `perf: <ID> key=value ...`. `collect_perf_baseline` keeps the integers from
every benchmark that passed and rewrites `baseline.json` whenever at least one passed, so a filtered
run (`perf:B7`) leaves the file holding that benchmark alone: restore the others before committing.
The brutal run writes under `build/tests/12_PERFORMANCE_BRUTAL/` and is not committed.

**Comparison is manual** (CLAUDE.md 22.2): nothing reads the file back, and its
`regression_threshold_pct` field is inert. The numbers are QEMU cycle counts, comparable only on one
host and QEMU version. B7 is where the capability table's single global lock (CLAUDE.md 7.8) shows
most. Real-silicon numbers are in `tests/hardware/x86_64/5_PERFORMANCE.md` and CLAUDE.md 23.3.
Brutal iteration counts are sized to fit TCG timeouts; they live in `services/probe/src/main.rs`.
