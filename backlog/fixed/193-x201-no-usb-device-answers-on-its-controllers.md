# 193. X201: no USB device answers on its controllers

**Status: FIXED 2026-12-30 - on the laptop: four devices behind its hub answer, and did so again after each of five kills of the driver.** Part of `backlog/178`.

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

It works on the laptop: the hub answers, and behind it the fingerprint reader (`147e:2016`).

## The second fault: the controller stops

Three starts of the driver, three different ends: the reader refused its configuration; the reader refused its address; the reader was bound, and then the hub
itself stopped answering. After the first request that hung, nothing answered again. So it was the controller, not a device.

The controller goes on walking a queue in memory for as long as its schedule runs, finished or not. The driver cleared that queue to build the next request in
it, and stopped the schedule only afterwards. If the controller looks in between, the link to the next queue reads as address 0, and it goes there. The driver
now stops the schedule first, for control and for bulk transfers. The line that says a transfer ran out of time also gives the controller's own state.

The fault was there on every machine with this driver, waiting for the wrong moment.

## On the laptop

| | |
|---|---|
| Starts of the driver | 6 (one at boot, five after `kill ehci`) |
| Transfers that ran out of time | 0 |
| Devices that did not come up | 0 |

`hardware` lists them, and each stands at the same place each time:

```
147e:2016    USB device           -              no driver   on ehci, port 1.3
0a5c:217f    USB device           -              no driver   on ehci, port 1.4
17ef:1005    USB device           -              no driver   on ehci, port 1.5
17ef:4816    USB device           -              no driver   on ehci, port 1.6
```

The first is the fingerprint reader. This controller gives one device to a driver, and the reader is it; several at once, and the second controller, are
`backlog/195`.

## What QEMU can show

Only that a 32-bit controller still works (`osdev test driver-packages`). The laptop is the test of the rest.
