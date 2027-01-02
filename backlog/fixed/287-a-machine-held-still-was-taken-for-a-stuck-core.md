# 287. A machine held still from outside was taken for one with a stuck core, and stopped

**Status: FIXED** 2027-01-02, in QEMU. Seen first on 2027-01-01 in `osdev test jobs` at `e4bb3dcb`, and again the next day in `osdev test driver-packages`.

## What was seen

Everything after one command timed out, and QEMU used no more processor time. The first time, the serial output was lost. A suite writes it out at the first timeout since then, and the second time it said:

```
KERNEL PANIC: panicked at kernel/src/task/scheduler.rs:2304:21:
LIVENESS WEDGE: core 0 made NO progress for 14288793481 counter ticks (1x the 7773690600 allowed); it was running task slot 8 'block-driver'
```

## Why

Every core records each tick, and looks whether another has been silent for 3 seconds. The alarm came after 5.51 seconds, and a core that looks every 10 ms raises it at 3.0. So the core that looked had been away as well. The memory of the stopped machine, read through QEMU's monitor, says so: core 1 had last run 5.40 seconds before, core 0 5.51.

The PC had held the whole emulated machine still, and the cycle counter went on meanwhile. The first core to come back found the other silent and called it stuck. What made the PC do so is not known. The first time left no log, and is taken to be the same.

Holding QEMU's process still for 4 seconds stopped the old kernel, at the first try; the new one is held for 1, 4, 6 and 8 seconds and goes on. On a real PC, firmware that takes every core for so long would do the same; that has not been seen.

## What was done

A core that finds that it has itself not run for half the limit says so, and gives every core a fresh start, since it cannot judge them on a time it did not see. A core that is really stuck is caught one limit later. The decision is `was_away` and `silent_for` in `kernel/src/clock.rs`, tested on the PC with the figures above.

What it does not do: a machine held still again and again, for more than half the limit each time, puts off the alarm each time. Each is said in the log.
