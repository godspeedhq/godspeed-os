<!-- SPDX-License-Identifier: Apache-2.0 -->
# Finding a driver for the hardware in front of you

**Status: APPROVED 2026-12-31, step 1 of section 13 in progress (`backlog/245`). Nothing else here is built.**

A machine should be able to say which of its devices have no driver, find the packages that drive them, and install them, with or without a network. Support for
hardware should grow by packages other people write, not by the system growing.

## 0. In one paragraph

Most of this exists. A driver is already a signed package, its contract already names the device it drives, a machine already lists its devices and what drives each, and a
package already travels as one file to a machine with no network. What is missing is one lookup: from a device to the packages for it. This proposes **a small file
for each device in the registry, made from the contracts**, one command that reads it (`godspeed drivers`), and one that writes down what a machine has
(`hardware inventory`). No change to MISCIS, no new system call, no database, no new service, no new package format and no new utility.

## 1. What exists

| Needed | Today |
|---|---|
| a driver outside the system image | a `driver` package, granted one device (`docs/developer-services-design.md` 13) |
| what a driver drives, stated and signed | its contract: `hw_pci_class`, `hw_pci_id`, `hw_usb` or `hw_device`. The manifest holds the contract's digest and the publisher signs the manifest |
| authority apart from metadata | the supervisor gives a package only what its contract asks for AND the operator approved. Memory for DMA, the network and typing each have a question of their own, which `yes` does not answer |
| a machine's devices and their drivers | `hardware`, `hardware problems` |
| activation without a restart | installing starts the driver, and a built-in one stands down for that device alone |
| recovery | five restarts, then left down and said so; the built-in driver comes back; an upgrade that does not start puts the old version back |
| verified distribution | the registry: signed root, timestamp, snapshot, index, manifest, files |
| no network | a `.gsp` file, installed with every check but freshness; `download serial` brings one over the console cable |
| dependencies | `[requires]`, at most 8, planned before anything is asked |
| conformance | GDCS, with simulated and physical runs reported apart |
| starting a driver | `godspeed new driver`, `gs::driver`, `docs/driver-porting.md` |

The ThinkPad X201's drivers were made this way, as packages, from the published interfaces.

## 2. What is missing

1. **No way from a device to a package.** `godspeed search` matches names.
2. **A contract names one chip.** A driver for a family of chips has to name the whole class, which claims too much, or be published once for each chip.
3. **The registry's own signed list does not reach millions of packages** (section 4.1).
4. **No inventory a program can read back.** `hardware report` is text for a person.
5. **A Godspeed machine fetches only for its own architecture.** The `godspeed` tool on a workstation can fetch for another (`--arch`).
6. **A machine uses one drive** (`docs/drives.md`: several drives are designed, not built). A machine with its own disk cannot read a package from a USB stick. **This
   is the largest gap in the offline story**, and has nothing to do with drivers.
7. **A release cannot be withdrawn.** Only a publisher's key can be revoked, which takes everything it signed.
8. **A physical result has nowhere to go.** GDCS's hardware mode is waiting, and the registry holds no evidence.

## 3. Where this differs from what was asked for

| Asked for | Proposed | Why |
|---|---|---|
| compatibility metadata in the package | the contract, and nothing beside it | A second list can disagree with the one that grants the device. The contract is what the supervisor enforces |
| ACPI and device tree identifiers | not now | The system finds no device by either. A device on no bus is named by kind (`hw_device`), and an identifier nothing can look up is dead weight |
| subsystem IDs, revisions, machine models | not in matching | No driver has needed one yet. None is in the inventory, so a rule can be added when one does (CLAUDE.md 26.2) |
| `driver install missing` | the list, then `godspeed install a,b` | A driver may reach all of memory, or see all traffic. "Install whatever is missing" asks somebody to approve what they have not read |
| a choice made when several match | shown, never chosen | The rule already kept when two registries offer one name |
| a `driver` utility | `godspeed drivers` | A driver is a package. Two package managers would be two of everything |
| a review of every package | an automatic check of every package, and a person's review of publishers | A person reading each release does not scale, and suggests a safety nobody checked |
| "supported" | never said | A driver that runs is not one that works. The words are in section 5 |

