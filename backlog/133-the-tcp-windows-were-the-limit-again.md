# 133. The TCP windows were the limit again, once the upload was fixed

**Status: OPEN (2026-12-17). The 1 MiB receive window and the 256 KiB send arena made the T630 worse and are both taken back (carded at `d1996a41`); the per-ask time is measured and is not the driver's. Open: whether the send ring costs the cable upload (1.3 against 1.8 MiB/s in one run), then why a same-core ask costs about 230 us.** Asked for by the operator after the `backlog/fixed/132` card:
"Are you sure that's the best speed we can get? Can we eek out more for my internet's quite quick." Steps 1 and 3 of
the plan agreed then; step 2 (the RTL8168's receive batching) is `backlog/93` step 3, next.

## What was seen

The T630 at `d8415da8`, `net speed` against Cloudflare on the cable: download 6.8 MiB/s, upload 1.8 MiB/s.

- **Upload:** 1.8 MiB/s with a 64 KiB send arena is that arena once a round trip of about 35 ms. The arena, not the
  link, was the limit.
- **Download:** 256 KiB a round trip of about 35 ms is 7.3 MiB/s, and it reached 6.8. The window was close to the
  limit. The other is asking `nic-driver` for frames: 2,754 ms of the 3.6 s, 1.9 frames an ask (`backlog/93` step 3).

## The change

- The send arena `SND_BIG` from 64 KiB to 256 KiB, and a ring: an acknowledgement moves its head (`snd_head`) rather
  than copying what is left down to the front, which at 256 KiB would be up to 256 KiB copied per acknowledgement.
- The receive arena `RCV_BIG` from 256 KiB to 1 MiB; the window scale follows it (`Conn::our_ws`).
- Memory: two connections, so 2.5 MiB of regions, inside `net-stack`'s 16 MiB limit.

## Step 2: measured before it is changed

`backlog/93` step 3 planned to have the RTL8168 hand over more frames an ask, as `dwc2` does for the Pi 2. It would
gain almost nothing here: an IPC message is at most 4 KiB (CLAUDE.md 8.5), so one ask carries at most two full
frames, and the T630's download already averaged 1.9. The Pi 2 gained because its driver gave one frame an ask.
`nic-driver` and `net-stack` were on the same core (core 1), so placement is not it either.

What is left is the cost of each ask, about 300 us, against a same-core round trip of about 50 us (BP1). Where the
rest goes is not known, so it is measured first: `nic-driver`'s `AskClock` splits each batch ask into the time
inside the driver (the ring walk, the copy out of DMA memory, the reply) and the time between asks (net-stack and
the messaging), over windows of 4,096 busy asks, and says what its own counter reads cost. The T630 card reads it.

## Evidence (QEMU)

- The full build with every gate; `osdev test net-speed` 16 passed (the server saw all 25 MiB down and 10 MiB up on
  every run; `net-stack`'s self-test 83 checks, the send ring's wrap among them); `osdev test godspeed` 170 passed.
- The instrument prints in QEMU's e1000: 4,096-ask windows at 1.0 to 2.0 frames an ask, a counter read 6 us.
- One `godspeed` check was found racing, not broken: the hello-driver package prints from its own task, and its line
  came after the install's prompt in two runs of four, one with this change and one without it, while the
  instrument showed `net-stack` never busy. The check now waits up to 20 s for the line before the next command.

## The T630 card, 2026-12-17, image `da56d328`

| link | download | upload | before (`d8415da8`) |
|------|----------|--------|---------------------|
| cable | **2.7 MiB/s**, 2,699 segments sent again, 11 gaps waiting 6.3 s | 1.5 MiB/s | 6.8 down, 1.8 up |
| USB radio, two runs | 371 and 515 KiB/s | 529 and 642 KiB/s | 440 down, 767 up |

- **The 1 MiB receive window is what made the cable download worse.** The RTL8168's ring is 256 frames, about
  370 KiB of segments; a 1 MiB window let Cloudflare send more than that at once, the chip stopped its receiver
  ten times in the one download (`RTL8168 receiver restarted`, ISR 0x00d5), and 5,014 segments arrived ahead of a
  gap. `RCV_BIG` is back to 256 KiB, with why beside it. The radio's window is `RCV_RADIO`, 32 KiB, unchanged,
  so its figures moving both ways is the radio, not this.
- **The 256 KiB send ring lowered the upload in all three runs** (cable 1.5 against 1.8 MiB/s, the radio 529 and
  642 against 767 KiB/s), so `SND_BIG` is back to 64 KiB; the ring stays, at that size. Whether the larger one
  overran something further along, as the receive window overran the ring, is not shown: the card does not count
  an upload's resends. What limits the upload is not yet measured.
- **Where an ask's time goes (`AskClock`):** on the cable, 20 to 35 us an ask inside `nic-driver` (ring, copy,
  reply) and 320 to 670 us between asks. `net-stack` counted 3,506 ms in 13,597 asks of `nic-driver`, 258 us an
  ask, so about 230 us of each is the messaging and scheduling around the ask, not the driver's work, against
  about 50 us for a same-core round trip in BP1. A counter read measured under 1 us. That 230 us is the
  download's next question: it is what limits how fast frames come off the ring, and so how large a window can be.

## The T630 card, 2026-12-17, image `d1996a41` (both taken back)

| link | download | upload | before (`d8415da8`) |
|------|----------|--------|---------------------|
| cable | 6.4 MiB/s | **1.3 MiB/s** | 6.8 down, 1.8 up |
| USB radio | 439 KiB/s (stopped at the 25 s cap) | 770 KiB/s | 440 down, 767 up |

- `selfcheck` on the radio: ran 674, failed 0, skipped 1 (the QEMU-only `selfcheck-driver` device).
- **The download is back.** No overrun during it: every `RTL8168 receiver restarted` line in this log says
  "nothing was collected for 1 s and the chip did not say it stopped", four at boot before any traffic and the
  rest once a second after the cable test, when the cable carried nothing; none has the overrun ISR 0x00d5 of
  the `da56d328` card.
- **The radio is where it was** on both counts.
- **The cable upload is not.** 1.3 MiB/s against 1.8 at `d8415da8`, with the send arena the same 64 KiB. The
  code between the two is the send ring (`snd_push`, `snd_drop`, `snd_copy` in place of a `copy_within`) and the
  `AskClock` instrument in `nic-driver`. One run cannot tell that from the Internet's own variation; the upload
  ramped from 45 KiB/s and reached 1.3 MiB/s only at its end. Owed: two more cable runs, and if they stay low, an
  A/B of the ring.
- `AskClock` on the cable download: 34 and 39 us an ask inside the driver, 229 and 603 us between asks, 1.7 and
  1.9 frames an ask, as on the `da56d328` card.

## Evidence owed

- QEMU: the full build's gates, `osdev test net-speed`, `osdev test godspeed`.
- T630: `net speed` on the cable, and the `batch asks in a busy stretch` lines it prints during the download.
