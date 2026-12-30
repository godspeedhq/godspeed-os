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

The same 8 MiB file sent over WiFi to a far server on the X201, twelve times each, three of one and three of the other in turns:

| | Before | After |
|---|---|---|
| Mean | 2.6 MiB/s | 3.3 |
| Middle | 2.3 | 2.8 |
| Worst | 1.0 | 1.4 |
| Timeouts in all | 11 | 1 |

Just before those, the old one took 64 seconds for one of them, 127 KiB/s.

## Open

- **The first loss comes at the same place.** With either one the widest window was 148 KiB in seven of the 24 and 528 KiB in two, and mostly one single
  segment had to go again. Loss on the air does not choose its place, so something fills up or lets go of a frame there. An upload that loses nothing runs at 5 to
  6 MiB/s, and one that does at 2 to 3, so this is now the larger half.
- **The window opens until something is lost.** Leaving slow start when the round trip grows (RFC 9406) would lose less in the first place.
- **As a receiver `net-stack` tells no ranges**, so a sender to us still learns of one hole a round trip.
