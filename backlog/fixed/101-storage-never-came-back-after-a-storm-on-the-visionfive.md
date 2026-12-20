# 101. Storage never came back after a storm on the VisionFive

**Status: FIXED (2026-12-11),** `46da6ce2`, carded on the VisionFive and the Pi 4 the same day. Recorded
after the fact at the operator's request; found and fixed inside one card round of `feat/v1-groundwork`.

## What was seen

VisionFive 2 Lite at `25e94fd6`, after `chaos max-carnage all-services 100`: the kernel and every service
were up, but `fs` stayed at "storage unavailable ... awaiting storage recovery" for good. The USB stick was
still in and `xhci` still reported it.

## Why

`block-driver` is given the USB host that reports a disk only while `hw-enumerator` says the machine has
no PCI disk controller (`pci_class_absent` in the supervisor). Two defects made one bad storm round
permanent:

1. **A stale cached cap, asked for ever.** `ask_bdf_answer` resolved `hw-enumerator` through the SDK's
   send-cap cache and never looked the name up again. Once `hw-enumerator` had restarted, every ask
   answered `SendFailed`: 298 times in one QEMU storm.
2. **The failure was silent and read as an answer.** It returned `None` with no log line, and `None` was
   taken as "a PCI controller may exist", so `block-driver` was started with no host. Nothing asked
   again: `xhci`'s disk report had not changed, so `storage_report` never acted, and `block-driver`'s own
   self-heal needs a host it was never given.

## What was fixed

- `ask_bdf_answer` reacquires `hw-enumerator` by name once on `SendFailed` or `PeerDied`
  (`gs::cap::reacquire`, as `probe_hw_enumerator` already did; the gate in `one_way_check.py` refused
  the SDK's raw `reacquire_by_name`). A class question is safe to ask again.
- The failed ask is logged, `pci_class_absent` answers `Option<bool>`, and an unknown answer sets
  `UsbState::storage_unsure`. While it is set the main loop waits on a 2 s bound and `storage_recheck`
  asks again; a storage driver this supervisor started whose hosts differ from what it should hold is
  restarted. An adopted one is left alone.

## Evidence

- QEMU riscv64 `virt`, stick behind `xhci`, `-smp 4`, `chaos max-carnage hw-enumerator,block-driver 30`.
  Before: 298 failed asks, 30 spawns with no host, storage unavailable after the storm. After: 0 failed
  asks, 31 of 31 spawns given `xhci`, a file written before the storm read back. Identity 24/24.
- **Pi 4 card:** 38 of 38 `block-driver` spawns given `xhci`, storage back after 100 rounds.
- **VisionFive card, 100 rounds:** the backstop fired for real once. `hw-enumerator` was itself dead when
  asked ("could not be reacquired by name ... not running"), `block-driver` started with no host and the
  flag was set; 0.36 s later `hw-enumerator` was back, the supervisor logged "block-driver is restarted to
  hold the USB host(s) it should (1 now, 0 given)", and `fs` logged "storage recovered".
