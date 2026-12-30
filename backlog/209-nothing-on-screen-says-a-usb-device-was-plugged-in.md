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
