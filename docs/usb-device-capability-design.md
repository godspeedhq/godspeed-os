# A USB device is a capability

**Status: BUILT for every USB host: `ehci` 2026-12-30, `xhci` and `dwc2` 2026-12-31, each tried on its hardware.** For `backlog/191`, part of `backlog/178`. How a driver is
started for its device is `docs/usb-device-drivers.md`. Sections 10, 12 and 13 say what building it changed.

## 1. What was wrong

A USB driver was wired to its host controller's service (`xhci`, `ehci`, `dwc2`) and asked it for transfers. The host bound one device and served it to whoever may
send to it. Two things follow:

1. A driver for a harmless device could work the device another driver was given, when both are on one host.
2. One host carried one device with a driver of its own. The ThinkPad X201 has two controllers and several such devices.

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

- **Authority.** A host gained `RESOURCE_MINT` as it was moved, and all three hold it. `fs` and `net-stack` hold it too; it lets a service make capabilities for things it owns and reaches nothing else.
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
toggles and its own part of the arena. The report to the supervisor lists every device the host has bound, each with its binding's number.

Built for `ehci` on 2026-12-30. What was decided on the way:

- **One report with everything in it, not one for each device.** A lost report is put right by the next, as before. The supervisor acts only on what is new in
  it, so plugging in a second device does not start the first one's driver again.
- **Which devices are bound:** any but a hub, a keyboard or mouse, and a disk. It was only the vendor-specific ones, and a Bluetooth adapter, a webcam and a card
  reader are none of those. Binding a device nobody drives does nothing but configure it.
- **Two devices that say they are the same:** a package names a device by its vendor and product, so the first of two alike is driven. When it leaves, the
  other is.
- **An IN that the device has not answered stays with the controller** until the driver asks again. Starting it afresh each time could lose data: behind the
  hub, a slow device may have handed the hub its answer already. Behind the hub a transfer is one packet, so that a transfer part way always holds nothing.
- **Interrupt endpoints:** `interrupt_in`, as `bulk_in`. A Bluetooth adapter reports its events on one.
- **A driver may not move its device to another address.** A device told to answer at the address of the one beside it would be sent
  that one's traffic. Setting an address is the host's alone, and `ehci`, `xhci` and `dwc2` all refuse it (found by review the same
  day, before any driver ran on it).
- **Recorded limit:** the controller works for one device at a time. An IN waits up to 20 ms for its device, and the others wait behind it, a keyboard on the
  same controller too.

A device with several interfaces (a webcam) stays one device with one driver.

## 7. What a driver's author sees

Nothing new. `UsbDevice::granted` waits, for a bounded time, for the capability instead of looking for the host, and every call after it is as it was. The built-in
`wifi-usb` moves too: a host that still answered plain requests for it would have the same hole. It has moved on every host
(2026-12-30 and 31): it holds the dongle's capability and may send to no USB host.

## 8. Order of work

1. `ehci`, with one device, through a capability. The X201 has only this controller, and QEMU has a test for it (`osdev test driver-packages`).
2. `ehci` with several devices (built 2026-12-30), and both controllers of the X201.
3. `xhci` with `wifi-usb`, measured before and after on the T630 (built 2026-12-31).
4. `dwc2` with `wifi-usb`, on the Raspberry Pi 2 (built 2026-12-31).

## 9. The test that closes it

Two devices on one host, two packages. The first driver asks for the second's device, by every way it has: it is refused each time, and the second works on. It is
shown to fail on the code of today first.

## 10. What building it changed (`ehci`, 2026-12-30)

- **The driver tries what it is given before it takes it.** Whoever may send to a driver can send it a note that looks like the host's. Such a note cannot carry
  a capability to a device, since nobody but its maker can pass one on, but it can carry a useless one. So `UsbDevice::granted` asks the device who it is
  first, and drops a capability that does not answer.
- **A request carries a number of its driver's choosing**, returned with the answer, so an answer that came too late is not taken for the next one. The host
  therefore reads what the kernel says of a message before it looks inside it.
- **What the kernel says of a message is said once.** Reading the badge and then the sender's authority found the second one empty, and `ehci` refused the
  supervisor itself: the suite caught it. `gs::ipc::Request` now carries both from one read.
- **Neither side waits on a full queue.** Sending a capability used to wait for room, whatever the sender wanted. The supervisor and the host each sent the
  same note without one first, which was no guard: that note could take the last place, and the send after it then waited for a driver that need never
  receive. Since 2026-12-31 a sender may ask the kernel not to wait (`gs::ipc::try_send_granting`): a full queue refuses, and the capability stays.
