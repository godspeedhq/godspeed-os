# 272. X201: the dock's DVD writer is not looked for

**Status: FIXED - 2027-01-01: a disc is seen and read. Writing one was never part of it.** Part of `backlog/178`.

The disk controller (`8086:3b2f`) has sockets 0, 1, 4 and 5, and `block-driver` stops at the first disk, the laptop's SSD in socket 0. So nothing says whether the DVD writer
in the dock's bay is there.

## Wanted

1. `drives` and `hardware` name what is in the other sockets, without making `fs` wait for the empty ones: an empty one takes about 0.6 s to be sure of.
2. A disc can be read: its size, and the files on it (ISO 9660), from the shell.
3. Writing a disc is not part of this.

The controller is one device and `block-driver` holds it, so a package cannot drive the writer beside it. Reading it belongs to `block-driver`, which would give a second device beside the disk; reading
the files on a disc does not, and can be a package.

## What is built

- `block-driver` finds a CD or DVD drive on another port and gives it memory of its own (`services/block-driver/src/optical.rs`). It never waits for the drive: a question is answered at once, with "ask again" while the drive is busy, so the disk beside it is not held up.
- `fs` passes the two questions on and knows nothing of what is on a disc. Programs ask with `gs::fs::Fs::disc` and `read_disc`.
- `drives` shows it as drive 1 with the kind of disc, and `hardware status` has a row for it. `drives flash 1` is refused; before, it meant "erase drive 0 and name it 1".
- The files of a data disc (ISO 9660 and Joliet) are read by a package, `godspeed/disc`, a service that answers for paths on the disc: `dir disc://`, `read`, `copy`, `cd` and `tree` take one (`backlog/276`).

## Seen on the X201, 2027-01-01

A data CD of 11 MiB in the dock: its name, its four files, and two of them copied to the disk, 727,456 bytes in 0.9 s.
