# 136. The Pi 4's radio is held by its 32 KiB window, and behind that by a one-line bus

**Status: OPEN (2026-12-17). Not started; queued behind `backlog/135` (the VisionFive's bus), on the operator's
word: "do you think the pi2 and pi4 need network bandwidth update like we're doing for the visionfive?" - yes.**

## What was seen

The Pi 4 at `0ba68d1e` (2026-12-17), `net speed` against Cloudflare, two runs each:

| link | download | upload |
|---|---|---|
| CYW43455 radio | 996, 976 KiB/s | 639, 678 KiB/s |
| cable (GENET) | 3.1, 3.1 MiB/s | 1.5, 1.7 MiB/s |

## Measured: the window is the limit (the VisionFive, 2026-12-20)

`ab3b1c4a` made net-stack say, for each connection it releases, its smoothed round trip, how many data segments
came while the window offered was under two segments, and the most data left unread. Carded on the VisionFive's
AIC8800 at `12d1b35a` (the v0.33.0 candidate), cable out, `net speed` twice:

| run | download | round trip | segments with under two segments of window | most unread |
|---|---|---|---|---|
| 1 | 844 KiB/s | 34 ms | 3 | 31 KiB |
| 2 | 906 KiB/s | 35 ms | 3 | 31 KiB |

32 KiB a 34 ms round trip is about 940 KiB/s, and the downloads reached 90 to 96% of it. The window was nearly
shut for 3 segments of about 15,000, so the client's reads are not the limit: the window's size is. The same run
lost little (in run 1, 5 segments resent and 122 ahead of a gap, against 38 and 201 on 2026-12-17) and the
driver turned away no frame. Uploads were 480 and 482 KiB/s, a separate question (the send side).

So step 1 below holds for the AIC8800 as for the CYW43455, with the same precondition: the radio's receive queue
(`lib/wifi/src/rxq.rs`, 32 slots on the serve loop's stack) and the chip read must take a larger window's
bursts first, or a larger window turns frames away.

## Where the limits are, in order

1. **The window.** Over a radio `net-stack` offers at most `RCV_RADIO`, 32 KiB (`services/net-stack/src/tcp.rs`),
   half of the 64 KiB region each radio driver reads the chip into, so a burst the window allows always fits one
   read. 32 KiB a round trip of about 30 ms is about 1 MiB/s: what the download measured. Lifting it needs the
   read region larger, or read more often, first; a window larger than what is taken off the chip in time is
   what made the T630 worse in `backlog/133`.
2. **The bus.** The Pi 4's SDIO host runs one data line at 25 MHz (`OPERATING_HZ`, `services/wifi-driver/src/main.rs`),
   about 3 MB/s raw; `services/wifi-driver/src/host.rs` says the 4-bit bus and the 50 MHz mode "were left out when
   only commands rode the bus, and have not been needed since". Linux runs this chip on four lines. This becomes
   the limit once the window is lifted, not before.
3. **The cable, unexplained.** 3.1 MiB/s, where the T630 reached 6.8 MiB/s on the same link and target
   (`tcp.rs`, `RCV_BIG`). Not measured where the time goes; measure before changing anything.

## The plan, one change per card

1. The radio's read region and window, together, with the 64 KiB region's reason kept (a burst the window allows
   fits one read).
2. The 4-bit bus: CCCR bus interface control to 4-bit, then the host's data width, as Linux's
   `sdio_enable_4bit_bus` does.
3. The cable: find where its time goes first.
