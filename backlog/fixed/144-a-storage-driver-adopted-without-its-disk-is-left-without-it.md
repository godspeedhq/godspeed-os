# 144. A storage driver adopted without its disk is left without it

**Status: FIXED (2026-12-23).** QEMU-verified; carded on the Pi 2, one storm. Opened on the operator's word.

## What was seen

The Pi 2, image at `39bebe3b`, 2026-12-22, after `chaos max-carnage all-services 10`: the kernel lived through 71
kills and 7 supervisor respawns, and storage never came back. `fs` had 0 sectors, `/system` could not be read, and
WiFi did not rejoin.

## The cause

`block-driver` is given its USB host only while that host reports a disk, so one started before the report has no
host, and the report restarts it (`storage_report`). A supervisor that ADOPTED a running driver did not act on a
host's first report, taking it that the supervisor before had given the driver its host from the same report. The
storm broke that:

1. Supervisor 5 started `block-driver` with no host: `dwc2` was still coming back.
2. It was killed before `dwc2` reported.
3. Supervisors 6 and 7 adopted the driver. `dwc2` reported the disk to 7, which logged `block-driver adopted with its
   USB host as dwc2 last reported it - left as it is`.

Nothing looks again, and the driver cannot reach a host it was not given.

**Since** `03d61851` (2026-12-06), in v0.33.0. **Who is exposed, by the code:** any board whose disk is on USB with no
PCI disk controller. Seen on the Pi 2 only.

## The fix

The supervisor no longer assumes. `usb_hosts_held` says what a running storage driver holds: what this supervisor
gave it, or, for an adopted one, what the kernel says is in its capability table. `storage_report` and
`storage_recheck` (which skipped an adopted driver the same way) restart the driver only when that differs from what
it should hold. `UsbState::storage_quiet`, which carried the assumption, is gone. Supervisor only.

**Shown to be needed, then to work:** `osdev test storage-adopt` boots with a USB disk and no SATA controller. Its
test-only feature `report-lost-test` makes the supervisor that started the driver never hear the report; that
supervisor is then killed. Before the fix 8 passed and 2 failed, storage never coming back; after it, 10 of 10. It
also kills the next supervisor and checks that a driver that has its disk is NOT restarted.

**Also run:** `bus-unanswered` 7/7, `adopt-storm` 7/7, `fs-restart` 11/11, `identity` 25/25, `driver-packages` 38/38,
`files` 270/270. The Pi 2 build in QEMU with a USB stick, `chaos max-carnage all-services 10` once: four supervisor
respawns, and the file written before it read back. That storm did not hit this bug's window by chance (its adopted
drivers held their host), so the evidence for the fix is `storage-adopt`.

**Recorded:** an adopted driver whose USB host was itself replaced holds a capability to the dead one, reads as
holding none, and is restarted once more than it needed.

## The card (Pi 2, image `a095d2c6...`, 2026-12-23 05:20)

`write /t.txt hello`, then `chaos max-carnage all-services 10` once (seed 759623144483): 70 kills, 5 supervisor
respawns, no kernel panic. Storage was mounted again 0.7 s after the prompt came back, `read /t.txt` printed `hello`,
and WiFi rejoined.

- **Shown on hardware:** the changed code restarts a driver that lacks its disk (three times in the storm and once at
  boot), and storage comes back.
- **Not shown on hardware:** the exact case. It came close: supervisor 4 adopted a driver started with no disk, but the
  storm killed that driver 0.2 s before the report was read, and an ordinary restart gave it its disk. That case rests
  on `storage-adopt`.
- One storm of the three asked for was run.

## The second card: the exact case, forced (Pi 2, image `2ee957e8...`, 2026-12-23 11:47)

The first card did not meet the exact case, so this one makes it: `arm_build.py --release --report-lost`, whose first
supervisor never hears of the USB disk. `read /t.txt` answered `storage unavailable`.

- **The fix, shown on hardware.** `chaos kill-storm supervisor 1`: the next supervisor adopted `block-driver`, heard the
  disk report 0.05 s later and restarted it with its host. `fs` mounted again 2.1 s after the adoption, with nothing
  typed, and `read /t.txt` printed `hello`.
- **No needless restart.** The same command again: the third supervisor adopted the driver, said it already holds its
  host and left it running. The file read back again.
- No kernel panic.
