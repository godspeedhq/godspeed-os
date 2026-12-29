# 174: a PC's processor stays at the speed its firmware chose

**Status: OPEN (2026-12-29).** Measured on the Wyse; nothing changed yet.

## What was seen

The Wyse's firmware leaves its processor at 1.5 GHz, and Godspeed never asks for more. The part can do 2.7 to 2.8 GHz: a test kernel
that asked for it at boot, on every core, ran at 1.8 times the speed, measured by the processor's own counters.

`docs/power.md` 15 already has a governor that asks for the full clock while a core is busy and lets it fall when nothing is.
The kernel answers it on the Pi 4 only (`CpuClock`). On a PC the answer is "not here", so nothing happens.

## What it is worth

Not network speed. The slow downloads it was suspected of were `backlog/fixed/172`, and with that fixed the cable is at the speed of the
line at 1.5 GHz. What it would shorten is work the processor itself does: encryption, and the network
driver's copying (3.6 s of a 9 s download at 1.5 GHz, 0.6 s at 2.7).

## What it needs

- The kernel's x86 answer: the lowest and the full ratio, asked for on every core, since each core has a setting of its own.
- An amendment to `CLAUDE.md` 12.3, which says only the Pi 4 answers.
- A look at AMD, whose processors are asked in another way. Until then the T630 goes on answering "not here".
- A look at the processor's temperature under a long load.
