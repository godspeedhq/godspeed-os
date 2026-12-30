# 212. One loss slows an upload for seconds

**Status: OPEN - found 2026-12-30 measuring the X201's WiFi (`backlog/197`).** It is `net-stack`'s, so it is every machine's and every link's.

`net speed` against a far server, 10 MiB up, a round trip of 30 to 60 ms. `net-stack` now says how a connection's sending went when it ends:

| Upload | Losses the peer told of | Timeouts | Widest congestion window |
|---|---|---|---|
| 6.8 MiB/s | 0 | 0 | 10236 KiB |
| 6.8 | 0 | 0 | 10212 |
| 3.0 | 1 | 0 | 164 |
| 2.8 | 0 | 1 | 165 |
| 2.4 | 0 | 2 | 165 |
| 1.3 | 2 | 0 | 147 |
| 1.2 | 3 | 0 | 119 |

## Done

The window grew by one segment for each acknowledgement. A receiver that takes many segments at once answers them with one, so it grew several times too
slowly. It counts the bytes now, eight segments at most for one acknowledgement (RFC 9406 4.2). Over WiFi the mean of six uploads was 2.6 MiB/s before and of the
eight after 4.1. The runs vary a good deal, so that is a direction and not a figure.

**The peer says what it holds, and every lost piece goes at once** (SACK, RFC 2018 and RFC 6675; `services/net-stack/src/resend.rs`, `docs/tcp-design.md`).
After a timeout everything goes again as the window opens, where one piece went and the timer was waited for once more. And a timer is not judged while the
driver still has frames to read. The self-test loses five segments of twenty, and then all of them, and counts the round trips; without SACK read, or with only
the first piece sent again, it fails.

A slowing down is taken back when nothing was lost: all that went again the peer had already, or nothing had to go (RFC 3708, RFC 4015).

The same 8 MiB file sent over WiFi to a far server on the X201, three with one and three with the other in turns, in two rounds:

| | Before | After |
|---|---|---|
| Mean of the first 12 | 2.6 MiB/s | 3.3 |
| Mean of the second 12 | 3.8 | 3.5 |
| Mean of all 24 | 3.2 | 3.4 |
| Worst of all | 1.0 | 1.4 |
| Timeouts in all | 11 | 2 |

So the timeouts are nearly gone, and **the mean is not shown to be better**: 0.2 is less than one round differs from the next. Just before those, the old one took 64
seconds for one upload, 127 KiB/s; that has not been seen since, with either.

## Open

- **After one real loss an upload stays slow.** One that loses nothing runs at 4.5 to 7 MiB/s, and most that lose something at 1.5 to 3.5. The window is halved and then
  grows by one segment a round trip (RFC 5681), which 8 MiB is too short to recover from. That is what the standard asks for and no longer a defect of ours.
- **CUBIC (RFC 9438) was weighed in a model and not built.** 8 MiB, a 256 KiB buffer, 400 runs of each:

  | Round trip 40 ms | Now | CUBIC |
  |---|---|---|
  | Nothing lost | 5.3 MiB/s | 5.3 |
  | One of the first three segments lost | 1.9 | 1.9 |
  | 1 in 3000 lost | 3.6 | 4.3 |
  | 1 in 1000 lost | 1.9 | 2.5 |

  It gives a fifth to a third more for a loss on the way and nothing for the worst case, the loss at the start. The two losing rows fit what was measured.
- **The first segments are lost more often than the later ones, and beyond this network.** 256 KiB sent by cable, again and again: to the far server 6 of 42 lost one to
  three segments at the start, to a PC on the same network none of 12. The far server did not say it had them already, so they were lost and not overtaken. Once or
  twice before it was seen that nothing had to be sent again; since the slowing down is taken back for that, it has not come up on the wire, only in the self-test.
- **The window opens until something is lost.** Leaving slow start when the round trip grows (RFC 9406) would lose less in the first place.
- **As a receiver `net-stack` tells no ranges**, so a sender to us still learns of one hole a round trip.
