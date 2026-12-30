# 209. Nothing on the screen says a USB device was plugged in

**Status: OPEN - found 2026-12-30.** Seen on the X201 (`backlog/178`), true of every machine.

A memory stick and a WiFi dongle were plugged into the X201's dock and the screen said nothing. The dongle had been found:

```text
ehci: USB device 0bda:8176 on root port 1 > hub port 1 bound for a driver of its own - high speed
supervisor: USB 0bda:8176 attached on ehci, which wifi-usb is not wired to - not started
ehci: the USB device 0bda:8176 bound for a driver of its own is gone
```

Those lines go to the serial log. Only a keyboard or a mouse is announced on the console, so somebody without a serial cable cannot tell a device that has no
driver from a socket that does not work.

**Wanted:** one line on the console for a device plugged in or pulled out, naming it and what drives it, or saying that nothing does. `hardware usb` has the same
facts already.

## What was wrong

`xhci` and `dwc2` have said it for a dongle and a stick since they were written. `ehci` said it for a keyboard and a mouse only, and on the X201 everything is
on `ehci`.

## Built 2026-12-30

```text
 USB: storage connected, driven by godspeed/usb-stick (ehci)
 USB: device 0bda:8176 connected, driven by wifi-usb (ehci)
 USB: storage connected, and nothing here drives it (ehci)
 USB: storage removed (ehci)
```

- `ehci` knows what was plugged in and the supervisor knows what drives it, so the supervisor's message about a driver now carries its name, and a second message says
  that there is none (`lib/usb/src/usbdev.rs`, `encode_driver`). Only a sender that holds `service_control` is believed.
- What was there at boot is not announced, and one that `hardware <device> off` switched off is not announced twice.
- `osdev test driver-packages` pulls a device out and plugs it in, with and without a driver, and reads these lines.

Not yet seen on the laptop.
