# 139. What 136 left open on the Pi 4's network: a panic at quit, a link change, empty event frames, a dead holder

**Status: CLOSED (2026-12-22).** Items 1 to 3 fixed and carded; item 4 moved to `backlog/fixed/142`, the
operator's choice of the kernel. Opened 2026-12-21. Opened on the operator's word, when `backlog/fixed/136` closed with these four
recorded in it: "Do the 4 as a new backlog (you can link it to 136) and lets close it entirely." Each was seen on
the Pi 4 cards of 2026-12-21; the evidence below is quoted from `backlog/fixed/136`, where each was first written
down. One change per card, in this order. Item 1 fixed and carded 2026-12-21 (`05e70e9d`). Item 2 fixed and carded both ways 2026-12-22 (`3ce36e45`, `816c1632`). Item 3 fixed and carded 2026-12-22 (`a79dd017`). Item 4 is the operator's to choose.

## 1. `godspeed-pm` panics when the operator quits it

**Seen:** once in three quits (`backlog/fixed/136`, the run-2 upload failure at `b16fdda3`): at the quit of a
download, `recv_timeout failed: EndpointDead - endpoint is gone; dying so the supervisor restarts us`, from
`sdk/rust/src/service_context.rs` (`recv_timeout`). Not seen at the two quits of the four-connection card.

**Done when:** a program quit by the operator ends without a panic line, and a service whose endpoint
really is gone still dies loudly.

**Cause (2026-12-21), from the lines of that log:** `pipe: aborted` at 15:54:26.305 (the shell's quit, which
kills the program), the panic at .320, and `kill_task: slot=15 'godspeed-pm' freed 205 frames` at .345. So the
panic came while the kill was under way: the program ran on after it was marked Dead. `kill_task_by_slot` sends
the task's core a wake straight after the Dead claim so the task stops at once (backlog/90 D14), but on AArch64
that wake (`SGI_WAKE`) was acknowledged and nothing else (`kernel/src/arch/aarch64/exceptions.rs`). That breaks
`wfi` on an idle core and leaves a core running the task in user mode where it was, until its next tick, up to a
quantum: time enough to find its own endpoint killed and panic. On x86 the same wake enters the scheduler.

**Built: `05e70e9d`.** When the wake interrupts user mode (vector 9) and the interrupted task is Dead, the
handler enters the scheduler as the timer tick does from the same place, marked not a tick (backlog/90 D12).
Any other wake still only breaks `wfi`; the neutral kernel is untouched. The SDK's panic stays: a service
whose own endpoint is really gone still dies loudly. **QEMU (Pi 4 image, with a temporary line, not
committed, printing each time the new path fired):** `chaos kill-storm` of `events` 40/40, `net-stack`
30/30, `time` 30/30, `fs` 30/30 and `supervisor` 20/20, every round recovered, no panic, no fault; the new
path fired 72 times, each a killed task taken off a core that was running it. **Card:** the Pi 4, cable in:
`net speed`, quit with `q` during the download, five times; expected no `PANIC in service` line at any quit,
each run after a quit connecting.

**Carded at `05e70e9d` (2026-12-21), the Pi 4, cable in. FIXED.** Five `net speed` runs quit with `q` during the
download, then one run to the end (5.4 MiB/s down, 1.5 MiB/s up). No `PANIC in service` line at any quit, where
one quit in three showed it before. At each quit `kill_task ... 'godspeed-pm' freed 205 frames` followed
`pipe: aborted` within 0 to 19 ms. Every run after a quit connected. No fault, no panic. The boot's
`block-driver died, restarting - killed by supervisor` is not this change: it is on the Pi 4 cards before it too
(2026-12-20 23:52, 2026-12-21 12:20, 13:13, 14:14, 16:54).

**Recorded, not changed here:** the 32-bit ARM port's doorbell has the same shape (`arch/arm/irq.rs`, "a
core that is running a task picks it up at its next tick"), deliberately, after a wedge; RISC-V not yet
checked. Those are ports this item did not see fail.

