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

## Random numbers for the laptop

**The security chip (TPM).** Such a chip has a random number generator and gives its numbers to whoever asks. To find out, in this order:

1. Whether this laptop's chip answers at all, and whether the firmware leaves it switched on.
2. What its driver would need. Its registers are at a fixed address and not on PCI, so the kernel would name one more device kind (CLAUDE.md 12.3).
3. How its numbers reach a program that makes a key. Today `gs::task::hw_random` asks the kernel, which asks the processor. A service that hands out random
   numbers is trusted with every key made from them.

**Not done: numbers from timing.** The small differences in how long things take can be gathered into a key. How unpredictable they are on a given machine cannot
be shown, and it would look the same when it is not enough.
