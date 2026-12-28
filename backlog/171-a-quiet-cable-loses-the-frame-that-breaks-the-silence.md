# 171: a quiet cable loses the frame that breaks the silence

**Status: OPEN (2026-12-28).** Fixed in `nic-driver` and proven on the T630. The Wyse, which has the same network chip and is
where the fault the old rule guarded against was seen, is still to be run.

## What was seen

On the T630 `nic-driver` restarted the RTL8168's receiver every few seconds while the cable was quiet, over 2,700 times in an
evening. Every such line said that nothing had been collected for a second and that the chip had not said it stopped.

A restart empties the receive ring. The driver did not look in the ring first, so a frame that arrived just after a quiet
second was thrown away unread. A test build counted what each restart held:

| Frames thrown away | Restarts |
|---|---|
| 0 | 3 |
| 1 | 5 |
| 2 | 1 |

## Why it restarted at all

On 2026-10-19 the Wyse's receiver took 24 frames, one ring's worth at the time, and then nothing, without saying it had
stopped. From then on a second of silence was enough for a restart. The ring is 256 now, and in every restart logged on the
T630 the driver was near the start of it: the receiver had not stopped, and the cable was quiet.

## The fix

After a second of silence the driver asks the chip for its own counters, and asks again a second later. Only if they rose while
nothing came off the ring did frames arrive and never land, and only then is the receiver restarted. A receiver that says it
stopped is restarted as before, once every frame in the ring has been taken.

The first version compared the counters with the number of frames taken. That was wrong: the chip's missed count also rises
while a ring is full, and the receiver goes on by itself once it has descriptors again. A flood on the T630 showed it.

## Proof, on the T630

- **It still catches the fault.** A test build moved the driver 100 descriptors ahead of the chip, so that frames landed where
  it did not look. The receiver was restarted 1.9 s later, with the new reason, and the machine answered pings.
- **It leaves a working receiver alone.** No restart in 45 quiet seconds, some pings and a `net speed`.
- **`net speed` on the fix:** 9.1 MiB/s down, 4.2 MiB/s up.

Pings from another machine did not settle anything, before or after: some were lost with no restart near them, and that machine
was on WiFi.

## Left

- The Wyse: a quiet spell with no restarts, and whether its receiver ever stops without saying so now that the ring is 256.
