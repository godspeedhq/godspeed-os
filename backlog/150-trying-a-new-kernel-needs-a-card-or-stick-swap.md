# 150. Trying a new kernel or supervisor needs a card or stick swap

**Status: OPEN (2026-12-28): the VisionFive, the Pi 2, the Pi 4, the T630, the Wyse and a ThinkPad X201 boot an image over the network, in one command each. `os` and `os install` are built for PCs (2027-01-02), and a T630 starts from its own disk. It takes a second version from a signed file and goes back. A registry for them and the other boards are left.**

## What is true today

Entry 149 lets a development image restart a built-in service from a file, so a fix to a service needs no new image.
The kernel, the supervisor, `godspeed-pm` and any change to a service's contract still do: the boot medium goes to the
PC and back each time.

- The whole OS is one file: about 4 MB for the Pi 2 and the VisionFive, 6 MB for the Pi 4. On x86 it is in a 64 MB
  image.
- It runs from memory once booted.
- The Pis and the VisionFive boot from the microSD card. The USB stick is their storage, not their boot medium.
- The x86 machines boot from a USB stick.
- GSFS takes a whole disk: its superblock is at LBA 0, where a partition table would be.

## First: network boot, for development

The PC serves the image, and the board fetches it at every reboot. A new image is then a build and a `reboot`, with no
disk changed and little or no OS code.

It has worked on the Wyse (2026-05-22): `tftpd64` on the PC serving DHCP and TFTP, Limine's `BOOTX64.EFI` fetching the
kernel, on a wired switch of its own, because the home router's DHCP answered first.

It needs a cable and the PC switched on, so it is for development and is not an install.

