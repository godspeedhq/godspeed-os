# 135. The VisionFive's radio ran at 400 kHz on one data line, where its vendor runs 4.95 MHz on four

**Status: OPEN (2026-12-17). Step 1 built (the vendor's 4.95 MHz at the vendor's point, still one line), owed a
VisionFive card; step 2 (the 4-bit bus) after it.** Taken up from `backlog/93` on the operator's word, after the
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
   `VENDOR_BUS_HZ` between CCCR `0xF2` and byte mode, as `aicwf_sdiov3_func_init` does, so the whole upload
   and the runtime run at it. Prediction: the clock line reads `4950000 Hz (asked 5000000 Hz, ciu 49500000 Hz,
   div 5)`; the upload, about 9 s at 400 kHz, takes well under half that; the radio joins; `net speed` over it
   rises several-fold from 103 KiB/s.
2. **The 4-bit bus**: CCCR bus interface control (`0x07`) to 4-bit, then the host's `CTYPE` to 4-bit, as
   `sdio_enable_4bit_bus` does. Linux does this before the vendor's clock change; it goes in as its own card.
3. **Only if both hold, and only with a reason:** high speed (CCCR `0x13`) or a clock above the vendor's.
   The vendor does not, so this would be past the reference and needs its own evidence first.
