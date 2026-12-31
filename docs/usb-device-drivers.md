# USB device drivers on demand - HARDWARE-VERIFIED ON THE PI 2 (`dwc2`); `xhci` HARDWARE-VERIFIED ON THE PI 4 (2026-10-06)

Agreed with the operator on 2026-10-06, while the USB WiFi dongle was being brought to `xhci`
(`docs/wifi-usb.md` section 7, U2): *"I would like the connected device to be recognised and the
appropriate driver/service loaded"*. `ehci` support for the dongle was asked for too, then set aside the
same day once its size was clear: *"if ehci is not compatible with the wifi dongle, then lets put an
honest limitation and we'll work on the xhci"* (section 4).

Until now a USB device's driver has been either inside the host driver (keyboards, mice, disks, the
Pi 2's ethernet) or a service started at boot whether or not its device is there (`wifi-usb`, which
idles until its host tells it a dongle is bound). This note is the third way: **a device that appears
gets its driver started; a device that leaves takes its driver with it.**

## 1. Who does what

The split is the whole design, and it is the constitution's split (CLAUDE.md 26.10: mechanism in the
host, policy in a service).

1. **The USB host reports facts, never decisions.** When a host (`xhci`, `ehci`, `dwc2`) enumerates a
   device it does not drive itself, it tells the supervisor: *attached - VID:PID, interface class,
   which host, which port*. When the device leaves: *detached*. A host never names a driver. If it
   could, a compromised USB driver could start any image it liked; reporting facts gives it nothing it
   did not already have.
2. **The supervisor decides, from its own table.** A match table maps a report to a driver image the
   supervisor already holds - `0bda:8176 -> wifi-usb` today, an interface class later. The supervisor
   spawns that driver wired to the host that reported it. The table is the policy, and it lives in the
   service that owns policy about what runs.
3. **A detach stops the driver on purpose, and it stays stopped.** Two cases the supervisor must keep
   apart, because today it restarts every managed service that dies:
   - the driver **crashes while its device is present**: restarted, as every service is;
   - the device **leaves**: the driver is stopped and NOT restarted, until the device is attached
     again.
4. **The supervisor's own restart reconciles.** A respawned supervisor (CLAUDE.md 6.2) asks each USB
   host what is attached, adopts the drivers already running for those devices, starts the missing
   ones and stops any whose device is gone - the reconcile it already does for every other service.
   Gone means every host the driver is wired to has answered: the hosts answer in no fixed order, and on
   the T630 `ehci`'s empty report arriving first stopped a running `wifi-usb` on 10 of 63 respawns
   (`UsbState::gone`, 2026-11-02). On the T630 card at `790b6c90` (2026-11-03) the one respawn of
   30 that lived long enough to hear the hosts heard `ehci` first and kept `wifi-usb` running, joined;
   pulling the dongle still stopped it, once, and plugging it in started it and it rejoined.

What stays as it is: the keyboard, mouse and disk paths inside the hosts. This is for devices a host
does not drive itself.

## 2. The protocol

Host to supervisor, one message each, `try_send`, no reply expected - the host must never wait on the
supervisor (8.9):
- `ATTACHED [host, port, vid, pid, class, binding generation]`
- `DETACHED [host, port, binding generation]`

The **binding generation** names one bind on that host. `usbfn::OP_INFO` returns it as well (built
2026-10-12, `2e3c4052`), so the started driver - and a driver comparing after any re-enumeration - can tell
"the same dongle, still bound" from "the same kind of dongle, bound again" (a replug, or a host re-scan that
reset it). Since 2026-10-28 its high 16 bits are the host's instance - the kernel's restart count for its name,
`ServiceContext::instance` - and its low 16 that instance's bind count (`usbfn::next_gen`), so a restarted
host never repeats its previous instance's, whatever its clock does (it was taken from the machine's counter
until then, which could not promise that where the counter was uncalibrated; `backlog/fixed/84` C2). Before it, on `xhci` a
re-enumeration of the same dongle read as unchanged (`docs/wifi-usb.md` 25).

Supervisor to host, for the reconcile: `ASK` (`usbdev::ASK`, one byte, no reply capability). The host
answers with its ordinary report rather than a reply, so a late answer can never be mistaken for one of
the supervisor's commands, and there is one message carrying the state instead of two.

