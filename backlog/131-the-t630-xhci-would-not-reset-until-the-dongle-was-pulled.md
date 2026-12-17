# 131. The T630's xHCI controller would not reset after a chaos kill, until the WiFi dongle was pulled out

**Status: OPEN (2026-12-17), fix built, T630 card owed.** Found on the T630 card for `backlog/fixed/130`
(2026-12-16, image `df08321e`), in a `chaos max-carnage all-services 100` run, and taken up on the operator's word:
"record it in a new backlog and lets fix it now".

## What was seen

The run passed: 100 rounds, 743 kills, the kernel alive, every service restarted. But USB on the `xhci`
controller (00:10.0, where the WiFi dongle sits) was dead from the second round on:

1. Chaos killed `xhci` at 23:55:19, about 0.6 s after its restart, while `wifi-usb` was reading the dongle's
   registers through its control endpoint.
2. The next instance reset the controller cleanly and Enable Slot completed. Address Device to the dongle then
   got no completion, and so did the Disable Slot and Enable Slot after it, with the controller reporting no
   error: `post-command USBSTS=0x00000018 (HCH=0 HSE=0 HCE=0 CNR=0)`, the command ring running (CRR=1), the
   command TRB read back correctly, nothing on the event ring.
3. Every instance after that found the controller still running: `TIMEOUT ... waiting for USBSTS.HCH`, then
   `TIMEOUT ... waiting for USBCMD.HCRST to clear`, three times, then `CONTROLLER WILL NOT RESET after 3
   attempts - USB IS DEGRADED`.
4. The operator pulled the dongle out and put it back (23:58:41). The controller reset at once, the dongle was
   addressed, and `wifi-usb` came back.

Each `xhci` was given the same device, register window, DMA arena and IOMMU domain (00:10.0, 0xfeb68000,
0x4139000, domain 129), so the grant is not the cause. The kernel cleared bus mastering and released the IOMMU
domain on each death, as it should. This is the hang `docs/wifi-usb.md` recorded on 2026-10-08: the first
command completes, the next ones do not, then the controller never resets, about one in 500 restarts then, and
only a power cycle was tried. Here it came at the second restart, and an unplug ended it.

## What was wrong, in the driver

- **A command that got no completion was never aborted.** The controller runs commands in order, so one it
  never finishes blocks every command after it (xHCI 4.6.1.2). Software stops it with Command Abort (CRCR.CA);
  Linux does, in `xhci_abort_cmd_ring`. `xhci` gave up on the command and issued more, which all waited behind
  it.
- **A controller that would not halt was reset anyway.** xHCI 5.4.1 leaves HCRST on a running controller
  undefined, and Linux's `xhci_reset` refuses it ("Host controller not halted, aborting reset"). `xhci` wrote HCRST after
  the halt timed out, and the reset never cleared.
- **Nothing released the device the controller was stuck on.** The unplug did. A port reset does not restart a
  device's own firmware; cutting its power does, and Linux's hub driver power-cycles a port that will not
  enumerate (`hub_port_connect`).

## The fix (built, `services/xhci/src/main.rs`)

1. `run_command` aborts a command that got no completion (`abort_command`): CRCR written with CA and the next
   command's address, CRR waited on for up to 5 s, the aborted TRB turned into a No Op, and the abort's own
   events read and said.
2. When the controller will not halt, every root port with a device on it is released (`release_root_ports`):
   its power cut for a second where the controller can switch port power (HCCPARAMS1.PPC), the port disabled
   where it cannot. Then the halt is asked for again, and a controller that still will not halt is not reset;
   that counts as a failed reset, under the existing bound of three and the existing `USB IS DEGRADED` line.
3. An Address Device that got no completion: if the abort could not stop the ring, the controller is treated as
   wedged (the port poisoned and the controller re-initialised, as before); if it could, the slot is disabled
   and, where the controller can switch port power, the port's power is cut for a second before the next try.
4. Boot says once whether this controller can switch port power, so a card says which release it will get.

**What it cannot do (recorded).** On a controller without port power control, a device whose firmware hung
cannot be restarted by software: its port is disabled, the controller freed for everything else, and the device
itself needs an unplug. The T630's answer is on its next boot (`xhci: port power control yes|no`).

## Evidence owed

- QEMU: `xhci`'s own suites still pass (the hang cannot be made there).
- T630: the same image's `chaos max-carnage all-services 100` with the dongle in. The fix shows as `aborted -
  the ring stopped` or `releasing ... root port(s)` where the old log had `WILL NOT RESET`, and USB working after
  the run with no unplug.
- Wyse: `backlog/13` part B's 105 `Enable Slot - no completion` lines on a healthy controller may be the same
  missing abort; the Wyse card can say.
