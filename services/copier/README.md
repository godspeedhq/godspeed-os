# services/copier/

The service behind `background` (`utilities/55_background.md`, `docs/job-control-design.md`): a job
runner for work that must outlive the prompt. The shell spawns it and sends it one job (`CP_OP_START`);
`jobs` and `foreground` ask where it has got to (`CP_OP_STATUS`, `CP_OP_OUTPUT`). A detachable command
typed at the prompt (`copy` of a file, `delete <dir> recursive`, `drives check`, `drives scrub`) runs as
this job too, unless a job is already live (`run_typed_as_job` in the shell).

Kinds: `KIND_COPY` (stream one file in `IO_CHUNK` pieces), `KIND_DELETE_TREE` (one `fs` request; `fs`
does the walk), `KIND_CHECK` and `KIND_SCRUB` (one `fs` sweep, the verdict rendered here into the shell's
lines), `KIND_CHURN` (sustained writes, so a power cut has something to land in).

**The test for a new kind** is whether the work is a bounded sequence of `fs` requests this service can
describe in a fixed-size row and a 4 KiB transcript (`TRANSCRIPT`). Not whether it is slow, and not
whether it produces output: output waits in the transcript until `foreground` replays it. That rules out
`selfcheck` (a long report that drives other commands), `chaos` (it kills services, authority this
service does not hold), `find` and `run`.

One job at a time: a second `START` while one runs is refused, never queued (CLAUDE.md 26.6).

**Why a task and not shell code:** `docs/job-control-design.md` 4. **Spawned on demand, not restarted**:
it is not in `MANAGED`, because a respawned copier would not know what it was copying. The shell reports
its death as the job `lost`.

**What it holds:** `fs`, its log, and the board's audio driver for the "done" sound (`board::COPIER_PEERS`).
No `console_push` (CLAUDE.md 6.4), no spawn, no network. It can still write to the console through
`log_write`, as every task can; it stays off the prompt only because it never calls `gs::io`. Recorded limit (CLAUDE.md 26.7): the design
describes per-file READ and WRITE caps, but the shell's `spawn` takes only a name, so the real bound is
the whole `fs` peer.

## An interrupted copy deletes its destination

`fs` allocates the whole extent up front, so an interrupted copy would leave a full-size file with an
undefined tail. Cancel and failure both remove it (`discard_partial`) and say so; a failed removal is
reported too.

## Traps when changing it

1. **`Slow` is not `Failed`.** `fsr` maps `gs::Error::OutcomeUnknown` (the deadline passed; `fs` may
   still act) to `Slow`. Only positional reads and writes (`fs_idempotent`) are re-sent, up to
   `CHUNK_TRIES`. A delete, rename or new-file write is never re-sent: a re-send reports failure for
   work that succeeded.
2. **While a check, scrub or tree delete runs, it answers nothing**: it is single-threaded and blocked in
   one `fs` request. The shell reads silence from a live `copier` as busy, not gone.
3. **Talk to `fs` through `gs::fs::Fs`**, which checks and strips the reply tag.

Tests: `osdev test jobs`, part of `osdev test fs-all`.
