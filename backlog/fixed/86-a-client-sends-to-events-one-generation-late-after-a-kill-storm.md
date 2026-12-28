# 86. Some client sends to `events` one generation late for about 30 s after a kill storm

**Status: FIXED (2026-12-28), proven on the Pi 4 (the last section).** Opened 2026-10-13. Moved out of `backlog/fixed/73` when that entry was closed: it was the
residual recorded there as "not this bug", and recorded nowhere else.

## Evidence

Pi 4, 2026-10-04: after `selfcheck`'s own `chaos kill-storm events`, some client went on sending to
the `events` endpoint one generation late for about thirty seconds, in bursts that line up with the
`events` part of `selfcheck`, then stopped:

```
cap::get: ResourceId(116) gen mismatch cap=783 rec=803 liveness=Alive      (31 lines)
```

Nothing failed because of it.

## What is ruled out

- Not the SDK trace path: it reacquires after a failed send.
- Not a lost log line: logs never go to `events` (CLAUDE.md 11.4); only traces and metrics do.

## Candidates, not checked

A long-lived service that talks to `events` directly and is never restarted by the storm, so it keeps
its spawn-time capability: `recorder` and `copier` were the two named at the time.

## Next step

Name the caller before changing anything. The kernel's mismatch line names the resource and both
generations but not the sender; the cheapest discriminator is to log the calling task's name on that
line (one argument at the call site), run `chaos kill-storm events` in QEMU, and read which service it
is. Then that service reacquires on `EndpointDead` the way the SDK trace path does (CLAUDE.md 14.3).

## 2026-12-11: the caller is named, and what QEMU shows

**Done, the step above.** The mismatch line ends with `by=<task>`, the task whose system call held the
stale capability (`capability/table.rs`, through `scheduler::current_task_name`; a lock-free read of
the name table, after the capability lock is dropped). The next sighting names its sender outright.

**The two candidates are ruled out by reading, not by a run.** `recorder` drains `events` through
`gs::call::request_within`, which reacquires by name and resends once on a dead endpoint, and has since
`da78b838` (2026-09-23), before the Pi 4 sighting. `copier` never talks to `events`.

**What a QEMU storm shows** (`osdev shell --cmd "chaos kill-storm events 1" ...`, x86, -smp 4, two
runs). While `events` is dead, `fs` tries it up to ten times (`liveness=Dead`), which is expected: the
name is not registered again until the new instance is up. Once it is (`liveness=Alive`), every client
misses exactly once and then reacquires (`time`, `net-stack`, `shell`, `block-driver`, `nic-driver`,
`console`), **except the supervisor, which missed three times in each run**.
That is a lead, not a cause: thirty lines over thirty seconds from one sender, the Pi 4 shape, did not
happen in QEMU.

**Next step:** the Pi 4, `selfcheck` (whose `40-persist.gsh` storms `events`), and read `by=` on the
repeating line. If it is the supervisor, read where it sends to `events` and whether that path
reacquires (14.3).

## 2026-12-28: it is the supervisor, and it never stopped

`chaos kill-storm events 10` on the Pi 4 (`ae926a7c`): 30 lines from the supervisor, three for each kill, every one with the
capability of the very first `events` (`cap=3`) while the record went from 336 to past 370. Every other sender missed once or
twice and moved on.

The three are the supervisor's own log lines ("died, restarting", "name-map +", "restarted"). A service offers `events` a copy
of each line it logs (`log_copy` in the SDK), for `events log`. That path did not reacquire, on the reasoning that the metric and
trace paths, which share its slot, soon would. The supervisor uses neither. So after the first restart of `events`, no line of
the supervisor's was in `events log` again, and nothing said so. The lines on serial and in the kernel's ring were never affected.

**The fix:** `log_copy` reacquires `events` by name when it finds it dead, and offers the line once more. Not from inside
itself: a reacquire that has to drop another peer's capability logs that, which comes back into `log_copy`, and a second
reacquire there would have removed the capability the first was about to use. A review found that before it ran on a board.

**The proof:** the same storm on the Pi 4 at `9f8d2aac`. The supervisor misses once for each restart and each time with the
capability of the restart before it (`cap=3 rec=39`, `cap=39 rec=43`, ... `cap=71 rec=75`), and its lines are in `events log`.
The same in QEMU.

**Found on the way:** those lines had no owner, because the supervisor never told the trace code its name, so
`events log | where owner=supervisor` found nothing. It does now.
