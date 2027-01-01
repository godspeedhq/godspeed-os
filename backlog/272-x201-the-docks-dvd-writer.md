# 272. X201: the dock's DVD writer is not looked for

**Status: OPEN - 2027-01-01.** Part of `backlog/178`.

The disk controller (`8086:3b2f`) has sockets 0, 1, 4 and 5, and `block-driver` stops at the first disk, the laptop's SSD in socket 0. So nothing says whether the DVD writer
in the dock's bay is there.

## Wanted

1. `drives` and `hardware` name what is in the other sockets, without making `fs` wait for the empty ones: an empty one takes about 0.6 s to be sure of.
2. A disc can be read: its size, and the files on it (ISO 9660), from the shell.
3. Writing a disc is not part of this.

The controller is one device and `block-driver` holds it, so a package cannot drive the writer beside it. Reading it belongs to `block-driver`, which would give a second device beside the disk; reading
the files on a disc does not, and can be a package.
