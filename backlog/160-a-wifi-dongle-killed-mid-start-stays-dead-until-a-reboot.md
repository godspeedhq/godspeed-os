# 160: a WiFi dongle whose driver is killed while starting it stays dead until a reboot

**Status: OPEN (2026-12-27).** Seen on the VisionFive 2, in 4 of 18 all-services storms (`backlog/155`), and on the
Pi 4 before (`backlog/fixed/83`).

## What is known

- The hub sees the dongle, resets its port, and the port comes up at high speed. The dongle then does not answer the
  command that gives it an address. Each of three tries is given up after about a quarter of a second.
- The three tries share one port reset.
- The wait is a count of looks, not a time.
- A reboot brings it back. Cutting the hub port's power did not, nor did cutting the root port's.
- Killing `wifi-usb` or `xhci` by hand 22 times did not cause it. Only the storm does, which kills them again while they
  are still starting.