## 4. The device index, for millions of drivers

**Decided 2026-12-31: designed for millions of packages from the first day.** One file of every device would be fetched whole by every machine at every change, so
there is none. **Each device has a file of its own**, and a machine asks only for the devices it has:

```text
devices/pci/8086/10ea.toml        packages that name this chip
devices/usb/147e/2016.toml
devices/kind/keyboard_controller.toml
```

```toml
format       = 1
id           = "8086:10ea"
manufacturer = "Intel"
name         = "82577LM Gigabit Network Connection"
kind         = "network card"

[[driver]]
package     = "example/intel-82577"
description = "Wired network, up to 1000 Mbit/s"
arch        = ["x86_64", "aarch64", "riscv64"]
shown_on    = 1
```

- **The hardware's name and maker come from the public PCI and USB ID lists**, not from contributors, who could name one chip two ways. A chip on neither list has its
  ID alone. The description is the driver's, from its manifest.
- **A part on no bus has no ID.** It goes by the fixed name its drivers already use (`hw_device`), such as `keyboard_controller`.
- **The registry writes them**, from the contract and the manifest it has just checked, when a release is finalised. Nobody edits one, and all can be made again.
- **The architectures are the driver's**, not a level above it, since one driver is often built for all four. They are taken from the manifest, which already lists a binary for each. So a Pi is never offered a driver that has only a PC's.
- **It is a hint, and grants nothing.** The contract is read again after the fetch, and the supervisor grants from that. A false line can only make the system offer a
  package, which the operator then sees by name and publisher.
- **Drivers that name only a class are not in a chip's file.** They are listed by class (`devices/pci-class/040300`), and only when asked for.
- **Many packages for one chip:** those shown on hardware first, 40 to a page, as `godspeed search` pages today. At most 16 devices a package, so nobody can claim them all.

### 4.1 What signs a million small files

Today's snapshot is one signed document with a line for every package. It has the same fault, found while checking this: a machine fetches all of it (about 100 bytes a
package, so about 100 MB for a million), and the Worker rebuilds it from every package's index at every publish. So the package index changes with the device index:

**A tree of digests.** The snapshot names one digest, the top page's. Each page has at most 16 lines, each the digest of a page below, and the last level lists files and
their digests. A file's place is the first digits of the SHA-256 of its path. Four levels give 65,536 last pages, so two million files are about 30 to a page.

| | one list | the tree |
|---|---|---|
| a machine fetches, for one lookup, at a million packages | about 100 MB | four pages of about 1 KB, a last page of about 3 KB, and the file |
| the registry rewrites, for one publish | the whole list | the pages on the way down, for each file changed |
| what is trusted | the snapshot's signature | the same: every page is checked against the one above it |

- **Pages are named by their digest**, so a publish in the middle of a machine's lookup changes nothing under it. Old pages are swept after the snapshots naming them expire.
- **Publishes close together are signed together**, so the one signer is not asked once for each.
- **"Not there" can be shown too:** the last page is checked, and the file is not on it.
- **It is still files.** Any web server can hold them, so a mirror and a registry of your own keep working, and `godspeed-trust` writes the same tree.

The sizes are worked out, not measured. Step 2 makes a registry of a million made-up packages on a PC and measures both columns before the format is settled.

### 4.2 What else does not reach millions

| Today | At millions |
|---|---|
| `search` and `list available` read every name | words of names get files in the same tree; listing everything stays paged and slow, and says so |
| the publishers' keys are one document, held in at most 8 KiB on a machine | a file for each publisher, in the tree, signed offline as now. **Not solved here:** one person signing for every new publisher does not scale either |
| an index holds at most 40 releases | the newest 40, older ones in a second file |

The registry's formats change once, for all of this and for withdrawing a release (section 8), before anybody outside the project depends on them.

**The contract's change (built 2026-12-31):** `hw_pci_id` and `hw_usb` also accept a list, of at most 16, on one line. The
supervisor asks for each in turn and gives the driver the first this machine has. One package is still given one device,
and `gs::driver::device::pci_id` tells it which.

**Nobody writes a manifest.** An author writes the contract, which `godspeed new driver` starts for them, and `godspeed package`
makes the manifest from it. So a device's ID is written once, in the signed contract, and the registry reads it from there: a
second copy in the manifest could disagree with the first. `godspeed check` and `gdcs check` hold the list to these rules
before a package reaches the registry.

