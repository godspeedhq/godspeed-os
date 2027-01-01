# 172: asking the time held up every download on x86

**Status: FIXED (2026-12-29).** In the kernel, measured on the Wyse.

## What was seen

The Wyse downloaded over the cable at 2.3 to 2.7 MiB/s, to this PC and to Cloudflare alike, where the T630 on the same image
managed 7 to 9. Its processor was running at 1.5 GHz. At its full 2.7 GHz the network driver's own share of the time fell to a
sixth, and the download was no faster. So something was taking a fixed time that no processor could shorten.

## Why

A test kernel timed every question the services ask it. One stood out: "what second is it" (`InspectKernel` query 17).

| | Before | After |
|---|---|---|
| Time for one answer | 321 us | 1.2 to 2.5 us |
| Asked during a download | 3,000 times a second | 11,000 to 28,000 times a second |

On x86 the kernel read the battery-backed clock chip for every answer. The chip gives one register at a time over a slow bus, every
register is read twice to be sure of it, and only one core may read at once. 3,000 answers of 321 us are a second of waiting in every
second, shared between `net-stack` and the program downloading. Both ask in every pass of a wait, because every wait has a bound.

The other boards never had this: their second comes from a counter in the processor.

## The fix

The kernel gives its last answer again for up to one scheduler quantum (10 ms), and reads the chip after that. The answer is in whole
seconds, so nothing is lost.

"Up to one quantum" is judged by two clocks, the processor's cycle counter and the scheduler's ticks, and both must agree
(`clock::second_is_fresh`). Each has stood still on some machine, and a second believed too long would stretch every bounded wait.
Where either is in doubt the chip is read, as before. `date` still reads the chip itself.

It adds no syscall and decides nothing: the same question gets the same answer, sooner.

## Evidence

The Wyse, one test kernel with and without the fix, both at full clock, `net speed`:

| | Before | After |
|---|---|---|
| Cable, to this PC | 2.0 to 2.8 MiB/s down, 2.4 to 3.1 up | 3.5 to 4.3 down, 2.9 to 3.3 up |
| Cable, to Cloudflare | 2.3 to 2.7 down, 2.1 to 3.0 up | 3.9 to 4.5 down, 5.5 to 6.1 up |
| WiFi dongle | 0.7 down, 1.6 up | 1.1 to 1.3 down, 1.2 up |

This PC downloaded from Cloudflare at 3.7 to 3.8 MiB/s in the same few minutes, so the cable is at the speed of the line. What more it
could do needs a faster machine to talk to.

The rule for giving an answer again is tested on the host (`cargo test -p kernel --lib clock`): each clock alone is enough to refuse,
and so is a counter that ran backwards.

**The real image** (2026-12-29), at the 1.5 GHz its firmware leaves it at, `net speed` to Cloudflare: the cable 4.2 MiB/s down and
8.0 up, the WiFi dongle 1.0 down and 0.8 up. The table's figures were at full clock (`backlog/fixed/174`).
