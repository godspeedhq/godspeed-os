# 261. A driver for a device the machine has not got fails with `InvalidArgument`

**Status: OPEN - built 2026-12-31, to be seen on the X201.** Found by offering the X201 the driver of the T630's temperature (`backlog/fixed/234`).

The kernel refused it, rightly, and its log said why: "this machine has no processor temperature this kernel can read". The person who typed `godspeed install` was
shown another thing:

```text
  start  godspeed/carrizo-thermal 0.1.0  the kernel refused to start it: InvalidArgument
```

**Why.** The kernel answers a spawn with one number for every refusal but two, and the supervisor printed its name.

**Fixed in the supervisor, with no change to the kernel's answer.** A device that is on no bus (`hw_device`) cannot be looked up before the driver is started, so its absence is the usual reason. The
answer names the device, says "most likely", because the kernel's number does not prove it, and points at the serial log, which does.

A PCI or USB device is looked up first, and its absence was already said in words.
