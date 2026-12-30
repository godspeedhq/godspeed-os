# 208. A USB package turned down a host newer than itself

**Status: OPEN - corrected 2026-12-30, in the test that found it.** Found while building the second USB controller (`backlog/195`).

A USB driver package is given its device as a capability, in a message that also names the host. `gs::driver::bus` looked the name up in the list it was
built with, and dropped the capability when the name was not there. So a package built yesterday, installed on a machine whose device is on `ehci2`, was
given its device by the host and then said:

```text
ehci2: 46f4:0003 given to its driver, and to nobody else
kind-uas: no USB device was granted - nothing to drive
```

The name is only for the log: the device is reached through the capability. A host whose name the library does not know is now called `a USB host`, and what
decides is whether a device answers.

A package made before this keeps the old library, and has to be made again to drive a device on `ehci2`. The X201's packages are among them.
