# 158: a core going idle could install a dead task's page table, and the kernel panicked

**Status: FIXED (2026-12-27): proven on the VisionFive 2. The Pi 2 ran four storms without a panic (2026-12-28, `backlog/155`). The Pi 4 ran one of 229 kills without a panic (`ae926a7c`, 2026-12-28), and the T630 one of 298 (2026-12-28). The Wyse has not run it.**

Under `chaos` (`backlog/155`) the VisionFive panicked three times. One core went silent as it left a task for its idle
loop, and ten seconds later the others stopped the machine, as they should.

## What was wrong

A core turned its interrupts on and announced itself ready a moment before it recorded the page table its idle loop comes
back to. A task woken in that moment ran first. Coming back from it, the core recorded that TASK's table as the idle one.

Nothing showed until the task was killed and its table's memory reused. The next time the core went idle it installed
whatever was there. That did not map the kernel, so the core could fetch neither its next instruction nor the handler
that would have reported the fault.

Whether it could happen was settled at each boot. Every port has the gap. The VisionFive prints a line in it, which makes
it 2 to 3 ms long.

## The fix

- A core runs no task until it has recorded its idle table: `CORE_CAN_IDLE` in `kernel/src/task/scheduler.rs`. A task
  woken before that is picked up by the idle loop's first look.
- On RISC-V, a switch checks that the table it is about to install maps the kernel, and says what it found if it does
  not. The same fault would now name itself at once.

No syscall, capability or kernel responsibility was added.

## How it was shown

| Where | Without the fix | With it |
|---|---|---|
| QEMU, the gap stretched to 300 ms, one run each | panic in round 1 | 12 rounds of 12 |
| VisionFive, `chaos max-carnage all-services 30 yes verify pace 1000`, a fresh boot each time | panic in the sixth storm | 23 storms, no panic |

`osdev test identity` passes 25 of 25, and `osdev test cores` finds the same 13 services on 1, 4 and 16 cores.

## Not covered

No test holds the order in place: taking `CORE_CAN_IDLE` out would pass every suite, since the gap is too short in QEMU
unless it is stretched.
