# 139. What 136 left open on the Pi 4's network: a panic at quit, a link change, empty event frames, a dead holder

**Status: OPEN (2026-12-21).** Opened on the operator's word, when `backlog/fixed/136` closed with these four
recorded in it: "Do the 4 as a new backlog (you can link it to 136) and lets close it entirely." Each was seen on
the Pi 4 cards of 2026-12-21; the evidence below is quoted from `backlog/fixed/136`, where each was first written
down. One change per card, in this order. Not started.

## 1. `godspeed-pm` panics when the operator quits it

**Seen:** once in three quits (`backlog/fixed/136`, the run-2 upload failure at `b16fdda3`): at the quit of a
download, `recv_timeout failed: EndpointDead - endpoint is gone; dying so the supervisor restarts us`, from
`sdk/rust/src/service_context.rs` (`recv_timeout`). Not seen at the two quits of the four-connection card.

**Not known:** why its own endpoint is gone while it still runs. Not guessed here; finding that out is the first
step. **Done when:** a program quit by the operator ends without a panic line, and a service whose endpoint
really is gone still dies loudly.

## 2. A link that changes mid-connection is not followed

**Seen:** the cable came up at 15:54:14 during a download over the radio, and the download stalled; net-stack
re-configured for the cable (`the link's address changed ... re-configuring`, `services/net-stack/src/main.rs`)
only at 15:54:29, when `net` asked. The stalled connection was not moved.

**Done when:** net-stack notices the change when it happens, not when asked, and a connection left on the old
link either carries on or fails loudly at once, never stalls.

## 3. The radio's 0-byte event frames

**Seen:** twice in one radio upload at step 2 (`a frame on the event channel is 0 bytes, which cannot hold its
4-byte BDC header`, 87 ms apart, beside one `no transmit credit (seq 49, firmware max 49)` and one frame
`nic-driver` could not send), and twice again in the radio run between the cable cards. The upload finished at
full size each time. **Not known:** where they come from. **Next step:** an instrument in the radio's receive
path naming what the bus delivered around such a frame, carded, before any fix.

## 4. net-stack is not told when a connection's holder dies

**Seen:** a download quit with `q` leaves its connection held until net-stack reclaims it, up to
`RECLAIM_IDLE_MS` (15 s), because nothing tells net-stack its holder died. At two slots this refused the next
run's upload (`connection table is full`); `MAX_CONNS` 4 (`707df9b4`) made room beside it but did not remove the
cause. **Two ways, both touching authority (CLAUDE.md 7.10, 4.4), so the operator's to choose:** the kernel says
a delegated resource's last capability is gone, or the supervisor tells net-stack a client died. Designed and
put to the operator before anything is built.
