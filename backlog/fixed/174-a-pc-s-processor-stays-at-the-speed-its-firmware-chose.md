# 174: a PC's processor stays at the speed its firmware chose

**Status: FIXED - 2027-01-01, on the X201 and the T630.** Found on the Wyse (2026-12-29), whose processor is answered for too but was not connected.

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

## What was done

The kernel's x86 answer is `kernel/src/arch/x86_64/speed.rs`: it reads the processor's own list of speeds, never writes it, and asks every core for the lowest or the highest when `power` says so
(`CLAUDE.md` 12.3). Processors it does not know by model still answer "not here".

`generate 200MiB random seed 7`, which is the processor's work alone:

| | Firmware's choice | Held at the slowest | Now |
|---|---|---|---|
| X201 (Intel, 2010) | 28.8 MiB/s | 14.5 | 28.6 to 28.7, at 2659 MHz; 1197 MHz at rest |
| T630 (AMD, 2016) | 16.0 MiB/s | 12.1 | 16.0, at 2200 MHz; 1000 MHz at rest |

So on these two the gain is at rest. The one that gains at work is the Wyse, which is still owed its look.

- **The X201's highest setting ran no faster than its plain full speed** (26.5 MiB/s). That setting is for one core alone; one step above plain full speed lets the processor choose, and is what is asked for.
- **Its highest setting is not read from a register on that generation.** A trial read of a register the processor has not got stopped the machine as it started.
- The governor's two limits, and why a short job still loses up to a tenth of a second, are in `docs/power.md` 15.
- The temperature under a long load was not looked at. The firmware's own limit on it stands as before.
