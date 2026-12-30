# 211. X201: a driver that asks for more memory than at its first start is refused

**Status: OPEN - found 2026-12-30 upgrading the WiFi driver.** Part of `backlog/178`.

`intel-6200` 0.2.6 asks for 2 MiB of memory for its card where 0.2.5 asked for 1. The upgrade was refused and the old version put back, which is right. What the
operator is told is not enough:

```
start  godspeed/intel-6200 0.2.6  the kernel refused to start it: InvalidArgument - the version installed before is back, and running
```

The reason is in the log alone: the kernel sets a device's memory aside at its first start since boot, keeps it for every later start, and gives no more.

A restart of the machine does not help by itself: the installed version, the old one, starts first and settles the size again. What works is to uninstall
the driver, restart the machine and install the new version.

To decide: say that in the message; or let an upgrade be recorded and take effect at the next boot; or let the kernel take a larger area when the first is
given back.
