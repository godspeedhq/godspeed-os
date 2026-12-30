# A USB device is a capability

**Status: DESIGN, 2026-12-30. Nothing here is built.** For `backlog/191`, part of `backlog/178`. What runs today is `docs/usb-device-drivers.md`.

## 1. What is wrong today

A USB driver is wired to its host controller's service (`xhci`, `ehci`, `dwc2`) and asks it for transfers. The host binds one device and serves it to whoever may
send to it. Two things follow:

1. A driver for a harmless device can work the device another driver was given, when both are on one host.
2. One host carries one device with a driver of its own. The ThinkPad X201 has two controllers and several such devices.

They are one piece of work: a host with several devices has to know which one a request is about, and that is also what has to be checked.

## 2. The shape

The host makes a capability for each device it binds, as `fs` does for a file (CLAUDE.md 7.10). The kernel stamps each request with the device its capability is for,
so a request cannot name another. A driver holds a device, and no longer the host.

1. The host binds a device, mints its capability, and reports the device to the supervisor, as now.
2. The supervisor starts the driver the device's numbers name. The host is **not** one of its peers.
3. The supervisor tells the host "the driver of this binding is here", with a capability to send to the driver.
4. The host sends the driver its device's capability.
5. The driver asks through it. The host answers a request that came through a device's capability, and refuses any other.

When the device leaves, or is bound again, the host revokes the capability. Every copy is dead at once.

## 3. Two facts that decided it

Both were read in the kernel on 2026-12-30.

- **The supervisor cannot hand the capability over itself.** The kernel takes the right to pass a device's capability on from everyone but its owner
  (`narrow_embedded_for_receiver`). So the host gives it to the driver, and the supervisor only says who the driver is. This is better: a driver's
  capability never passes through a third program.
- **The host can tell that step 3 came from the supervisor.** The kernel marks every message whose sender held `service_control`
  (`Message::sender_controls`, CLAUDE.md 14.4). The shell, `chaos` and `control` hold it too, and each can stop any service already.

## 4. What it costs

- **Authority.** The three hosts gain `RESOURCE_MINT`, which `fs` and `net-stack` hold. It lets a service make capabilities for things it owns and reaches nothing else.
  Commandment VII pins who holds it, so `COMMANDMENTS.baseline.toml` and the model's grant table change with it.
- **Kernel.** None: no system call, no privilege, no new rule.
- **Speed.** A request goes through `ResourceInvoke` and a wait, where today it is one `Call`. It is to be measured with the WiFi dongle, before and after.
- **A lost guarantee, to be bounded.** `Call` wakes the driver at once if the host dies. An invocation does not, so the driver waits out its bound (2 s today) and
  then learns that the capability is dead.

## 5. When something dies

| What | Then |
|---|---|
| The driver | the supervisor starts it again and repeats step 3; the host sends a new capability and revokes the old |
| The host | its capabilities die with it. It binds its devices afresh, with new numbers, and the supervisor starts their drivers again |
| The supervisor | the drivers run on. It asks each host what it has, as now, and leaves a driver alone whose device it finds unchanged |
| The device, unplugged | the host revokes; the supervisor stops the driver, as now |

## 6. Several devices on one host

A host's table of bound devices is fixed in size, 8 to begin with. A ninth is listed by `hardware`, not bound, and said. Each has its own endpoints, its own data
toggles and its own part of the arena. The report to the supervisor becomes one for each device, with the binding's number.

A device with several interfaces (a webcam) stays one device with one driver.

## 7. What a driver's author sees

Nothing new. `UsbDevice::granted` waits, for a bounded time, for the capability instead of looking for the host, and every call after it is as it was. The built-in
`wifi-usb` moves too: a host that still answered plain requests for it would have the same hole.

## 8. Order of work

1. `ehci`, with one device, through a capability. The X201 has only this controller, and QEMU has a test for it (`osdev test driver-packages`).
2. `ehci` with several devices, and both controllers of the X201.
3. `xhci` and `dwc2`, with `wifi-usb`, measured before and after. The boards are packed away, so this is checked in QEMU as far as QEMU goes and recorded as not
   tested on hardware.

Until step 3 the hole stays open on `xhci` and `dwc2`, and `backlog/191` stays open.

## 9. The test that closes it

Two devices on one host, two packages. The first driver asks for the second's device, by every way it has: it is refused each time, and the second works on. It is
shown to fail on the code of today first.
