# 195. X201: every USB socket, on both controllers

**Status: OPEN - found 2026-12-30.** Part of `backlog/178`, and the second step of `backlog/191`.

The laptop has two USB 2.0 controllers (`00:1a.0` and `00:1d.0`), each with a hub of the chipset's own behind its first port. The `ehci` service is one program
and drives one controller, so what is behind the other does not exist for GodspeedOS. And each controller's driver gives a driver of its own to one device
only, while this laptop has several inside it: the webcam, the fingerprint reader, Bluetooth.

## What it needs

1. Which device is behind which controller (`backlog/fixed/193` has to work first).
2. A second instance of `ehci` for the second controller, or one program with both.
3. Several devices for each, each with its own capability (`docs/usb-device-capability-design.md`, section 6). **Built 2026-12-30 for `ehci`:** eight for each
   controller, tested in QEMU with two (`osdev test driver-packages`).
4. A stick in a socket seen as a disk: `ehci` binds no storage today, only `xhci` does.

## The second controller needs a decision about the kernel, 2026-12-30

The supervisor can name either controller (`HwClass::Ehci` carries which one). Two things in the kernel are still made for one:

| What | Why one is not enough |
|---|---|
| `EHCI_DMA_PHYS` (`kernel/src/task/mod.rs`) | one reservation of memory for the kind. Both drivers would be given the same memory, and each controller would write over the other's |
| `EHCI_MSI_VECTOR`, and one endpoint for each vector in `IRQ_TABLE` (`kernel/src/interrupt/route.rs`) | the second driver to start takes the first one's interrupts |

The memory has a pattern to follow: a device granted by its PCI class has a reservation of its own, by its place on the bus (`PCI_DMA_PHYS`).

The interrupt has two answers:

1. **The second driver is given none, and polls.** `ehci`'s waits are bounded already, so it works without. A spawn request would say whether it wants the
   interrupt. It costs a wake-up every few milliseconds, and nothing in the routes changes.
2. **One vector wakes both drivers.** Both controllers use the old shared interrupt lines, so an interrupt may be either's. Each driver looks at its own
   controller. It costs a route with more than one owner, and the proofs of routes in `verification/miscis-lean` assume one.

**The first was chosen (operator, 2026-12-30), and it is smaller than this table says.** A device granted by its PCI class already has a reservation of its own and
an interrupt only when its contract asks (`hw_pci_irq`), so the second controller is granted that way and the kind is left as it was. In the kernel that leaves
one condition: taking the controller from the firmware at a spawn is done for an EHCI granted by class too. The table of driver memory went from 6 places to 8,
because this laptop with the second controller fills six.

## The second controller, built 2026-12-30

`ehci2` is the `ehci` program again, with a contract of its own (`services/ehci/contracts/ehci2.toml`) and no interrupt. It looks at its controller every
250 ms, and every 10 ms while a keyboard or mouse is on it.

- **Which controller is whose** is the supervisor's. Drivers of one class have its devices in the order it lists them (`nth_of`), and `hw-enumerator` is asked for the
  n-th. Its answer says which it was asked for, so that a late answer cannot give both drivers one controller. The program is told its place as its mode.
- **It may type,** as `ehci` may: a keyboard can be plugged into either.
- **Found while there:** a package that names the EHCI class was thought to displace no built-in driver, since `ehci` names its controller by kind. Both would have
  driven it. The driver of the device the package is given is stood down now, whichever of the two it is.
- A machine with one says `one EHCI controller on this machine`, and runs one.

**Seen in the dock on 2026-12-30, before `ehci2` was on the laptop:** the WiFi dongle `0bda:8176` was found in a socket on the first controller's own hub, port 1.
`wifi-usb` does not drive it there, because it may send to `xhci` and `dwc2` only. In another socket neither the dongle nor a memory stick was seen.

The hub behind the first controller, probably the dock's, needs `ehci` to walk a hub behind a hub, and no kernel change.

## The second controller on the laptop (2026-12-30)

`ehci2` drives `00:1d.0` with a memory area of its own. The controller has three ports, and on the first the same kind of hub as the other's
(`8087:0020`), here with eight ports, all of them empty. The first controller's devices work as before. So the memory stick and the WiFi dongle in the
dock are behind the hub on the FIRST controller's port 5, which `ehci` does not look behind.

## The hub behind the hub (2026-12-30)

`ehci` looks behind a hub plugged into its own hub now, and lists the hub itself. On the laptop, the first controller:

| Socket | What is there |
|---|---|
| 1.3, 1.4, 1.6 | the fingerprint reader, Bluetooth, the webcam, as before |
| 1.5 | a hub, `17ef:1005`, four ports: the dock's |
| 1.5.2 | the WiFi dongle, `0bda:8176`, bound for a driver |
| 1.5.3 | the memory stick, `1f75:0902`, driven by the package `usb-stick` since 2026-12-30: 15288 MiB, read at 18 to 20 MiB/s |

A socket is a longer number for it, so the lists `ehci`, the supervisor and the shell exchange changed together.

**Found while there: the hub was asked about its ports for nothing.** `backlog/fixed/193` moved the descriptor of the hub's own reports, and the place its
result is read from did not move with it. What was read said "changed" every time, so every port was asked once a second, and the
hub's sequence bit was kept from the wrong word. It is read from the descriptor's own place now.

## The WiFi dongle in the dock (2026-12-30)

`wifi-usb` drives the dongle through `ehci`, from socket 1.5.2, two hubs down. It is given the dongle as a capability and no USB host as a peer
(`docs/usb-device-capability-design.md`). It joined with the key the machine already had, 1.5 s after its firmware was loaded, and carried the
network: `net speed` 1.2 MiB/s down (25 MiB) and 1.2 MiB/s up (10 MiB, nothing sent twice). That is what this dongle does on the other boards
(`backlog/fixed/154`).

What `ehci` needed:

- **To say when something came.** It answered each ask for a received frame by waiting up to 20 ms. A driver can now ask to be told
  (`UsbDevice::notify_bulk_in`): its bulk IN stays in the controller's list beside the polled endpoints, and it is sent a note.
- **An error that was got over is not a failure.** A transfer was called failed when any error bit was set, also when the controller had tried
  again and it went through. Only a halt is a failure.
- **A transfer is picked up where it stopped.** The dongle missed three transactions in a row while its firmware was loaded, in the last step of a
  block that had arrived whole: `setup 0x80000e00, data 0x80000c00, status 0x80008148`. `ehci` gave up there, and the dongle answered
  nothing more. It goes on from where it stopped now, up to 32 times, as Linux does, and sends nothing a second time.
- **A stage that halts ends a control transfer at once.** It waited out a second for the last stage, which could not come.

**A mistake made on the way.** The endpoint of a driver that is told was left out of the controller's list while a frame waited to be collected, and
was then armed outside it, where it heard nothing more. The join got as far as the second handshake frame.

3568 of 24878 received frames were marked by the access point as sent again, and `wifi-usb` dropped the ones it had. None was lost.

**What is left:** a hub behind two hubs is not looked behind. No dongle has been on `ehci2`, whose sockets have no interrupt.
