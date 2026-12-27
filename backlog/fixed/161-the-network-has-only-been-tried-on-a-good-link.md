# 161: the VisionFive's network has only been tried on a good link

**Status: FIXED (2026-12-27).** Tested on the VisionFive, and nothing needed changing. Step C of `backlog/155`: a
stand-in for `net-stack` that loses, repeats, reorders and damages frames, run on a board.

## On the VisionFive (2026-12-27)

The stand-in was put in with `restart net-stack with`, and three files of random bytes (20 KB, 300 KB, 1.5 MB) were
downloaded to the board and uploaded back, each hashed by the PC as it arrived.

| | Good link | Bad network |
|---|---|---|
| 1.5 MB down, the whole command | 4 s | 12 s |
| 1.5 MB up, the whole command | 5 s | 64 s |
| Files that came back | 3 of 3, the same | 2 of 2, the same |

- **Nothing wrong was kept.** Every file that made the round trip had the hash it left with. The third was never
  fetched: its download was the connect that failed, below.
- `ping` and `net dns` answered through it. After a plain `restart net-stack` the next download worked.
- **One connect of 32 failed**, with no answer to its SYN in 8 s, though the PC's address had been found. The likely
  cause is the stand-in: it also flips bits in ARP frames, which carry no checksum, so a wrong address is believed. On a
  real cable the Ethernet checksum catches that. Not proven.
- **Uploading is slow on such a link.** With 7 frames of 100 lost or damaged each way the congestion window stays at a
  few segments, too few for three duplicate acknowledgements, so most losses likely wait for the timer. Not measured.
- **`[q]` quits while a file is moving:** three downloads and one upload, each back at the prompt within 70 ms.
