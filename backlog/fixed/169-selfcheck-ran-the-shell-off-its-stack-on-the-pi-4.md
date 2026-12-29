# 169. `selfcheck` ran the shell off its stack on the Pi 4

**Status: FIXED, 2026-12-28, on the Pi 4: `selfcheck` runs to its end, 693 ran, 0 failed, 1 skipped.**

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

## The second one, in the package manager

With that fix (`c8cc3f66`) the same line wrote its 6,684 bytes, and the shell's own measure when a pipe begins fell from 132,945
to 82,945. `selfcheck` went on to its last part and stopped again, this time in `godspeed-pm`: `godspeed search selfcheck` ran
that program off its stack while it set up a secure connection, at the same address each time. The shell waited its 120 s for an
answer and went on.

Again large values held for longer than they were used:

- `service_main` kept a second copy of the answer's table under every command, because sending the answer took it by value.
- `search` and `list available` made their table in the frame that then opened the connection, and its spare copy stayed there.

| Frame | Before | After |
|---|---|---|
| `service_main` | 62,992 | 32,624 |
| the listing | 24,880 | 64 |

## The wait that made it look like a hang

The shell waited its whole 120 s for a package manager that was dead, and again for the next command, so `selfcheck` seemed to
stall. It now looks every 5 s whether the program is still running. On the Pi 4, with the package manager still crashing,
`godspeed search selfcheck` was answered 5.4 s after the crash: `pipe: 'godspeed-pm' ended before it finished answering`.

## The third, found by counting every command

At `7d7f63af` the search passed and the packages part ran on to `godspeed install <file>.gsp`, where the shell ran off its stack
again. So the deepest path of every command was totalled from the binary on the board, by adding up the frames along its calls,
and the worst were all the same thing: reading an answer into a table took 70 KiB of stack to make a 25 KiB table, at the
deepest point, under callers that already held two to four of them. A table is now read into the one its caller has
(`Table::decode_into`), and one answer has one table.

| The deepest path below the command | Before | After |
|---|---|---|
| `godspeed cleanup` | 261,152 | 105,696 |
| installing a package with what it needs | 226,272 | 170,048 |
| installing a package file | 212,608 | 107,216 |
| a `godspeed` report | 161,840 | 105,616 |

`selfcheck` itself uses about 58,000 above a command.

## The last failure was the script's

At `16faae9f` nothing crashed: 684 ran and one failed, a `mkdir /sc`. The part before it starts `background drives scrub`, and a
scrub is one request to `fs` for its whole length, by design. The card has 27,530 blocks to verify, which took 5.4 s; the next
part's `dir /sc` gave up after 5 s, so the folder it should have cleared was still there. QEMU's disk is too small to show it.
The part now waits for its scrub to end, up to 180 tries a second apart, and then checks that it is `done`.

The run that passed was the image of `16faae9f` with the shell replaced by one carrying that script. The skip is a driver for
a device only QEMU has.

The VisionFive 2, which also has a radio of its own, passed as well (`1bda3d5a`): 691 ran, 0 failed, 1 skipped.
So did the T630 (`23f29660`, `xhci` replaced by the one of `backlog/fixed/170`): 677 ran, 0 failed, 1 skipped.

## What is not closed

While a check, a scrub or a recursive delete runs, `fs` answers nobody else, and a command that waits 5 s says `storage
unavailable` when the disk is only busy.


`scripts/stack_fit_check.py` bounds one frame, not a path, as it says itself, so it could not see this. By the same count the
deepest path left is `hardware compare` inside a script, about 257,000 bytes if everything on it goes wrong at once.
