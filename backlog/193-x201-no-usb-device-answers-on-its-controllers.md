# 193. X201: no USB device answers on its controllers

**Status: OPEN - cause found and fixed in the code 2026-12-30, not yet run on the laptop.** Part of `backlog/178`.

## What was seen

The laptop's USB 2.0 controller (`00:1a.0`, Intel `8086:3b3c`) finds a high-speed device on its first port, resets it, and never gets an answer:

```
ehci: port 1 after reset: PORTSC=0x00001007 enabled=1 -> HIGH-SPEED (hub or HS device on EHCI; ...)
ehci: a control transfer ran out its full budget (device gone?) - parking between polls
ehci: the device on root port 1 did not answer its descriptor
```

That device is on every machine of this kind: the chipset's own hub, which every USB socket is behind. So nothing in any socket could work.

## The cause

The controller says `addr64=1` when the driver starts, and it is the first one here that does: QEMU's says 0, and so does the T630's.

A controller with 64-bit addressing reads five more words after each transfer descriptor and each queue head: the upper halves of the buffer addresses (EHCI
1.0, appendix B). The driver placed its descriptors 32 bytes apart, which is right for the 32-bit form and for no other. So the upper half of each address was
read out of the next descriptor, and the controller was sent to memory that does not exist.

## The fix

Every queue head and descriptor has room for the longer form, and the upper halves are written as zero. Three places were wrong: control transfers, the
keyboard's and hub's polling, and a driver's bulk transfers. Compile-time checks hold the distances. A 32-bit controller sees nothing different.

## What QEMU can show

Only that a 32-bit controller still works (`osdev test driver-packages`). The laptop is the test of the rest.
