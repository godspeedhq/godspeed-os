# 230. X201: the blue Fn keys, and the light over the keyboard

**Status: OPEN - 2026-12-31. The firmware does the light, dimming, volume and mute by itself; the other keys need a decision.** Part of `backlog/178`.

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

## What the laptop answered (2026-12-31)

A trial driver looked at all the chip's registers every 0.7 seconds while each key was pressed, and somebody watched the laptop.

| Key | What happened | Who does it |
|---|---|---|
| Fn+PgUp | register 0x3B went 0x10, 0x12, 0x10: its light bit on, then off | the firmware |
| Fn+End, and the volume and mute buttons | the screen dimmed, the volume changed and was muted | the firmware |
| Fn on its own | code e0 63 at the keyboard controller, and bit 0 of register 0x46 while it is held | |
| Fn+F3, F5, F7, Space, the microphone button, ThinkVantage | nothing seen to change | nobody, as far as seen |

**The lamp over this laptop's keyboard does not light,** under Windows either. The chip says that it is on. Most likely the lamp or its cable is broken.

**The kernel was changed to allow both commands, tried, and changed back before it was committed.** It let 0x84 through, and 0x81 for register 0x3B alone, on an X201 alone, for the light's bit
alone. The light went on and off as the driver asked. It is not kept, because it gave nothing: the firmware already does the light by its key, and 0x84 never had an event to
give. The chip's event bit never stood in any look, so the firmware most likely takes each event first, as it does until a system says that it wants them.

## What is left

The goal is that every key of this keyboard does its work. The keys in the last row are left, and there are two ways to hear them:

1. **The clock's battery-backed memory, read only.** Linux's `thinkpad_acpi.c` (its hotkey_read_nvram) reads five bytes there, at 0x57 to 0x60, where a ThinkPad's firmware flips a bit for some
   keys: ThinkVantage, zoom (Fn+Space), the other screen (Fn+F7), hibernate (Fn+F12), the light, the brightness and the volume. Whether an X201 keeps them is not known until it is read.
   They hold nothing for Fn+F3, Fn+F5 or the microphone button. The kernel would have to let a driver read those five bytes, and no others.
2. **The ACPI handshake,** which the kernel makes today only to turn the machine off. Then the events should come through 0x84. The firmware may stop doing the light, the brightness and the
   volume, which would then be ours to do, and what else it stops doing is not known.

The first changes nothing in the machine, so it is the one to try first. Neither is decided.
