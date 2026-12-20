# services/recorder/

Drains the `events` log to a file, so a capture outlives the screen. Driven only by the shell's
`events persist start|stop|status` (`utilities/47_events.md`, `docs/observability.md` 9b), over three
ops on its own endpoint: `REC_OP_START`, `REC_OP_STOP`, `REC_OP_STATUS`. It needs `events` (the source,
read with a cursor) and `fs` (the destination), and nothing needs it.

**Why not part of `events`:** a file write is a request/reply to `fs`, and `events` is a single-threaded
loop; waiting on a sick disk it would stop draining, and every service's traces and metrics would
overflow its queue (CLAUDE.md 8.5) exactly when they matter. Nothing depends on `recorder`, so its
stalls cost nothing. A service that reports a storage failure must not be downstream of storage
(`docs/logging.md`).

**Spawned on demand, never at boot, deliberately not restarted.** A respawned recorder would not know its
target path. So it is not in `MANAGED`, and a capture opens with a header line and closes with a footer:
a file with no footer says the recorder died. Every line also reached serial and the kernel ring first
(CLAUDE.md 11.4). A `sticky` capture is resumed after a reboot by the shell at startup (`sticky_resume`,
recorded in `/system/services/events/sticky`), not by a restart.

**Bounded by construction.** `fs` allocates a file's whole extent up front (`OP_WRITE_NEW`), so a capture
is a fixed size chosen at start. `PIECES` files rotate, so total disk use is the budget. It rotates rather
than stops (stopping would keep the start of a session and lose the crash at its end), and rotation
renames: the path asked for is always the newest piece, `<path>.1` the one before. Coverage is measured,
never promised: `status` reports the real fill rate and what the budget covers at it.

## Traps when changing it

- **The file must be zero-filled.** `OP_WRITE_NEW` writes no data blocks, and `fs` refuses to read a
  block whose stored CRC is zero. A test must assert the capture reads back, not only that bytes were
  written.
- **The fill is incremental** (`fill_step`, `FILL_CHUNKS_PER_TICK`): `start` answers at once and `status`
  says `preparing` until done. While preparing, the loop polls (`gs::ipc::try_recv`) rather than parking
  for `DRAIN_MS`, or the fill crawls. Never block a caller on unbounded device I/O.
- **Every reply echoes the op it answers at byte 1** (`reply_op`); the shell refuses a reply that answers
  a different question. Keep the echo in any new reply.
- **The header and footer are written in the on-disk form** (`recorder: ...`); every other line arrives as
  `owner US text` and is converted. A test must match the whole line, since the recorder's own log line
  also comes back through the drain.
- **Talk to `fs` through `gs::fs::Fs`**, which checks and strips the reply tag.

Tests: `osdev test sticky` (a capture across a reboot) and `osdev test fs-twoclient` (part of
`osdev test fs-all`).
