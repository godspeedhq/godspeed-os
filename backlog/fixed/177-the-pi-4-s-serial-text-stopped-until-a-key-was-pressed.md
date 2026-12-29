# 177. The Pi 4's serial text stopped until a key was pressed

**Status: FIXED (2026-12-29).** In the kernel, proven on the Pi 4.

## Seen

Raspberry Pi 4, 2026-12-29, over serial. `status` stopped part-way down its table and went on only when the next command was typed:
2 of 14 runs, and once before that. `serial: log lines lost to a full ring` was printed too, and rows were missing. The board itself
was not held up, and its screen does not use this path.

## Cause

Text for the serial wire goes into a ring in the kernel (`kernel/src/arch/aarch64/mod.rs`). Whoever writes next sends up to eight
pieces of it. Nobody else did, so when the last writer stopped with more than that waiting, the rest stayed there until something
wrote again. It has been so since the ring was added, 2026-09-02, and its comment said as much.

The missing rows are a second fault. The ring holds 256 lines, and the shell writes a table a cell at a time, each cell taking a
line's place. A few milliseconds of another core's line on the wire were enough for one table to overflow it.

## Fix

1. A core with nothing to run sends one waiting line each time round its idle loop, and sleeps when there is none.
2. Console text that carries on an unfinished line joins it in the ring, so the ring holds lines.

The first alone, on the board: nothing waited for a key any more, and more was lost than before, 40 reports in 26 runs of `status`,
because the idle cores took the wire between the shell's pieces.

Both, on the board: 40 runs of `status`, every one finished and nothing lost.

## Left

- The Pi 2 keeps its kernel log lines in a ring of the same shape (`kernel/src/arch/arm/mod.rs`). It has not been seen to stop there,
  and is not changed.
