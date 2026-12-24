# 147. A respawned supervisor starts its own driver on a card an installed package holds

**Status: OPEN.** Fixed 2026-12-24 and checked in QEMU; a card on the T630 is owed.

## Evidence (T630, 2026-12-24, the card for `backlog/127`)

`godspeed/kind-nochip` held the RTL8168 and `nic-driver` was stood down. `chaos kill-storm supervisor 1`, and the new
supervisor started `nic-driver` on that card, then read that the package held it and stopped `nic-driver` again about
0.1 s later ("stood down again"). In between `nic-driver` had reset the card, and its death turned the card's bus
mastering off and released its IOMMU confinement.

`kind-nochip` only reads registers, so nothing broke. A package that uses DMA would be left with a card that was reset,
cannot reach memory, and is not confined. That is read from the log and the code; no such package has been tried.

## Why

A respawned supervisor starts its built-in drivers first and reads the installed packages last (`Installed::boot`,
after "supervisor: ready"), because on a cold boot the packages need everything else up. On a respawn a package may be
running already, and nothing asked. It has been so since packages could take a device over (`5fcaf500`).

## Fixed (2026-12-24), in the supervisor alone

- A supervisor that starts and finds a package running holds back every built-in driver that is not running
  (`HeldBack`, `services/supervisor/src/main.rs`), and says so once for each. A cold boot finds none and is unchanged.
- Once the installed list and each running package's contract are read, a held driver is started if no package holds its
  device, and left down if one does.
- The drivers the disk is reached through (the storage driver, `xhci`, `dwc2`) are held back only while `fs` answers. When
  it does not, they must start, or nothing could ever be read.
- A running package whose own files cannot be read keeps the built-in drivers waiting while it runs, said out loud.
  Before, the supervisor said nothing and started its driver on the package's device.
- A driver given its device back is started even by a supervisor that never started it before.

## Shown

`osdev test driver-packages` has the check: 51 passed and that one failed without the fix, 52 of 52 with it. Also
identity 25, kinds 20, fs-restart 11 and cores, all passing. The card's own script was run in QEMU from start to end.

Two faults of the suite itself were found on the way: its pauses typed `sleep`, which is not a command here, so they
waited for nothing (`wait` now); and one check read the log before the line it needs had arrived.

## What is not covered

- **`fs` not answering, or a package's files unreadable, while a package runs** has not been tried on a machine or in a
  suite.
- **A package that took over a USB host or the disk's controller**, on a machine where `fs` is not answering when the
  supervisor starts: the built-in driver is started on its device, as before.
- **A package running but not on the installed list** (a supervisor killed in the middle of an install) is not known to
  the new supervisor, so its device is not either.

## The card

`py scripts/board.py x86 --card <script>` bakes one gsh script into that image as the command `card`, so a hardware test
is one word at the prompt. No other image has the command. This card's script installs `kind-nic`, kills the supervisor,
checks that `nic-driver` stays down and the package runs, gives the card back and removes the test key.
