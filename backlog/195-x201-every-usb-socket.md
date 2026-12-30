# 195. X201: every USB socket, on both controllers

**Status: OPEN - found 2026-12-30.** Part of `backlog/178`, and the second step of `backlog/191`.

The laptop has two USB 2.0 controllers (`00:1a.0` and `00:1d.0`), each with a hub of the chipset's own behind its first port. The `ehci` service is one program
and drives one controller, so what is behind the other does not exist for GodspeedOS. And each controller's driver gives a driver of its own to one device
only, while this laptop has several inside it: the webcam, the fingerprint reader, Bluetooth.

## What it needs

1. Which device is behind which controller (`backlog/fixed/193` has to work first).
2. A second instance of `ehci` for the second controller, or one program with both.
3. Several devices for each, each with its own capability (`docs/usb-device-capability-design.md`, section 6). **Built 2026-12-30 for `ehci`:** eight for each
   controller, tested in QEMU with two (`osdev test driver-packages`).
4. A stick in a socket seen as a disk: `ehci` binds no storage today, only `xhci` does.
