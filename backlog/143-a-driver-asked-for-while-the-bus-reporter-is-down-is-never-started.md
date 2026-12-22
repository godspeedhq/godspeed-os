# 143. A driver asked for while `hw-enumerator` is down is never started, or starts without its disk

**Status: OPEN - fixed in QEMU, card owed on the T630 (2026-12-22).** Opened on the operator's word: "Yes, fix it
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

**Next step:** a T630 card: `chaos max-carnage all-services 3` a few times, then a file read back from the SATA
disk and the USB keyboard still typing.
