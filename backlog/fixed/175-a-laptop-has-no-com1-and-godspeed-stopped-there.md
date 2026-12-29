# 175: a laptop has no COM1, and Godspeed stopped there

**Status: FIXED (2026-12-29).** The laptop boots to `gsh>`, and is read and typed on over its network cable.

## What was seen

A ThinkPad X201 started from the network, brought up its 4 cores and stopped. The last line on its screen said the console
input ring was full, with nobody typing.

## Why

It has no COM1. A port that is not there reads as all ones, and one of those bits means "a byte is waiting". The timer
interrupt on core 0 reads for as long as that is so, and never returned. The same fact about COM2 was found and fixed
long ago; every PC until now had a COM1. QEMU with no serial port stops in the same place.

## What was done

- The drain knows an absent port by its all-ones status, and takes at most one ring's worth at a time.
- With no COM1, the kernel's console is the first serial port on PCI, from the first line of the boot. On a machine with Intel
  AMT that is Serial-over-LAN: a serial port the machine's management processor carries over the network cable.
- `scripts/board_console.py open --port amt:<address>` shows it, logs it and types on it, as it does a serial cable.
  `scripts/amt_sol.py` is the client, and works on its own too.

## Tested

QEMU: only a PCI serial port (the whole boot is logged there, and a typed command runs), no serial port at all (the cores
idle, where they were stuck), and an ordinary COM1.

On the X201 itself: the serial port on PCI was found at 0x1808, the whole boot arrived over the network cable, and `about`,
`hardware` and `net` were typed from the PC and answered. The session drops while the machine restarts, and the console opens it
again by itself.

## Left

- The X201's own network chip (Intel 8086:10ea) says "no cable" with one in, so `net` does not work there.
- Its second USB controller is not driven, and the first found no device it could use.

- The raw letters the fault stubs write before any Rust runs still go to COM1 only.
- With no COM1 and several serial ports on PCI, the first is taken.
