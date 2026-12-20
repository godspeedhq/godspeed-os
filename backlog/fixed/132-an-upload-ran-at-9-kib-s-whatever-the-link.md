# 132. An upload ran at 9 KiB/s whatever the link

**Status: FIXED (2026-12-17), T630-verified: upload 9 KiB/s to 1.8 MiB/s on the cable and 767 KiB/s on the USB radio.** Found by the T630 card for `backlog/fixed/119`, and taken up
on the operator's word: "yeah fix it now". It is `backlog/93` step 5 (the send path), given its own entry so it can
close on its own card.

## What was seen

`net speed` against Cloudflare on the T630, image `0573c6e8`:

| link | latency | download | upload |
|------|---------|----------|--------|
| cable, RTL8168 | 40 ms | 6.5 MiB/s | 9 KiB/s, 5217 sends refused for room |
| USB radio, RTL8188CUS | 50 ms | 629 KiB/s | 9 KiB/s, 4305 sends refused for room |

The same upload on two links with different latency and a download 10 times apart: the network did not set it.

## What was wrong

Two things in `net-stack`, each enough on its own:

1. **With data on the wire, the serve loop still waited `POLL_MS`.** A segment goes out from a poll and an
   acknowledgement is read in one. The loop polls back to back only while polls find frames (`streaming`); on the
   T630 an acknowledgement comes 40 ms after its segment, a poll finds nothing, and the loop went back to every
   `POLL_MS` (100 ms). So a segment went out at one poll and its acknowledgement was read at the next: about 2 KiB
   every 220 ms, which is 9 KiB/s. QEMU hid it: its acknowledgements come within a millisecond, every poll found
   frames, and the loop never waited (537 to 587 KiB/s there before this fix).
2. **The send arena was 2 KiB** (now `SND_SMALL`, the fallback), so even polled at once an upload could have one
   2 KiB round trip in flight: at most 50 KiB/s at the cable's 40 ms. And `poll_one` gives one frame a call, so a
   poll sent at most one segment per connection.

## The fix

- **Three paces in the serve loop**: frames arriving or data the windows let go (`Tcp::can_send_any`), no wait;
  data on the wire awaiting its acknowledgement (`Tcp::in_flight`), every tick; otherwise `POLL_MS` as before.
- **`poll_step` sends what the windows allow** after the frames it read (`push_out`): segment after segment,
  without asking the driver for frames between them.
- **Each slot is given a 64 KiB send arena** (`SND_BIG`), a region asked of the kernel once and kept for the slot's
  life, beside its 256 KiB receive arena (`Tcp::give_buffers`). Without one the slot keeps the 2 KiB arena and boot
  says so. 64 KiB is what a peer that does not scale can offer; `cwnd` decides how much of it is used.
- **Not done, and why**: polling inside each send (`COP_SEND`), as a read does, was tried first. It cut QEMU's
  upload to 409 KiB/s, and to 44 KiB/s with the client on another core than `net-stack`, because every 1 KiB
  send then waited out a driver round trip before it was answered.

## Evidence

- QEMU, 2026-12-17: the full build's gates; `osdev test net-speed` 16 of 16, upload 526 and 563 KiB/s against 537 to
  587 before (QEMU's acknowledgements come within a millisecond, so it cannot show the T630's gain; it shows nothing
  was lost, the client on either core); `osdev test godspeed` 170 of 170.

- T630, 2026-12-17, image `d8415da8` built clean, `net speed` against Cloudflare (boot: `tcp send arena 64 KiB per
  connection`):

  | link | latency | download | upload, before | upload, after |
  |------|---------|----------|----------------|---------------|
  | cable, RTL8168 | 60 ms | 6.8 MiB/s | 9 KiB/s | **1.8 MiB/s**: 10 MiB in 5.5 s, 27 sends refused for room |
  | USB radio, RTL8188CUS | 60 ms | 440 KiB/s | 9 KiB/s | **767 KiB/s**: 10 MiB in 13.3 s, 356 sends refused for room |

  No pushed frame refused by the driver, no retransmission on the upload connections. The radio's upload is now
  faster than its download; the download's limit is the radio's receive path (`backlog/93` step 6).
