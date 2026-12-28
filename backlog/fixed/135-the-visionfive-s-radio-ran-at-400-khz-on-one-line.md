# 135. The VisionFive's radio ran at 400 kHz on one data line, where its vendor runs 4.95 MHz on four

**Status: CLOSED (2026-12-28), the Pi 4 and the dongle run too (the last section). Opened 2026-12-17. Step 1 (the vendor's 4.95 MHz) carded at `18303cd8`: the radio about 8 times faster,
and kept. Step 2 (the 4-bit bus) carded and taken back, then KEPT on 2026-12-27 once the clock was understood: the
radio about twice as fast down and four times up (the last section).** Taken up from `backlog/93` on the operator's word, after the
card round at `0ba68d1e`: "wifi on the vision5 is dog slow".

## What was seen

The VisionFive 2 Lite at `0ba68d1e`, `net speed` against Cloudflare:

| link | download | upload |
|---|---|---|
| AIC8800 radio | 103 KiB/s | 81 KiB/s |
| cable (DWMAC) | 3.5 MiB/s | 1.0 MiB/s |

The radio is about 35 times slower than the cable beside it. `backlog/93` had it at 37-60 KiB/s in October and
set it aside there; two cards that raised the bus to 25 MHz each left the radio down (`ae94e8a5`, `0e9aec68`,
reverted in `860fe372`), and the revert asked for the reference to be read before a third try.

## What the reference does on this board (read 2026-12-17)

- **Linux's SDIO core makes the bus 4-bit and high speed at card setup**, before any vendor code:
  `jh7110-common.dtsi` gives `mmc1` `bus-width = <4>` and `cap-sd-highspeed`, the Lite's own tree caps it at
  `max-frequency = <50000000>`, and the board's Debian boot logged `new high speed SDIO card` at 49.5 MHz
  (`docs/wifi.md` 44).
- **`dw_mmc-starfive.c` adds nothing below the UHS modes**: the internal divider, and a sample phase set only
  by tuning (SDR50/SDR104). So 4-bit at 25-50 MHz on this host is plain `dw_mmc`.
- **StarFive's build of the vendor driver then drops the bus to 5 MHz and leaves it there.** Its
  `aic8800D80_bsp/aic_bsp_driver.h` sets `FEATURE_SDIO_CLOCK_V3` to 5 MHz (Radxa's `09c65d61`: 150 MHz), and
  its `aicwf_sdiov3_func_init` adds a block Radxa's lacks: straight after CCCR `0xF2` = `0x7F`, before any
  firmware, the clock is set to that. Nothing raises it after; the runtime driver's own setting is inside
  `#if 0`. `dw_mci_setup_bus` makes 5 MHz divider 5 of 49.5 MHz, the 4.95 MHz the Debian boot logged.
- **Our pins already match** `mmc1_pins` on all six (CLK, CMD, D0-D3: pull-up, 12 mA, Schmitt on the inputs),
  so a 4-bit bus is wired and muxed (`kernel/src/arch/riscv64/sdio.rs`).

So on its own image the radio runs 4 lines at 4.95 MHz, about 2.5 MB/s of bus; this driver ran 1 line at
400 kHz, about 50 KB/s. Nothing on this board runs the chip at 25 MHz, which fits both failed cards. Whether
the bus is the whole limit, or the polled PIO host and the 32 KiB radio window take over first, the cards
will say.

One thing in the old cards is not explained by this: the second (25 MHz after the firmware started) saw its
first CMD53 end with `INT 0`, no response timeout at all, which points at the host rather than the chip.
Not needed for steps 1 and 2, which never run above 4.95 MHz; recorded for whoever goes past the vendor.

## The plan, one change per card

1. **Built: the vendor's 4.95 MHz, at the vendor's point, on one line.** `aic::setup` sets the bus to
   `BUS_HZ` between CCCR `0xF2` and byte mode, as `aicwf_sdiov3_func_init` does, so the whole upload
   and the runtime run at it. Prediction: the clock line reads `4950000 Hz (asked 5000000 Hz, ciu 49500000 Hz,
   div 5)`; the upload, about 9 s at 400 kHz, takes well under half that; the radio joins; `net speed` over it
   rises several-fold from 103 KiB/s.
   **Carded 2026-12-17 at `18303cd8`, the cable out:** `dw_mmc card clock 4950000 Hz (asked 5000000 Hz, ciu
   49500000 Hz, div 5)` straight after function setup; fmacfw's 327,440 bytes in 3,206 ms; joined; no bus error.

   | radio | before (`0ba68d1e`) | step 1 (`18303cd8`) |
   |---|---|---|
   | download | 103 KiB/s | 815, 784 KiB/s |
   | upload | 81 KiB/s | 494, 475 KiB/s |

   The cable beside it unchanged (3.5 and 3.3 MiB/s down, 1.0 MiB/s and 956 KiB/s up).
2. **Tried and taken back: the 4-bit bus** (`509b2012`, carded 2026-12-17, reverted to step 1's code). Linux's
   `sdio_enable_4bit_bus` order, card first then host, at the start of `aic::setup`. It took: `4-bit bus - card bus
   iface 0x40 -> 0x42, host follows`, the clock line `4950000 Hz ... 4-bit bus`, the radio joined, no bus error.
   It gained nothing and cost upload:

   | radio | step 1, 1-bit | step 2, 4-bit |
   |---|---|---|
   | download | 815, 784 KiB/s | 767, 774 KiB/s |
   | upload | 494, 475 KiB/s | 116, 117 KiB/s |
   | fmacfw, 327,440 B | 3,206 ms | 3,196 ms |

   **The bus is not the limit.** 327,440 bytes is about 0.53 s of a one-line bus at 4.95 MHz, so most of the
   3.2 s is the cost per block (320 block writes, about 10 ms each: polled PIO and each write confirmed), which
   a wider bus does not touch; and the download sits where step 1 left it, near what a 32 KiB window a round
   trip allows.

   **The upload loss is NOT explained, and the driver could not have said:** it counts no failed or retried
   send, and logged nothing during either upload. Only the bus width changed between the two cards. Recorded,
   not reasoned away; it matters to anyone who tries the 4-bit bus again, and to the Pi 4's (`backlog/fixed/136` 2).
3. **What is left, if more is wanted:** the per-block cost (about 10 ms a 512-byte block on the upload), and the
   32 KiB radio window `backlog/fixed/136` names first. A faster clock or high speed (CCCR `0x13`) is past what the
   vendor does on this board and would not touch either.

## With the 64 KiB window (`backlog/fixed/136` step 1b), 2026-12-22

The release card at `ff40e0a3`, the first time this board ran it. `net speed` against Cloudflare:

| link | download | upload |
|---|---|---|
| AIC8800 radio | 1.0, 1.0, 1.0 MiB/s (815, 784 KiB/s before) | 504, 479, 479 KiB/s (494, 475 before) |
| cable (DWMAC) | 3.5, 3.5, 3.3 MiB/s | 1.0, 1.1, 1.0 MiB/s, as before |

The window was part of the radio's limit here too, and what it costs a USB dongle (`backlog/fixed/137`) it does not cost
this chip: 61, 4 and 8 segments came again of about 18,000 a run.

## The clock was four times what the driver said, and the 4-bit bus works, 2026-12-27

Measured on the board over the network, with the cable in and `net use wifi` (`backlog/fixed/152`), the radio's service
replaced live.

**The clock.** 1000 reads moved 10,856,448 bytes in 4.53 s on ONE data line: 19.2 Mbit/s, which a 4.95 MHz clock cannot
carry. The controller's input is 198 MHz, not 49.5: Linux sets the generator's divider to 8 for the 50 MHz the device tree
asks for, and nothing on our way up touches the 2 it starts with. So "4.95 MHz" was 19.8, and the two "25 MHz" cards that
left the radio down were at 99 MHz. `CIU_HZ` is corrected; the bus stays at the 19.8 MHz it has really run at since
`18303cd8`.

**The 4-bit bus**, tried again: 9,493,504 bytes in 1.04 s, 4.4 times faster, and a full frame is sent in about 80 us where
it took 240. The upload rose. Why it fell in step 2 is still not known; two runs on this same day, before anything was
changed, gave 8 and 75 KiB/s up and later ones 1 MiB/s, so the air is a possible cause and not a proven one.

**A messageful at a time.** `nic-driver` asked the radio for one frame an exchange, and once more to find nothing.
`OP_NET_RX_BATCH` (0x13) brings what one message holds, as `dwc2` already answers for the Pi 2's cable.

`net speed`, MiB/s (the local server is a PC on the same WiFi, so each byte crosses the air twice):

| | local, down | local, up | Cloudflare, down | Cloudflare, up |
|---|---|---|---|---|
| before | 0.7, 0.6, 1.2, 1.0 | 0.01, 0.07, 1.1, 1.0 | 1.2 | 0.96 |
| the 4-bit bus | 1.8, 1.2, 2.1, 2.0 | 2.1, 1.8, 2.0, 1.9 | | |
| and the batch | 2.1, 2.0, 2.6, 2.0, 2.2, 2.0 | 2.0, 2.2, 1.8, 2.2, 2.2, 1.8 | 1.7, 1.9, 1.8, 2.1, 1.8, 1.9 | 1.7, 1.8, 1.2, 1.7, 1.5, 1.5 |

On 2026-12-22 Cloudflare gave 1.0 down and about 0.48 up.

**Tried and not kept: a 128 KiB window.** 0.7, 0.7, 1.0 MiB/s down from Cloudflare with the radio's queue turning frames
away, and 0.9, 1.0, 1.2 with a queue of 128 slots, against 1.8 to 2.1 at 64 KiB before and after.

## The Pi 4 and the dongle, 2026-12-28

Both radios of the Pi 4 at `89b5277f`, which take the same batch, in MiB/s:

| | local, down | local, up | Cloudflare, down | Cloudflare, up |
|---|---|---|---|---|
| its own radio (CYW43455) | 2.9 | 2.0 | 2.1 | 1.4 |
| the USB dongle | 1.0, 1.2 | 1.2, 1.3 | 0.9 | 1.0 |

Nothing failed, and neither driver restarted. That was the last thing owed.