**Closed on both since (`f382a6a7`, 2026-12-24), in the neutral kernel:** a receive that fails in a task already killed
no longer returns to it. In QEMU 39 such lines became 0 on the Pi 2 image and 87 became 0 on RISC-V. **Carded on the
Pi 2:** 20 rounds of `chaos max-carnage all-services`, 144 kills, no `PANIC in service` line. **And on the VisionFive (2026-12-26,
image built from `94470896`):** 20 rounds, 145 kills, no such line, where the image before the fix printed 5 in 10
rounds and 64 kills. Afterwards all 14 services were up, 3 of 3 pings answered by cable, and `drives check` found the
disk consistent.
The image without the card script (`4d01837a`), same day: `selfcheck` 678 passed and 0 failed, then 20 rounds and 141
kills with no such line, then the same checks passed.

## 2. A link that changes mid-connection is not followed

**Seen:** the cable came up at 15:54:14 during a download over the radio, and the download stalled; net-stack
re-configured for the cable (`the link's address changed ... re-configuring`, `services/net-stack/src/main.rs`)
only at 15:54:29, when `net` asked. The stalled connection was not moved.

**Done when:** net-stack notices the change when it happens, not when asked, and a connection left on the old
link either carries on or fails loudly at once, never stalls.

**Cause:** net-stack asked `nic-driver` for the link's address only on a control request (ops 0, 1, 3, 6,
12, as `net` sends), at most every `ADDR_CHECK_SECS` (2 s). A download's requests are all badged with its
connection, so none of them asked; `nic-driver` had moved the frames to the cable at once (the cable always
wins), the replies went on to the radio's address, and the download stalled until `net` asked.

**Built: `3ce36e45`.** A connection's own requests ask too, still at most every 2 s. After re-configuring on a
different link, every open connection is ended with `Fault::LinkChanged` (`Tcp::end_for_link_change`): its
address and next hop belong to the old link. Each is closed as a peer's reset closes one, so bytes already
received stay readable and its client is told at its next call (the slot reaped, the capability revoked);
listeners stay; one log line says how many. A rejoin through a different access point (the other
re-configure beside it) is left as it was. **QEMU:** the Pi 4 image's TCP self-test PASS, 82 checks (five
new: two open connections ended and named, the unread bytes kept and the slot not reaped under them, a free
slot left alone, nothing ended when nothing is open); `osdev test net-speed` on x86, 16 passed, downloads
1.7, 2.2 and 2.1 MiB/s (1.9, 2.4 and 2.2 before), no false link change in its log. QEMU has no second link,
so the switch itself is the card's. **Card:** the Pi 4, the radio joined, the cable out: `net speed`, and
plug the cable in during the download; expected within about 2 s `the link's address changed ...
re-configuring` and `ended 1 open connection(s)`, `net speed` reporting the download failed rather than
sitting, and the next `net speed` over the cable. Then the other way: the cable out during a download.

**Carded at `3ce36e45` (2026-12-22), the Pi 4, cable in at boot: the cable-out direction PASSES.**
`net speed` over the cable, 5.6 MiB/s down, 1.5 MiB/s up. A second run, the cable pulled at 39% of the
download: the last progress line at 09:31:45.846, `nic-driver: the cable is out` at 47.132, `the link's
address changed (02:00:00:00:00:01 -> 98:fe:54:1c:dc:54) ... re-configuring` at 47.146, a new lease
(192.168.4.34) at 47.221, `ended 1 open connection(s)` at 47.271, and `net speed` ended at 47.596 with `the
server closed the connection before the answer was complete`. A third run over the radio finished: 1.8 MiB/s
down, 773 KiB/s up. No panic. **Not yet shown:** the cable plugged in during a radio download, the direction
this item was seen in. **Recorded:** the client's line names the wrong cause. The connection's fault is
`LinkChanged`, but the revoked capability reaches `gs::net::Stream::recv` as end of stream, so `net speed`
reports the server closing it.

**The same boot, the cable plugged in while idle (2026-12-22).** `nic-driver: genet link came up after
bring-up` at 09:33:55.807, with no download running; net-stack re-configured for the cable only at 09:34:21.727,
when `net` asked, 26 s later. Nothing was open, so nothing was lost, and the two `net speed` runs after it went
over the cable (7.8 and 5.4 MiB/s down, 1.6 and 1.5 MiB/s up). It shows a gap in `3ce36e45`: a connect (op 23)
is neither a connection's request nor one of the ops that ask, so a `net speed` run before `net` would connect
from the radio's address over the cable and be ended by its first request's check, a loud failure rather than
a stall. The plug-in during a radio download is still owed.

