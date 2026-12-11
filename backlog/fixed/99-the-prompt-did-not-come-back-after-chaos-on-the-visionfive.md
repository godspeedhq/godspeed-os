# 99. The prompt did not come back after `chaos` on the VisionFive until Enter was pressed

**Status: FIXED (2026-12-11),** `2664df9c` (riscv64) and `d5721c94` (Pi 4), each carded on its board the
same day. Recorded after the fact at the operator's request; it was found and fixed inside one card round
of `feat/v1-groundwork`.

## What was seen

On the VisionFive 2 Lite at `46da6ce2`, `chaos max-carnage all-services 100 yes` ended with
`chaos: done - foreground returned to the shell` and no `gsh>` under it. The machine was alive: pressing
Enter drew the prompt at once. The Pi 2 and the Pi 4 drew the prompt by themselves after the same storm.

## Why

The console foreground (syscall 40, `ConsoleForeground`) was a stub on riscv64: a claim answered -1
(`backlog/90` D27) and `console_foreground_allows` was hard-wired true. So the shell never stepped aside for
a full-screen app. It stayed blocked in `console_read` for the whole storm, and when `chaos` ended nothing
woke it; the next byte that arrived was the Enter the operator typed. On the Pis the release of a claim
wakes the blocked reader and pushes a newline, and the shell redraws `gsh>` when it gets the console back.

## What was fixed

1. **riscv64 has the foreground (`2664df9c`).** Ported from the Pi 2 (`arch/arm`), which has the complete
   form: one owner slot, a 45 s lease renewed by the owner's own output, a release that wakes
   `CONSOLE_READ_WAITER`, and a lapse logged once ("its claim lapsed, console returned"). What it still does
   not do, recorded at the code: a non-owner's output still reaches the screen while an app runs, because
   the display mirrors the serial write on this port.
2. **The Pi 4's claim is renewed by its owner's output (`d5721c94`).** Found reading the Pi 4 card for the
   same storm: nothing on aarch64 renewed the lease, so every claim lapsed 45 s after it was taken however
   much the owner drew. The Pi 4 log said `its claim lapsed` 45 s into `chaos max-carnage` while `chaos`
   was still drawing; from then on the shell could read keys meant for `chaos`. The prompt still came back
   at the end, which is why it looked fine. `console_write_bytes_gated` now renews when the writer owns the
   claim, the line `arch/arm` has.

## Evidence

- QEMU riscv64 `virt`, `-smp 4`, `chaos max-carnage all-services 20`, nothing typed afterwards: `gsh>`
  drawn right after `chaos: done`. QEMU `raspi4b`, 30 rounds: no `claim lapsed`, prompt back.
- **VisionFive, 2026-12-11:** 10 rounds, `gsh>` at 14:24:32.010, 14 ms after `chaos: done`, nothing
  pressed; then 100 rounds (699 kills), `gsh>` 16 ms after `chaos: done`, no `claim lapsed`, no panic,
  keyboard and stick replugged afterwards and `dir` answered.
- **Pi 4, 2026-12-11, at `d5721c94`:** 100 rounds (763 kills), no `claim lapsed` (the card before the fix
  had one at 13:11:41), `gsh>` 15 ms after `chaos: done`, storage back.
- **Pi 2, at the tip:** 100 rounds, prompt back by itself, as before (its code is unchanged).

## What this did not touch

`set_console_echo` still answers false on riscv64, and non-owner output is not held off the screen there
(item 1 above). Neither was seen to matter on the card.
