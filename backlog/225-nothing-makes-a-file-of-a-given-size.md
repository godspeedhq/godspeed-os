# 225. Nothing makes a file of a given size

**Status: OPEN - built into the shell 2026-12-30 (`utilities/72_generate.md`), and run on the ThinkPad X201 (`backlog/226` has the figures).** It becomes a package once the shell can hand a program one file ("Built in, or a package").

To measure a disk or a network, or to test the edge of a size, somebody needs a file that is large, or exactly so many bytes. GodspeedOS cannot make one. `write` takes what is
typed or piped, a pipe carries 16 KiB, and `copy` makes one file from one. So the file is made on another computer and downloaded, which needs a network to test a disk.

`generate` makes one, for testing disks, networks, damage, speed and recovery. It is to be small and predictable: no kernel change, and nothing new where something exists.

## The command

    generate 1024 to file.bin
    generate 10MiB to test.bin
    generate 100MiB random to test.bin
    generate 100MiB random seed 42 to test.bin
    generate 100MiB zero to test.bin
    generate 100MiB to test.bin overwrite
    generate 100MiB to test.bin check
    generate check test.bin
    generate check test.bin seed 42
    generate help

**Sizes.** A plain number is bytes, and so is `B`. `KiB`, `MiB`, `GiB`, `TiB` are 1024 times each; `KB`, `MB`, `GB`, `TB` are 1000. `0` makes an empty file. Anything else (`1.5MiB`,
`10X`, `10M`, a size past 64 bits) is refused, saying what is read. `10M` is refused because it does not say which of the two it is. (The shell's `events` budgets refuse `MB` for the
same reason; here both kinds are wanted, since a disk is sold in one and memory in the other.)

**Contents.**

- *Pattern*, when nothing is said: always the same bytes. Each depends on its place in the file, so a missing, repeated, misplaced or changed block is seen.
- *random*: looks random and does not compress. The same seed gives the same bytes on every machine. With no seed it picks one from the clock and says which. It is not for
  secrets, so it does not need the hardware's random numbers, which the X201 lacks (`backlog/fixed/224`).
- *zero*: every zero is really written.

Pattern and random are **one generator**: the pattern is a seed that is always the same. It works in whole 64-bit numbers written low byte first, from the seed and the place, so
every processor gives the same bytes, and a check can start anywhere.

    gsh> generate 100MiB random to /test.bin
      wrote       /test.bin
      contents    random, seed 8841207734
      size        100.0 MiB (104,857,600 bytes), all written
      time        3.1 s   32.3 MiB/s

    gsh> generate check /test.bin seed 8841207734
      damaged     /test.bin   first wrong byte at 41,943,040

(The figures are made up.)

**`generate check`** reads a file back and compares. Without it the pattern has no use: nothing else could say that a file is damaged. It needs no second copy, so a file fetched from
another machine is checked the same way. With no `seed` it tries the pattern, then zeros; a random file needs its seed. It pipes as records.

## How it writes

1. The whole line is understood, the path looked at and the room asked for, before anything is touched.
2. A file that exists is refused without `overwrite`. The new file takes its space before the old one gives its own back, so an overwrite needs room for both.
3. `create_sized`, then `write_at` in pieces of `IO_CHUNK` from one fixed buffer. A larger piece is used when `gs::fs` can send one (`backlog/221`).
4. `settle` after the last piece, and only then is it called written. The time and the speed include that.

A bar and `[q]`, as `download` has.

**When it fails,** it says where the file was going, how many bytes were accepted and why it stopped. An `fs` that is slow is offered the same piece again, which is harmless: the same
bytes go to the same place. When `fs` restarted in the middle, or `settle` answers that some may be lost, the file is begun again and that is said, three times at most, as `copy` does.

**An unfinished file is deleted, and that is said**; if it cannot be deleted, that is said. An old file that was to be replaced and may still be there is left alone. The file has its full size from the first moment (`create_sized`), and what was not
written yet can hold an older file's bytes, which pass their checksum. Left there, it would look finished in `dir`. If the program itself dies nobody can tidy, and `generate check`
is what finds out.

## Built in, or a package

A package can be installed and upgraded alone, which is what is wanted. Two things stand in the way today:

- **It would hold the whole disk.** A package that writes a file must be granted `fs`, and that is every file on it, `/system` too. CLAUDE.md 14.1 calls that trusting it with the machine.
  It is a great deal for a program that writes one file of junk.
- **It would not know the folder one is in.** A utility package is handed the words of its line and nothing else, so `to file.bin` has no meaning to it.

Three ways:

1. **Built into the shell**, like `copy` and `churn`. Works now, with the least code. Upgraded with the OS.
2. **A package granted `fs`.** Works now with whole paths only, and with that authority.
3. **The shell opens the one file and hands the package a capability to it.** A file is already a capability (CLAUDE.md 7.10), so no kernel change. The package could write that file and
   nothing else, and would need neither `fs` nor the folder. It is new in `gs::program` and in the shell, and every later package that reads or writes a file would use it.

Decided 2026-12-30: 1 now, with the generator and the reader of its line in a file of their own that knows nothing of the shell (`services/shell/src/pattern.rs`). Then 3 as an entry of
its own, and `generate` the first to move.

## Tests

On the PC, with no machine: sizes and units, overflow, the generator against bytes written down once, and that it gives the same when begun in the middle.

In QEMU: 0, 1, 507, 508, 509 and 3556 bytes and one either side; a size that is no multiple of the buffer; the same seed twice, and on a second architecture; a file that exists, with and
without `overwrite`; too little room; `[q]`; `fs` killed half way; one byte changed, and the check naming its place.

On hardware: the speed on each board, and a file larger than the machine's memory on the T630. On a Pi 2 with a USB stick that takes too long to be part of a suite.

Memory needs no test of its own beyond the build's stack check: there is one fixed buffer and no heap.

## Why it is not part of `write`

`write 10MiB to /big.bin` already means something: a file named `10MiB` that holds the words `to /big.bin`. It would go wrong without a word.

## Done when

It has its page in `utilities/`, its help and the tests above, and its speed on the T630 stands here.

## Found on the way

`fs` counted the blocks of a new file with a sum that wraps near 2^64 (`create_sized`), so a size of that order would have made a file of one block that says it is enormous. It now
divides without the sum and answers that there is no space.
