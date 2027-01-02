# 282. Several drives: names from the hardware, one in use, and what each holds

**Status: OPEN.** 2027-01-01. Steps 1 to 4 of [what to build](#what-to-build) are built, the fourth in QEMU only so far. Which drive is in use is written on it, and any other that holds GSFS is reached by
a path that names it.

## The list

```
gsh> drives
  #  NAME   LABEL    FORMAT   SIZE         FREE         MODEL
  0  ssd    Windows  NTFS     457862 MiB   -            Samsung SSD 860 EVO 500GB
* 1  ssd2   data     GSFS     228936 MiB   228700 MiB   KINGSTON SA400S37240G
  2  hdd    PHOTOS   exFAT    953869 MiB   -            WDC WD10EZEX-08WN4A0
  3  disc   -        empty    -            -            HL-DT-ST DVDRAM GT33N
  4  usb    GODSPEED FAT32    15288 MiB    -            SanDisk Extreme
  * in use: `/` is this drive
  GodspeedOS 1.0.0 is on ssd2 (started this machine) and usb
```

(The models are examples.)

**A drive is called what it says it is**, and nothing is guessed:

| Name | How it is known |
|------|-----------------|
| `ssd`, `hdd` | a SATA disk can report how fast it spins, or that it does not |
| `nvme` | it is connected so (no driver yet) |
| `disc` | it reports itself as a CD or DVD drive |
| `usb` | it is plugged in by USB, whatever is inside: that it can be pulled out matters more |
| `sd` | the board's card slot |
| `drive` | a SATA disk that does not say |

The first of a kind has no number, then `ssd2`. There is no `tape`: there is no driver, and a tape is not read at any place in it.

- **MODEL is the drive's own text.** A SATA disk gives one, which may or may not have the maker in it; USB and disc drives give a maker and a model, and both are shown. `-` where there
  is none. Never a serial number. On a narrow screen it is the first to be cut short. The records have it, and FREE, as columns.
- **The lines under the list** say what is in use, and which drives have GodspeedOS, a line for each version. It is not a column, which would be empty for nearly every drive, and not the
  label, which belongs to whoever gave it, is part of paths, and can be typed by anyone. What is said comes from looking at the drive.
- The install stick is labelled `GODSPEED` when the image is made, without a version.

## The first start on a machine with many drives

1. Each drive is asked what it is, and enough is read to know its format. **Nothing is written to any of them.**
2. With none marked as in use, none is used. Files can be read on any drive whose format is known. Settings are not kept and packages are not installed, and `cd` says that there is no home.
3. `drives flash ssd2 as data` formats, and only formats. `drives use data` then chooses it, at once, as none was in use.
4. The mark is on the drive, so the next start finds it in any socket.

| What happens | What is said |
|--------------|--------------|
| `drives flash` of a disk with another system's files | refused, naming the format; `force` goes past it, and still asks |
| `drives flash` of the stick the machine was started from | refused likewise, since the machine could not be started from it again |
| `drives use` of a drive that is not GSFS | refused, with `cd ssd:` to look at it |
| A stick is pulled out | the next command on it says so (`backlog/fixed/283`) |
| The drive in use is missing at the start | none is in use, and no other is taken |
| A second marked drive, from another GodspeedOS machine | none is in use, and both are named |
| A drive cannot be read | it is listed as `could not be read`, and flashing it needs `force` |

The question names the drive with its model, and the formats: `ssd2, KINGSTON SA400S37240G, 228936 MiB, raw -> GSFS`. For the one in use it says what is lost: files, installed packages,
trusted keys, WiFi keys, settings. A message that needs storage says `no drive is in use`, and names `drives`, since there is no one name to flash.

## Parts of a drive

**`drives` looks after files, and `os` after the system.** `drives flash` gives the whole drive to GSFS, but for 1 MiB at the front with a partition table. `os install` makes room for the system when
somebody wants it there (`backlog/150`), so a drive that only holds files loses nothing to it.

- **The room comes from the end of the files**, and they stay: GSFS puts a new file in the first place that fits, so the end is normally empty. When something is there, `os install` refuses and
  changes nothing. `os remove from` can give the room back.
- **It is 512 MiB, 256 for each of two copies.** The whole system is about 4 MiB (2027-01-01), so that is some 60 times today's. It stays small, since drivers and apps are packages and are kept with
  your files. `os install` measures first.
- ChromeOS and Android keep two copies of the system for the same reason. ChromeOS, too, keeps what is yours in a part of its own.
- A drive flashed before 2027-01-01 has GSFS from its first block and no place for a table. It goes on working as it is, and has to be flashed once more to have the system put on it.
- Not checked: that a PC with the older firmware (the X201) and the Pis start from a part at the end of a large drive.
- Settings, packages and your files stay in one part, as folders, `/system` and `/users`. Two parts would each have a fixed size, so one could be full while the other is empty, and
  `/` would be two trees joined, which is mounting.
- Putting the system in again, or a newer one, writes its own part only.

**Another system's disk can have several parts** (decided 2027-01-01). `drives show` lists them, and is built: of a disk by `fs` (`OP_PARTS`), and of a stick by the package that reads it. The label is that of a GSFS part;
another system's is `-` for now. Reaching a part by its number after a dot is not built:

<!-- doc-command-ok: a mock-up, of which `cd ssd2.2:` is not built -->
```
gsh> drives show ssd2
  PART  FORMAT   SIZE         LABEL
  1     FAT32    100 MiB      -
  2     NTFS     228300 MiB   Windows
  3     NTFS     530 MiB      -
gsh> cd ssd2.2:Users
```

- Parts are counted from 1, in the order of the drive's own table. `1.2:` is the same place, by the drive's number.
- `ssd2:` with no part is the largest one that can be read.
- A label finds its part, whichever drive that is on, and two with the same one are refused, as for drives. The prompt is `gsh:ssd2.2>`.
- **Only files are reached so.** `drives flash` and `drives reset` take a whole drive and refuse a part, so that a mistyped number erases nothing.

**There is no `drives partition`.** The two needs for one are met: `drives flash` for files, and `os install` for the system. Sizes chosen beforehand leave one part full and another empty. To
share a drive with another system, its files have to be made smaller first, which its own tools do. What may come, when somebody needs it, is `drives flash` or `os install` into space that is
already empty.

## What to build

1. **Built 2027-01-01.** `drives flash` writes the table, with GSFS in a part of its own (`services/fs/src/parts.rs`, `docs/persistence.md` 6.19), on a drive of 1 GiB or more. In QEMU on a 120,000 MiB
   drive: formatted twice, read after a restart with its first table damaged, reset. The X201's disk, flashed the old way, was read and checked with it: 966 files, none bad. Not yet done to a real disk.
2. **Built 2027-01-01**, and tried in QEMU with three disks and a disc, and on the X201 and the T630, which have one disk each. `block-driver` finds every SATA disk, up to 8, and serves each by its number, with memory of its own. `drives` and its records list them by name and model, with what each
   holds. Nothing but drive 0 can be changed, checked or opened by a path, and that is said.
   - The first disk is found at the start, as before. The others are looked for when somebody asks for the list, so a start is no slower, and a disk plugged in later is found too.
   - **One that lets a command run out of time is left alone** until the list is asked for again. While that one command runs, the others do wait: the driver does one thing at a time.
   - One pulled out is not listed, and is still counted, so the others keep their names and numbers. One put in its place is asked what it is before anything is read from it.
   - A disc drive's number comes after the disks', so it goes up by one when a disk is added.
   - Left: a USB stick beside a SATA disk (`backlog/276`), a second disc drive, and the SD card.
3. **Built 2027-01-01**, in QEMU, and on the X201 and the T630, where `drives use ssd` was typed once and held over a restart. The mark that says "in use", which `drives use` writes and formatting does not (`docs/drives.md` 5). `fs` uses the marked one, and none where there is not exactly
   one. No disk had the mark before, so **each machine needs `drives use` once**, and says so until then.
   - Tried with two GSFS drives, another system's and a disc: chosen, found again, moved at a restart, taken back, two marked at once, and the disk driver killed while the drive in use is not the first.
   - `drives flash` and `drives reset` now send the drive's number, and `fs` erases nothing when it is not the one it would write to. Before, `fs` erased "the drive", whichever it was turned to.
   - A disk exchanged while the machine runs is seen by the driver, which then answers nothing for it until `fs` has looked at the marks again. **Not tried:** QEMU was not made to exchange one.
   - Every drive's first blocks are read at the start now, so one that answers slowly makes the start slower. Not measured on a machine with several.
4. **Built 2027-01-01, in QEMU.** Paths to the other drives, and every command that changes or checks one (`docs/drives.md` 3 and 4). The request carries the drive's number before it (`OP_ON` in
   `services/fs`). A number is not the drive: where a disk is pulled and another gets its number between two requests of one command, the second goes to the other disk. `fs` asks what is there each
   time it opens one, and a request that fails closes it, but it has no mark to know the disk by, as it has for the one in use. Left: the parts of a drive (`ssd2.2:`), which needs a package that reads another system's files and is given a part of a disk, as `usb-stick` is given a stick.
5. The stick the machine was started from: how the system knows which one it was is not looked at yet.

An NVMe disk has no driver at all, which is separate work (`backlog/290`): a machine whose only disks are NVMe starts with no storage.
