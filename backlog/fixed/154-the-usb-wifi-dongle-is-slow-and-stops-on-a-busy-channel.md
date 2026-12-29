# 154: the USB WiFi dongle is slow, and all but stops on a busy channel

**Status: FIXED (2026-12-27): proven on the VisionFive and the Pi 2 (2026-12-28, 760 KiB/s down: `backlog/fixed/137`). The Pi 4 at `89b5277f` (2026-12-28): 1.0 and 1.2 MiB/s down, 1.2 and 1.3 up. The T630 (2026-12-28), to Cloudflare, twice: 983 KiB/s and 1.0 MiB/s down, 425 and 427 KiB/s up.**

The dongle is an RTL8188CUS: 2.4 GHz, one antenna.

## What was wrong

| Fault | What it did | The fix |
|---|---|---|
| `xhci` armed one receive transfer at a time | the chip waited for each frame to be collected | eight buffers, all armed |
| the link queue held 8 frames | 450 to 750 frames in 21,000 lost after the chip had acknowledged them | 64 |
| the chip was powered down with its radio running | about 1 restart in 4 after a busy run never joined | the radio is quieted first, as Linux does |
| **the receiver's gain was set once and never changed** | on a noisy channel, a download fell from about 1.5 MiB/s to 10 KiB/s and stayed there | the gain follows the noise |

## The last one

Restarting the driver, an earlier driver file that had been fast, a board reboot and a replug all left it slow, so it was
neither new code nor a stuck chip. The access point was sending at 1 and 2 Mb/s, where it had used 39 to 65.

The chip counts how often its receiver starts on something that is not a frame:

| Gain | False starts in 200 ms |
|---|---|
| 0x1e (what the driver set) | 794 to 882 |
| 0x24 | 466 to 594 |
| 0x2a | 21 to 77 |
| 0x32 | 0 |

One build, switching between two gains and nothing else, one download each: 10 KiB/s at 0x1e, 1.2 MiB/s at 0x32, 13 KiB/s
at 0x1e, 1.3 MiB/s at 0x32.

With the gain following the noise by itself, on the same channel: 1.0 MiB/s down and 1.1 MiB/s up over a full
`net speed`, then 1.1 MiB/s after a sweep, and 1.1 and 1.0 MiB/s after the driver was restarted. What made the noise was
not measured.

## The access point drops the dongle, seen

2026-12-27, 12:51, on the VisionFive, not staged: as `net use wifi` moved the link to a dongle that had carried nothing for
13 minutes, the access point sent a deauthentication (reason 2). `wifi-usb` said so and had joined again 1.1 s later.
What `net` said in the meantime is `backlog/fixed/156`.

## After a storm

One image with all of it built in, on the VisionFive, 2026-12-27: `chaos max-carnage all-services 100` (seed 438766547505)
killed 767 times with no kernel panic. The same 15 services were running after it, and the dongle joined again by itself.
`net speed` over the dongle: 1.3 MiB/s down and 1.4 up before, 1.5 and 1.3 after. A run left to finish lost none of about
23,000 frames in the link queue; frames are lost there only while the cable carries the traffic and nobody takes them.

## What is left

- **A quiet channel has not been measured with the final code.**
- **12 to 16 % of the access point's frames are still sent twice.** None of the fixes moved that.
