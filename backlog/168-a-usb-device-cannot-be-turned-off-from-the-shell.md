# 168: a USB device cannot be turned off from the shell

**Status: OPEN (2026-12-28).** Built and proven on the Pi 2. Built in `xhci` and proven on the Pi 4, the VisionFive and the T630; `ehci` is to follow. It follows `backlog/160`.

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

- The same for `ehci`.

## In `xhci`

`xhci` builds everything again on each change, so a device that is off is one every pass steps over
(`services/xhci/src/sockets.rs`): it gets no slot, no endpoint and no transfer. Its port is not reset, which leaves a USB 2
port disabled. A SuperSpeed port trains itself and its link is left up on purpose: shut, the device would come back as a USB 2
one on the port beside it.

- Its other devices go through a rebuild, as they do for an unplug.
- Two empty reads in a row are needed before a device that is off counts as pulled out.
- A dongle the driver gives up on (`backlog/fixed/83`) shows as `off` too, and `on` retries it.
- `osdev test usb-off` drives it: a stick on a root port, and a keyboard and a mouse with the same IDs behind a hub.

## On the T630 (2026-12-28, `23f29660`)

- **The dongle:** `wifi-usb` was stopped, and started again after `on`.
- **The keyboard** was bound again and types. It left the dongle dead beside it, which is `backlog/fixed/170`, fixed the same day.
- Its disk is not on USB, so no stick was tried.

## On the VisionFive (2026-12-28, `1bda3d5a`)

The dongle, the stick and the keyboard, each off and on, with the others listed as running once each had settled:

- **The dongle:** `wifi-usb` was stopped, and after `on` it was back on its network.
- **The stick:** `read` said that storage was unavailable, and after `on` the file written before it read back.
- **All three off at once:** the cable stayed up. The keyboard came back alone, and `restart xhci` brought back the rest.
- With all of them off, `xhci` looks behind the hub again every 2 s and says so each time, as it does for a hub with nothing
  plugged in. It stops when one is on.

## On the Pi 4 (2026-12-28, `ae926a7c`)

- **The stick** was switched off after a file was written to it. `read` said that storage was unavailable, and the cable stayed
  up. After `on` the file read back.
- **The dongle:** `wifi-usb` was stopped. After `on` it was back on its network in 4 seconds.
- **The keyboard,** and all three off at once. One came back alone, and `restart xhci` brought back the rest. It types.
- `chaos max-carnage xhci 60 yes verify pace 1500` hung the dongle (`backlog/160`). `xhci` switched off that one socket and
  said so, `on` answered that the dongle did not reply, and it stayed off. The storm's verdict was PASS.
- **A silent device is slow to give up on.** The controller holds each try for about 1.8 s, and it is tried three times, so
  each pass keeps the disk and the keyboard waiting for about 6 s. It is bounded: two passes, and one more if the socket is
  seen to change. A shorter limit on the command was tried and gained nothing, because the abort then waits instead.
- **After `restart xhci` such a device is not listed,** since nothing has read what it is. The log names its port.

## On the Pi 2 (2026-12-28)

Each device was switched off and on once, with the others listed as running throughout:

- **The WiFi dongle.** The network stayed up on the cable, `wifi-usb` was stopped, and after `on` it joined again by itself.
- **The stick**, straight after a file was written to it. While it was off, `read` said that storage was unavailable. After
  `on`, `fs` mounted it again and the file was there.
- **The keyboard.** It was bound again in under two seconds, and typed.
- **The ethernet chip** was refused, as soldered to the board.
