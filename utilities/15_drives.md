# Utility: `drives` - manage attached disks

**Status:** **Built + QEMU-verified** (step 3 = the data primitives: `flash` / `label` /
list, as a shell built-in over `fs` - `osdev test drives` 7/7). The boot-layer
(`drives godspeed install` / `update` / `default`) and the multi-drive selectors (`use` /
`use default`) are reserved and specified here so the vocabulary is coherent from the
start, but are later steps (see §8). This doc is the user-facing utility surface; the
architecture/rationale lives in `docs/drives.md`
(multi-drive model, addressing, default-flag) and `docs/prime.md` (the boot layer).
Trails `CLAUDE.md`; does not amend it.

---

## 1. What it is

`drives` manages attached disks from the shell: list them, format (flash) a raw one as
GSFS, name it, and - later - choose the working drive and the boot drive. It is the
user-facing front end to `fs` + `block-driver`.

Because GodspeedOS boots from a removable image and disks are pluggable, the system needs
an explicit, *user-initiated* way to act on a disk - which is also what keeps it honest:
the constitution forbids *silent* reformatting (§3.12), and a human running `drives flash`
(and confirming `[y/N]`) is the opposite of silent.

## 2. Two layers: a data drive is not a bootable drive

The single most important distinction this utility draws:

- **`drives flash`** makes a drive a **GSFS data drive** - a place to hold files. That is
  *all* it does. The drive is **not** bootable; it carries no kernel, no bootloader.
- **`drives godspeed install`** makes a drive a **bootable GodspeedOS** - it stamps the
  ESP boot region (Limine + kernel, A/B slots) *and* a GSFS world onto it (GodspeedOS
  Prime, `docs/prime.md`). This is a separate, heavier operation.

The boot-layer verbs live under a **`godspeed` sub-namespace** (`drives godspeed install`
/ `update` / `default`) because their object differs from the data verbs'. In the data
layer the object *is* the drive - you `flash` the drive, `label` the drive - so flat verbs
read right. In the boot layer the object is **GodspeedOS**, installed *onto* a drive, so
the namespace names it and a bare `drives install` ("install the drive?") never happens.

Conflating them is the mistake to avoid: formatting a data disk and installing an OS are
different acts with different consequences, so they are different verbs. Likewise there
are **two distinct "defaults"** (§5), one per layer - never one ambiguous `default`.

## 3. Naming a drive

Every drive has a name and a number, shown by `drives`, and either is taken wherever a drive is named. The name is what the drive says it
is: `ssd` does not turn, `hdd` does, `drive` is a SATA disk that does not say, `usb` is a stick, and `disc` a CD or DVD drive. The second of a kind is `ssd2`. `docs/drives.md` has the whole
model and its reasons.

```
gsh> drives set label archive for ssd
ssd: data -> archive
gsh> drives set label data for 0
ssd: archive -> data
```

**A command that changes a drive takes no label**, since two drives can have the same one, and erases nothing until the drive is said:

```
gsh> drives reset data
drives: 'data' is a label, and a drive is named here by its name or number: ssd, or 0
```

**A CD or DVD drive comes after the disks** (2027-01-01, `backlog/fixed/272`), with the kind of disc in it by the drive's own word. MODEL is the drive's own text, `-` where it gives none:

```
gsh> drives
  #  NAME    LABEL        FORMAT   SIZE         FREE         MODEL
* 0  ssd     data         GSFS     457862 MiB   457650 MiB   KINGSTON SA400S37480G
  1  ssd2    -            NTFS     228936 MiB   -            Samsung SSD 860 EVO 250GB
  2  disc    BACKUPS      CD-ROM   11 MiB       -            HL-DT-ST DVDRAM GT33N
  * in use: `/` is ssd
  ssd2: another system's, not read
  disc: read only
```

(The models are examples.) **Every SATA disk is listed** (2027-01-01, `backlog/282`). Any of them that holds GSFS can be opened by a path, checked and labelled, and any can be formatted, in use or not. Nothing is written to one that no command names.

With none in use the list says so, and what to type:

```
  ssd: not in use
  no drive is in use: `drives use ssd` chooses it
```

`empty` is a drive with no disc, and `getting a disc ready` can last half a minute after a new one is put in. Godspeed writes no disc, so a `CD-RW` is read only here too.
The label is the disc's own, and `-` where it has none. Every subcommand that changes a drive refuses it.

