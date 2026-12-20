# 131. The T630's xHCI controller would not reset after a chaos kill, until the WiFi dongle was pulled out

**Status: FIXED (2026-12-17), T630-verified: the controller is never left wedged; the dongle still needs an unplug on a controller that cannot switch port power.** Found on the T630 card for `backlog/fixed/130`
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

## Evidence

- QEMU, 2026-12-17: `osdev test iommu` 9 of 9, `driver-packages` 38 of 38, `fs-unplug` 8 of 8 (riscv64, its xHCI
  `port power control no`). The hang cannot be made in QEMU.
- T630, 2026-12-17, image `0573c6e8` built clean, the dongle on xhci port 6, `chaos max-carnage all-services 100`:
  100 rounds, 789 kills, the kernel alive, no spawn refused. `xhci: port power control no`. Address Device to the
  dongle got no completion 88 times and was aborted every time ("completions [25, 24]"); the controller would not
  halt 6 times, and each time "releasing 1 root port(s) ... disabled" was followed by "reset: halted" and
  "reset: done". `WILL NOT RESET`, an HCRST timeout and `USB IS DEGRADED`: none, against every restart of the
  2026-12-16 run. Port 6 was skipped "until it is replugged"; after the run every service was up, and the operator's
  replug brought the dongle back, joined.

## What is left (recorded)

The T630's controller cannot switch port power, so a dongle whose own firmware has hung stays hung until it is
pulled out: the controller is freed and its port skipped, said in the log, and nothing else on the controller is
affected. On a controller that can, the same code cuts the port's power for a second instead. Nothing in software
reaches the T630's port power. `backlog/13` part B (the Wyse's `Enable Slot - no completion` on a healthy controller)
may have been this missing abort; the Wyse card will say.
