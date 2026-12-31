# Utility: `generate` - a file of any size, full of known bytes

**Status:** Built (`backlog/225`), verified in QEMU (`osdev test generate`). In no released image yet.

    generate <size> [zero | random [seed <number>]] to <file> [overwrite] [check]
    generate check <file> [seed <number>]

    gsh> generate 100MiB to /big.bin
      wrote     /big.bin
      contents  pattern
      size      100.0 MiB (104857600 bytes), all written
      time      3.1 s   32.3 MiB/s

    gsh> generate check /big.bin
      good      /big.bin   100.0 MiB (104857600 bytes), pattern, every byte as it was written

For testing a disk, a network or the edge of a size. The figures above are an example.

- **The size:** a number is bytes. `KiB`, `MiB`, `GiB`, `TiB` are 1024 times each, and `KB`, `MB`, `GB`, `TB` are 1000. `10M` is refused, because it does not say which.
- **The contents:** a pattern, unless told otherwise. It is the same every time and on every machine, and each byte depends on its place, so a part that is missing, repeated, out of
  its place or changed is seen. `random` does not compress; the same seed gives the same file, and without a seed it says which it picked. It is not for secrets. With `zero` every
  zero is really written.
- **A file that is there** is refused without `overwrite`. The disk needs room for the old one and the new.
- **`check` at the end** reads the file back as soon as it is written, against exactly what was asked for: `generate 4GiB to /big.bin check`. A file that is not good is kept, to be
  looked at, and the command fails.
- **A bar** while it works, and `[q]`.

## `generate check`

It reads a file back and says `good`, or where the first wrong byte is. No second copy is needed, so a file that came from another machine is checked the same way. It sees by itself
whether a file is the pattern or zeros; a random one needs its seed. Anything else is `unknown`.

**A file cut short is good as far as it goes**, because its bytes are the right ones. Compare the size it shows with the one you asked for.

It fails unless the file is good, so a script can `assert ok`. Piped, it is one record: `path`, `size`, `contents`, `result` (`good`, `damaged`, `unreadable`, `unknown`) and `wrong_at`.

## When it cannot finish

A file has its full size from the first moment, and what is not written yet can hold an older file's bytes. So one that could not be finished is deleted, and `generate` says so, with how many
bytes were accepted and why it stopped. If `fs` restarts in the middle, the file is written again from the beginning, three times at most. "All written" is said when the disk has it,
not when `fs` took it, and the time includes that.

It is built into the shell. Why it is not a package yet is in `backlog/225`.
