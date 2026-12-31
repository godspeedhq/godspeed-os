# 233. T630: which monitor is connected

**Status: FIXED 2026-12-31 on the T630.** `hardware` said `no driver` for the graphics chip, 00:01.0, `1002:9874`. A driver now says which ways out for a
picture the machine has, which are on, what is drawn, what is sent, and which monitor is on each. The picture stays the firmware's, drawn on by `console`.

## What it is

`carrizo-display`, a package in the drivers' own repository, made with `godspeed new driver --pci 1002:9874 --class 030000`. It is given the chip's registers and
nothing else: no memory of its own, no interrupt. A device given without memory is not confined and its bus mastering is not touched, when it starts or when it dies
(`kernel/src/task/mod.rs`), so the picture cannot be lost by the driver's coming and going.

The first version only read. Its answer decided the second: the first way out runs in the DVI way, through an HDMI adapter, so the monitor describes itself on
the two-wire bus in the cable and not on DisplayPort's side channel.

## Seen on the T630

```
carrizo-display: ready, 1 output(s) on, sending 1920x1080, 86350 pictures so far
carrizo-display: output 1 is on, shows 1024x768, monitor EXAMPLE, likes 3840x2160, 1872x1053 mm
carrizo-display: output 2 is off, shows -, monitor -, likes -, - mm
```

- The monitor's description came whole at the first try. Its name is changed here.
- Killed, it was started again, and 544 pictures had been sent in the 9 seconds between the two starts: 60 a second, none missed.
- GodspeedOS draws 1024x768 and the chip stretches it to 1920x1080.

## Not done

- A monitor plugged in by DisplayPort alone answers on the side channel, which the driver does not speak. It says `not read`.
- Outputs 2 and 3 had nothing plugged in, so their numbers are taken and not seen.
- `display`, the command, asks the X201's driver only: `backlog/235`.
