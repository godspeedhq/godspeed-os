# 270. Two cores stopped during a chaos run, in QEMU, once

**Status: OPEN - 2027-01-01.** Seen once, at the end of the `shell` suite, in `chaos max-carnage all-services 2` with the drawn seed 215975681327240:

```
kill: ABANDONED slot 9 - core 2 still using it ... its irqs 15938->15938 ... That core took NO interrupts
kill: slot 11 'block-driver' released by its core - finishing its abandoned kill
KERNEL PANIC ... LIVENESS WEDGE: core 0 made NO progress for 9162414617 counter ticks (1x the 7772445900 allowed);
  it was running task slot 12 'chaos'; since its last stamp it has taken 0 timer interrupts
```

**What points to the PC and not the kernel:** a release build of the shell was compiling on the same PC. In that run one repaint of the console took 479 ms, and in the
next, with nothing else running, 19 and 131 ms. Core 2 came back by itself. Two cores that take no interrupt at the same time is what a PC that does not run QEMU's
threads looks like from inside.

**What is not shown:** that it was so. The next run passed, 334 of 334 with no panic, but it drew another seed, and a seed replays what is killed and not when.

**To settle it:** that seed several times on a quiet PC, then several times beside a compiler. A panic on the quiet PC makes this a kernel bug.

**2027-01-01, the seed again, in QEMU with four cores:** 18 runs in three boots on a quiet PC (about 3 s each), then 36 in three boots while the shell was compiled over and over
with three jobs at low priority (up to 10 s each). All 54 ended with the kernel alive: no panic, no abandoned kill, no stopped core. So it is not that seed by itself. It does not show the
cause: the first time the compiler had more jobs and ordinary priority, and the whole suite had run before it in the same boot. Left open until it is seen again or that is repeated.