## 5. Matching

Two rules, the same on the machine and in the tool, in one shared function (`godspeed-package`):

1. **Exact:** the vendor and device ID, or the device kind, is one the package names.
2. **By class:** the package names a class and no chip. Shown apart, as `may drive it`.

The manifest lists the architectures a package has a binary for: `x86_64`, `aarch64`, `armv7`, `riscv64`. A package with none for the target's, or built for a system release the target cannot start, is shown with that reason and cannot be picked. Rows are
sorted by rule, then name, so two runs agree. Where a built-in driver runs, packages are shown only when that device is asked about.

What may be said about a pair of device and driver:

| Word | Means |
|---|---|
| `claimed` | the signed contract names this chip |
| `may drive it` | it names only the class |
| `shown on` | a report names this package version, this chip and this machine (section 7) |

What may be said about a device keeps `hardware`'s words: `running`, `set by firmware`, `not in use`, and `installed, not running`. One is added: `not known`, for what this
system has no way to see. `hardware` cannot list what is on no bus it reads, and says so rather than counting the machine as covered.

## 6. The inventory

`hardware inventory` answers in records, as `status` and `dir` do, so it can be filtered and written as JSON, YAML or TOML. `hardware inventory | to json | write <file>` keeps
it, and JSON is what is carried: the shell reads it back (`from json`), and so does every tool on another computer. Built 2026-12-31, and
described in `utilities/58_hardware.md` 2b. One entry, from the ThinkPad X201, as TOML:

```toml
[[record]]
bus = "pci"
at = "00:02.0"
id = "8086:0046"
class = "030000"
manufacturer = "Intel"
kind = "display (VGA)"
driver = "godspeed/ironlake-display"
state = "running"
```

It holds no serial number, network address, disk name, machine name or user name. It is a claim by whoever carries it, so it is read as untrusted: bounded, strict, and
used only to choose what to offer.

## 7. The commands

```text
hardware inventory                              what this machine has, for a program to read
godspeed drivers                                packages for this machine's devices that have no driver
godspeed drivers <device>                       every package for one device, whatever drives it now
godspeed drivers for <file>                     the same, for the machine that wrote the file
godspeed fetch <pkg>,... offline for <file>     each as a .gsp, for that machine's architecture
godspeed install <pkg or file>,...              as today
```

```text
(typed: godspeed drivers)
DEVICE     KIND              PACKAGE                 VERSION  CLAIM
00:1f.6    thermal sensor    example/ibex-thermal    0.2.1    claimed, shown on 1 machine
00:16.0    serial            -                       -        nothing published drives 8086:3b64
2 devices without a driver; 1 has a package - `godspeed install example/ibex-thermal`
Not seen: devices on no bus this system reads.
```

*(A mock.)* The workstation's `godspeed` tool gets the same `drivers for <file>`, so the second computer need not run GodspeedOS.

**With a network:** `godspeed drivers`, read, `godspeed install`, `hardware`.

**Without one:** `hardware inventory` on the machine; carry it; `godspeed drivers for` and `fetch ... offline for` on another; carry the files back; `godspeed install
<file>.gsp`; `hardware`. The match, the plan and the checks are the same code. Only the carrying differs:

| Carried by | Today |
|---|---|
| the console cable | works: `download serial`. The inventory comes back as text on the same console |
| a USB stick | only on a machine whose one drive is that stick, until several drives work (section 2, item 6) |

**What a release should carry.** Finding a driver needs a network, so the drivers worth building in are the ones that get a machine there: network cards, disks, USB hosts,
the keyboard. The rest should be packages.

## 8. Publishing

Any publisher the registry knows may publish. The registry checks each release itself and refuses it when one of these fails: the signature by a key of that publisher;
the contract against the schema and the driver rules; a device named; a binary for at least one architecture, each no larger than a machine accepts; a licence stated; a
version never published before.

GDCS's result and a report from real hardware are **shown, not required**: requiring hardware nobody else has would keep out the very drivers wanted.

