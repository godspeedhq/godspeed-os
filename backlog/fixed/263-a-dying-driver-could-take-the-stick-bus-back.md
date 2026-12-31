# 263. T630: a driver being killed could take the memory sticks' bus back

**Status: FIXED 2026-12-31, on the T630.** Found by reading the kill path after a review, never seen to happen.

A kill marks the task dead, asks the core it is on to stop, and gives the device back without waiting for that core. A `DevicePort` call under way there could ask for the bus just after the kernel
had given it back. The bus would then belong to a task that is gone, and the chipset's own small controller could not use it until a later driver gave it back.

**The fix:** each access to that bus and its release hold one lock, and an access looks inside it whether its task is dead. It either ends before the release or does nothing. The other
devices behind `DevicePort` hold nothing, so they need none of it. `scripts/source_order_check.py` pins the order (`portTurn`, and the kill's claim before the device).

**Measured on the T630 before the fix,** with a test driver that reads without end and, at its start, tries a read without asking for the bus: killed four times in the middle of reading, the bus was free each time. So the
release worked, and what the fix closes is a window of a few microseconds.

**On the fixed kernel:** four more kills, free each time, and the real driver read both sticks after. QEMU: `adv` 20/0, `kinds` 38/0, `shell` 330/0.

**Seen beside it:** the test driver was reading when the T630 was restarted, and found the bus still taken at its first start after. A restart does not clear the mark. The real driver reads for an eighth of a
second at its start and gives the bus back at every start, so this heals itself. The same line shows that the test can tell a taken bus from a free one.
