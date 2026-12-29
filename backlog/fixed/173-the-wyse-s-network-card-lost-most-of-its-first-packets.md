# 173: the Wyse's network card lost most of its first packets

**Status: FIXED (2026-12-29), on the Wyse.** The T630 uses the same code with an older chip, and has not run it yet.

## What was seen

- On some boots there was no address for one to two minutes.
- The receiver stopped after exactly one trip round its ring, 256 packets, without saying so. The check of
  [171](171-a-quiet-cable-loses-the-frame-that-breaks-the-silence.md) found it and restarted it, and it then ran for good.

## What it was

At boot the driver switched the receiver on and set its configuration afterwards. That configuration says how the chip fetches its
descriptors, the notes that tell it where to put each packet. The chip had already fetched a batch under the settings its reset
left. From then on it handed every descriptor back with the right length and no error, but only the first packet of each batch was where the
descriptor said. A restart sets nothing new, so it always worked.

## How it was found

Each step on the Wyse, booted over the network with a test driver:

1. The buffers were filled with a marker instead of zeros. Packets 0, 17 and 37 of the first 48 had arrived; in the others the marker was
   untouched. The same three on every boot.
2. Flushing the processor's cache changed nothing, so it was not an old copy being read.
3. The PC sent packets with a number in them, and a test kernel searched memory for them. The lost ones were nowhere in usable
   memory, so nothing in use was being overwritten there. Reserved memory was not searched.
4. With the configuration set first, 60 of the first 60 arrived.

## What was done

- The receive configuration is written before the receiver is switched on.
- The RTL8168G and later get the receive settings Linux's `r8169` driver gives them. The Wyse's 8168H had an older chip's. This alone did not
  cure the fault.
- `net` says `tx idle` when nothing has been sent yet, where it said `tx TIMEOUT`.

Linux switches the receiver on first, as this driver did. Why that does not hurt it there is not known.

## Proof, on the Wyse with the real image

- Two network boots, each with an address and a working `ping` at the first look.
- 23,545 frames through one driver instance, where it used to stop at 256. No receiver restart, no error, none missed.
- `chaos kill-storm nic-driver 10`: 10 of 10 recovered, and `chaos max-carnage all-services 20`: 151 kills, no panic. The network
  was back with an address after each.

## And on the T630 (2026-12-29)

The order this replaces was chosen for a T630 whose network did not come back after a storm (`backlog/fixed/19`). `nic-driver` killed
15 times with 1,800 frames a second arriving: 15 of 15 recovered, and an address, a `ping` and a download after. The cable to
Cloudflare: 4.9 MiB/s down and 7.3 up.

One earlier storm that night did leave the receiver deaf, and it was not this: the IOMMU was refusing the card its own memory
(`backlog/fixed/176`).
