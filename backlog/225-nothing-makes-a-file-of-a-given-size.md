# 225. Nothing makes a file of a given size

**Status: OPEN - designed 2026-12-30, not built.** To be built after the speed work of `backlog/221`.

To measure a disk or a network, or to test the edge of a size, somebody needs a file that is large, or exactly so many bytes. GodspeedOS cannot make one. `write` takes what is
typed or piped, a pipe carries 16 KiB, and `copy` makes one file from one. So the file is made on another computer and downloaded, which needs a network to test a disk.

## The command

    gsh> generate 100M to /big.bin
      wrote    /big.bin   100.0 MiB   in 1.9 s   52.6 MiB/s

    gsh> generate check /big.bin
      good     /big.bin   100.0 MiB   every byte is as it was written

    gsh> generate check /big.bin
      damaged  /big.bin   first wrong byte at 41,943,040

(The times are made up.)

- **A plain number is bytes**: `generate 1024 to file.bin`, in the folder one is in. `K`, `M` and `G` are 1024 times each, and `KiB`, `MiB`, `GiB` say the same. `0` makes an empty file.
- **A size it cannot read is refused**, with what it does read: `1.5M`, `10X`.
- **Each byte follows from its place in the file.** So a check needs no second copy, and a file that came from another machine is checked the same way. The pattern may not repeat at the
  size of a block, or a block written in the wrong place would pass.
- **It does not replace a file**, and it looks for the room before it begins.
- A bar while it works, and `[q]`: what was written so far is then deleted.
- `generate check` pipes as records: path, size, result, and where the first wrong byte is.

## Why it is not part of `write`

`write 10M to /big.bin` already means something: a file named `10M` that holds the words `to /big.bin`. It would go wrong without a word. A keyword in front, as `append` is, would do for
writing, and the check, which only reads, would have no place there.

## Done when

It has its page in `utilities/`, its help and its tests, sizes on both sides of a block (508 and 509 bytes) are among them, and a check finds one changed byte and says where.