**A USB stick from another system comes last** (2027-01-01, `backlog/276`), while `godspeed/usb-stick` runs for it: FAT16, FAT32 and exFAT, read only. FREE is `-`, as working it out would mean reading the
whole table. A stick it cannot read is listed too, and the line below the table says why.

```
  2  usb     HOLIDAY      FAT32    15288 MiB    -            Sharkoon Extreme
  usb: read only
```

**Files on a drive are reached by a path that begins with it** (2027-01-01, `backlog/276`), by name, number or label:

```
gsh> dir disc:
gsh> read disc:Autorun.inf
gsh> copy disc:setup.exe /users/default/setup.exe
gsh> cd 1:
gsh> dir BACKUPS:
gsh> copy /users/default/a.jpg ssd2:photos/a.jpg
gsh> read archive:notes.txt
```

- The name is the drive's and not the disc's, so it is the same whatever is in it. A label goes with the disc.
- In a label, large and small letters are the same. Quote one with a space in it: `"HOLIDAY 2026:"`. Two drives with one label are refused, and both are named.
- `move` works within one drive. Between two it says to `copy` and then `delete`.
- A name or a number comes before a label, so a disc labelled `ssd` cannot pass for the disk.
- A path that names no drive is on the drive in use, as always; after `cd disc:` a relative one is on the disc.
- Nothing on a disc, or on a stick from another system, can be changed: `delete disc:x` says so.
- How files are laid out on a disc is known to a package, `godspeed/disc`, and not to `fs`. Without it, such a path says which package to install.
- `disc:x` is always from the top of the drive, wherever you were on it. There is no other way to write it: `disc:/x` is answered with `disc:x`.
- So a new file or folder cannot have `:` in its name. One that has it from before, or from another system, is opened as `./notes:old.txt`.
- A file of your own that is called `disc:` is `./disc:`.

### 3.1 There is no `mount` (and why)

A POSIX reflex says "you flash a disk, then you *mount* it." GodspeedOS has **no `mount`**,
deliberately. In Unix, `mount` grafts a filesystem into the *one global directory tree*
(`/mnt/usb`) - it exists because Unix has a single unified namespace you must splice
external filesystems into. GodspeedOS has no such tree: **each drive is its own
independent tree**, addressed as `<drive>:<path>`. There is nothing to graft into, so
there is nothing to mount.

A drive's availability **is** its physical presence:

```
  plug in a raw drive → `drives` shows it as raw
  flash it            → available at once (by name, number or label)
  unplug it           → it disappears from `drives`
  replug it           → it reappears
```

When you address `disc:notes.txt`, the service that reads that drive walks the path - no "load into fs" step, no mount table, no bounded mount-slots. "Where am
I working" is a single **current location** (drive + directory), moved by `cd` (a
file-command utility, §3.2), *not* a mount. This note exists so the concept is not
reintroduced by reflex (cf. `14_poweroff.md`).

### 3.2 `drives use` and `cd`

Two things could be meant by "the current drive", and each has its own word:

- **The drive the system lives on**: its settings, packages and keys, and every path from `/`. That is `drives use`.
  The choice is written on the drive, so it is the same one in whichever socket it is. With none in use it is at once, and with one in use it is from the next start:

  ```
  gsh> drives use ssd2
  ssd2, labelled 'archive', is in use from the next start
    ssd is until then. `reboot now` starts again
  ```

  `drives use ssd` takes that back. With two drives marked, as when one from another machine is plugged in, none is in use until you choose (`docs/drives.md` 5).
- **Where you are**: a drive and a folder on it. That is `cd`, which takes a drive too: `cd disc:projects`.

`/` is always the drive in use and not the one you happen to be on. If it moved with `cd`, `copy HOLIDAY:a.jpg /users/default/a.jpg` could put the file back on the stick it came from.

## 4. Labelling is optional, and separate from flashing

`flash` *formats*; `label` *names*. They are deliberately separate verbs:

- `drives flash ssd` → a GSFS drive, with no label forced. `drives use ssd` then puts it in use.
- `drives set label archive for ssd` → give it one later; the same command relabels.
- `drives clear label for ssd` → take it away.
- `drives flash ssd as archive` → the one-shot convenience (format **and** label).

An unlabelled drive is not broken - it genuinely *has no identity yet*, so addressing it by
name or number is honest, not a fallback. Forcing a name at flash time would be imposing
policy; GodspeedOS adds identity deliberately (like the boot/default flags), never by
compulsion.

