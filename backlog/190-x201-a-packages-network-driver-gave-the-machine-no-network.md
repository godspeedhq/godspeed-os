# 190. X201: a package's network driver gave the machine no network

**Status: OPEN - built 2026-12-29 and proven in QEMU; the laptop's own card is next.** Part of `backlog/178`.

## What was missing

A package could be given the network card, and `nic-driver` was then stopped. The network stack asks for `nic-driver` by name, so the machine had a driven
card and no network.

## What it is now

`docs/network-card-package.md` has the design. In short:

- **An author fills in four things** (`gs::driver::net`): the card's address, its link, send a frame, read one. `godspeed new driver` writes that shape for
  a card of the network class, and the contract says `net_frames = true`.
- **`nic-driver` stands in front of the package**, without the card, and still chooses between cable and WiFi.
- **The operator is asked by name**, and `yes` on the line does not answer it.
- **The kernel did not change.**

## What was seen in QEMU

`osdev test driver-packages`, 70 of 70. The network answers through the package, and comes back when the package, `nic-driver` or the supervisor is killed.
Uninstalled, `nic-driver` has its card again. What it costs is in the design's section 5: about 16% of the download and 35% of the upload.

**A check that passed for the wrong reason.** The first version of the test asked only whether the network answered. The package had been refused and
`nic-driver` had taken its card back, so it answered. The test now also asks which program is running.

**What the refusal was.** The package asked for more device memory than the kernel keeps for that card. All that was said was `InvalidArgument`. The
supervisor now refuses it before anything is stopped, and gives both sizes.

## What is left

The driver of the laptop's card (Intel 82577LM), and the cost measured on it.