**The VisionFive does it (2026-12-27).** Its U-Boot (2021.10, in the board's flash) stops for two seconds for a key and
has `dhcp`, `tftpboot` and `booti`. Over the serial line, on the home network and beside the router's own DHCP:

    setenv autoload no
    dhcp
    setenv serverip <the PC>
    tftpboot ${kernel_addr_r} vf.img
    load mmc 0:3 ${fdt_addr_r} /dtbs/6.12.5-starfive/starfive/jh7110s-starfive-visionfive-2-lite.dtb
    booti ${kernel_addr_r} - ${fdt_addr_r}

- The image is 4 MB and took 7 s at 600 KiB/s, from a small read-only TFTP server on the PC. It reached `gsh>`.
- The first was the image already on the card (`537c8e7a`), to prove the way. New ones are booted the same way since.
- Nothing is saved: the image is in memory, `saveenv` is not used, and a plain reboot boots the card.
- The card is still needed for the device tree, and to boot without the PC.
- `dhcp` needs `autoload no`, or it asks the router for a file.

**One command does it:** `py scripts/visionfive_netboot.py`, with `board_console.py open --allow-danger` in a window of its
own. It reboots the board, stops U-Boot, serves the image itself and stops when the board has it: 32 s from `reboot` to
a running kernel. `scripts/README.md` has the three lines.

**The Pi 2 does it (2026-12-28), a v1.1 board, whose chip cannot.** `bootcode.bin`, the first file its chip reads from the card,
can fetch the rest over the network. It does when the card holds neither `config.txt` nor `start.elf`: with `config.txt` there and
`start.elf` not, it stopped and asked nothing. Nothing in the chip is changed: the setting some guides give, which turns on USB boot in the chip itself, is
permanent and is for later boards.

- `py scripts/pi_netboot.py` reboots the board, answers it beside the router's own DHCP, sends the files and waits for `gsh>`:
  47 s at `0d49442e`, with the USB disk and the dongle plugged in. `docs/pi2-deploy.md` has how to make the card.
- It asks for each file twice, once for its size and once for its bytes. The first try sent the kernel's size, took that for the
  whole, and stopped serving; the board sat at the rainbow screen.
- **37 s of the 47 are the two large files.** The board asks for 512 bytes at a time and waits for each, 2.2 ms from a PC on
  WiFi: 16.6 s for `start.elf`, 20.4 s for the kernel, nothing lost. The rainbow screen is the kernel's part.
- **Do not send blocks ahead of its answers.** Four ahead brought `start.elf` in 4.8 s, but the board kept 353,280 of its
  3,029,888 bytes, reported it read, ran it and hung. It does not check the size it was told.
- **The card does not boot without the PC.** The board's two renamed files are put back by hand.

**The Pi 4 does it (2026-12-28), with no card in it.** Its boot loader is in a chip on the board, which also holds the order it
tries things in, and the shipped order leaves the network out. The order was changed once, from a card, to card, network, USB:
`docs/pi4-netboot.md`. A board with a bootable card in it starts as before.

- `py scripts/pi_netboot.py --board pi4`: 16 s from the first answer to the kernel running (`89b5277f`), and 20 s to
  `gsh>`. It asks for a folder named after its serial number, is told no, and then asks for the plain names.
- The first two tries went unanswered. The program knew a Pi 4 by a list of network chip numbers that this one was not on. It
  goes by the request now, in which a Pi 4 names itself (`4iPR`).
- With nobody answering, the board goes round its order about every 40 s until somebody does.

**The T630 does it (2026-12-28), on the home network beside the router's DHCP.** `scripts/x86_netboot.py`: the firmware asks, the
router gives it an address, and the script says where the files are. It reached `gsh>` with its USB stick out.

- **The T630 asked as an old BIOS does, not as UEFI**, so it is served Limine's BIOS loader. The script serves both, and both reach
  `gsh>` in QEMU. **UEFI works on hardware too (2026-12-29):** the Wyse asks as UEFI, and asks a second time on port 4011 for
  its file. A ThinkPad X201 boots as an old BIOS.
- **With the stick in, the T630 booted the stick**, though it had been set to boot from the network. Its boot order is still to be
  looked at.

- It answers one machine, by its network card's address: any PC in the house would ask in the same words.
- **The Limine on the stick, 12.3.1, crashes this way.** It fetched the kernel and then faulted, before the kernel ran. Limine
  gives 12.3.3 as the release that fixed network boot. 12.12.0 reached `gsh>` with the same kernel and settings, so the script
  serves that one, held to its checksum. The stick and the releases stay at 12.3.1.
- `board.py x86` keeps the kernel it put in the stick's image, since a test suite's build replaces the one under `target/`.

**To find out, from each board's documents and then on the board:**

1. Whether the T630's firmware can network boot as the Wyse's does. (It can: above.)
2. Whether the VisionFive's U-Boot, whose environment is the compiled-in default, can be made to fetch over the
   network from the card's own boot menu file, without changing its flash. (By serial it can: above.)
3. Whether the Pi 4 can. (It can: below.)
4. Whether x86 can do it on the home network, beside the router's DHCP, instead of on a separate switch. (It can: above.) The
   VisionFive can, because its U-Boot is told the server's address and does not need DHCP to name it.
5. What each board does when the PC does not answer. It should boot its card or stick as it does now. (The Pi 2 cannot: above.)

**A thing to weigh:** a plain network boot checks no signature, so whatever answers first on that network supplies the
kernel. That is a development arrangement only.

## Faster still: write the new image to the microSD from the board

For the Pis and the VisionFive, whose OS is one file on the card. The board downloads the image, writes it over that
file, and reboots. No cable or server is needed at boot, unlike network boot, and it is the first part of the two-copy
install below. Looked into on 2026-12-27, by reading only; nothing was run.

**Writing it safely.** The card is FAT, but the writer need not be able to change a FAT. The PC puts a file of a fixed
size on the card once, larger than any image. The writer finds that file's blocks by reading, and overwrites those and
no others. Nothing else on the card can be damaged by a power cut.

**Each board:**

- **VisionFive: the best place to start.** The card's controller and the radio's are the same kind, a DesignWare
  SD/MMC host, and `services/wifi-driver/src/dwmmc.rs` already drives the radio's. What is missing is the SD card
  commands (`services/block-driver/src/sdhci.rs` has them, for another controller), the card's window, clocks and pins
  as a device kind, and the writer. Its firmware is in flash and not on the card, so a bad write cannot brick it. The board's own log shows
  the card is `mmc0` and the radio is on the other host, so driving one leaves the other alone. It also shows U-Boot
  finding the ethernet port, and stopping for two seconds for a key, which is how its settings can be read.
- **Pi 4.** The card is on a controller of its own, `emmc2` (`kernel/src/arch/aarch64/sdio.rs`), apart from the
  radio's. Whether `sdhci.rs` can drive it is not checked.
- **Pi 2.** `sdhci.rs` drove its card before it was taken out of the build, for destroying two of them.

**Whoever may write the card can replace the kernel.** So it is a service of its own, never `block-driver` and never
reachable by `fs`: the two cards were lost because storage was given the whole card.

**Going back by itself, on the Pi 4.** Its firmware has this built in, called `tryboot`: a reboot asked for in a
special way uses another set of files once, and the reboot after that uses the usual ones. So a kernel that hangs is
undone by a power cycle. A forum answer says the Pi 3 and earlier cannot choose between partitions this way; what the
Pi 2 can do is not known. How the VisionFive's U-Boot could do the same is not known either.

## Or boot from the USB stick

If a board's boot loader can load the kernel from the USB stick, the board can replace it with the storage driver it
already has, and no card driver is needed. To find out:

1. Whether each board can boot from USB: the Pi 4 by its own firmware, the VisionFive by its U-Boot, the Pi 2 perhaps
   with only its first boot file left on the card.
2. How the stick would be shared. GSFS takes a whole disk today, and a boot loader wants a FAT partition, so GSFS must
   first be able to live in a partition. That is also what x86 needs, below.

A kernel that will not boot is easy to recover here: the stick goes to the PC, or the board boots its card.

## Kept for later: install to the boot disk, with two copies

The real feature, for a machine that is not on a desk beside a PC. The boot disk or card holds two copies of the OS, A
and B.

1. The command below downloads a new image and checks its signature.
2. It writes the image over the copy that is not running, and reads it back.
3. It reboots into that copy, once.
4. If the new copy does not reach a healthy prompt, the next boot goes back to the old one.

Step 4 is the one that matters: without it, one bad kernel means a swap again.

**The command, proposed:** a utility of its own, `os`.

    os                                         the version, which copy is running, and what the other one holds
    os upgrade                                 the newest release, from the official address
    os upgrade from /path/to/os.gsp            from a file, or a link to the PC
    os upgrade from https://a.private.repo     the newest release there
    os list [from <address>]                   the releases for this board, and which one is running
    os rollback                                boot the other copy
    os install to <drive>                      put the running OS on another drive, so the machine boots from it

- Its own utility and not a part of `godspeed`: the OS is not a package. It has another key, another writer and a
  reboot at the end, and `rollback` has no meaning for a package. The download can still be done by `godspeed-pm`, as
  `download` and `upload` already are.
- A link may be plain `http://`: the signature is what is trusted, not the connection.
- **A `.gsp` and not a `.img`.** An `.img` has no signature and no digest, and does not say which machine it is for.
  The x86 one is a whole disk with its own partition table, so writing it would erase the storage part.
- **A private repository's images need its own key, trusted on the machine first**, by a step that asks. An address is
  not enough: whatever answers there would supply the kernel. The official key is not needed for them, and trusting one
  repository's key trusts it for the OS only.
- **`from` is for that one command.** The next plain `os upgrade` looks at the official address again, so a test against
  another one does not quietly stay.
- **The official address is the registry's**, `registry.godspeedhq.org`, in a section of its own for OS releases: they are not packages, and an image is larger than a package's 2 MiB. The address is
  ours, the OS already speaks to it, and it can answer what the newest release for a board is. A GitHub release holds the same files, for a person and as a second copy. Neither is trusted: the
  signature is, by a key that is never kept at the registry, and an older release is refused unless `os rollback` asks for it.
- **It is never held in memory whole.** It is downloaded to a file in pieces, its signature is checked, and it is written to the other copy in pieces and read back.
- **The file names the board**, not only the architecture: a kernel for one AArch64 board is not a kernel for another.
- **Signed by a key for the OS alone.** No package publisher's key, and no key for the package registry, can sign one.
- **`godspeed-pm` downloads and unpacks; something smaller writes the boot disk**, after checking the signature again.
  `godspeed-pm` reads whatever the network sends, so it should not hold the right to overwrite the kernel.

**`os install to <drive>`: from the microSD card or the stick to the drive** (idea, 2026-12-27). A new machine boots once
from the card and puts itself on its drive.

- **It formats as part of installing, and there is no `os format`.** A bootable drive is a boot part and a storage part
  laid out together, so formatting it alone leaves a drive that neither boots nor stores. A drive that only holds files
  is `drives flash`, which exists.
- **It erases the drive**, so it names it (label, size, what is on it), asks as `drives flash` does, and refuses the
  drive the machine booted from.
- **It lays out both copies**, A and B, so that `os upgrade` and `os rollback` work on it from the first day.
- **It replaces the planned `drives godspeed install`** (`utilities/15_drives.md` 2, `docs/prime.md`), which is not built:
  one place for the OS on a disk, and `drives` stays about files.
- **Where the image comes from is open.** The x86 machines can read their own stick. The Pis and the VisionFive have no
  driver for the boot card, so there it is a signed `.gsp`, or that driver first.
- **The machine must then boot from that drive.** The x86 machines can. For the others it is the question of the USB
  stick, above.

**The words, 2027-01-01** (`backlog/282` has the drives). `os` and `os install` are built since 2027-01-02 (`utilities/74_os.md`, `docs/drives.md` 6); the rest is not:

| Command | What it does |
|---|---|
| `os` | each drive that has GodspeedOS, its version, which one started the machine, and which starts next |
| `os install on <drive>` | put it on a drive |
| `os use <version>`, `os use <version> once` | on one drive, which of its copies starts: from now on, or the next time only |
| `os use <drive>`, `os use <drive> once` | the same between drives; the drive is named, since two can have the same version |
| `os remove from <drive>` | take it off, and keep the files |

- **`once` is how a new one is tried.** If it hangs, switching the machine off and on brings the old one back.
- **A drive that holds files takes the system without losing them.** `os install` takes 512 MiB from the end of the files, which is normally empty, and gives it a part of its own. When something is
  there it refuses and changes nothing. So the line above that installing always erases is no longer so (`backlog/282`, `docs/persistence.md` 6.19).
- Whichever version starts uses the drive that is in use, so both see the same settings and packages. A newer one must not keep them in a way the older one cannot read.
- **Starting from another drive is the hard part**, since the machine's firmware chooses before any of this runs. Either the firmware is told, which changes something kept in the machine and which
  an older PC may not have, or the same disk always starts and its boot loader hands over. Neither has been looked at yet. So: install first, then two copies on one drive, then between drives.

**`os install on <drive>` is enough by itself on a blank drive** (decided 2027-01-01): it formats it, makes it the one in use and installs, after one question. `as <label>` labels it.

| The drive | What it does |
|---|---|
| Blank | all three |
| GSFS, with 512 MiB free at its end | makes room there and installs, and the files stay |
| GSFS with something at its end | refuses, says so, and changes nothing |
| GSFS flashed before 2027-01-01, with no partition table | refuses, and says to copy the files off and use `drives flash` |
| Another system's | refuses without `force`, and still asks with it |
| The one the machine was started from | refuses: it is there already |

With another drive in use already, that one stays in use, and it says so: installing does not move anybody's settings.

The whole form is `os install on <drive> [as <label>] [force] [yes]`, as `drives flash` has it. `yes` answers the question and still prints it. It is not `force`, so a mistyped drive cannot erase
another system, and it does not answer the questions that `godspeed install` asks by themselves, of a driver that sees everything the machine sends or that can reach all of its memory.

**Drivers are not in the system, but for those that the others cannot be installed without**: the disk, USB and the keyboard, the screen, and a wired network card. Everything else is a package, so
a machine has the drivers that it needs and the system stays small. Firmware that a chip needs is the large part of some, and goes with its package.

**The install stick carries driver packages as files**, for a laptop whose only network is WiFi and whose WiFi driver is a package. `os install` reads what hardware the machine has, and offers the ones
that are for it (`docs/driver-discovery.md`, step 3). The stick may be as large as it likes; what is installed is not.

| Board | What it would need |
|---|---|
| HP T630, Dell Wyse | The disk driver exists. The disk must hold a boot part and a storage part, which erases it once, and GSFS must be able to start somewhere other than LBA 0 |
| VisionFive, Pi 4 | A driver for the boot card, able to write only the two copies |
| Pi 2 | The same, with more risk: writing storage to its boot card has already destroyed two of them (`services/block-driver/src/main.rs`) |

**Settled while building `os install`, 2027-01-02:**

- **Who writes the boot medium:** `fs`, which holds the disks already. It reads the system from the kernel itself and takes it from nobody.
- **Where the image comes from:** what the machine was started from, which the loader leaves in memory. So a laptop that only starts over the network can install too.
- **Both ways of starting a PC**, on one drive: Limine's first blocks go in a part of their own before the files, and its UEFI file on the FAT part.
- **Going back:** the menu has both copies and waits three seconds. Limine has nothing that starts a copy once and then the other by itself, so `once` still needs an answer.
- `os` does not say which drive started the machine. The loader could tell the kernel, and that is not asked yet.

**Open questions:**

- How each board's boot loader chooses between two copies, and how it goes back by itself. This decides the design.
- Who may write the boot medium on the boards that are not PCs: no driver for their boot card exists.
- Which key signs an OS image, and how a release image and a development one differ in what they accept.
- Whether the update path of CLAUDE.md 16 needs an amendment, since it covers services and not the kernel.

## The next step

Two small things to look at first, since they decide which way is shortest:

1. On the VisionFive, stop U-Boot at its menu and print its boot settings: whether it can boot from the network or USB.
   **Done (2026-12-27):** the network works, above. For USB it has `usb`, `usbboot` and `fatload`; not tried. It also has
   `fatwrite`, so it may be able to write a new image to the card itself; not tried, because a bad write there could
   stop the board booting without the PC.
2. On the VisionFive, a read-only trial: identify the card through its own controller and read its first block.

## `os upgrade` and `os use`, in QEMU (2027-01-02)

Built as `utilities/74_os.md` and `docs/drives.md` 6 describe, and checked by `osdev test os` with releases that are this very system with another number in it: one that is good, and ones that are
no release, changed, signed by another key, for another processor, older, and damaged near the end; a power cut while one is written; and machines started from the drive after each.

Found on the way, and fixed before it was ever in a commit:

- **The running system was not known again.** `fs` took the version of its own crate, 0.1.0, for the system's. So it kept the copy that starts and not the one that runs, and a second upgrade before
  a restart would have gone over the running one. The number now comes from the one place that the shell's and the kernel's do.
- **A release cut at one exact byte stopped `fs`** before its signature was looked at. The reading is in `lib/bootvol` now, tested with a file cut at every byte.
- **An install went on after somebody else had formatted the drive** (this one was in `os install`, pushed the same day): the rest went where files were then. Each request asks anew whether it is the
  same filesystem with the same table. Shown once by a build whose shell formats the drive in the middle of its own install; no test in the tree has two programs at it.

**On a PC, 2027-01-02.** The HP T630, started from its own disk, took a second version as a signed file of 4.3 MiB, listed both, restarted into the new one with its files, was sent back with `os use`,
and restarted into the first. Nothing was offered over the network, and nobody was at the machine. `drives check` was clean after it. Both were signed with a key made for the trial.

- **With the system on its disk the T630 no longer asks the network first.** To start it over the network again, `drives reset` its disk.

**Fixed after a security review of the commit:** the two new requests were not among those refused while the machine shuts down; the file could be exchanged between the question and the writing, so
the version that was agreed to is now part of the request; and `osdev system-file` signs a development image only when told to.

## `os upgrade` from a registry (2027-01-02)

The registry only has files to serve, `system/<arch>/latest` and the releases, since a release is believed for the system key's signature alone (`docs/self-hosted-registry.md` 7). `os upgrade` has the package manager ask,
which has the network, the settings and the roots already, and downloads with what `download` uses. From there it is a file like any other.

Changed from the plan above: no `from <link>`. The settings file names the registries, and a second way of naming one would be a second place to look.

`osdev test os` does it against folders on a plain web server: no system there, an older one, the running one, a file with another version in it, one signed by the wrong key, and a good one, which is then started.

**On the T630**, which starts from its own disk, against a folder on a plain web server of the network:

```text
gsh> os upgrade
Download GodspeedOS 0.35.1+8d4e7151, put it beside 0.35.0+60eab9fb, and start it from then on. Continue? [y/N] y
fs: GodspeedOS 0.35.1+8d4e7151 is on the drive in use, and starts next

gsh> reboot now
gsh> os
running  GodspeedOS 0.35.1+8d4e7151 x86_64
gsh> os upgrade
GodspeedOS 0.35.1+8d4e7151 is the newest there is, and it is running
gsh> os use 0.35.0
GodspeedOS 0.35.0+60eab9fb starts next: `reboot now`

gsh> reboot now
gsh> os
running  GodspeedOS 0.35.0+60eab9fb x86_64
```

4.2 MiB came in about a second. The download was gone afterwards, the files on the drive were as before, `drives check` found nothing and the six installed packages were back after the restarts. Asked with the settings it
had before, the official registry answered over TLS that it has no system.

**Left:** a release in the release workflow and the official registry, with the real key; `os remove`.
