# 162: `selfcheck` had not run on the VisionFive's latest build

**Status: FIXED (2026-12-27).** It passes, and nothing needed changing.

`fs`, `xhci`, `chaos` and the kernel's idle path had all changed since `selfcheck` last ran on this board
(`backlog/fixed/158`, and the entries beside it).

Run on four harts: **678 checks, 0 failed, 1 skipped, in 97 s.** The skip is the driver package made for a device only
QEMU has; its signature and contract were checked, and it was not started.
