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

The first is the smaller change. Neither is made: a change to the kernel is the operator's to choose.

Above the kernel: a second name for the same program, a host number for it in `lib/usb`, and its row in the supervisor. The hub behind the first
controller, probably the dock's, needs `ehci` to walk a hub behind a hub, and no kernel change.