**As built (Pi 2, `docs/wifi-usb.md` 26):** `sdk/rust/src/service_context.rs` `usbdev`. One message,
`REPORT` - present or not, the binding count, VID:PID - instead of separate attached and detached
messages: each report is the host's whole state for its device, so a duplicate is harmless. The host is in
it since 2026-10-23 (byte 11, `HOST_DWC2`, `HOST_XHCI`, `HOST_EHCI`; section 4c); the port is not. Three hosts
report (`dwc2`, `xhci`, `ehci`), each with one such device. The binding
generation was a count restarting with each host instance until 2026-10-12; it is now the gen above, and
`OP_INFO` carries it.

## 3. What it changes

- **Not the kernel.** The supervisor already spawns and kills services; the hosts already send it
  nothing, and will send it this.
- **New grants, pinned with their reasons:** `dwc2` and `xhci` each gain the supervisor as a peer, for
  the reports (`ehci` too, 2026-10-23).
- **`wifi-usb`** is no longer started at boot. It is spawned with its dongle already bound, and the
  supervisor stops it on the report that the dongle is gone (decided in the first card: the driver does
  not exit by itself). On every board that embeds it, since `xhci` reports too (`docs/wifi-usb.md` 27),
  and that is now the Pi 4 and the VisionFive as well, beside their onboard radio.
- **`wifi status` with no dongle** says "no wireless radio", which is then literally true.
- **`utilities/56_wifi.md` 11** (`wifi hardware`) reads the radios that exist at that moment, and
  `nic-driver`'s bridge follows radios appearing and leaving, which the saved choice's fallback
  already describes.

## 4. The three hosts

