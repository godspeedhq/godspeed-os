# 159: a USB driver that died took file writes with it, and nobody was told

**Status: OPEN (2026-12-27): cause proven, fix built, being tested on the VisionFive 2.**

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
