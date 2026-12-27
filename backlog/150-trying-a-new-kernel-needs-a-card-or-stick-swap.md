# 150. Trying a new kernel or supervisor needs a card or stick swap

**Status: OPEN (2026-12-27): an idea to refine. Nothing is designed in detail and nothing is built.**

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

**To find out, from each board's documents and then on the board:**

1. Whether the T630's firmware can network boot as the Wyse's does.
2. Whether the VisionFive's U-Boot, whose environment is the compiled-in default, can be made to fetch over the
   network from the card's own boot menu file, without changing its flash.
3. Whether the Pi 4 and the Pi 2 can, and what each needs on the card or in its firmware settings.
4. Whether it can work on the home network, beside the router's DHCP, instead of on a separate switch.
5. What each board does when the PC does not answer. It should boot its card or stick as it does now.

**A thing to weigh:** a plain network boot checks no signature, so whatever answers first on that network supplies the
kernel. That is a development arrangement only.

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
    os rollback                                boot the other copy

- Its own utility and not a part of `godspeed`: the OS is not a package. It has another key, another writer and a
  reboot at the end, and `rollback` has no meaning for a package. The download can still be done by `godspeed-pm`, as
  `download` and `upload` already are.
- A link may be plain `http://`: the signature is what is trusted, not the connection.
- **A `.gsp` and not a `.img`.** An `.img` has no signature and no digest, and does not say which machine it is for.
  The x86 one is a whole disk with its own partition table, so writing it would erase the storage part.
- **The file names the board**, not only the architecture: a kernel for one AArch64 board is not a kernel for another.
- **Signed by a key for the OS alone.** No package publisher's key, and no key for the package registry, can sign one.
- **`godspeed-pm` downloads and unpacks; something smaller writes the boot disk**, after checking the signature again.
  `godspeed-pm` reads whatever the network sends, so it should not hold the right to overwrite the kernel.

| Board | What it would need |
|---|---|
| HP T630, Dell Wyse | The disk driver exists. The disk must hold a boot part and a storage part, which erases it once, and GSFS must be able to start somewhere other than LBA 0 |
| VisionFive, Pi 4 | A driver for the boot card, able to write only the two copies |
| Pi 2 | The same, with more risk: writing storage to its boot card has already destroyed two of them (`services/block-driver/src/main.rs`) |

**Open questions:**

- How each board's boot loader chooses between two copies, and how it goes back by itself. This decides the design.
- Who may write the boot medium. It is an authority nothing holds today, and more than any built-in service is given.
- Which key signs an OS image, and how a release image and a development one differ in what they accept.
- Whether the update path of CLAUDE.md 16 needs an amendment, since it covers services and not the kernel.

## The next step

Answer the five network boot questions, then choose the first board.