- **Evidence.** A report is a small signed file beside the release: the package's digest, the GDCS version, the machine, the chip and what was shown. It is kept apart
  because a release never changes and evidence comes later. Whoever signs it is named, since the author saying "it works here" is worth less than somebody else saying it.
- **Withdrawing.** A release can be marked `withdrawn` with a reason. It is no longer offered or installed anew. A machine that already runs it keeps running it and says
  so in `godspeed list updates`: nothing stops a driver from a distance. A stolen key is still answered by revoking the key.
- **Firmware** a device needs is inside the driver's binary, with its maker's licence beside it, as the X201's WiFi driver does. If that licence forbids passing it
  on, the package cannot be published, and says which file the operator must bring.

## 9. Trust

- A contributor gains nothing by publishing: a package does nothing until an operator installs it, and then has the one device it named.
- **DMA is the limit of that.** Where nothing confines a device (every Pi, the VisionFive, and some devices on a PC), a driver with DMA memory can reach all of memory
  (CLAUDE.md 6.4). The index cannot fix it, and a longer list of drivers makes it matter more. The question at install says so today and stays.
- GDCS conformance is not a safety verdict, and no listing may word it as one.
- Once installed, a driver never needs the registry again.

## 10. When things go wrong

| Case | What happens | Whose part |
|---|---|---|
| no network at all | section 7, by cable or stick | `hardware`, `godspeed` |
| the fetching machine is another architecture | the inventory decides | `godspeed` |
| several packages match | all shown, none chosen | operator |
| a driver does not start | said so; the built-in, or the version before, is back | supervisor, `godspeed-pm` |
| a driver keeps crashing | left down after five restarts; the built-in returns | supervisor |
| a package it needs is missing | refused before anything is fetched, naming it | `godspeed-pm` |
| an upgrade starts but works worse | **not noticed by the system.** `godspeed install <pkg>@<old>` goes back | operator |
| a file damaged on the way | refused by its digest | `godspeed-pm` |
| a withdrawn release, or a revoked key | refused when online. A file made before cannot know; its age is shown and asked about | `godspeed-pm` |
| a claim for a chip never tried | shown as `claimed` | the reader's |
| the registry is down | installed drivers are not affected; `godspeed drivers` says it cannot ask | |
| power lost while installing | the package's folder is unfinished and is not started; install again | `godspeed-pm`, `fs` |
| an incomplete inventory | the devices listed are matched; the machine's own record says what is missing | `hardware` |
| a new system release cannot start a driver | said at boot with the reason; the built-in drives the device, if there is one | supervisor |

To be checked while building, rather than believed: the power-loss row, by cutting power during an install in QEMU.

## 11. Versions

`gs::driver` is promised only from v1 (`docs/compatibility.md`). Until then a system release may leave a published driver unable to start, and has: `backlog/208`. So
**a registry other people fill should wait for v1**. An index before that is useful to this project and would fill with stale packages if opened wider.

## 12. Changes to what is promised

| Part | Change | Needed? |
|---|---|---|
| MISCIS, system calls | none | |
| supervisor | tries each ID of a list instead of one | only for the list |
| contract schema | `hw_pci_id`, `hw_usb` accept a list | needed when one driver serves two chips |
| registry formats | the tree of digests, device files, `withdrawn` in an index | yes; all at once |
| commands | `hardware inventory`, `godspeed drivers`, `for <file>` | yes |

## 13. Order

1. **The inventory and the list of IDs.** Useful alone, and nothing outside this repository changes.
2. **The tree, the device files and `godspeed drivers`**, with withdrawing, in one format change, measured at a million packages first. The X201's drivers, published, are the first real test.
3. **`for <file>`**, over the console cable first. A USB stick waits for several drives, which is its own work.
4. **Evidence**, when GDCS can run on hardware.
5. **A public list of machines.** A web page made from the device files and the reports. An inventory reaches it only when somebody sends it, as a pull request. Not
   before there are reports worth reading.

## 14. To decide

1. Is `godspeed drivers` right, rather than a `driver` command?
2. Should the X201's drivers be published under `godspeed/`, from their private repository, to test step 2? A package is public.
3. Do the format changes go into the next release, while nobody else depends on the old ones?
4. Do several drives (a USB stick beside a disk) come before step 3?
