# 137. The Pi 2's cable takes a tenth of its link: the LAN9514 is read in bursts of 8 where Linux reads 37

**Status: FIXED (2026-12-28)**, measured on the Pi 2. Typing on its keyboard, and a held key, checked by hand. **Not checked:**
unplugging a device and plugging it back, now that the hub is asked every 100 ms.

## The result (2026-12-28, `088a164a`)

`net speed` against Cloudflare, in KiB/s, the same image and machine either side of the change:

| Link | Download before | after | Upload before | after |
|---|---|---|---|---|
| Cable | 1,600 | 2,100 | 800 | 940 to 1,000 |
| USB dongle | 400 | 760 | 345 | 605 to 625 |

Against a computer on the same network the cable takes 2.6 to 2.7 MiB/s on a fresh boot, and 2.0 to 2.2 after storms.

**The burst size named in the title was not the limit.** Linux's shape (37 packets, 18,944 bytes, a delay of 0x2000) was tried
in place of ours, the driver restarted the same way for both, four runs each: 2.0 to 2.2 MiB/s with it, 1.8 to 2.2 without. It
is not kept. The bursts did grow, to 6 KB each, with nothing lost.

What was:

- **A full queue kept its interrupt up,** and the driver slept a millisecond each time in place of answering the request that
  would have emptied it: 12,255 sleeps in one run. The channel now stops asking until there is room: 3.
- **The keyboard and the hub were asked on every pass,** 0.6 ms each. They are asked at their own intervals.
- **A sleeping core missed its wake.** A program on the USB driver's core took the download at half speed (1.0 MiB/s), and
  waited 14 of 25 seconds to be heard. The kernel now looks again with interrupts masked before it halts, as it does on the
  Pi 4: 1.5 MiB/s, 7 seconds. `osdev test identity` passes, and storms on the board did not panic.
- **Copying eight bytes at a time** helped neither the disk (79.8 s for 10 MB both ways) nor the cable by itself. It is kept: it
  is fewer trips to memory the processor does not cache.

## What limits it now

- **One question brings at most two frames,** what a 4 KiB message holds, and takes 0.9 ms. That is about 3 MiB/s at best.
- **The core shared with the USB driver is still the slow one.** The Pi 2's wake from another core ends a halt, and does not
  interrupt a program that is running, which goes on to its next 10 ms tick. The reason is recorded in `arch/arm/irq.rs`.
- **Upload is half the download,** and why is not known.

## What was seen

The Pi 2 at `0ba68d1e` (2026-12-17), `net speed` against Cloudflare, two runs each:

| link | download | upload |
|---|---|---|
| cable (LAN9514 on USB 2.0) | 1.2, 1.2 MiB/s | 347, 349 KiB/s |
| RTL8188CUS radio | 161, 147 KiB/s | 183, 175 KiB/s |

The Pi 2's Ethernet is 100 Mbit, about 11 MB/s; the cable takes about a tenth of it. Every byte of it crosses
USB 2.0 through `dwc2`, so this is USB host and LAN9514 work, not a clock setting.

## The radio got slower, and is put back (2026-12-22)

The Pi 2's release card found its radio download far below the table above. `backlog/fixed/136` step 1b had doubled
the window over every radio, 32 to 64 KiB, for the Pi 4's. The same image with only that put back:

| window | download, one figure a run |
|---|---|
| 64 KiB | 89, 66, 25, 17 KiB/s |
| 32 KiB | 146, 166, 157 KiB/s |

Uploads were the same either way (161 to 181). So a USB dongle's radio is offered 32 KiB (`RCV_DONGLE`) and a radio on
the board keeps 64: `nic-driver` names the dongle apart in its status (3, where 2 is the board's radio). **Not known:**
why the larger window loses frames there; and the three fast runs came on a fresh boot, the slow ones late in one.

**Carded as built, 2026-12-22 (`39bebe3b`), two runs, both offering "at most a 32 KiB window":**

| when | download | upload | data segments sent again |
|---|---|---|---|
| 30 s after boot | 170 KiB/s | 176 KiB/s | 45 |
| 56 minutes later, the dongle just replugged | 88 KiB/s | 132 KiB/s | 62 |

So the window is not the whole of it: 32 KiB also gave a slow run, with no storm before it. Its upload was slower too,
which the window we offer does not govern, so that run points at the air or the dongle. The 32 KiB stays: no run at 64
has passed 89. **Not shown:** a run after a storm. The storm lost the storage first, and the radio had no keys to join.

**The dongle's link was dead after the idle hour.** It joined at 19:12:59, sent its last frame by 19:14:24, and sent
none until 20:07, when neither name server answered; `ping` then lost 5 of 5 with beacons still arriving. Replugging
the dongle joined it again at once. The log has no deauthentication and no rekey from the access point. An access
point dropping an idle station is recorded twice (`backlog/64`; `lib/wifi/src/serve.rs`, reason 4), but there the
driver was told and rejoined. That this was the same drop, unheard, is a guess.

## The lever already recorded

`services/dwc2/src/net.rs` says it of itself: the LAN9514's turbo receive is set to a burst cap of 8 packets and a
4,096-byte transfer (`SMSC_BURST_PKTS`, `RX_BURST`) with a bulk-in delay of `0x800`, where Linux's `smsc95xx` uses
37, 18,944 bytes and `0x2000` (`DEFAULT_BULK_IN_DELAY`, in v4.19, v5.10 and v6.6 alike). The `0x800` was chosen
on reasoning that was never checked against the reference (corrected in the comment 2026-10-21). `backlog/93`
named this next once the receive wedge was fixed (`4cd3a01d`).

## The plan, one change per card

1. Linux's receive shape: 37 packets, 18,944-byte transfers, the bulk-in delay `0x2000`, with `RXQ_BYTES` and the
   receive queue sized to hold it. The receive queue is fixed memory (26.6.1), so the larger transfer is a larger
   fixed buffer, said in the change.
2. Measure upload separately: 348 KiB/s is under a third of the download, and nothing above says why.
3. The radio (RTL8188CUS, `wifi-usb`): `backlog/93`'s receive aggregation, after the cable.
