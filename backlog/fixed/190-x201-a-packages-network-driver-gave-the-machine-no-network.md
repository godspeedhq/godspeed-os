# 190. X201: a package's network driver gave the machine no network

**Status: FIXED 2026-12-30, on the X201: its network runs through a driver package, at 1000 Mbit/s.** Part of `backlog/178`.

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

## On the laptop

The driver is `intel-82577`, for the laptop's Intel 82577LM, written from `godspeed new driver` and `gs::driver::net` alone. It got an address, pinged and moved
files on its first run, and the console the laptop's firmware carries over the same card stayed up.

| | Down | Up |
|---|---|---|
| to the internet, link at 10 Mbit/s | 1.1 MiB/s | 964 KiB/s |
| to the internet, link at 1000 | 4.8 MiB/s | 5.4 MiB/s |
| to a PC on the same network, over the PC's WiFi | 4.5 and 3.9 MiB/s | 2.8 and 3.0 MiB/s |

Killed, the package came back and the network with it; so did `nic-driver`.

**Why the link was slow.** The firmware leaves the card set for a sleeping laptop. Clearing that is stored at once and takes effect only when the driver
restarts the link, which the firmware refuses while it uses the link itself. Plugging the cable out and in is not enough. The driver now waits for the
firmware to allow it. The link was at 1000 after the console had been closed and the cable moved; which of the two did it was not separated.

## What a review of the change found

A package that drives no card could still reach the frames, by asking to send to `nic-driver` or to the package that carries the network. The first is now
asked about as a card's driver is, and the second refused. A USB driver reaching another USB device is older and wider, and is `backlog/191`.

## Not measured

What the package costs on this card: no built-in driver knows it, so there is nothing to compare with. QEMU's figures are in the design.
