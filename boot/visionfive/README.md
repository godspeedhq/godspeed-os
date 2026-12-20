# The VisionFive 2 Lite boot card

How to make an SD card that boots GodspeedOS on the StarFive VisionFive 2 Lite. The port itself is
`kernel/src/arch/riscv64/`; the investigations behind this procedure are `backlog/fixed/14` and `backlog/fixed/26`.

## Prepare the card

1. **Write an official StarFive VisionFive image to the card** with any imaging tool. Do not partition it by
   hand: this board's U-Boot needs that image's layout (below).
2. **Give partition 3 a drive letter, from an elevated shell.** Windows hides EFI System Partitions, so nothing
   shows in Explorer until you do: `Add-PartitionAccessPath -DiskNumber <N> -PartitionNumber 3 -AccessPath 'P:\'`
   (find `<N>` with `Get-Disk`).
3. **Build:** `py scripts/riscv_build.py --release --visionfive` (or `py scripts/board.py visionfive`). Add
   `--features riscv-single-hart` to bring up one hart.
4. **Deploy, from the same elevated shell:** `pwsh -File scripts\deploy_visionfive.ps1` (`-Esp X:` for another
   letter). It refuses a drive without `extlinux/extlinux.conf` and the board's device tree, checks the copied
   kernel by SHA256 and re-reads it from the device, confirms GodspeedOS is the default and the Debian labels
   survived, and backs the stock config up once to `extlinux.conf.orig`. Its log is `build\deploy_visionfive.log`.
5. **Boot.** The menu counts down one second, then boots GodspeedOS; a key opens it, where `l0` is still Debian.

To go back to stock: `Copy-Item P:\extlinux\extlinux.conf.orig P:\extlinux\extlinux.conf -Force`.

## Why partition 3

SPL, OpenSBI and U-Boot live in the board's SPI flash, so no card can brick it. But that U-Boot loads only from
`mmc 0:3`, compiled in: the FAT partition must be partition 3, which the official image gives you (p1 SPL, p2
U-Boot, p3 the EFI System Partition, p4 the Linux root). Our label is appended to the image's `extlinux.conf`, so
its Debian kernel stays in the menu as a known-good fallback.

## Files here

- `extlinux-on-stock-esp.conf` - what the deploy installs: the image's two Debian labels byte for byte, with
  `default` pointing at GodspeedOS.
- `extlinux.conf` - for a card carrying only our kernel, with the device tree at `/dtbs/`. Not interchangeable.
- `dtbs/jh7110s-starfive-visionfive-2-lite.dtb` - kept, not fetched: it carries the `motorcomm,*` and `snps,*`
  ethernet properties upstream Linux lacks and that this port's networking depends on. Do not substitute the
  upstream file. Read it with `dtc -I dtb -O dts`.

The kernel image is not kept here; `scripts/riscv_build.py` regenerates it.

## When it does not boot

| What you see | Cause |
|---|---|
| `Invalid partition 3`, `Couldn't find partition mmc 0:3` | The FAT partition is not partition 3. Re-flash the official image. |
| No drive letter after flashing | Expected; step 2. |
| `Access ... denied`, or a CIM resource error | The shell is not elevated. |
| The menu renders, then `Failed to load` for every label, Debian's included | CRLF in `extlinux.conf`: U-Boot reads the `\r` as part of each file name. `.gitattributes` pins `boot/**` to LF and `scripts/line_ending_check.py` enforces it; `file boot/visionfive/*.conf` must not say CRLF. |

**Two entries failing for one cause are one data point.** In `backlog/fixed/26` the Debian label's failure was
read as a control showing the fault was not ours; it failed for the same CRLF. A control has to run first, or in
a session of its own. And a measurement that contradicts something the project says out loud is the moment to
stop and reconcile, not to write the measurement down and move on. Never paste a multi-line PowerShell string into a console to write a config: hand over a
file and a one-line copy.
