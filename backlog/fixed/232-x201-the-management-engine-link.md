# 232. X201: the link to the management engine

**Status: FIXED 2026-12-31 - driven by a package, which says which versions the engine is made of.** Part of `backlog/178`.

The laptop's chipset holds a second small computer, the management engine, which runs Intel AMT: the console this machine is developed over. Its link to the
operating system is `8086:3b64`, at `00:16.0`. Nothing drove it.

`intel-me`, in the X201 repository, opens the link as an operating system does, asks one question, and leaves the link as it found it. It asks for registers and
the log, with no interrupt and no memory of its own for the device.

```
intel-me: the link is open - it speaks version 1.0
intel-me: the engine has 15 part(s) to talk to
intel-me: ready - AMT 6.1.10, build 1052
```

Killed, it came back and said the same. The console over AMT went on through every opening of the link.

## What was found on the way

- The firmware may ask the engine for its version without connecting, and coreboot does it so on this very chipset. Once the machine has started the engine reads that
  question and does not answer it. The link must be opened first: started over, its parts listed, one connected to.
- The part that answers for the firmware on later machines, `8e6a6715-...`, is not among this one's 15. The one that answers for AMT is.
- An answer longer than the link's 128 words comes in pieces, and the last says so.

## What it does not do

It changes no setting of AMT, and nothing here can.
