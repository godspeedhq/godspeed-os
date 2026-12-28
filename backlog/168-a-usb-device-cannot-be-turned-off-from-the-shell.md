# 168: a USB device cannot be turned off from the shell

**Status: OPEN (2026-12-28).** Built for the Pi 2 and not yet run there. `xhci` and `ehci` are to follow. It follows `backlog/160`.

## What it is for

A dodgy peripheral. One that floods the bus, types on its own or slows the others down can be shut out without unplugging it,
and without losing the rest of the bus.

It is **not** for removing a stick safely, which was the first reason written here. Godspeed needs no safe state before a
device is pulled out: everything that uses one recovers from losing it. So `off` waits for nothing, asks `fs` nothing, and
is the same event as a device pulled out.

## What is built

- **`hardware usb` lists everything plugged in**, whoever drives it. Each USB host sends the supervisor its whole list when it
  changes and when it is asked (`lib/usb/src/devlist.rs`).
- **`hardware <device> off`** goes from the shell to the supervisor to the host, which drops the device and switches its
  socket off. **`hardware <device> on`** resets it and binds it afresh.
- **Who may:** the supervisor obeys only a sender the kernel says held `service_control`, and the host asks the same of the
  supervisor. No kernel change.
- **What is refused:** a chip soldered to the board, and anything that is not in a USB socket. The keyboard is not refused,
  since a replug undoes it.
- A socket the driver switched off itself (`backlog/160`) shows as `off` too, so `on` can be tried before a replug.

## Left

1. Run it on the Pi 2: the keyboard, the stick and the dongle, each off and on.
2. The same for `xhci` (the Pi 4, the VisionFive and x86) and `ehci`.