| Host | Today | For a driver it does not run itself |
|---|---|---|
| `dwc2` (Pi 2) | binds the dongle, serves `usbfn` in full, tells `wifi-usb`, and REPORTS it (`usbdev`, 2026-10-06); the gen in `OP_INFO` (2026-10-12) | nothing |
| `xhci` (PCs, Pi 4, VisionFive) | U2a: binds the dongle, serves control transfers; REPORTS it and watches its root or hub port (`docs/wifi-usb.md` 27). U2b and U2c, the bulk IN and OUTs, hardware-verified on the Pi 4: the dongle joins WPA2 through the VL805 (28-32); the gen in `OP_INFO` (2026-10-12) | nothing |
| `ehci` (the T630's second controller) | the AMD hub on its root port with low-speed keyboards and mice behind it, as before; since 2026-10-23 also ONE vendor-specific device, and since 2026-12-30 up to eight of any class but a hub, a HID or a disk, behind that hub at any speed or straight on a root port, bound for driver packages and REPORTED as host `ehci` (section 4c) | the dongle: driven by `wifi-usb` since 2026-12-30, which holds it as a capability and is told of what it receives (section 4c) |

**`ehci` - a limitation until 2026-12-30, closed then (section 4c), kept for how it was.** A dongle in a socket that
routes to `ehci` (on the T630, its second controller) is NOT driven: `ehci` logs it as a high-speed
device on a hub port and skips it, and `wifi` reports no radio. Plug the dongle into an `xhci` socket -
on the T630, the front ports. What closing it would take, recorded so the size is known when it is
picked up: it has a control transfer that already handles both directions, but it
clears the whole arena on every call and runs only during enumeration. It has no bulk transfers at all,
and it serves no requests - it only drains its queue. The dongle is a HIGH-speed device, which `ehci`
skips by design today ("mass storage / hub - not a HID"). The good news is that a high-speed device
behind a high-speed hub needs no split transactions, which is EHCI's simple case. The work: bind it
by VID:PID instead of skipping it; a runtime control transfer that leaves the rest of the arena
alone; a bulk IN qTD kept armed, with its completion taken on the interrupt; a bulk OUT; and serving
`usbfn`, as `xhci` and `dwc2` do.

**Superseded in part, 2026-10-23 (section 4c):** `ehci` now binds a vendor-specific device, the dongle among them,
and serves its transfers, for an installed driver PACKAGE. What stays true of the paragraph above: `wifi-usb` is not
started for a dongle on `ehci` - it waits to be told of each held transfer (`NOTE_BULK_IN`), and `ehci` sends no
notices - so `wifi` still reports no radio there, and the front sockets are still the answer for WiFi.

## 4b. A device for an installed driver package (2026-10-23)

The design above names "an interface class later" for the match table. What was built instead is narrower and
needs no class: `xhci` and `dwc2` bind, beside the dongle, any device whose first interface is vendor-specific
(class 0xFF) - the classes a host has no driver of its own for - and report it with the same `usbdev` report.
The supervisor matches the report against the built-in drivers whose contract names that device by `hw_usb`
(`usb_matches`; until 2026-12-06 a table in its own text) AND against the installed driver packages that name a
device by `hw_usb`, and a package wins: it is started with the reporting host as its peer, and the built-in
driver of that device (`wifi-usb`, for the dongle) is kept down while it is installed. The package speaks the
function protocol through `gs::driver::bus`. One bound device per host still holds. Shown in QEMU with the FTDI
serial adapter behind `xhci` (`osdev test driver-packages`); `dwc2`'s side is built and unseen, since it serves a
high-speed device only and QEMU's `raspi2b` offers none. `docs/developer-services-design.md` 13.1 has the rest.

## 4c. `ehci` binds one too (2026-10-23)

Asked for by the operator the same day. `ehci` binds ONE device whose first interface is vendor-specific and that is
not a boot keyboard or mouse (which it drives itself), wherever it finds one: behind the T630's rate-matching hub at
high speed (straight through the hub) or at full speed (split through its translator), or straight on a root port.
It addresses it at 100, clear of the hub and the keyboards, configures it, finds its first interface's bulk
endpoints, and answers the function protocol for it: `OP_INFO` (with where it is), `OP_CONTROL`, `OP_CONTROL_ONCE`,
`OP_BULK_OUT` and `OP_BULK_IN`. `OP_REPLUG` is refused, as `xhci` refuses it. Every transfer is the async schedule,
one queue head at a time as its control transfer always was, in a part of the arena of its own; while keyboards are
polled the schedule is pointed back at their ring after each one (`services/ehci/src/bound.rs`).

**What differs from `xhci`, recorded rather than hidden (26.7).** No notices: a bulk IN waits up to 20 ms for the
device and says what came, nothing included, so a driver asks again (`gs::driver::bus` callers already do; `wifi-usb`
does not, which is why it is not started here). A device behind the hub is watched by asking the hub at most once a
second, and a device on a root port by reading the port on every wake (at most 250 ms apart); a re-scan for keyboards
leaves the bound device's port alone. Every root port is watched (2026-10-24; until then only the first one connected
at boot was, Audit 25's finding 5): the first with a high-speed device on it is taken, a port whose device is not
high-speed or not bound is passed over until it leaves, and when the bound device leaves every port is watched again.
Once a hub is found it is enumerated for the driver's life and no other root port is watched; the T630's back sockets
are all behind its one rate-matching hub, so there that costs nothing (a second hub on another root port would not be
seen - not on any board here, recorded).

**A device it does not bind is moved off address 0 (2026-10-25).** It used to be left where it was turned away, which
for one refused at its descriptor is the default address 0. A high-speed device sees every high-speed transaction on
the bus, so on the T630 the boot stick in one back socket - mass storage, never bound - answered for every high-speed
device plugged in after it: the WiFi dongle in another socket was read as `1f75:0902`, the stick, and never bound.
Keyboards were unaffected, since their transactions go through the hub's translator, which the stick does not see.
`try_bind` now gives every device it does not bind address 101 (`PARK_ADDR`), and one that took address 100 and then
refused its configuration is moved off 100 too. Shown in QEMU (`osdev test driver-packages`): a high-speed keyboard
(`usb-kbd,usb_version=2`) on one root port and a stick plugged into another after it; before the change the stick
was read as the keyboard, `0627:0001`, and now it is bound as itself.

**Several, and of more kinds, since 2026-12-30 (`docs/usb-device-capability-design.md` 6).** `ehci` binds up to eight devices, at addresses
110 to 117, every root port is served at once, and an interrupt IN endpoint is served beside the bulk ones. What this section says of
one device, of address 100 and of vendor-specific devices alone was so until then. `xhci` and `dwc2` still bind one, and of vendor-specific devices alone.

**A hub behind the hub, since 2026-12-30 (`backlog/195`).** `ehci` brings up a hub plugged into its first one, up to three of them, and
walks and watches their ports like the first one's (`services/ehci/src/hubs.rs`). A slow device there goes through the translator of the hub it is
plugged into. A hub plugged into one of those is listed, and what is behind it is not looked for. Seen on the X201, whose dock is such a
hub; QEMU has no high-speed hub to show it with.

**The WiFi dongle on `ehci`, since 2026-12-30 (`backlog/195`).** A driver there can ask to be told of what its device sends
(`UsbDevice::notify_bulk_in`, `usbfn::OP_BULK_NOTIFY`), as `xhci` and `dwc2` always tell. `ehci` then keeps that bulk IN in the controller's list
between requests, sends `NOTE_BULK_IN` when a transfer came, and answers `OP_BULK_IN` at once. The supervisor starts `wifi-usb` with no USB host as a
peer and `ehci` gives it the dongle. When the dongle is bound afresh, or on another host, the running `wifi-usb` holds nothing: the supervisor
stops it and its restart is given the dongle again. Joined and measured on the X201; not tried on the T630.

Until then it was not verified and out of scope (operator, 2026-10-25). The T630 card
after that fix booted the image before it (`248246c2`), so it showed neither the fix nor its absence. The operator
chose not to spend further cards on it: the dongle works through `xhci`'s sockets, and `wifi-usb` would still need
notices `ehci` does not send. Recorded with it, from the same card: typing on a keyboard in a back socket lags
slightly. `ehci` says why in its own log - `a HID report arrived with no interrupt - polling input at the 10ms
tick` - so keystrokes are taken on the scheduler tick rather than when they arrive. Not changed by this branch, not
investigated.

**The report names its host.** `usbdev`'s report gained a byte, the host (`HOST_DWC2`, `HOST_XHCI`, `HOST_EHCI`),
because a PC now has two hosts that report and "nothing attached" from one said nothing of the other. The supervisor
keeps what each host last reported (`UsbState::by_host`, `Installed::usb`): a package is started with the
host that HAS its device as its peer (`ehci` gives it the device instead), its device's leaving is taken from that host's report only, and a built-in
driver is started for a device only on a host that serves it: one that is its peer, or one that gives it the device.

**Shown in QEMU** with QEMU's mass-storage device straight on a `usb-ehci` root port: `ehci` binds it (in
a test build until 2026-12-30, and in every build since: a stick is a disk, which `ehci` serves to nobody itself, so a package may drive it), the
supervisor starts `kind-stick`, `ehci` gives it a capability to the stick (since 2026-12-30, `docs/usb-device-capability-design.md`; it had `ehci` as
its peer until then), and the package reads the stick's SCSI INQUIRY - a bulk OUT and
two bulk INs (`osdev test driver-packages`). **Not seen:** anything behind the T630's hub, the full-speed split path
above all, and the hub-port watch; those are a hardware card on the T630's back sockets.

