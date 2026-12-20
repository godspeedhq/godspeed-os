# examples/roster

A pipe **record producer**: sends a typed `Table`, not text, so the shell's record verbs work on real
fields. Try `roster`, `roster | where role=core` or `roster | sort reverse seat | select name seat`.
Record model: `docs/records.md`; transport: `docs/pipes.md`.

It builds a fixed four-row table with `gs::record` (`seat` is a desk number, not a CPU core), encodes
it with `Table::encode` into `BufSink`, a `RecordSink` over a fixed `[u8; 1024]` that sets `overflow`
instead of growing (CLAUDE.md 26.6.1), sends it in one message over `gs::ipc::peer_at(&ctx, 0)`, then
sends EOT (`0x04`) and yields forever. The contract declares only `log_write`, like `greet`.

The `Table` is the data; the shell's grid and `| to json` are views of it (CLAUDE.md 26.4). Do not
send JSON between stages.

## When changing or copying it

- The shell decodes and renders it in `cmd_roster` and lists its columns in `PRODUCER_COLS`
  (`services/shell/src/main.rs`): adding a column means updating that list. A new record producer
  must be added to `is_record_producer_service`.
- The columns are covered surface: `scripts/surface_check.py` pins them in
  `scripts/SURFACE.baseline.txt`, so removing or renaming one is a recorded break.
- Never let the encode overflow silently. The four rows fit, so this example never reads
  `BufSink.overflow`; a larger table must check it and be chunked, and no chunk may be a lone `0x04`.
- `gs::record` re-exports the SDK's types (`sdk/rust/src/record.rs`); see `stdlib/rust/src/record.rs`.
