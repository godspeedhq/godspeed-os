# 224. X201: no random numbers, so no secure connections

**Status: FIXED 2026-12-31, on the ThinkPad X201 where it was seen, and on the HP T630.**

`selfcheck` skipped its packages part on the X201 and ran it on the T630. It said why, and the reason was wrong: "the registry is not reachable from here (no
network, or it did not answer)". The network was up. The X201's processor has no hardware random numbers, a secure connection starts with a key nobody can guess,
and so GodspeedOS makes none:

    tls   this machine has no hardware random source, and a key share must not be guessable

So on this laptop nothing that needs such a connection works: `godspeed` with the public registry, `download` from an `https` address, `serve secure`, and an
upgrade that hands over its state.

## The reason given

`selfcheck` now asks `random`, which fails where there is no generator, and says which of the two it is.

## What was built

Not the security chip alone, because a simple machine may have neither a generator in its processor nor such a chip. The answer is a service, `random`, that gathers from whatever
there is, hashes it together, and refuses until it has enough. `docs/random-numbers.md` has the design, the measurements and what it does not promise.

- **Timing of its own work** is the source every machine has. Measured on the X201 and the T630 before it was relied on, checked at every start, and counted for a thirty-second of
  a bit a sample.
- **The processor's generator** is mixed in where there is one.
- **A driver's offers** are mixed in and counted for nothing, since the service cannot tell a generator from a program that says it has one. The laptop's security chip comes in here.
- **Never the clock.** A day has 86,400 seconds, and everybody knows roughly what time it is.

`gs::random` is how a program asks. `random status` shows the sources. The package manager, `serve secure`, the USB WiFi driver and an upgrade's handover now take their keys from it.

## The laptop's security chip

It answers. A throwaway kernel that only read the chip's registers at their fixed address (`0xFED40000`), 2026-12-30:

    tpm-probe: id 0x0000104a (vendor 0x104a, device 0x0000) rev 0x4e access 0x81 mapped-now true

`0x104a` is STMicroelectronics, and the `0x80` in the access register says that its registers are valid. The firmware leaves it enabled, and it gives out random
numbers: its driver, a package in the laptop's own repository, offers some every five minutes.

**With care:** on that one start the laptop beeped three times, over and over, until its sound was switched off, and on the next start, without the probe, it did not (`backlog/227`).

Its registers are not on PCI, so a driver needs the kernel to name one more device kind (CLAUDE.md 12.3).

## What the machines say

| | ThinkPad X201 | HP T630 |
|---|---|---|
| The processor's generator | none | yes |
| Timing, bits a sample | 5.35 at a start, 5.60 later | 5.80 at a start |
| Offered by the security chip | 68 times in one session | no such chip |
| `random` killed | six times, ready again each time, 3.36 to 3.63 | three times, ready again each time, 5.34 to 5.86 |

- **`selfcheck`** on the X201 runs its packages part, which it had skipped: 695 run, 0 failed, 1 skipped (a device only QEMU has).
- **`serve secure` and `download` with a code**, 8 MiB, both ways between the two: the X201 sent it at 5.0 MiB/s and fetched it at 8.4, every byte as it was
  written. A wrong code was refused at both ends, with nothing fetched.

**Not tried:** the ARM and RISC-V boards, whose timing has not been measured. `random status` on each says whether it passes.
