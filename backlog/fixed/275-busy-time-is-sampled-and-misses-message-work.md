# 275. Busy time is sampled, and work that ends in a wait is missed

**Status: FIXED - 2027-01-01, on the X201 and the T630.** Found while measuring `backlog/fixed/174`.

## What was seen

The X201 held at its slowest speed, the cores' shares of busy time added (`power`, one look a second):

| | Share of one core |
|---|---|
| Nothing running but the console's own line | 25 to 31% |
| `generate 24MiB`, which took twice as long as at the fastest speed, so the processor was the limit | 26 to 31% |

So a machine working as hard as it can looked like one at rest. The governor of `docs/power.md` 15 had nothing to go by, and `observe` showed the same wrong numbers.

## Why

The kernel gave a whole count to whoever a timer tick found running. Interrupts are off inside a system call, so a tick that comes due there is taken when it ends. When the call ended in a wait,
which is what a service does after each message, the tick found the core idle, and the copying of the message was nobody's.

## What is done

The time is counted and not sampled: at every switch and every tick the core reads the processor's counter and charges what passed to the task it was running (`charge_time` in `kernel/src/task/scheduler.rs`).
One counter read and two additions to each switch. InspectKernel query 6 and a task's `run_ticks` are now in the counter's ticks; query 7 is still the count of scheduler quanta, which `cores ticks` shows.
It is accounting of what the scheduler already does: no policy, no new query.

## Seen

| | At rest | `generate` at work |
|---|---|---|
| X201 | 0 to 4% of one core, all four added | 110 to 220% |
| T630 | 0 to 4%; 6 to 7% with `observe` running | the same order |

It also settled a wrong suspicion: the T630's USB service looked busy for a quarter of a core while nothing was going on. It is at 0%. The ports to the Pis and the VisionFive have the same change and were
not run on a board.
