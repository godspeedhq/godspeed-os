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

## The proposed design

Decided 2026-12-30: not the TPM alone, because a simple machine may have neither a generator in its processor nor such a chip. The answer is a service that gathers and mixes.

**Never the clock by itself.** A day has 86,400 seconds, and everybody knows roughly what time it is, so a key made from the date can be found by trying them all.

**What it mixes,** hashed together, so that a weak source cannot spoil a good one:

1. **Timing.** The same small piece of work takes a slightly different number of processor ticks each time, because of memory, interrupts and the disk.
2. **Events from outside:** when a key was pressed, a frame came in or the disk answered. Somebody on the same network can see some of these, so they are counted for little.
3. **A saved seed:** a secret file, mixed in at every start and replaced before anything is made from it. The first can come from the PC that writes the image. Each machine
   needs its own: two machines started from one copied image would share it, so it is never the only source.
4. **A hardware generator, where there is one:** the processor's, or the TPM's.

**Until there is enough, a secure connection is refused,** as it is today, and the reason says so.

**The kernel gathers nothing and decides nothing.** The service is trusted with every key made from its numbers, and which program may ask it is a capability like any other.

**The hard part is saying how much is enough.** How unpredictable the timing of a given machine is cannot be proved, only estimated from samples, and a simple processor may vary
very little. So the estimate must be a low one, checked on each board and by a health test at every start, and a machine that fails it goes on refusing.

## The laptop's security chip

It answers. A throwaway kernel that only read the chip's registers at their fixed address (`0xFED40000`), 2026-12-30:

    tpm-probe: id 0x0000104a (vendor 0x104a, device 0x0000) rev 0x4e access 0x81 mapped-now true

`0x104a` is STMicroelectronics, and the `0x80` in the access register says that its registers are valid. Not known yet: whether the firmware leaves it enabled, so that it gives out random
numbers. Asking that means sending it a command.

**With care:** on that one start the laptop beeped three times, over and over, until its sound was switched off, and on the next start, without the probe, it did not (`backlog/227`).

Its registers are not on PCI, so a driver needs the kernel to name one more device kind (CLAUDE.md 12.3).
