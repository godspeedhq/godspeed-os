# 170. Turning the keyboard off left the WiFi dongle dead

**Status: FIXED (2026-12-28), proven on the T630.** Found while testing `backlog/fixed/168` there.

## What was seen

The T630, with the keyboard and the RTL8188CUS dongle each in a socket of its own. After `hardware <keyboard> off` and `on`,
`hardware usb` listed both as running and `wifi-usb` said it was still joined, but every frame sent through the dongle failed
and `net` could not be reached. `restart wifi-usb` cured it.

## Why

`xhci` builds everything again on each change: it resets the controller, then every port with a device in it. The dongle is
reset with the rest and loses its firmware and its association.

Its driver has to be told, so that it starts the chip again from cold. `xhci` gave each binding a new number for exactly that,
but announced a binding only when the device's IDs had changed. The same dongle bound again was never announced.

Any change to another device on the same controller could do this, a keyboard replugged by hand included.

## The fix

`xhci` announces every binding. The driver already compares the number, and the supervisor already takes a repeated report as
one. The notice on the screen still appears only when something was plugged in or removed.

`dwc2` does not need it: it handles one socket at a time and leaves the others alone.

## Evidence

The T630, with the new `xhci` started from a file: the keyboard off and on, and the dongle was started from cold and back on
its network about three seconds after each. `net use wifi` then carried the frames, and `net speed` ran twice over it.

**Not covered:** an installed driver package for a USB device is not sent this notice.
