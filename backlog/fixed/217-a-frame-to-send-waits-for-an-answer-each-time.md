# 217. A frame to send waits for an answer each time

**Status: FIXED 2026-12-30, measured on the X201 and the T630. Pi 2, Pi 4 and VisionFive cards owed.** Found when the switch the machines share was changed for a gigabit one.

`net speed` to a computer on the same switch, three runs of each, MiB/s:

| | 100 Mbit/s, down | up | 1000 Mbit/s, down | up |
|---|---|---|---|---|
| X201, its card driven by a package | 8.9 to 11.2 | 8.3 to 9.6 | 14.8, 17.7, 23.4 | 6.0, 11.7, 15.6 |
| T630, RTL8168 | 9.6 to 11.2 | 2.5 to 9.3 | 11.9, 13.7, 14.8 | 3.1, 7.8, 8.4 |

The link is no longer what holds them back. Of an upload's 1.1 s on the T630, 1016 ms went on `nic-driver`: 7692 frames, one question and one answer each,
132 us apiece. On the X201 it was 71 us, through two drivers. A message is 4 KiB and holds two whole frames, so putting several in one would only halve that.

## Done

- **A frame is handed over without waiting.** `net-stack` queues up to eight (`PUSH_RUN`) and waits for the last. Nobody read the answers, and TCP finds a lost
  frame whoever lost it. The message is `gs::driver::net::SEND` and the frame, without a reply capability; a card's package says in INFO that it takes one
  (`UNANSWERED`), and one that does not is asked frame by frame as before.
- **An acknowledgement is handed over the same way** while a download runs.
- **The RTL8168's send waits for the frame before it,** not for its own to leave the wire.
- **Frames were copied out of the RTL8168's and the e1000's memory a byte at a time.** An ask took 50 us inside the driver. Eight bytes at a time now, as the
  VisionFive's does.
- The Pi 4's send never looked whether its ring of eight was full. It waits up to 5 ms for a place now.

- **`nic-driver` gives its core up after each batch it hands over** (`give_way`). Without the wait for an answer it was never idle, and a program on its core ran
  only at the 10 ms tick: on the X201 with everything on core 1, 83 to 124 Mbit/s down and 9 to 11 up. With it, 103 to 117 and 160 to 172.

No kernel change.

## After

One run with the program on each of the four cores, started from the network with the built image, Mbit/s (the table above, in the same unit, beside it):

| | before, down | up | after, down | up |
|---|---|---|---|---|
| X201 | 124 to 196 | 50 to 131 | 234 to 266 | 172 to 189 |
| T630 | 100 to 124 | 26 to 70 | 128 to 163 | 91 to 119 |

No send timed out, and `net-stack` counted at most one loss in each upload it logged.

## Left

- Over a radio every frame is still asked for: `nic-driver` waits for a radio's answer on the endpoint `net-stack` sends to, and would take a frame for it.
- With `nic-driver` moved by hand to a core of its own, a program on that core is still held back: `backlog/220`.
