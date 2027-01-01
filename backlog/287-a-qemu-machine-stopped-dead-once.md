# 287. A QEMU machine stopped dead during `background copy`, once

**Status: OPEN** - seen once, 2027-01-01, in `osdev test jobs` at `e4bb3dcb`. Not reproduced, cause not known.

## What was seen

Eight checks passed, then every one after `background copy /nosuch.txt /out.txt` timed out. That command starts the copier service.

- The disk image was last written 12 seconds after the machine started, and nothing more was seen to happen.
- 90 minutes later the QEMU process had used 7.5 seconds of processor time, and 0.02 seconds in a 5 second sample. So it was not a busy loop, and not an idle machine either: an idle one still takes its timer ticks.
- The serial output was lost. The suite keeps it in memory and writes it when it ends, and it was stopped before that.

The processor time fits a machine whose cores are all halted with interrupts off (a panic) and one that QEMU has paused (the suite starts it with `-no-reboot -no-shutdown`, so a triple fault pauses it). Nothing says which, or whether the fault is the kernel's or QEMU's.

## What was tried

The same image and a copy of the disk, started again and typed the same commands, with QEMU's monitor open: 32 starts and 96 starts of the copier, 21 of those machines beside a compile with three jobs. None stopped.

## What was changed

A suite whose wait times out now writes what the machine has said so far to `build/tests/last_timeout_serial.log`, so the next one leaves evidence.

## What is left

See it again. Then read that log, and ask QEMU's monitor for `info status` and `info registers -a` before stopping the machine.