## 5. Order of work

1. **Finish U2a on the T630:** the dongle's bring-up through `xhci` (DONE 2026-10-06, on the T630 and
   then the Pi 4, `docs/wifi-usb.md` 25 and 27).
2. **On-demand drivers, on the Pi 2 first** (DONE 2026-10-06, hardware-verified on the Pi 2: plug, unplug, replug, a kill and a supervisor respawn, `docs/wifi-usb.md` 26), because `dwc2` + `wifi-usb` is the hardware-verified path:
   the reports, the match table, stop-on-detach, the generation. Then the same on `xhci`, with the
   dongle's port watched (DONE 2026-10-06, hardware-verified on the Pi 4 rather than the T630, the
   operator's choice of test board; `docs/wifi-usb.md` 27).
3. **U2b and U2c:** receive and transmit through `xhci` (DONE 2026-10-07: both hardware-verified on
   the Pi 4, the dongle joined, `docs/wifi-usb.md` 28-32), then `nic-driver`'s radio bridge on x86 (DONE
   2026-10-07 on the RTL8168, hardware-verified on the T630 and the Wyse, `docs/wifi-usb.md` 39-41; the
   e1000, QEMU's, has none).
4. **`wifi hardware`** (`utilities/56_wifi.md` 11) once a board can have two radios: the report BUILT
   (2026-10-06, checked in QEMU), and `wifi hardware use` (DONE, both hardware-verified on the Pi 4,
   `docs/wifi-usb.md` 37).

Each step is a card on hardware, one change per flash, with its prediction written before it runs.
