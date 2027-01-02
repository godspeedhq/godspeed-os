# 290. There is no driver for an NVMe disk

**Status: OPEN (2027-01-02), not started.** No test machine here has one, and it waits until one does.

A PC from about 2016 on often has an NVMe disk and nothing else. GodspeedOS starts on it and has no storage, so `os install` has nothing to install on. `hardware` names the disk's
controller (PCI class `010802`) and says that nothing drives it.

What it would take:

- **A program of its own**, or a part of `block-driver`, beside SATA and USB. It must be built in: a disk driver is one of those that no package can be installed without (`backlog/150`).
- The controller is found by class as the others are (CLAUDE.md 12.3), with its registers, one interrupt and a DMA arena. It is one register window, an admin queue pair and one pair for the disk.
- `fs` needs to know when a write is on the medium. NVMe has a Flush command, which is the barrier the journal asks for (CLAUDE.md 6.1).
- Its name is `nvme`, then `nvme2` (`docs/drives.md` 2).
- QEMU has such a disk (`-device nvme`), so it can be written and tested without one. A real one is still needed before it is called supported.