**Carded at `3ce36e45` (2026-12-22), the cable plugged in during a radio run: PASSES.** The cable came up at
09:37:40.905 during the upload; `the link's address changed (98:fe:54:1c:dc:54 -> 02:00:00:00:00:01)` at
41.454, a lease at 43.480 (the DHCP answer took 2.0 s, against 75 ms at the pull; not looked into), `ended 1
open connection(s)` at 43.524, and `net speed` ended at 43.785 with `the upload failed: the connection broke
before the answer was complete`. The next run went over the cable, 7.1 MiB/s down, 1.7 MiB/s up. No panic.
Both directions now meet **Done when**.

**The connect gap closed: `816c1632`.** Ops 21 and 23 ask for the link's address too, before they connect.
x86 `osdev test net-speed` 16 passed, no false link change. **Carded 2026-12-22 (10:07), not yet the case it
closes:** the cable plugged in and `net speed` run at once, and the re-configure (32.444) came before the
connect (`op 23 reached dispatch` at 32.604), the run over the cable at 6.6 MiB/s. But `net speed` resolves
its name first (`gs::net::Net::resolve`, op 1, which already asked), and `op 23 reached dispatch` is logged
before the check runs, so the change was seen by the name lookup, not the connect. A connect by address,
which sends no lookup, is the case: `tcp <ip> <port>` (op 21 alone) after plugging the cable in.

**Carded again 2026-12-22 (10:10), and again not the case.** The cable came up at 10:10:34.401 and the
re-configure followed at 34.446, before any command: the `time` service's network ask (op 12, which already
asked) was the request, and `time: wall clock set from the network` followed at 34.851. `tcp 1.1.1.1 80`
(op 21 at 46.306) then found the cable already configured and reached `established`. So with the clock not
yet set, `time`'s own retries catch a link change within a fraction of a second; the connect check acts
only when nothing else is asking, which is once the clock is set.

**Carded at `816c1632` (2026-12-22, 10:13), the same boot, the clock set: the connect check PASSES both
ways. FIXED.** The cable out, then `tcp 1.1.1.1 80`: `op 21 reached dispatch` at 10:13:22.008, `the link's
address changed (02:00:00:00:00:01 -> 98:fe:54:1c:dc:54)` at 22.028, a lease at 22.092, and only then
`tcp -> 1.1.1.1:80` at 22.138, reaching `established` over the radio. The cable in, then the same:
`op 21 reached dispatch` at 44.278, the change back to the cable at 44.299, `tcp -> 1.1.1.1:80` at 44.430,
`established`. In each the request that opened the connection was the one that asked, and the connection
started on the link that carries it. (Each `tcp` held the serve loop about 8 s, `a serve pass took 8220 ms`:
op 21 drives its connection inside the request until its budget ends, as it always has; not this change.)

## 3. The radio's 0-byte event frames

**Seen:** twice in one radio upload at step 2 (`a frame on the event channel is 0 bytes, which cannot hold its
4-byte BDC header`, 87 ms apart, beside one `no transmit credit (seq 49, firmware max 49)` and one frame
`nic-driver` could not send), and twice again in the radio run between the cable cards. The upload finished at
full size each time. **Not known:** where they come from. **Next step:** an instrument in the radio's receive
path naming what the bus delivered around such a frame, carded, before any fix.

