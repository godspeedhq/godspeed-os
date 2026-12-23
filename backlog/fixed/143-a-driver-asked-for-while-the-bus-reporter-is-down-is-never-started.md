# 143. A driver asked for while `hw-enumerator` is down is never started, or starts without its disk

**Status: FIXED (2026-12-23).** QEMU-verified, and shown on the T630 with the case forced (last section). Opened on the operator's word: "Yes, fix it
with its own backlog".

## What was seen

`osdev test files`, 2026-12-22, after `chaos max-carnage all-services 3`: `read: storage unavailable`, six times
over, until the test ended. It passed in the run before; it is a matter of timing. The storm killed the
supervisor and then `hw-enumerator` while the new supervisor was starting the drivers:

    supervisor: hw-enumerator could not be reacquired by name to ask class 0x010601 - not running
    supervisor: block-driver started with no PCI device of class 0x010601 - hw-enumerator did not say which device carries it
    supervisor: xhci not started - it drives PCI class 0x0c0330 and hw-enumerator did not say which device carries it
    supervisor: audio-driver not started - ...
    block-driver: no disk - no SATA controller, and no USB host with a disk was given

## The cause

Since `ea2a18f4` (2026-12-14, in v0.33.0) the supervisor names each PCI driver's device by asking `hw-enumerator`.
"No such device" and "nobody answered" were then acted on alike, and for good:

- **`block-driver` was started with no disk**, because its contract names a second way to one (a USB host).
  `storage_recheck` asks again only about the USB half, so on a machine whose disk IS the PCI controller nothing
  restarted it.
- **Every other PCI driver was not started, and never entered the name-cap map.** `reconcile` and `converge`
  skip a name the map does not hold, taking it for a driver this machine has no hardware for. On a PC `xhci` is
  the USB keyboard.

**Who is exposed:** a machine with PCI. The T630 and the Wyse: SATA storage, USB, sound, ethernet.

## The fix (`b6776573`)

- **Two answers, not one** (`Unnamed`). ABSENT is final, as it was, and `block-driver` still starts without a PCI
  disk where there is none. UNANSWERED starts no driver, `block-driver` included: a driver keeps for its whole
  life what it was started with.
- **The start is owed** (`NameCapMap::owed`), and `start_owed` asks again on every pass of the main loop, which
  wakes every 2 s while anything is owed. It ends when `hw-enumerator` answers, and that is a service the
  supervisor itself restarts.

**Shown to be needed, then to work:** `osdev test bus-unanswered` takes `hw-enumerator` as silent for the first
20 s (the test-only feature `bus-unanswered-test`). Before the fix, 4 passed and 3 failed: storage, `xhci` and
`nic-driver` never came back. After it, 7 of 7, with nothing typed.

## Not changed, recorded

- **An installed driver package** whose device goes unanswered is refused with that reason, as it was, and is not
  owed a start (`installed.rs`).
- **`Installed::nic_on_bus`** is asked once, when the supervisor starts, and no answer is taken as "no ethernet
  card on the bus" until it restarts. It decides only whether an installed ethernet package stands the built-in
  driver down.

## The cards (image `490bfdf5...` on the T630, `fc140502...` on the Wyse, 2026-12-23)

- **T630:** three storms of `chaos max-carnage all-services 10` (seeds 217431846244025, 274271272933589,
  231107267622374): 232 kills, 12 supervisor respawns, no kernel panic. The SATA disk mounted again, and a 9.5 MiB
  file was read from it and uploaded three times. `/t.txt` was not read back.
- **Wyse:** five such storms, 25 supervisor respawns, no kernel panic, a file read back after each.
- **Not shown:** the fix itself. `hw-enumerator` never went unanswered in any storm logged on either machine, so nothing was owed
  a start. That case rests on `osdev test bus-unanswered`.
- **T630 again, the same day:** more storms, two of them logged (seeds 218358680694150 and 276261681649435: 181 kills,
  14 supervisor respawns, no kernel panic). `read /t.txt` printed `hello` after each, and the operator reports that
  the USB keyboard typed after all three storms of the recheck without being unplugged.
- **The keyboard, in the first set:** the log shows it unplugged at 09:53:44 and plugged back in. The operator reports
  that it never stopped working while in use, so there is no fault here.

## The case, forced on the T630 (image `d9b755d6...`, 2026-12-23 11:53)

No storm met it, so `osdev image --mode bus-unanswered` makes it: `hw-enumerator` is taken as silent for the first 20 s.

- **The fault:** `block-driver`, `xhci`, `ehci`, `audio-driver` and `nic-driver` were each asked for and not started.
  `fs` waited 20 s for a disk and came up without one.
- **The fix, shown on hardware:** with nothing typed, all five were started within 1.7 s of each other once it answered
  ("hw-enumerator answers now, and it was owed"). `fs` mounted the SATA disk 0.1 s after its driver started.
- **Then:** `read /t.txt` printed `hello`; `net` showed the cable up, an address and a ping answered; a 9.5 MiB file read
  from the disk was uploaded at 2.9 MiB/s. The USB keyboard was set up 1.2 s after its driver started. No kernel panic.
- **Seen:** `audio-driver` came up before the disk, could not read its settings file, and started at the defaults.
