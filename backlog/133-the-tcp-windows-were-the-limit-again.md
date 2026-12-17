# 133. The TCP windows were the limit again, once the upload was fixed

**Status: OPEN (2026-12-17), built, T630 card owed.** Asked for by the operator after the `backlog/fixed/132` card:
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

## Evidence owed

- QEMU: the full build's gates, `osdev test net-speed`, `osdev test godspeed`.
- T630: `net speed` on the cable, and the `batch asks in a busy stretch` lines it prints during the download.
