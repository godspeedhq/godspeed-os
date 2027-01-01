# 276. A stick from another system cannot be read, and is called "not formatted"

**Status: OPEN, decided 2027-01-01.** Steps 1 and 2 are built, and a FAT stick has been read on the X201.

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
2. **Read FAT32 and exFAT. BUILT 2027-01-01**, and FAT16 with them, in the package `godspeed/usb-stick` 0.2.0: a reader of our own (`fat.rs`, no heap), which answers with `gs::drive`.
   It reads volumes that Linux made, in tests on the PC, and a damaged one is an error and never a crash. On the X201 a stick of 15288 MiB with a FAT16 part was listed by `drives` and
   `dir usb:`, and a file of 360448 bytes copied from it was the original to the byte. An exFAT or FAT32 stick has not been in a machine yet. One stick at a time, the one model the package's
   contract names, and its largest part. `background copy` from a stick asks for the same `gs::fs` in `copier`, which the next image has.
3. **Read NTFS**, for Windows disks. Never written.
4. **Write FAT32 and exFAT**, by itself and later: a mistake there costs somebody their files.
5. Read ext4, if it is asked for.

## How

- **Each format is a program of its own, a package, and not part of `fs`.** What is on a stranger's stick may be damaged or made to do harm. The reader holds a
  capability to that stick alone, so the worst it can do is die, and the machine's own disk is not in its reach.
- **The commands are those there are.** `dir`, `read` and `copy` take a path on another drive, and `disc` is no longer a command. Decided 2027-01-01, and built for the disc (`gs::fs::served_by`, `resolve_path` in the shell):
  - Each drive has a **name**, given by what it is and not by what is in it: `disc` for the CD or DVD drive, `usb`, `usb2` for sticks. `drives` shows it, and so does its number.
  - A path may start with either: `disc:path/` or `1:path/`. One that does not is on the machine's own disk, as today.
  - A drive can be reached by its label too: see *Names and labels*.
  - The path is only text. What lets a program reach a disc is a capability to the service that reads it, asked for in its contract like any other peer: the shell has it, `fs` is not asked, and the
    `copier` behind `background copy` has not got it yet.
  - A file of our own called `disc:` is reached as `./disc:`.
- **Memory is fixed** (CLAUDE.md 26.6.1): no heap.

## Names and labels

Decided 2027-01-01. Built for `drive` and `disc` the same day: names, numbers, labels and the commands. `usb`, and a second disc drive (the disk driver looks for one), are not.

**Every drive has a name and a number, and either is taken wherever a drive is named.** A disk is `drive`, then `drive2`. The first CD or DVD drive is `disc`
and the next `disc2`; the first stick is `usb` and the next `usb2`, as the second EHCI controller is `ehci2`. The first has no `1` form, and `disc1:` is answered with
`disc:`. A drive keeps its name and number while it is plugged in, whatever else comes or goes; what was unplugged gives them back.

```
gsh> drives
  #  NAME    LABEL        FORMAT   SIZE
* 0  drive   data         GSFS     457862 MiB (457650 MiB free)
  1  disc    BACKUPS      CD-ROM   11 MiB   read only
  2  usb     HOLIDAY      FAT32    15288 MiB
```

**A path may begin with a label as well**, `HOLIDAY:photos`, or `"MY STICK:photos"` with a space in it. Which stick is `usb` depends on the order they were plugged in;
a label goes with the stick.

- Large and small letters are the same.
- Two drives with one label: refused, naming both, `usb:` or `usb2:`.
- A name or a number comes before a label, so a stick labelled `disc` cannot pass for the disc drive.
- It is looked up at each command. After `cd HOLIDAY:` and another stick in its place, the next command fails and reads nothing of the other.

**A command that changes the drive itself takes its name or number, and never its label**, since two can have the same label. The drive is always said:

| Command | In place of |
|---------|-------------|
| `drives set label TRIP for usb2`, which also renames and prints `usb2: HOLIDAY -> TRIP` | `drives label [drive] <name>` |
| `drives clear label for usb2` | nothing |
| `drives flash drive as data` | `drives flash [drive] [label]` |
| `drives reset drive` | `drives reset [drive]` |

`drives check` and `drives scrub` destroy nothing, and may leave the drive out: that is the one in use. The old forms are gone, and get the usage line. `drives flash` and `reset` show
the drive's name, label and size in their question.

**A format is given with `format`**, `drives flash usb as HOLIDAY format exfat`; with none it is GSFS. `as` is always the label. `gsfs`, `fat32` and `exfat` can be
written, and the drive in use is always GSFS, since the system's own settings and packages are on it. The question shows the old format and the new, `FAT32 -> exFAT`, as another
system cannot read GSFS. A FAT32 or exFAT label has at most 11 characters, and a longer one is refused. `force` is for disks alone: most sticks come formatted, so for a stick
it would be typed every time and mean nothing.

A disc's label was written when it was burned and cannot be set. A stick's is written on the stick, so it needs writing to FAT first. Nothing keeps a name of this machine's
own for a drive whose label cannot be changed: one stick would be called two things on two machines.

Order: the words above for the disk, and labels of discs; then sticks, read by name and label; then setting a stick's label.

## Libraries looked at, 2027-01-01

Read from crates.io and each project's source; none has been compiled here yet.

| Format | Library | Licence | Heap |
|--------|---------|---------|------|
| FAT32 | `fatfs` 0.3.6 | MIT | optional |
| FAT32 and exFAT | `exfat-embedded` 0.2.0 | MIT or Apache-2.0 | none, by its own description; young |
| NTFS | `ntfs` 0.4.0 | MIT or Apache-2.0 | needed; forbids unsafe code |
| ext2, 3, 4 | `ext4-view` 1.0.0 | MIT or Apache-2.0 | needed; forbids unsafe code |

NTFS and ext4 therefore mean either a reader of our own, as `disc`'s for ISO 9660 is, or a fixed arena handed to the library inside its own program.