- **Recorded limit:** a supervisor that was itself restarted does not know which binding a running driver was given, and takes it to be the present one. If the
  host bound the device afresh in that same moment, the driver is left with a dead capability until it is restarted; it is told it has no device.

## 11. A stream (`ehci`, 2026-12-31)

A camera sends pictures over isochronous transfers: a place in every microframe, and a packet that is missed is gone. That does not fit "ask, and wait for the
answer", so a stream is started, collected from and stopped, by three more requests on the same capability.

| Request | Answer |
|---|---|
| `OP_STREAM_START`: interface, the setting that sends, endpoint, bytes a microframe | the device is sending |
| `OP_STREAM_IN` | the packets since the last time, each after its length, beside the reply (`gs::attach`), and how many were lost or damaged |
| `OP_STREAM_STOP` | the device is out of that setting |

- **The host holds the device's setting, not the driver**, so a driver that dies leaves no camera on. The host stops a stream when its device is unbound or given to
  a new driver, and when nobody has collected for 2 seconds.
- **One stream at a time**, of at most 2048 bytes a microframe: the ring is 512 KiB of the arena and holds 128 frames, and a larger packet would leave fewer than 32.
- **A loss is said, never hidden.** Which packet it was is not known, so the driver throws away the picture it was putting together.
- The ring starts after the device has taken its setting. A camera can take longer over that than the ring lasts, and what passed was counted as lost.
- No confinement was given up: the ring is inside the arena `ehci` already asks for, which grew from 64 to 640 KiB.

## 12. `xhci` (2026-12-31)

- **One place makes and ends what a host gives away:** `godspeed_usb::grant`, used by `ehci` and `xhci`.
- **Still one device a host.** `xhci` binds the first dongle or vendor-specific device it finds. More than one is not built.
- **A pass ends the grant.** `xhci` starts its controller afresh when a device comes or goes, and every device is bound again with it. What the last binding
  gave away is revoked before the pass starts, and the supervisor starts the driver again for the new one. Before this the driver was told, and brought its
  device up again by itself: the device had lost its set-up either way.
- **`xhci` no longer names a driver.** It told `wifi-usb` of each received frame by name, whichever driver had the device. It now tells the endpoint the supervisor
  sent it, so an installed driver is told as well, and `wifi-usb` is not among its peers any more.
- **What a driver was sent and did not collect** is dropped when the device is given to the next one.

**On the HP T630** (2026-12-31), the WiFi dongle on `xhci`, `net speed` to a computer on the same network, three runs each at -58 dBm, in KiB/s:

| | Before | With the capability |
|---|---|---|
| Down | 1793, 2041, 1783 | 1992, 1964, 2082 |
| Up | 740, 724, 754 | 2285, 1756, 1575 |

It costs no speed. The two images differ in more than this, so what made sending faster is not known.

**When something ends, there:** `wifi-usb` killed, joined again after about 10 s, the access point having refused its first try. `xhci` killed: the dongle was bound afresh and
its driver was on the network again within seconds. `hardware 0bda:8176 off`: the driver ended and the cable took over. `on`: joined again.

## 13. `dwc2`, and what went with it

`dwc2` was the last host whose driver was its peer. It binds one device for a driver of its own, as before, and now makes a capability for it like the others:

- `wifi-usb` may send to no USB host on any board, and `dwc2` may no longer send to `wifi-usb`: it tells its driver through the capability the supervisor
  brings with the request to give the device away.
- What the last driver was sent and did not collect is dropped when the next one is given the device.
- The Raspberry Pi 2's USB host is also its network card, so every USB driver package there was asked the network question. It no longer reaches that host, so
  the question is asked by the contract alone, as on every other board.
- Two messages of the protocol had `dwc2` as their only user and are gone: the notice that the binding had changed (a driver is started afresh instead), and the
  one that named a notice taken in place of an answer (every answer now carries its request's number).

**On the Raspberry Pi 2, with the RTL8188CUS dongle, 2026-12-31.** The dongle is given to `wifi-usb` and joins 3 s after `dwc2` binds it. Killed, `wifi-usb` is
given it again at once; with `dwc2` killed the dongle is bound afresh and has joined 4 s later; switched off and on with `hardware`, it joins again. The disk and
the cable come back with `dwc2`; the keyboard was seen to in QEMU alone. `net speed` over the dongle, the same day, with this change against the commit before it:

| | download | upload |
|---|---|---|
| before, 3 runs, -50 dBm | 685 to 745 KiB/s | 602 to 651 KiB/s |
| with it, 7 runs, -58 dBm | 709 to 786 KiB/s | 564 to 671 KiB/s |

No difference that the runs can show. In two of the three warm restarts the dongle refused its first firmware block, once on each image: `backlog/160`.
