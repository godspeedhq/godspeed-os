# 267. `hardware` says no driver for the serial port the kernel uses

**Status: OPEN - 2027-01-01.** Seen on the X201, which has no COM1. Its kernel uses a serial port on PCI, the one of the laptop's management hardware, and all that
is read from or typed to that laptop over its network goes by it:

```
hw-enumerator: 00:16.3 class 0x070002 vendor 0x8086 device 0x3b67 bar0 0x00001809
serial: no COM1 on this machine; using the serial port on PCI at 0x1808
  00:16.3      communication        -           no driver   Intel 8086:3b67
```

The last is `hardware`, and it is wrong: the device is in use, by the kernel, as the IOMMU is, which is shown as `kernel` and `in use`. `hardware` counts it among the
devices without a driver, and it was on this project's list of drivers still to be written.

**To be decided:** how it is known. The kernel does not say which port it took, except in its boot log, and a log is for people to read. The device's class is not
enough: on a machine with a COM1 the kernel uses that, and such a port has nobody. So the kernel has to answer, in `InspectKernel`.

## Built 2027-01-01

InspectKernel query 32 answers the PCI device the console is on, or -1 (`CLAUDE.md` 4.4). In QEMU, with no COM1 and a serial port on PCI, `hardware` shows that device as `kernel` and `in use`,
and a machine with a COM1 shows nothing new. To be seen on the laptop.
