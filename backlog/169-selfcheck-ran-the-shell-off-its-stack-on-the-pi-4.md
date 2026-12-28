# 169. `selfcheck` ran the shell off its stack on the Pi 4

**Status: OPEN, 2026-12-28. The fix is built, owed the Pi 4.**

## What happened

On the Pi 4 (`9f8d2aac`) `selfcheck` stopped in its hardware part and a fresh prompt appeared. The line it was on:
`hardware report | write /hw_self.txt`. The shell died of a write one page below its stack (`FAR 0x7ffbf960`; the stack ends at
`0x7ffc0000`), and the supervisor started it again. The kernel and every other service carried on.

## Why

The user stack is 256 KiB, and this one line needed more. From the frames in the shell on that image:

| | Bytes |
|---|---|
| Used when the pipe began, measured by the shell in the same run | 132,945 |
| of which `pipe_run` alone | 75,104 |
| `hardware report`, down to its firmware section | 51,424 |
| that section's builder, holding a second copy of its table | 29,216 |
| asking the radio, at its deepest | about 88,600 |
| Total | about 302,000 of 262,144 |

Only a machine with a radio a driver here serves asks that last question, and the deepest part of it runs only when an old reply is
waiting to be cleared or a line has to be logged. In QEMU there is no radio, so the shell suite passes there.

Two things were wrong in the same way, a large value handed back by copy:

1. `pipe_run` held up to four streams of 16 to 24 KiB, because each producer built its own and returned it. That was under every
   pipe, not just this one.
2. The firmware view made its table and then asked the radio, with a copy of the table in its caller as well.

## The fix

- A pipe holds one stream, and a text producer writes into it. Building a table, decoding one, and the last `write` of one each
  have a frame of their own, gone when they are done.
- The radios are asked first, and the table is made from their answers.

| Above the producer | Before | After |
|---|---|---|
| A text pipe | 75,104 | 25,808 |
| A pipe of records | 75,104 | 50,896 |

## What is not closed

`scripts/stack_fit_check.py` bounds one frame, not a path, as it says itself, so it could not see this. By the same count the
deepest path left is `hardware compare` inside a script, about 257,000 bytes if everything on it goes wrong at once.