**Instrument built: `c6c88dd1`.** `frames::pull` describes the first eight event-channel sub-frames too short
for their BDC header, then every 64th (`short event frame #N`): a whole read or a sub-frame of a superframe,
the read's header (`frmlen`, `dataoff`, `seq`, `nextlen`, `maxseqnr`, `chanflag`), the glom descriptor's
chunk count, and the length and channel of the sub-frames either side. Pi 4 image built, QEMU boots to `gsh>`
(QEMU has no radio, so the line itself is the card's). **Card:** the Pi 4 on the radio, cable out, three
`net speed` runs; the line is expected where `a frame on the event channel is 0 bytes` appears.

**Carded at `c6c88dd1` (2026-12-22, 10:29), the Pi 4 on the radio, three `net speed` runs: the cause is
named.** One, in the second run's upload: `short event frame #1 - 0 byte body, sub 0 of 1, a whole read; the
read: frmlen 12 dataoff 12 seq 177 nextlen 0 maxseqnr 87 chanflag 0x01`. A whole read of exactly the 12 bytes
of headers is the chip's header-only flow-control frame (`docs/wifi.md`, `frmlen 12, dataoff 12` is not
impossible), this one marked as the event channel. `Session::note_frame` takes every frame's credit before it
looks at the channel, so nothing was lost; it counted a header-only frame only on the control channel, so this
one went on to `parse_event` and was called a broken event. The runs: 1.6, 1.9 and 2.1 MiB/s down, 739, 759
and 786 KiB/s up, no panic.

**Fixed: `a79dd017`.** A frame with no payload is counted as header-only whatever its channel, and
`parse_event` takes no payload as no event. A body of one to three bytes is still described and reported.
Pi 4 image built, QEMU boots to `gsh>`. **Card:** as above; expected no `a frame on the event channel is 0
bytes` and no `short event frame`, and `wifi debug stats` counting header-only frames.

**Carded at `a79dd017` (2026-12-22, 10:57), the Pi 4 on the radio, three `net speed` runs. FIXED.** Neither
line appeared; the runs were 1.7, 2.1 and 1.9 MiB/s down, 747, 773 and 767 KiB/s up, no panic. Weak evidence
on its own (the card before met one such frame in three runs, and a run may meet none), so the fix rests on
the instrument's reading of the one it met. The capture ended in `wifi debug stats`' control rows, before the
header-only count.

## 4. net-stack is not told when a connection's holder dies

**Seen:** a download quit with `q` leaves its connection held until net-stack reclaims it, up to
`RECLAIM_IDLE_MS` (15 s), because nothing tells net-stack its holder died. At two slots this refused the next
run's upload (`connection table is full`); `MAX_CONNS` 4 (`707df9b4`) made room beside it but did not remove the
cause. **Two ways, both touching authority (CLAUDE.md 7.10, 4.4), so the operator's to choose:** the kernel says
a delegated resource's last capability is gone, or the supervisor tells net-stack a client died. Designed and
put to the operator before anything is built.

**Chosen 2026-12-22, and moved to `backlog/fixed/142`.** The operator: "Between 1 and 3, lets apply first principles
to the spirit of Godspeed", then "Lets go for the kernel". The kernel is the only part of the system that
knows a capability's end; reporting it is mechanism, and the owner learns which resource, not who held it.
The supervisor's route was set aside because it needs identity. The shell asking a program to quit before
killing it (CLAUDE.md 14.5's separate clean-shutdown codepath) was weighed too: it covers a quit, not a crash,
and is not built. `net-stack`'s 15 s reclaim and `MAX_CONNS` 4 stay until 142 lands.

## Post-mortem

- **1, the panic at quit, was a kernel fact in the arch layer.** AArch64 retired a kill's stop interrupt
  without leaving the dead task, so it ran on to its next tick and met its own revoked endpoint. One
  condition in `aarch64_irq_dispatch` (`05e70e9d`), QEMU's kill-storms first, then five clean quits on the card.
- **2, the link change, was two gaps in who asks.** The link's address was read only on control requests,
  so a download never asked (`3ce36e45`), and a connect by address never asked either (`816c1632`). The
  first card of the second looked like a pass and was not: the name lookup and then the `time` service's
  ask had caught the switch first. Reading the order of `op 21 reached dispatch` against the check is what
  showed it; `tcp <ip>` after the clock was set is what tested it.
- **3 was a frame mislabelled by us, not by the chip.** A header-only flow-control frame marked as the event
  channel, counted as header-only only on the control channel. The instrument (`c6c88dd1`) named it on its
  first card; the fix (`a79dd017`) is three lines.
- **Not changed, on purpose:** a connection does not survive its link's address changing. The operator,
  2026-12-22: switching belongs to the programs using `net-stack`, which is `backlog/141` for `download`.
