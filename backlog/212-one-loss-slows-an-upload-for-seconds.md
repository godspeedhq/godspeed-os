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

## Open

- **One missing piece a round trip.** After a loss, the sender learns of the next hole only when the one before is filled. The peer could say what it
  has (SACK, RFC 2018 and RFC 6675); `net-stack` neither offers that nor reads it. Several pieces lost together cost as many round trips.
- **The window opens until something is lost.** Leaving slow start when the round trip grows (RFC 9406) would lose less in the first place.
- **A timeout that was none.** Seen twice: nothing acknowledged for 200 ms, and the acknowledgement in the very poll in which the timer was found to have
  run out. What has come should be read before the timer is judged.
