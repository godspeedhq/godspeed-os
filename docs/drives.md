# The drives model

> **Status:** design, non-normative. What is built is said in each section. The commands are `utilities/15_drives.md`; the formats of other systems are
> `backlog/276`. Trails `CLAUDE.md`; does not amend it.

## 1. What a drive is

A drive is a disk, a disc or a stick, with its own tree of files. There is no single tree that all of them are joined into, so there is nothing to mount: a drive's
files can be reached while it is plugged in, and not when it is not.

**One of them is in use.** It is the one GodspeedOS keeps its settings, packages and keys on, and every path from `/` is a path on it. `drives use <drive>` chooses it. Looking
at another needs no choosing: `cd` goes to it, and `/` stays where it was. If `/` moved too, `copy HOLIDAY:a.jpg /users/default/a.jpg` could put the file back on the stick it
came from.

## 2. Naming one

Every drive has a **name** and a **number**, and either is taken wherever a drive is named. It keeps both while it is plugged in, whatever else is pulled out.

| Drive | Name | Built |
|-------|------|-------|
| A SATA disk that says it does not turn | `ssd`, then `ssd2` | yes, where it holds GSFS (`backlog/282`) |
| A SATA disk that says how fast it turns | `hdd`, then `hdd2` | the same |
| A SATA disk that says neither | `drive`, then `drive2` | the same |
| A CD or DVD drive | `disc`, then `disc2` | the first, numbered after the disks |
| A USB stick | `usb`, then `usb2` | where it is the machine's only disk (`backlog/276`) |

The name is what the drive says it is, and nothing is guessed. The first of a kind has no `1` in its name, as the second EHCI controller is `ehci2`.

It may also have a **label**, which is written on the drive itself and goes with it from machine to machine.

## 3. A path on a drive

`<drive>:<path>`, where the drive is given by name, number or label:

```
dir disc:
read disc:notes.txt
copy "HOLIDAY 2026:beach.jpg" /users/default/beach.jpg
cd ssd:
```

- In a label, large and small letters are the same.
- **Two drives with one label are refused, and both are named.** Nothing is guessed.
- **A name or a number comes before a label**, so a stick labelled `ssd` cannot pass for the disk.
- **One colon and no slashes** (decided 2027-01-01). In a web address, what follows `//` is the name of a machine, and `disc://photos` would say that `photos` is one. The prompt spells a drive
  the same way, `gsh:disc>`. `disc:/photos` is answered with `disc:photos` and not taken.
- **A name cannot have `:` in it**, which `fs` refuses for a new file or folder, as Windows does. One that has it from before, or from another system, is opened as `./notes:old.txt`.
- **A program is given the number**, `1:photos/a.jpg`, and `gs::fs` takes such a path everywhere. Names and labels are what a person types, and the shell looks them up.
- **Two drives beside the one in use are open at once**, so a copy between two sticks opens each of them once. A third closes the one asked for longest ago: nothing is lost by it, and it
  is slower. Opening a drive finishes what was cut off on it, as any start does, so it can be written to by that.
- **A disc, and a stick from another system, are read by a package**: `godspeed/disc`, and `godspeed/usb-stick` for FAT and exFAT (`backlog/276`). Each holds a capability to that device alone, so the worst a
  damaged stick can do is end the program that reads it. Nothing on either can be changed. Without the package, the path says which to install.
- **`move` does not go between drives.** It would be a copy and then a delete, and a failure between the two would have to be explained; it says so, and both words are there.
- **A label is looked up at each command.** After `cd HOLIDAY:` and another stick in its place, the next command fails and reads nothing of the other.

## 4. Changing a drive

`drives flash`, `reset`, `set` and `clear` change the drive itself. They take its name or number and **never its label**, since two drives can have the same one, and **the drive is
always said**, since with two plugged in a default would sooner or later erase the wrong one. `flash` and `reset` show which drive it is in their question: its name, label, model, size, and what it holds now.
All of them work on any drive that is listed, in use or not.

`drives show <drive>` lists the parts of a drive, whoever divided it, and takes a label as it changes nothing. A place in the table that is not on the drive keeps its number and says `not on it`.

`drives check` and `drives scrub` destroy nothing, and mean the one in use when no drive is said. `drives use` erases nothing either, and takes a label.

`drives flash` needs no restart. `fs` refuses to format a disk that holds another system's files or partitions, or one that it could not read,
unless `force` is given. The whole drive is for files, but for 1 MiB at the front with its partition table (`docs/persistence.md` 6.19).

A disc's label was written when it was burned and cannot be changed. Nothing keeps a name of this machine's own for such a drive: one drive would be called two things on two machines.

## 5. Which one is in use (built 2027-01-01, `backlog/282`)

Which drive is in use is written on the drive itself, so that it is the same one in whichever socket it is.

| Marked as in use, at the start | What happens |
|--------------------------------|--------------|
| One drive | It is the one in use |
| None | None is in use, even with one GSFS drive there: it is said, and `drives use` chooses |
| Two or more | None is in use: they are named, and `drives use` chooses |