## 5. The boot default (later - Prime)

There is no `default` in the first cut because, with one data drive and no install, there
is nothing to choose. The one settled persistent default is the **boot default**:

| Default | Verb | Layer | Means |
|---------|------|-------|-------|
| Boot default | `drives godspeed default <drive>` | boot | which **installed** GodspeedOS the machine boots (ESP/bootloader level; `docs/prime.md`) |

A persistent *working-location* default - booting straight into a particular data drive,
which a session `cd` does not survive - is the only thing the dropped `drives use default`
would have added. It is **deferred** (§3.2, §26.2): decided alongside the file commands and
multi-drive, not invented now. (When it lands it is the data layer's concern, kept distinct
from the boot default - you might boot off drive 0 yet work on drive 1.)

## 6. Command set

| Command | Effect | Persists? | Step |
|---------|--------|-----------|------|
| `drives` | list every drive: number, name, label, format, size, free space and model. The format is `GSFS`, `raw`, or the name of another system's file system (`FAT32`, `exFAT`, `NTFS`, `ext`, `FAT32+NTFS` for two partitions, `partitions` for a table whose contents are not known), which is not read yet | - | **3** |
| `drives show <drive>` | the parts a drive is divided into, in the order of its own table: the older kind and the newer, at most 16. By name, number or label, since it changes nothing | data: yes | 2 |
| `drives use <drive>` | the drive the system lives on: its settings and packages, and every path from `/`. By name, number or label, since it erases nothing. At once when none is in use, and otherwise from the next start (§3.2) | - | **3** |
| `drives flash <drive> [as <label>] [force] [yes]` | format the drive as a GSFS data drive (asks `[y/N]` - it ERASES); optional label. It does not put the drive in use, which is `drives use`; the one that is in use stays so. `fs` REFUSES a disk that holds another system's files or partitions, and one it could not read; the word `force` formats it anyway. The word `yes` answers the `[y/N]` in advance (the warning still prints), as for `seal`; like `force` it is recognised anywhere, so neither can be a label | data: yes | **3** |
| `drives set label <label> for <drive>`, `drives clear label for <drive>` | label a drive, label it anew, or take its label away; prints the old and the new. At most 31 plain characters, without `/` or `:`. Two drives may have the same one (§3) | data: yes | **3** |
| `drives reset <drive> [force]` | un-format a drive back to raw (asks `[y/N]` - it ERASES the GSFS marker); the inverse of `flash`. NOT a secure wipe (data blocks remain) - a quick clean slate, mainly for re-testing the raw→flash path | data: yes | **3** |
| `drives check [drive]` | verify (fsck): rebuild the bitmap/free count, report CRC failures and names a folder holds twice (it removes neither) | data: yes | **3** |
| `drives scrub [drive]` | read-only integrity sweep: verify every block's CRC, change nothing | - | **3** |
| `drives godspeed install <drive>` | install bootable GodspeedOS onto the drive (Prime) | **yes** | 6 |
| `drives godspeed update <drive>` | A/B kernel update of an installed drive | **yes** | 6 |
| `drives godspeed default <drive>` | which installed GodspeedOS the machine boots | **yes** | 6 |
| `drives godspeed` | list installed GodspeedOS drives / help | - | 6 |
| `drives version` | print the version | - | **3** |
| `drives help` | print usage | - | **3** |

Drive *contents* (`dir` / `read` / `write` / `cd` / `mkdir`) are **their own utilities**, not
`drives` subcommands - they operate on paths within a drive, addressable as
`<drive>:<path>`, or `/abs` / `rel` (`docs/drives.md` 3).

### 6.1 The list is a record producer (typed pipes)

Bare `drives` prints the table above; **piped**, the *list* view is a record producer
(`docs/records.md`, `utilities/31_records.md`) emitting columns
**`index` / `name` / `label` / `format` / `size_mib` / `free_mib` / `model`** (`free_mib` is empty for a raw,
unformatted drive). So the inventory is queryable as data - useful once multi-drive (step 4)
lands:

```
drives | where format=GSFS          only formatted drives
drives | where free_mib>0           drives with space left
drives | select label free_mib      a compact free-space view
drives | to json                    the inventory as JSON
```

Only the **list** is a record producer; the action verbs (`flash`/`label`/`reset`/`godspeed …`)
are unchanged - they mutate, they don't emit records.

