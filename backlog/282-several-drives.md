# 282. Several drives: names from the hardware, one in use, and what each holds

**Status: OPEN.** 2027-01-01. Decided, and only the words are built: `docs/drives.md` 5.

`block-driver` stops at the first SATA port that has a disk, and that disk is the machine's storage. Another disk is not shown by `drives` at all, and one put in an earlier
socket takes the first one's place without a word. `drives use` is there, and with one disk found it can only say whether that one is in use.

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
| `drives use` of a drive that is not GSFS | refused, with `cd ssd://` to look at it |
| A stick is pulled out | the next command on it says so (`backlog/283`) |
| The drive in use is missing at the start | none is in use, and no other is taken |
| A second marked drive, from another GodspeedOS machine | none is in use, and both are named |
| A drive cannot be read | it is listed as `could not be read`, and flashing it needs `force` |

The question names the drive with its model, and the formats: `ssd2, KINGSTON SA400S37240G, 228936 MiB, raw -> GSFS`. For the one in use it says what is lost: files, installed packages,
trusted keys, WiFi keys, settings. A message that needs storage says `no drive is in use`, and names `drives`, since there is no one name to flash.

## Parts of a drive

**GodspeedOS takes a whole drive, in two parts:** a small one at the front for the system, from which the machine starts, and the rest for GSFS. GSFS takes the whole disk today, from its first
block, so nothing could be started from it and adding that later would erase it. So `drives flash` is to leave the front free, for two copies of the system (`backlog/150`), and GSFS is to start
after it. A drive flashed before that is flashed once more.

- The first part is not a drive and not in the list: nothing of yours is in it.
- **It is 512 MiB, 256 for each copy.** The whole system is about 4 MiB (2027-01-01), so that is some 60 times today's, and making it larger later would erase the drive. It stays small, since drivers and
  apps are packages and are kept with your files. Should it ever not fit: one copy in place of two, or only what starts the machine there and the rest in GSFS. `os install` measures first, and
  refuses before it would write over your files.
- ChromeOS and Android keep two copies of the system for the same reason. ChromeOS, too, keeps what is yours in a part of its own.
- A stick formatted as FAT32 or exFAT has no such part: it is for carrying files.
- Settings, packages and your files stay in one part, as folders, `/system` and `/users`. Two parts would each have a fixed size, so one could be full while the other is empty, and
  `/` would be two trees joined, which is mounting.
- Putting the system in again, or a newer one, writes the first part only.

**Another system's disk can have several parts.** The first step reads the largest one that it knows, as `ssd://`. How the others are reached is not decided.

## What to build

1. GSFS starts after a free front part, and `drives flash` leaves one.
2. `block-driver` finds every disk, with its name and model, and serves each by its number. **Each has a time limit of its own**: a failing disk can take many seconds, and the others must not wait for it.
3. The mark that says "in use", which `drives use` writes and formatting does not. `fs` uses the marked one, and none where there is not exactly one. No disk has the mark today, so each machine
   needs `drives use` once.
4. The list and the questions as above, and paths to the others.
5. The stick the machine was started from: how the system knows which one it was is not looked at yet.

An NVMe disk has no driver at all, which is separate work: a machine whose only disks are NVMe starts with no storage.