- **Formatting only formats.** It never makes a drive the one in use, or the first of several to be formatted would become it by the order they were typed in.
- With none in use, `drives use` takes effect at once. With one in use it takes effect at the next restart, since programs have their settings and packages open on the other.
- A choice for the next start can be taken back before it: `drives use` with the drive that is in use. If `fs` alone starts again first, that is the next start as well.
- **Moving the mark never leaves two.** The others lose it before the chosen drive gets it, so a power cut between leaves none in use, or the choice still to be finished at the next start.
- **A drive cannot choose itself.** Each has a number of its own, given when it is formatted or first in use, and the drive in use names the one that is to follow it. A
  stick that says it is next, and is not named, is left as it is, and the log says so. After a restart of `block-driver` the drive must have the same number (`backlog/fixed/288`).
- **Only the drive in use, and one that a command names, is written to**, and `block-driver` holds to that as well as `fs`. A driver that starts again is told of no drive, and may count them otherwise than the last one did. So it
  writes nothing until `fs` has read the mark again, which it does by itself.
- **A drive unplugged or exchanged while it runs** is not touched again until it has been asked what it is and the marks have been read anew.
- Nothing is moved: settings and packages stay on the drive they are on.
- Only a GSFS drive can be used so. Another is refused, and `cd` is how to look at it.

The last two rows of the table cost a start without storage. A guess there could take the settings, packages and trusted keys of a drive that came from another machine.

## 6. The system on a drive (built 2027-01-02, `backlog/150`)

`os install on <drive>` (`utilities/74_os.md`) takes 512 MiB from the end of the files and makes two parts of a drive that had one:

| Blocks of 512 bytes | What |
|---|---|
| 0 | the loader's first block, with the drive's own table entries in it |
| 1 to 33 | the partition table, which now has three parts |
| 34 to 2047 | the loader's next blocks, for a PC that starts the older way (BIOS). A part, so that nobody takes them for free |
| 2048 on | the files |
| the last 512 MiB | the system: a FAT32 volume with the loader, its menu, and room for two copies of GodspeedOS |
| the last 33 | the copy of the table |

- **The files are made smaller first**, in one journalled change, and only then does the table say so. A power cut between leaves a drive whose files are right and whose table is older, which the same command mends.
- **The volume is worked out and not kept anywhere.** `lib/bootvol` says what each of its blocks holds, from the lengths of the files. So nothing of 512 MiB is built, and only the blocks that
  hold something are written. FAT is there for the firmware and the loader, which can read nothing of ours.
- **The menu is the last thing written**, and is cleared first. Until it is there the drive starts nothing and `os` does not list it. Before it come the volume, the loader's blocks, and block 0, each on
  the medium before the next.
- **Where the system comes from.** The kernel hands out the files that the boot loader read at the start: the system, and the loader's own, which every image and the network start name as modules
  (InspectKernel query 33). A machine started with an older menu has them not, and `os install` says so before it asks anything.
- **`fs` writes it, and reads it itself.** It already holds the disks. The request says which drive and what the version is called, and never what to write, so nobody can have another system put there.
  It is refused to a sender that does not hold `service_control`, by the kernel's word for it (CLAUDE.md 14.4).
- **It is written a piece at a time**, up to 56 KiB for each request, so `fs` serves others between two of them.

Checked in QEMU by `osdev test os`: a blank drive, one with files, one with files in the way, another system's, and a power cut in the middle; then machines started from those drives alone,
the older way and by UEFI.

**On a PC, 2027-01-02.** The HP T630's own disk, a 120 GB SSD in the layout from before partition tables, was refused, then flashed, given a file and the system. With nothing offered over the
network it started from that disk, the older way: the first line of the kernel came 17 seconds after the restart was asked for, and the prompt within 25. The file was there.

**A newer one beside it** (`os upgrade`, `services/fs/src/upgrade.rs`). The volume has a fixed place for each of two copies, so one is replaced while nothing of the other is touched:

1. The signed text is checked, and then the whole start-up volume is read back and has to be one that this system makes, to the last byte.
2. The copy that goes is taken off the menu. The menu is one block and is always a whole one, so this happens or does not.
3. The system is written and hashed in one pass, and only if the hash is the signed one are its tables and folder written, and last the menu with both.

A stop anywhere leaves a menu that names copies which are whole. The copy that goes is the one that is not running, and when neither runs, as on a PC started over the network, the one that does not start.

Checked in QEMU by `osdev test os`, and on the T630 on 2027-01-02: to a second version and back, each time started from its own disk.

## 7. Left out

- **Mounting.** There is no tree to join a drive to.
- **A "current drive" that `cd` is relative to.** Where you are is one thing, a drive and a folder on it, and `cd` moves it. `drives use` is not that (section 1).
- **A name that says which socket a drive is in.** The socket is where it is, not what it is.
