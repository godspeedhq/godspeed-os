# Deploying GodspeedOS to a Raspberry Pi 2

GodspeedOS on the Pi 2 uses **two pieces of media**, and they are not interchangeable:

| Medium | Holds | Prepared by |
|--------|-------|-------------|
| **microSD card** | the Pi firmware + our `kernel7.img` (the OS boots from here) | Raspberry Pi Imager + the steps in Part 1 |
| **USB stick** | the GSFS filesystem (all persistent data) | `diskpart clean` + `drives flash`, Part 2 |

The SD card is the boot medium and is never formatted by the OS (`fs` refuses it - it is where the
firmware lives). The USB stick is the storage, formatted by `drives flash` from inside the running OS.
This split is deliberate: the Pi has one SD slot and boots from it, so formatting that card would
destroy the boot medium. Storage goes on the USB stick.

---

## Part 1 - The boot microSD card

The card needs the Raspberry Pi firmware (`bootcode.bin`, `start.elf`, `fixup.dat`), a `config.txt`
pointing at our kernel, and `build/kernel7.img`. The firmware files are **not in this repo** (they are
Broadcom's, and large); the Raspberry Pi Imager writes them for you.

1. **Write any 32-bit Raspberry Pi OS to the card with the Raspberry Pi Imager.** You are only after the
   firmware and a FAT boot partition; the Linux userspace it also writes is ignored once `config.txt`
   points the firmware at our kernel.
2. **Reinsert the card** so Windows mounts the small FAT **boot partition** (labelled `bootfs` or
   `boot`).
3. **Run `powershell -File scripts\deploy_pi.ps1 -Board pi2 -Drive E`** (substituting the card's drive
   letter). That writes both files, performs the `config.txt` rename, and verifies the result: it
   refuses a partition that is not a Pi 2 boot partition, compares the kernel by SHA256 after copying,
   and reads `config.txt` back off the card to check it names `kernel7.img` and carries no carriage
   returns. Add `-Check` to diagnose a card without writing anything - which also answers "which board
   is this card currently set for" on a dual-boot card that carries both Pi firmwares.

   The two files it writes, if you would rather copy them by hand: `build/config-pi2.txt` **onto the
   card AS `config.txt`, replacing the Imager's** (say yes to overwrite), and `build/kernel7.img`.
   Ours is the canonical `boot/pi2/config.txt`, staged next to the kernel by `arm_build.py`. It is
   three lines:
   - `kernel=kernel7.img` - load our flat image by name (the firmware loads it at `0x8000`, where
     `kernel/kernel-arm.ld` expects it).
   - `arm_64bit=0` - force a 32-bit boot; our port is ARMv7, and this guards against a 64-bit OS image's
     default trying to load a `kernel8`.
   - `enable_uart=1` - keep the PL011 clock stable so the 115200 8N1 serial console is not garbled.
4. **Optionally keep a `kernel7.img.bak` on the card.** On the original stock card this `.bak` was the
   Raspbian kernel - a way back to Linux. Ours is just a copy of our own image, so it buys a manual
   rollback and nothing else. Nothing reads it: the script's "is this the right card?" guard is the
   firmware check (`bootcode.bin` / `start.elf` / `fixup.dat` must all be present), not this file.
5. **Eject safely, boot the Pi, watch serial (115200 8N1).** You should see `GodspeedOS arm32: _start
   reached...`, then the boot, then `dwc2-svc: USB vector armed`, and on the first device interrupt
   `dwc2-svc: *** USB INTERRUPT DELIVERED TO USERSPACE ***`. If serial is blank, the firmware cannot read
   the card (bad FAT / wrong files); if it prints `_start` then stops, the kernel faulted.

**The volume label does not matter** (`boot`, `bootfs`, anything): the script is told the drive letter
and nothing reads the label.

**Reflashing after the first setup** is the same command - `deploy_pi.ps1 -Board pi2 -Drive E` - and it
leaves the firmware in place. By hand it is just the new `build/kernel7.img`, with the firmware,
`config.txt` and `.bak` staying put; verify that copy by **SHA256 match** (source vs card), which is
the reliable check and not a boot attempt.

---

## Part 2 - The storage USB stick

`fs` refuses to format a stick that still carries a partition table unless you pass `force` (the
guard against another system's disk (`services/fs/src/holds.rs`) - it assumes a partitioned disk might be someone's data or a boot medium). The
clean way to prepare a stick is therefore to **blank it first** on the PC, after which `drives flash`
takes it with no `force` needed.

### Blanking the stick (Windows `diskpart`)

> **This destroys the selected disk. Select the wrong one and you wipe it - your system drive is in the
> same list.** Identify the stick by size, and confirm it the safe way below before selecting anything.

```
diskpart
list disk                     <- note every disk and its SIZE
```

**Confirm which disk is the stick before selecting it.** The safe method: run `list disk`, physically
**remove** the stick, run `list disk` again - the disk that *disappeared* is your stick. Reinsert it and
select that number. (This is exactly the check that catches "Disk 0 is 953 GB" being the system drive,
not the stick.)

```
select disk N                 <- N = the stick you confirmed by size + disappear/reappear
clean                         <- removes the partition table (fast; also zeros the first/last MB,
                                 which is where a stale GSFS superblock + its backup live, so this is
                                 enough for fs to see a blank disk)
exit
```

- `clean` is sufficient: it zeros the MBR/GPT area and the first/last megabyte, which covers both the
  partition signature `fs` checks at block 0 **and** the GSFS backup superblock at the last block.
- `clean all` (what you may see used) zeros **every** sector - thorough but slow on a large stick, and
  unnecessary for `fs`. Use it only if you want the whole medium provably blank.

### Formatting it in GodspeedOS

Boot the OS with the blanked stick attached, then at the `gsh>` prompt:

```
drives flash 0 as data               <- blank disk: no 'force' needed. formats as GSFS, labelled "data"
drives use 0                         <- puts it in use: settings, packages and `/` are on it
```

If the stick still has a partition table (you skipped the blanking), `fs` refuses it and tells you to
add `force`:

```
drives flash 0 as data force         <- overrides the foreign-disk guard; ERASES whatever is there
```

After formatting, the stick is mounted and ready - `write`, `read`, `dir`, `selfcheck`, etc. all work,
no reboot.

### Durability caveat (this hardware)

A USB mass-storage stick acknowledges a write when it has the data in its own buffer, not when it is on
flash, so something has to force it to the medium. This section said our stick **refuses SCSI
SYNCHRONIZE CACHE** and that durability therefore rode on **FUA** (a `USE_FUA` switch, which is no longer in `services/dwc2`).

**The refusal was never true.** Across seven sessions and three USB stacks the device has accepted
`SYNCHRONIZE CACHE(10)`, and on 2026-09-23 an unassisted power cut on this board landed inside the
journal's commit window and recovered in the strong form - `journal recovered 4 block(s)`, nothing
torn, and the free count still matching a full tree rebuild. `fs` asks for the flush at each journal
barrier and the stick honours it, which is what makes the ordering enforceable here.

See `CLAUDE.md` §6.1, amendment 2026-09-23, for the full treatment and the evidence.

### If the stick misbehaves - it may be the stick

USB sticks fail, and a failing one is not always obvious: a dodgy stick can stay electrically connected
(so the port still reports it present) while its own controller wedges under sustained I/O, dropping off
the bus roughly once per heavy run. The recovery layers catch it, but it costs a few operations each
time. If a stick drops off repeatedly under load, **swap it before assuming a software bug** - one bad
stick cost a week of chasing a ghost that a $3 swap settled (`milestones/ALMANAC.md`, 2026-07-27). Eight
consecutive clean `selfcheck` runs on a good stick is the bar.

---

## Booting over the network, for development

A new image without moving the card: build it, then one command, about a minute. For a network you trust: nothing checks who
answers.

**Make the card, once.** It is an ordinary boot card (Part 1) with two files renamed.

1. Copy the whole card into `build/pi-card` on the PC. The firmware is sent from there.
2. On the card, rename `config.txt` to `config.txt.off` and `start.elf` to `start.elf.off`. Leave `bootcode.bin`.
3. Add an empty file named `UART`, and the boot loader prints on the serial line.

**Boot it.** The network cable must be in, and the PC on the same network.

```
py scripts/board_console.py open --allow-danger
py scripts/board.py pi2 --development
py scripts/pi_netboot.py
```

The first line stays open in a window of its own. Add `--power` to the last when the board is off or not answering, and switch it
on when told to.

**To undo it,** give the two files their names back. Until then the card boots nothing without the PC, on a Pi 4 either if it is
a card for both, because `config.txt` is the switch.

---

## Troubleshooting the boot

| Symptom | Meaning |
|---------|---------|
| Red LED on, green LED doing nothing, **no serial output** | The firmware cannot read the card - bad FAT partition, or missing/incompatible firmware files. Re-image the card (Part 1). |
| Rainbow screen on a card made for network boot | The firmware arrived and the kernel did not. Run `py scripts/pi_netboot.py --power` and switch the board off and on. |
| Serial prints `_start reached` then stops | Our kernel faulted early - a real kernel bug, not a media problem. |
| `gsh>` prompt but `storage-unavailable` / no `drives` | No USB stick, or it is not enumerating. Check it is attached; try Part 2 on a known-good stick. |
| Green + red LEDs, nothing on screen or serial, card won't mount in the PC either | The SD card itself has failed or corrupted. Re-image it (Part 1); if it will not take an image, use a different card. |
