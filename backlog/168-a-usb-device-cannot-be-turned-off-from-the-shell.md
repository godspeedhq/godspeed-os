# 168: a USB device cannot be turned off from the shell

**Status: OPEN (2026-12-28).** Built and proven on the Pi 2. `xhci` and `ehci` are to follow. It follows `backlog/160`.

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

The same for `xhci` (the Pi 4, the VisionFive and x86) and `ehci`.

## On the Pi 2 (2026-12-28)

Each device was switched off and on once, with the others listed as running throughout:

- **The WiFi dongle.** The network stayed up on the cable, `wifi-usb` was stopped, and after `on` it joined again by itself.
- **The stick**, straight after a file was written to it. While it was off, `read` said that storage was unavailable. After
  `on`, `fs` mounted it again and the file was there.
- **The keyboard.** It was bound again in under two seconds, and typed.
- **The ethernet chip** was refused, as soldered to the board.
