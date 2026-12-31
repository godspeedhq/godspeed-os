# 229. X201: `hardware` says "no driver" for parts an installed package drives

**Status: OPEN - designed 2026-12-31.** Part of `backlog/178`.

`hardware usb` on the X201 shows the webcam as `USB device - no driver on ehci`, while the package `godspeed/thinkpad-webcam` drives it. A PCI part driven by a
package reads the same way, and the count of parts without a driver includes the bridges, which need none.

## The design

- The supervisor's answer to `DEVICES` (`lib/supcmd`) gains two entries, before the USB ports: a part held by a package (its device and its place on the PCI bus)
  and a USB device held by one (vendor and product), each with the package's name. The supervisor knows both already.
- `hardware` shows the package in the DRIVER column. A part a package drives that is on no bus, such as the keyboard controller, has a row of its own.
- A bridge reads "not needed" and is not counted.
- The kernel does not change.