## 7. Implementation shape: a shell built-in sending to `fs` (as built)

> **Decided at build time (step 3b).** The earlier plan here was a *standalone service*
> like `observe`. Building it surfaced why that's the wrong shape for storage commands,
> and `drives` ships as a **shell built-in** instead. Recorded honestly, not silently.

`drives` (and the file commands) are **shell built-ins that send the drives/file API to
`fs` over IPC**; `fs` holds and enforces *all* disk authority. The shell gains only a
single narrow `ipc_send = ["fs"]` cap (plus its own endpoint for the reply-cap pattern) -
**not** any new disk authority of its own. Three reasons the built-in is right here, where
`observe` went standalone:

- **`fs` is the enforcing authority, not the shell.** A `SEND` cap to `fs` is not a
  dangerous capability - it can only *ask* `fs`, which validates every request. Adding it
  to the shell creates no new dangerous combination; the shell's `spawn`/`kill`/`restart`
  caps are unchanged. (Contrast `observe`, which needed isolation because it would
  otherwise hold introspection *alongside* the lifecycle caps.)
- **Per-command services would be absurd.** A standalone `read`/`write`/`dir`/… each needs
  console + `fs` caps + a way to receive its arguments - ten services where one narrow
  send-cap on the shell suffices. The least-authority *win* is illusory once `fs` is the
  gatekeeper.
- **The `[y/N]` confirm is trivial in-shell** - the shell already owns the console and the
  read loop; no console-handoff dance is needed.

> **If least authority ever demands it**, the escape hatch is a *single* standalone
> `files` broker the shell forwards command lines to - not one service per verb. Not
> needed now (`fs` is the gate), recorded so the option is on the table.

After a flash, `drives use` makes the drive the machine's own **at once** when none was in use - no reboot. A reboot only *proves*
persistence (the bytes survive a power-cycle); it is never part of the workflow.

## 8. Build order (mirrors `docs/drives.md` §8)

1. **Hierarchical GSFS** - done (inodes + directories + path walking; `docs/persistence.md`).
2. **`drives` data primitives (step 3, this cut):** `flash` / `label` / list, on the
   single attached drive - proves the format-over-IPC + raw-tolerant-`fs` loop, and lets
   the OS format its own SSD (which unblocks on-hardware persistence verification).
   Needs: `block-driver` capacity request (IDENTIFY sectors → size the filesystem);
   `fs` raw-tolerant (serve the drives API even with no filesystem) + in-OS `format()`.
3. **File commands** - `dir` / `read` / `write` / `cd` / `mkdir` on the current drive; `cd`
   is the single current-location pointer (drive + dir).
4. **Multi-drive** - enumerate all SATA disks; per-drive block IPC; `<drive>:<path>`
   cross-drive addressing read on demand;
   (deferred) a persistent working-location default.
5. **Boot layer (Prime)** - `drives godspeed install` / `update` / `default`; ESP boot
   region + A/B kernel slots (`docs/prime.md`).

## 9. `help` / `version` (convention shape, `0_conventions.md`)

```
drives 0.4.0 - manage attached disks (records when piped)

usage:
  drives                        list attached drive(s)
  drives | <verb>               piped: records index/name/label/format/size_mib/free_mib/model
  drives show <drive>                   the parts a drive is divided into (changes nothing)
  drives use <drive>                    the drive the system lives on: its settings and packages, and `/`
  drives flash <drive> [as <label>]     format a drive as GSFS (ERASES)
  drives set label <label> for <drive>  label a drive, or label it anew
  drives clear label for <drive>        take a drive's label away
  drives reset <drive>          un-format a drive back to raw
  drives check [drive]          verify (fsck): rebuild bitmap/free, report CRC failures and duplicate names
  drives scrub [drive]          read-only integrity sweep: verify every block's CRC, report (changes nothing)
  drives version                print the version
  drives help                   print this message
```

(Each row is followed by a real example in the shell's own output, `help_block`.) Every
subcommand has its own help: `drives use help`, `drives flash help`, `drives set help`, `drives clear help`, `drives reset help`,
`drives check help`, `drives scrub help`.

> **Conformance note (honest, per `0_conventions.md` §3).** `drives` is being built
> spec-first against the conventions, so it implements its own `help` / `version` and
> per-subcommand help from the start (like `observe`, unlike the older shell built-ins).
