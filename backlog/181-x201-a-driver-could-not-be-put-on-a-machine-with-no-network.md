# 181. X201: a driver could not be put on a machine with no network

**Status: OPEN (2026-12-29).** Built and tested in QEMU; not used on the laptop yet. Part of `backlog/178`.

## Seen

ThinkPad X201, 2026-12-29, with a keyboard driver ready to install. A package reaches a machine by `download` or from the registry, and both need
the network. This laptop's network chip has no driver, so the driver that would fix that cannot be fetched either. On a PC files are kept on
the internal disk alone, so a USB stick does not carry one across.

## Fix

`download serial <bytes> to <file>` takes a file over the serial console, and `scripts/board_console.py put <file>` is the PC's half
(`utilities/65_download.md`). Each line has its place in the file and a checksum, and is answered before the next is sent, so a line that is
damaged or lost is sent again. It is in the shell: no change to the kernel, and no new authority.

`osdev test upload` sends 5000 bytes with one line spoiled, one cut in half and one sent twice, and compares the digest of what is on the disk.

## Left

- Used on the X201, over Intel AMT.
