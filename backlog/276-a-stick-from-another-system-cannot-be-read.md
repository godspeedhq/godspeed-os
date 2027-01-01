# 276. A stick from another system cannot be read, and is called "not formatted"

**Status: OPEN, decided 2027-01-01.** Step 1 and paths on a disc are built; the rest after the X201's and the T630's drivers.

## What is wrong

Godspeed reads its own file system and nothing else. A stick from Windows, a Mac or a camera is shown by `drives` as

    #  LABEL        STATUS   SIZE
    0  -            raw      256 MiB  - not formatted -

which is untrue for such a stick, and invites somebody to erase what is on it. `drives flash` refused a disk with a partition table or a FAT start block unless told to
force it, and would have erased one that is ext from its first block to its last, where the first block is empty.

## The steps

1. **`drives` says what it sees. BUILT 2027-01-01** (`services/fs/src/holds.rs`). The first block of a partition names FAT, exFAT and NTFS in plain bytes, and ext4's second kilobyte has its own number.
   Anything recognised is shown by name and as not ours, and `drives flash` and `drives reset` refuse it, as they refuse a disk
   that could not be read. Anything else is "not recognised", never
   "not formatted": only a disk whose first block is all zeros, and that has none of the marks, is blank. Seen in QEMU; no such stick has been tried on a machine.
2. **Read FAT32 and exFAT**, which are what sticks and camera cards have.
3. **Read NTFS**, for Windows disks. Never written.
4. **Write FAT32 and exFAT**, by itself and later: a mistake there costs somebody their files.
5. Read ext4, if it is asked for.

## How

- **Each format is a program of its own, a package, and not part of `fs`.** What is on a stranger's stick may be damaged or made to do harm. The reader holds a
  capability to that stick alone, so the worst it can do is die, and the machine's own disk is not in its reach.
- **The commands are those there are.** `dir`, `read` and `copy` take a path on another drive, and `disc` is no longer a command. Decided 2027-01-01, and built for the disc (`gs::fs::served_by`, `resolve_path` in the shell):
  - Each drive has a **name**, given by what it is and not by what is in it: `disc` for the CD or DVD drive, `usb`, `usb2` for sticks. `drives` shows it, and so does its number.
  - A path may start with either: `disc://path/` or `1://path/`. One that does not is on the machine's own disk, as today.
  - The label somebody gave a disc is shown and is not an address: it can be blank, hold spaces, or be another's too.
  - The path is only text. What lets a program reach a disc is a capability to the service that reads it, asked for in its contract like any other peer: the shell has it, `fs` is not asked, and the
    `copier` behind `background copy` has not got it yet.
  - A file of our own called `disc:` is reached as `./disc:`.
- **Memory is fixed** (CLAUDE.md 26.6.1): no heap.

## Libraries looked at, 2027-01-01

Read from crates.io and each project's source; none has been compiled here yet.

| Format | Library | Licence | Heap |
|--------|---------|---------|------|
| FAT32 | `fatfs` 0.3.6 | MIT | optional |
| FAT32 and exFAT | `exfat-embedded` 0.2.0 | MIT or Apache-2.0 | none, by its own description; young |
| NTFS | `ntfs` 0.4.0 | MIT or Apache-2.0 | needed; forbids unsafe code |
| ext2, 3, 4 | `ext4-view` 1.0.0 | MIT or Apache-2.0 | needed; forbids unsafe code |

NTFS and ext4 therefore mean either a reader of our own, as `disc`'s for ISO 9660 is, or a fixed arena handed to the library inside its own program.
