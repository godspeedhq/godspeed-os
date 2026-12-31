# 228. X201: USB memory sticks

**Status: OPEN - a stick in the dock is read, 2026-12-31. The driver killed, and the stick pulled out, are still to be tried.** Part of `backlog/178`.

`ehci`, which has every USB socket of the laptop and its dock, serves no disk. It gives one to a package's driver, like any other device
(`docs/usb-device-capability-design.md`). Two packages in the X201 repository: `usb-stick`, the driver, and `stick`, the command that asks it.

The driver **reads and cannot write**. The five commands it can say to a stick are: are you ready, why not, who are you, how big are you, and read.

## In the dock, 2026-12-31

```
gsh> stick
Sharkoon Extreme, release 1.00, 15288 MiB in blocks of 512
PART   FIRST BLOCK       MIB  KIND
1             2048        62  EFI system

gsh> stick speed
read 30996 KiB in 1500 ms: 20.1 MiB/s
```

## What it does not do

- One model of stick, by its number (`1f75:0902`). A package's contract names one device, and another stick needs its own line there.
- The files on it. They need a file system for FAT, which GodspeedOS does not have.
