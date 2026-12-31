# 230. X201: the blue Fn keys, and the light over the keyboard

**Status: OPEN - 2026-12-31.** Part of `backlog/178`.

Fn with another key is to do what is printed in blue: screen brightness (Fn+Home, Fn+End), the keyboard's light (Fn+PgUp), sleep, the radio, the other screen,
and the volume and microphone buttons.

## What is known, from other systems' sources and not yet from this laptop

- The Fn keys do not come through the keyboard controller as letters do. The laptop's **embedded controller** sees them and raises an event, which is taken with
  the command 0x84. The kernel refuses that command today (`docs/embedded-controller.md`).
- The light is one bit of the embedded controller's register 0x3B (coreboot's `ec.asl` for this family, which it calls `KBLT`). Changing it is a write, command
  0x81, which the kernel refuses because the same command can stop the fan. Reading it is allowed today.
- Linux finds the same key presses a second way on these machines: some leave a mark in the clock chip's memory (its ThinkPad driver):
  0x57, 0x58, 0x59, 0x5E and 0x60.
- The firmware may do the light and the brightness by itself when no system has asked for the events.

## Order of work

1. Read, while each key is pressed, what changes in the embedded controller's registers. It needs somebody at the keyboard, and no new authority.
2. If the firmware does a key by itself, say so here and leave it.
3. For the rest, a decision for the operator: the kernel allows 0x84, or a write to register 0x3B alone, and never the fan's 0x2F.
