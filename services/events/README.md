# services/events/

The observability sink: an IPC trace ring, a fixed metric table and a window of log copies, all
volatile, served to the `events` and `trace` utilities (`utilities/47_events.md`). Restartable, not in
the TCB. `src/main.rs` is the whole service; the wire format is `gs::trace::wire`. The design is
`docs/observability.md`.

## Logs never pass through it

`ctx.log()` is a syscall that writes the kernel ring and serial directly (CLAUDE.md 11.4), so logging
works while `events` is dead. What reaches this service is a best-effort copy sent afterwards. Never
invert that: observing a failure must not depend on a service that can fail. Boot lines from before it
starts are on serial and in `events log boot`.

## What it holds

All three are fixed-size (CLAUDE.md 26.6.1); none grows:

1. **The trace ring** (`RING`): request/reply events from services whose spawn request gives them a
   send to `events` (`ipc_send = ["events"]` in the contract, CLAUDE.md 13.6). Full overwrites the oldest and counts it. The instrumentation is in `gs::trace`, because
   the emitter knows its peer and opcode and the kernel must not (CLAUDE.md 26.10).
2. **The metric table** (`METRICS`): fixed slots keyed by `(owner, name)`. Full is refused and counted.
3. **The log window** (`LOG_BYTES`): a byte ring, read with `events log`.

It drains and drops anything it does not recognise, so a flood cannot leave its queue full for ever.
Replies go out non-blocking and the reply cap is reclaimed, so a reader that went away cannot stall it
(CLAUDE.md 8.9).

Its own rows (`ring.recorded`, `ring.dropped`, ...) are written into its table at read time, never sent
to itself. Its own death is reported by the supervisor's death record and serial.

## No durable storage, ever

A file write blocks on `fs`, and a blocked receive loop stops draining, so it would drop events on a
sick disk exactly when they matter. Persistence is `services/recorder/` (`events persist`).

## Restart

Spawned first, retried once; a failed spawn degrades observation and panics nothing (CLAUDE.md 11.3).
In `MANAGED`; a respawn starts empty. The recovery work falls on the publishers: the publisher side
(`gs::trace`, over the SDK's `ServiceContext`) reacquires the sink, resends the sample that found it
gone and republishes `msgs.received` (`docs/observability.md` 13). A missing row looks
exactly like a dead service, so a mistake there is silent.

The contract places it on core 2, off the shell's core 0: every trace event wakes it.
