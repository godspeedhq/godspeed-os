# 136. The Pi 4's radio is held by its 32 KiB window, and behind that by a one-line bus

**Status: CLOSED 2026-12-21.** Every step carded on the Pi 4 the same day. The radio: the receive queue (step 1a),
the 64 KiB window (1b, 1.2 and 1.3 MiB/s), the 4-bit bus (2, 1.5 to 1.8 MiB/s down, 759 to 790 KiB/s up). The cable
(step 3): GENET's copy in 8-byte reads (2.9 -> 5.2 to 5.9 MiB/s down), four connections (a run straight after a quit
connects), and two full frames an ask (5.7 and 6.9 MiB/s down, the second at the T630's 6.8). Closed on the
operator's word ("Ok keep going", to finishing the cable batching and then closing 136 with the rest recorded).
Left open, recorded below where each was seen and taken up in `backlog/fixed/139`: the radio's 0-byte event frames, a link change
mid-download not followed, `godspeed-pm`'s panic when quit (once in three quits), and net-stack not told when a
connection's holder dies. Taken up on the operator's word ("start on 136"). First opened on: "do you think the pi2
and pi4 need network bandwidth update like we're doing for the visionfive?" - yes.

## What was seen

The Pi 4 at `0ba68d1e` (2026-12-17), `net speed` against Cloudflare, two runs each:

| link | download | upload |
|---|---|---|
| CYW43455 radio | 996, 976 KiB/s | 639, 678 KiB/s |
| cable (GENET) | 3.1, 3.1 MiB/s | 1.5, 1.7 MiB/s |

## Measured: the window is the limit (the VisionFive, 2026-12-20)

`ab3b1c4a` made net-stack say, for each connection it releases, its smoothed round trip, how many data segments
came while the window offered was under two segments, and the most data left unread. Carded on the VisionFive's
AIC8800 at `12d1b35a` (the v0.33.0 candidate), cable out, `net speed` twice:

| run | download | round trip | segments with under two segments of window | most unread |
|---|---|---|---|---|
| 1 | 844 KiB/s | 34 ms | 3 | 31 KiB |
| 2 | 906 KiB/s | 35 ms | 3 | 31 KiB |

32 KiB a 34 ms round trip is about 940 KiB/s, and the downloads reached 90 to 96% of it. The window was nearly
shut for 3 segments of about 15,000, so the client's reads are not the limit: the window's size is. The same run
lost little (in run 1, 5 segments resent and 122 ahead of a gap, against 38 and 201 on 2026-12-17) and the
driver turned away no frame. Uploads were 480 and 482 KiB/s, a separate question (the send side).

So step 1 below holds for the AIC8800 as for the CYW43455, with the same precondition: the radio's receive queue
(`lib/wifi/src/rxq.rs`, 32 slots on the serve loop's stack) and the chip read must take a larger window's
bursts first, or a larger window turns frames away.

## Where the limits are, in order

1. **The window.** Over a radio `net-stack` offers at most `RCV_RADIO`, 32 KiB (`services/net-stack/src/tcp.rs`),
   half of the 64 KiB region each radio driver reads the chip into, so a burst the window allows always fits one
   read. 32 KiB a round trip of about 30 ms is about 1 MiB/s: what the download measured. Lifting it needs the
   read region larger, or read more often, first; a window larger than what is taken off the chip in time is
   what made the T630 worse in `backlog/133`.
2. **The bus.** The Pi 4's SDIO host runs one data line at 25 MHz (`OPERATING_HZ`, `services/wifi-driver/src/main.rs`),
   about 3 MB/s raw; `services/wifi-driver/src/host.rs` says the 4-bit bus and the 50 MHz mode "were left out when
   only commands rode the bus, and have not been needed since". Linux runs this chip on four lines. This becomes
   the limit once the window is lifted, not before.
3. **The cable, unexplained.** 3.1 MiB/s, where the T630 reached 6.8 MiB/s on the same link and target
   (`tcp.rs`, `RCV_BIG`). Not measured where the time goes; measure before changing anything.

## The plan, one change per card

1. The radio's read region and window, with the 64 KiB region's reason kept (a burst the window allows fits one
   read). Two cards, so each says one thing:
   - **1a, the receive queue (built 2026-12-21).** `lib/wifi/src/rxq.rs`: `RX_SLOTS` 32 -> 64, one whole superframe
     (`MAX_SUBS`), and the queue's frames in a region its caller asks for once (`RxQueue::alloc`), not on the serve
     loop's stack, which no longer carries about 51 KiB of it. The Realtek's per-link queue keeps a fixed array of 8.
     QEMU: the Pi 4 image boots to `gsh>`, no panic, and `wifi-driver`'s serve loop answers `wifi status` (QEMU
     has no radio); the queue's ring is host-tested against a stand-in region. `wifi-usb` cannot start in QEMU (no
     dongle is emulated), so its side runs first on the T630.

     **Carded on the Pi 4 at `f2268380` (2026-12-21)**, cable out, `net speed` twice: the same speed, and no frame
     turned away, as expected of a change that only makes room:

     | run | download | upload | round trip | segments with under two segments of window | most unread |
     |---|---|---|---|---|---|
     | 1 | 846 KiB/s | 583 KiB/s | 41 ms | 5 | 31 KiB |
     | 2 | 932 KiB/s | 600 KiB/s | 29 ms | 5 | 31 KiB |

     No "turned away" line, no fault, and in each download 4 segments of about 15,000 arrived ahead of a gap and 4
     came twice. The window is
     still what holds it: 32 KiB a 30 to 40 ms round trip is 800 KiB/s to 1.1 MiB/s, where both runs sit.
     The operator then ran `chaos max-carnage` for 13 minutes on the same boot: `wifi-driver` was killed and
     restarted 92 times, asking for its queue's region each time, and was never refused; no panic, nothing left down.
   - **1b, the window (built 2026-12-21).** `RCV_RADIO` 32 -> 64 KiB, so a radio connection's SYN now asks a
     window scale of 1 (64 KiB is one past what the unscaled field holds); a peer that does not scale is told
     65,535 bytes. A superframe stays within the 64 KiB read either way: its length is the hardware header's 16
     bits, whatever the window, so a larger window means more reads, not a larger one. **Card:** the Pi 4, radio,
     `net speed` twice; expected a faster download if the window is still the limit, and no "turned away" line.
     Then the VisionFive (the AIC8800 reports at most 127 blocks waiting, so a deeper queue there is the thing to
     watch).

     **Carded on the Pi 4 at `6aa432ca` (2026-12-21)**, cable out, `net speed` twice, each connection saying "at
     most a 64 KiB window":

     | run | download | upload | round trip | segments with under two segments of window | most unread |
     |---|---|---|---|---|---|
     | 1 | 1.2 MiB/s (25.0 MiB in 19.9 s) | 577 KiB/s | 39 ms | 0 | 54 KiB |
     | 2 | 1.3 MiB/s (25.0 MiB in 18.4 s) | 604 KiB/s | 28 ms | 0 | 5 KiB |

     About 40% up on step 1a's 846 and 932 KiB/s, and the whole 25 MiB now arrives inside the 25 s cap. No
     segment came ahead of a gap or twice, no frame was turned away, no fault. The window is no longer the limit:
     it was never near shut, and 64 KiB a 28 to 39 ms round trip allows 1.6 to 2.2 MiB/s. Where the time goes now:
     of 19.9 s, `net speed` spent 18.1 s waiting on `nic-driver`, and the radio's pulls took about 850 us each
     (`wifi-driver: pulls this minute`), most of them bringing one frame. That is the bus, step 2. Uploads are
     unchanged (577 and 604 KiB/s), as a receive window would leave them.
