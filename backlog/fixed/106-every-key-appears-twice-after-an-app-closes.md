# 106. Every key typed on an x86 keyboard appears twice after an app has closed

**Status: FIXED (2026-12-12),** `9c098867` on `feat/v1-groundwork`. Verified on the Wyse the same day: on
its own keyboard after `selfcheck` (673 run, 0 failed), `dir`, an up arrow and `let gw = 192.168.11.1` /
`echo $gw` each appeared once on serial, and the recalled `dir` printed no `[A`.

## What happens

On the Dell Wyse, typing on its own USB keyboard after `selfcheck` put every character on the console twice
(`lleett  ggww`, `ddiirr`), and arrow keys appeared as `[A`, `[D` and `[3~`. The lines the shell read were
right (every command ran as typed); only the echo was doubled. The `selfcheck` line typed before it was not.
Found while testing `backlog/fixed/105` on the Wyse; typing was on the physical keyboard, not the serial terminal.

## Why

Two things echo a key on x86, and only one is meant to be on at a time:

- the kernel, in `console_push_byte` (`kernel/src/arch/x86_64/mod.rs`), for each printable byte a USB keyboard
  driver pushes, while `CONSOLE_ECHO_ENABLED` is set; and
- the shell, which turns the kernel's echo off when it starts and echoes what it reads itself, so that an
  arrow key's `ESC [ A` is swallowed rather than printed.

`gs::app`'s `App::close` turned the kernel's echo back ON as it gave the console back
(`stdlib/rust/src/app.rs`). From then on both echoed. `selfcheck` runs a test app (`selfcheck-app`), which is
why the doubling starts after it.

Only x86 shows it: it is the one port whose kernel echoes (`set_console_echo` is a no-op on the others), and
the kernel echoes only keys a keyboard driver pushes, not the serial bytes QEMU's `-serial stdio` delivers. So
the Pis, the VisionFive and every QEMU suite could not see it.

## The fix (`9c098867`)

1. `App::close` leaves echo off.
2. The shell turns the kernel's echo off again after every command, rather than trusting the program that last
   had the console.

## Closing it

On the Wyse (or the T630), on the machine's own keyboard: `selfcheck`, then `dir` and an up arrow. Each
character appears once, on the screen and in the serial log, and no `[A` is printed.
