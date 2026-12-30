# 191. X201: a USB driver can reach the device another driver was given, if both are on one controller

**Status: OPEN - closed on `ehci` 2026-12-30, in QEMU; `xhci` and `dwc2` still have it.** Found by a security review of `backlog/fixed/190`. Part of `backlog/178`.

## What is wrong

A USB driver is given its controller's driver (`xhci`, `ehci` or `dwc2`) as a peer, and asks it for transfers (`gs::driver::bus`). A request does not say
which device it is about, and the controller's driver does not check: it serves the device it has bound to whoever may send to it. The send capability to the
controller is the whole authority.

So an installed driver for one harmless USB device could work the WiFi dongle that `wifi-usb` was given, and see and send what the machine does over it. The
operator was asked about the harmless device and nothing else. The network question (`docs/network-card-package.md`) is asked of a USB driver on the Raspberry
Pi 2 alone, where the controller itself is the network card.

It takes a signed package whose key the operator trusts, and the other device on the same controller.

## Why it belongs to the X201

One controller there is expected to carry several devices, each with a driver of its own: webcam, fingerprint reader, Bluetooth, and whatever is in the
sockets. Each driver must reach its own and no other.

## The way

The controller's driver gives out a capability for each device, as `fs` does for a file (CLAUDE.md 7.10): the kernel stamps each request with the device it
is for, and it cannot be made up. No kernel change is needed: `docs/usb-device-capability-design.md`. Then a driver holds a device and not a controller.

Asking the network question of every USB driver was considered and not done: it would say of a driver for a serial adapter that it sees the network, which is
the wrong thing to teach an operator to accept.
