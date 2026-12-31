# 229. X201: `hardware` says "no driver" for parts an installed package drives

**Status: FIXED 2026-12-31 on the X201 and the T630.** Part of `backlog/178`.

`hardware usb` on the X201 shows the webcam as `USB device - no driver on ehci`, while the package `godspeed/thinkpad-webcam` drives it. A PCI part driven by a
package reads the same way, and the count of parts without a driver includes the bridges, which need none.

## The design

- The supervisor's answer to `DEVICES` (`lib/supcmd`) gains two entries, before the USB ports: a part held by a package (its device and its place on the PCI bus)
  and a USB device held by one (vendor and product), each with the package's name. The supervisor knows both already.
- `hardware` shows the package in the DRIVER column. A part a package drives that is on no bus, such as the keyboard controller, has a row of its own.
- A bridge reads "not needed" and is not counted.
- The kernel does not change.

## What is left without a driver

On the X201 one part, `00:16.3`: the management engine's serial line, which the kernel itself uses as this laptop's console. On the T630 three: the memory sticks' bus
(`backlog/fixed/234`), the sound that goes with the picture (`backlog/236`) and the security processor (`backlog/not_required/237`).

Since 2026-12-31 the T630's memory sticks' bus names its driver too. That driver holds the device by kind and not by its place on the bus, so nothing joined the two, and the view showed the chip
without a driver and the driver on a row of its own.
