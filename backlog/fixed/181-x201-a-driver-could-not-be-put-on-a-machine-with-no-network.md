# 181. X201: a driver could not be put on a machine with no network

**Status: FIXED (2026-12-29), on the X201.** Part of `backlog/178`.

## Seen

ThinkPad X201, 2026-12-29, with a keyboard driver ready to install. A package reaches a machine by `download` or from the registry, and both need
the network. This laptop's network chip has no driver, so the driver that would fix that cannot be fetched either. On a PC files are kept on
the internal disk alone, so a USB stick does not carry one across.

## Fix

`download serial <bytes> to <file>` takes a file over the serial console, and `scripts/board_console.py put <file>` is the PC's half
(`utilities/65_download.md`). Each line has its place in the file and a checksum, and is answered before the next is sent, so a line that is
damaged or lost is sent again. It is in the shell: no change to the kernel, and no new authority.

`osdev test upload` sends 5000 bytes with one line spoiled, one cut in half and one sent twice, and compares the digest of what is on the disk.

## On the X201 (2026-12-29)

- The keyboard driver went over Intel AMT to a laptop with no network, 45486 bytes, no line sent again, and was installed and used.
- It took 70 s, because each line waited 0.15 s for its answer. The PC now sends eight lines ahead of the answers and goes back when one is lost.
  20 KB: 31 s with one line at a time, 17 s with two on their way, 10 s with four, 6 s with eight. Nothing was lost in any.
- `download serial` draws a bar, as `download` from a link does, and so does the PC's end.
- Not tried on a cable's serial port with eight lines ahead: the only machine at hand has none.

## Two faults in how it ended (2026-12-29)

- With lines sent ahead, a `q` in the file was read as a wish to stop while the disk was written, and the transfer failed. Those bytes are now kept as the file.
- After a failure the lines still coming were run as commands, and the `.partial` file stayed although nothing was said to be kept. They are now dropped,
  the file is deleted, and if it cannot be, that is said.

`osdev test upload` has a case for each. On the X201 46328 bytes went in 13 s with no line sent again, and one stopped with `q` left no file.
