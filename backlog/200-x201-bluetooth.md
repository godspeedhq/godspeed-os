# 200. X201: Bluetooth

**Status: OPEN - the adapter is driven; a scan is not seen to work yet.** Part of `backlog/178`.

The laptop's Bluetooth is a Broadcom adapter on USB, `0a5c:217f`, on the same controller as the fingerprint reader and the webcam. It needs
`ehci` to give several devices to several drivers, and its interrupt endpoint, on which it reports everything (`docs/usb-device-capability-design.md` 6).

Two packages in the X201 repository: `thinkpad-bluetooth`, the driver, and `bluetooth`, the command that asks it.

## On the laptop, 2026-12-30

```
ehci: USB device 0a5c:217f on root port 1 > hub port 4 bound for a driver of its own - full speed, address 111, interface class 0xe0
ehci: 0a5c:217f given to its driver, and to nobody else
thinkpad-bluetooth: ready, Bluetooth 2.1 by Broadcom, on ehci
```

Killed, it came back and said the same.

## What is left

- A scan that finds a device: `backlog/fixed/199` ended the first one.
- Pairing, sound and keyboards over Bluetooth are not part of this. They are a layer GodspeedOS does not have.