2. **The 4-bit bus (built 2026-12-21).** As Linux's `sdio_enable_4bit_bus` does it: the card first (CCCR Bus
   Interface Control bits 1:0 = `0b10`, read back), then the Arasan host (`CONTROL0` bit 1, read back), straight
   after the operating clock and before anything moves data, and again after a power cycle; a host reset returns
   the host to 1-bit, so a warm restart sets both ends again. A card or host that will not is said and the bus
   stays 1-bit. `lib/wifi`'s `sdio::enable_4bit_bus` is the VisionFive attempt's (`509b2012`), restored; that
   host keeps refusing (`backlog/fixed/135` step 2), and its bring-up path never asks. QEMU: both boards build, the Pi 4
   image boots to `gsh>` with no panic; QEMU has no radio, so the new step is first run on the card.

   **Card:** the Pi 4, cable out, `net speed` twice. Expected: `4-bit bus - card bus iface 0x.. -> 0x.2, host
   follows` and `host data bus 4-bit`, the firmware upload faster than before, the radio joined, and the download
   above step 1b's 1.2 and 1.3 MiB/s if the bus is the limit (each pull was about 850 us, mostly wire time at
   one line and 25 MHz). **Watch the upload:** on the VisionFive the same change cut it to a quarter,
   unexplained; step 1b's 577 and 604 KiB/s are the figures to hold.

   **Carded on the Pi 4 at `37103340` (2026-12-21)**, cable out, `net speed` twice. Both ends took it:
   `host data bus 4-bit - CONTROL0 0x00000000 -> 0x00000002`, then `4-bit bus - card bus iface 0x40 -> 0x42,
   host follows`; the firmware went up (stage 11 to stage 12 in 1.27 s), the radio joined, no fault.

   | run | download | upload | round trip | segments with under two segments of window | most unread |
   |---|---|---|---|---|---|
   | step 1b, 1-bit | 1.2, 1.3 MiB/s | 577, 604 KiB/s | 39, 28 ms | 0, 0 | 54, 5 KiB |
   | 1 | 1.5 MiB/s (25.0 MiB in 16.0 s) | 759 KiB/s | 42 ms | 0 | 59 KiB |
   | 2 | 1.8 MiB/s (25.0 MiB in 13.6 s) | 790 KiB/s | 22 ms | 0 | 5 KiB |

   A pull that brought a frame took 433 and 375 us (`wifi-driver: pulls this minute`), against about 850 us on
   one line. **The upload ROSE** (about 30%), where on the VisionFive the same change cut it to a quarter, so that
   loss is not a property of a 4-bit bus as such. No segment came ahead of a gap or
   twice, and no frame was turned away.

   **Seen during run 2's upload, and not explained:** twice, `a frame on the event channel is 0 bytes, which
   cannot hold its 4-byte BDC header`, 87 ms apart, between them one `no transmit credit (seq 49, firmware max
   49)` and one frame `nic-driver` could not send. Whether the 0-byte event frames happened on one line too is
   not known: the earlier cards' logs were not kept. Recorded, not reasoned away; the next radio card says
   whether they recur. Running out of credit is the firmware's flow control; the upload finished at full
   size either way.
3. **The cable: where its time goes (measured 2026-12-21).** The Pi 4 at `37103340`, the cable in (GENET, 1000
   Mbit negotiated), `net speed` twice, no change made for it:

   | run | download | upload | round trip | window nearly shut | most unread |
   |---|---|---|---|---|---|
   | 1 | 2.9 MiB/s (25.0 MiB in 8.4 s) | 1.4 MiB/s | 39 ms | 0 segments | 198 KiB of 256 |
   | 2 | 2.9 MiB/s (25.0 MiB in 8.4 s) | 1.6 MiB/s | 26 ms | 0 segments | 3 KiB |

   - **Not the window:** never near shut, no gap, nothing twice.
   - **Not lost frames:** every counter line read `overflow 0x0 rx_discards 0x0`.
   - **The driver, per frame.** Of 8.4 s, `net speed` spent 7.7 and 7.9 s waiting on `nic-driver`, over about
     18,000 asks that brought 0.9 frames each: about 430 us a frame. The ring was not the limit; it held 20 to 73
     frames waiting each time the counters were read (`rx_prod - rx_cons`), so frames arrived faster than they
     were taken.
   - **One frame an ask, by construction.** A batch reply is `BATCH_MSG_MAX`, 3,072 bytes, and the batch stops
     when a further full frame (`FRAME_MAX`, 1,600) might not fit, so after one 1,514-byte frame it always stops.
   - **The copy, suspected and not yet measured.** `receive` copies each frame out of the arena one byte at a
     time, and the arena is mapped Device-nGnRnE, so a full frame is about 1,500 uncached reads.

   So the time is in `nic-driver`, per frame, and two candidates share it: the byte copy, and an IPC round trip
   for every frame. **Next card, an instrument only:** `receive` times itself and its copy, and says both with
   the counters every 8,192 frames (`genet receive time`). Whichever dominates is the change after it.

   **The instrument, carded at `c094a6f9` (2026-12-21)**, cable in, `net speed` twice (2.9 MiB/s down both times,
   1.4 and 1.6 up, as before):

   | window | frames | bytes each | in `receive` | of it copying |
   |---|---|---|---|---|
   | download 1 | 8,192 | 1,507 | 239 us | 238 us |
   | download 1 | 8,192 | 1,512 | 240 us | 239 us |
   | download 2 | 8,192 | 1,494 | 237 us | 236 us |
   | download 2 | 8,192 | 1,513 | 240 us | 239 us |
   | uploads (acks) | 8,192 | 347, 360 | 57, 59 us | 56, 58 us |

   The copy is nearly all of `receive`, and about 158 ns a byte: one uncached read each. Of the 430 us a frame
   cost the download, it is 238; the rest, about 190 us, is the ask and its reply.

   **Built: the copy in aligned 8-byte reads** (`genet.rs` `receive`), 189 reads for a full frame instead of
   1,514, the instrument kept. **Card:** cable in, `net speed` twice; expected the copy near 30 us a frame if a
   wide read costs what a narrow one does, and the download up from 2.9 MiB/s by as much as the copy gave back.
   What is left after it is the one frame an ask.

   **Carded at `551db2d2` (2026-12-21)**, cable in, `net speed` three times (and once over the radio between):

   | run | download | upload | copy a full frame | in `receive` |
   |---|---|---|---|---|
   | before (`c094a6f9`) | 2.9, 2.9 MiB/s | 1.4, 1.6 MiB/s | 238 us | 239 us |
   | 1 | 5.2 MiB/s (25.0 MiB in 4.7 s) | 1.5 MiB/s | 32 us | 33 us |
   | 2 | 5.8 MiB/s (25.0 MiB in 4.2 s) | **failed**, see below | 33 us | 34 us |
   | 3 | 5.3 MiB/s (25.0 MiB in 4.6 s) | 1.4 MiB/s | 32 us | 33 us |

   The copy is 7.4 times cheaper, the 8-byte reads costing about what the 1-byte ones did (170 ns a read), and the
   download is 1.8 to 2 times faster, now near the T630's 6.8 MiB/s. No frame lost (`overflow 0x0 rx_discards
   0x0`), no gap, nothing twice, no fault. A frame now costs `nic-driver` about 190 us (3.6 s over 18,900 asks),
   nearly all of it the ask and its reply, one frame each: that is what is left on the cable.

   **Run 2's upload failed, and that is new:** `connect to 172.66.0.218:80 failed - the connection table is full
   (reached 'closed')`, 0.3 s after its download ended; the download's connection was released 2.4 s later. The
   table is `MAX_CONNS = 2` (`tcp.rs`). Once in three; not seen before, when downloads took 8.4 s. Not explained
   yet, and not caused by the copy as such: a faster download shortens the gap between its end and the upload's
   connect. Recorded for the next step rather than reasoned away.

   **Found the same day: not the faster download, an abandoned connection.** The log's own order:
   1. 15:54:02, a `net speed` over the radio started its download.
   2. 15:54:14, the cable came up mid-download (`genet link came up after bring-up`); the download stalled.
   3. 15:54:26, that run was quit (`pipe: aborted`). Quitting ends `godspeed-pm`, so its connection was never
      closed.
   4. 15:54:31, the next `net speed`'s download took the table's second slot, and finished.
   5. 15:54:36, its upload found both slots held and neither closing, so it was refused at once (no `connect
      waited` line: `any_closing` was false).
   6. 15:54:39, the abandoned connection was released, 13 s after its program ended.

   net-stack is not told when the program holding a connection dies. It lets a slot go when the connection is
   closing (a connect waits up to 4 s for one) or when its client has not touched it for `RECLAIM_IDLE_MS`, 15
   s, and neither held: the abandoned connection was open, and its program had read from it until it was killed
   10.5 s before. So quitting any download and starting another at once can hit this: `net speed` run again,
   or a `godspeed` fetch quit and retried.

   **Built: `MAX_CONNS` 2 -> 4** (`tcp.rs`), the operator's choice of three. Each slot is 320 KiB of regions
   (about 1.3 MiB of net-stack's 16 MiB limit for four) and about 10 KiB on the stack in each table. Four
   overflowed the 256 KiB stack on 2026-10-18, and as first built here it would have again, which the board
   build's frame list showed: the self-test (120 KiB, after its sections were made to share one table through
   `Tcp::reset`, 40 KiB) ran on top of the live table's frame (116 KiB, 72 with two), 276 KiB in all. The
   stack check measures single frames, so it passed. Fixed by running them one after the other: `service_main`
   runs the self-test, then calls `serve_forever`, so the deepest is about 160 KiB. QEMU: the Pi 4 image's
   self-test PASS (77 checks) with all four connections given their large arenas, and `osdev test net-speed`
   on x86, 16 passed, three downloads and three uploads in full. An abandoned connection
   still holds its slot for up to 15 s, but a whole run fits beside it. `MAX_LISTEN` stays 2. **Card:** the
   Pi 4, cable in: start `net speed`, quit it with `q` during the download, run `net speed` again at once, and
   twice more; expected every upload to connect, and the abandoned connection released within 15 s.

   **Carded at `707df9b4` (2026-12-21), the Pi 4.** The first boot's cable never settled (`PHY has not settled
   on a speed`, `rx_pkt 0x0`, no DHCP offer); `nic-driver` is unchanged since the card before, and the hardware's
   own receive count was 0, so a cable or switch-port matter, not this change. On the next try it came up after
   bring-up, after two runs over the radio. Self-test PASS (77 checks), all four connections with their large
   arenas, no fault, no panic.

   | run | link | download | upload |
   |---|---|---|---|
   | 1 | radio | 1.7 MiB/s | 764 KiB/s |
   | 2 | radio | quit with `q` at 17% of the download | - |
   | 3, at once | radio | 1.8 MiB/s | 774 KiB/s |
   | 4 | cable | 5.1 MiB/s | 1.4 MiB/s |
   | 5 | cable | 5.5 MiB/s | 1.6 MiB/s |
   | 6 | cable | quit with `q` at 14% of the download | - |
   | 7, at once | cable | 5.9 MiB/s | 1.5 MiB/s |

   Both runs straight after a quit connected and finished, which is what failed at `b16fdda3`. No `table is
   full`, no wait for a slot. 12 connections opened, 10 reaped: the two abandoned ones were still held when the
   log ended, as designed, since a slot is reclaimed only when the table is full and the connection unused for
   15 s. With four, a run (two at once: the upload connects before the download is reaped) fits beside two
   abandoned ones, and a third is reclaimed when needed. The cause stays open (below). `godspeed-pm` did not
   panic at either quit this time, so that line (below) was seen once in three quits.

   **Built: two full frames an ask (2026-12-21).** After the copy, a full frame cost the download about 223 us:
   33 in `receive`, about 190 the ask and its reply, one frame each (`18,848 asks brought 0.9 frames each`). The
   reply was capped at 3072 bytes and a frame is taken only while `FRAME_MAX` (1600) more fits, so after one
   1514-byte frame there was never room for a second. GENET's `BATCH_MSG_MAX` is now a whole message (4096):
   two full frames fit, a third never can, and up to eight small ones (acknowledgements) as before. Each frame
   is received straight into the reply behind its length, not through a frame buffer and a second copy. The
   radio's frames come through the same reply, so the radio gets two an ask too. The other backends keep 3072,
   so `BATCH_MSG_MAX` is no longer declared twice alike and its Commandment III debt entry is deleted (the gate
   asks for that). Host-tested against net-stack's own walk: seven full frames come as 2, 2, 2, 1, every byte
   through; ten small ones as eight; mixed sizes up to 1600 whole; an empty ring as `[0]`. QEMU: the Pi 4 image
   boots, `nic-driver` serving, no fault (its GENET receives nothing). **Card:** the Pi 4, cable in, `net speed`
   twice; expected `asks of nic-driver brought` near 1.8 frames each, and the download above 5.9 MiB/s, unless
   the connection itself is the limit (the T630's 6.8 MiB/s suggests it may be near).

   **Carded at `8a95f386` (2026-12-21), the Pi 4, cable in.** No fault, no panic.

   | run | download | upload | asks of nic-driver | frames an ask |
   |---|---|---|---|---|
   | 1 | 5.7 MiB/s (25 MiB in 4.3 s) | 1.4 MiB/s | 10,029 | 1.7 |
   | 2 | 6.9 MiB/s (25 MiB in 3.6 s) | 1.5 MiB/s | 10,334 | 1.7 |

   The asks for a 25 MiB download fell from 18,848 to about 10,000: the change does what it was built to. 1.7,
   not 1.8, because the small frames of the download's own traffic share the asks. The second run reached the
   T630's 6.8 MiB/s over the same connection, so the connection is now near the limit; the first, at 5.7, is
   below the last card's best (5.9), so runs still vary by about a fifth and two runs do not settle a gain
   smaller than that. The copy stayed at 32 to 33 us a full frame, as expected (unchanged).

   **The other two ways, not taken, recorded:**
   - **A shorter idle limit when the table is full** (say 5 s). Risks taking the slot of a live client slow
     between two requests, which is why 15 s was chosen.
   - **Tell net-stack when a connection's holder dies.** The cause itself: either the kernel says a delegated
     resource's last capability is gone, or the supervisor tells net-stack a client died. New mechanism
     touching authority (CLAUDE.md 7.10, 4.4), so design work, not a constant.

   **Two more seen in the same log, not fixed:**
   - **A link that changes mid-connection is not followed.** The cable came up at 15:54:14 and the radio's
     download stalled; net-stack re-configured for the cable (`the link's address changed ...`) only at
     15:54:29, when `net` asked. The stalled connection was not moved.
   - **`godspeed-pm` panicked as it ended**: `recv_timeout failed: EndpointDead - endpoint is gone; dying so the
     supervisor restarts us` (`sdk/rust/src/service_context.rs`), at the quit. A program quit by the operator
     should end without a panic line.

   **The radio run between** (still the 4-bit bus): 1.6 MiB/s down, 753 KiB/s up, and the two 0-byte event-channel
   frames again (step 2), both during it. They recur on four lines.
