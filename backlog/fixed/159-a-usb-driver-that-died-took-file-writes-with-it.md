# 159: a USB driver that died took file writes with it, and nobody was told

**Status: FIXED (2026-12-27).** Proven on the VisionFive 2 and in QEMU.

Found by `chaos ... verify` (`backlog/155`): a file held pieces of two different writes, and passed its checksum.

## What was wrong

`xhci` answers a piece of a file when it HOLDS it, and writes it with its neighbours up to 10 ms later. That is most of a
USB stick's speed. `dwc2` does the same. If the driver died in between, the pieces went with it. The writer sent again
only the one piece that had failed; the ones before it had been accepted.

- **Shown** by `chaos max-carnage xhci 60 yes verify pace 1500`, twice in two minutes. In one file, pieces 0 to 11 were
  from one write and 12 to 15 from another. `fs` lived throughout and only the write of piece 12 had failed. In the
  other, 0 to 14 were old and 15 new. At most sixteen pieces are held at once.
- **The checksum did not catch it,** though a comment in the driver said it would: the blocks still held an older file's
  data, whose checksum is good.
- **Any program that writes a file in pieces could lose some:** `copy`, `download`, `edit`, an install.
- Not affected: AHCI and SD, which write before they answer; folders and other metadata, which are never held.

## The fix

Nothing in the kernel. The writer asks.

- `fs` keeps a number that changes whenever something it accepted may be lost. A program notes it before it begins
  (`gs::fs::Fs::mark`) and asks again after the last piece (`settle`), which also has the disk finish every write. The
  same number: the file is on the disk. Another: `Error::Lost`, write the file again.
- **A new driver cannot know what the last one held,** so its first flush answers "lost", once. `fs` then changes its
  number and flushes again. A new `fs` starts from another number, so the two dying together is covered.
- `gs::fs::Fs::write`, `copy` and the shell's reports write the file again themselves, three times at most. The rest say
  what happened and leave the old file in place: the shell asks before it moves a temporary file over a real one.

## Proof (2026-12-27)

- **On the VisionFive 2,** more than twenty storms of 60 kills on `xhci`, which before the fix kept a mixed file twice in
  two minutes. No file was wrong. The writers were told of lost pieces instead: 57 writes in the first storm, with 184
  files checked.
- **In QEMU,** `osdev test fs-heldlost` kills the driver while it holds pieces: 40 writes were reported lost and 119 files
  checked, none wrong. All 25 filesystem suites pass.
- **The cost:** 10 MB copied on a USB stick in 18.0, 18.0 and 20.6 s before, and 20.7, 17.7 and 19.6 s after.

The Pi 2 has run it (2026-12-28): `dwc2` killed 60 times and three all-services storms, 68 file checks, none wrong. So has
the Pi 4 (`ae926a7c`, 2026-12-28): `xhci` killed 60 times, 96 writes told of lost pieces, no file wrong. Still owed a run on
hardware: the x86 boards.
