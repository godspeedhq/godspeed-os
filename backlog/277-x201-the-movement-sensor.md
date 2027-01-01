# 277. X201: the movement sensor

**Status: OPEN - 2027-01-01, designed; to be tried with somebody at the laptop.** Part of `backlog/178`.

ThinkPads have a sensor that feels the laptop fall, meant to park a spinning disk. This one has an SSD, so what is left is knowing how the laptop is held, and that it moved.

## How it is asked

The embedded controller answers for it, through a second set of ports: status at 0x1604, and sixteen bytes at 0x1610 to 0x161F, where a command is written and its answer is read.
Linux's `hdaps.c` and the tp_smapi project's `thinkpad_ec.c` and `hdaps.c` are the record of it, and the last of these lists the X201 (axes swapped, one inverted).

| First byte, and what follows | Meaning |
|---|---|
| 0x13 | does it have a sensor |
| 0x17, 0x81 | a check made before use |
| 0x14, 0x01 | sensor on |
| 0x10, rate (2 bytes), smoothing | how often it is read |
| 0x11 | the newest reading: both axes, a temperature, and whether a key or the pointer was touched |

The same ports take other commands, for the battery's charging among them, so a driver cannot be given the ports.

## The shape

One more kind for `DevicePort` (CLAUDE.md 12.3), for the movement sensor: a command is one of the five above and nothing else, and the kernel writes its bytes whole. Status is read, and the answer byte by byte.
A package asks and shows it.

## Why not unattended

`thinkpad_ec.c` says that a second command sent before the controller has begun to answer the first "may cause an EC hang due to firmware bug". That controller runs the fan, the charging and the
power button. The order is known and can be held to, but the first trial is for when somebody can switch the laptop off at the battery.
