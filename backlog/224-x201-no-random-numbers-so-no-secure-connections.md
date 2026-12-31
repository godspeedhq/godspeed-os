# 224. X201: no random numbers, so no secure connections

**Status: OPEN - seen 2026-12-30 on the ThinkPad X201.**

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

`0x104a` is STMicroelectronics, and the `0x80` in the access register says that its registers are valid. Not known yet: whether the firmware leaves it enabled, so that it gives out random
numbers. Asking that means sending it a command.

**With care:** on that one start the laptop beeped three times, over and over, until its sound was switched off, and on the next start, without the probe, it did not (`backlog/227`).

Its registers are not on PCI, so a driver needs the kernel to name one more device kind (CLAUDE.md 12.3).
