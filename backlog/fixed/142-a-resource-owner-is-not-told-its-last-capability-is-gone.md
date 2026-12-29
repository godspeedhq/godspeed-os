# 142. A resource's owner is not told when the last capability to it is gone

**Status: CLOSED (2026-12-24): built, checked in QEMU, and carded on the Pi 2, the Pi 4, the VisionFive, the T630 and the Wyse.** Opened on the operator's word, choosing the kernel over the shell for
`backlog/fixed/139` 4: "Lets go for the kernel ... we'll tackle this kernel suggestion separately in its new
backlog." Kernel work: designed and put to the operator before anything is built.

## Evidence

- `backlog/fixed/139` 4, first seen in `backlog/fixed/136`: a `net speed` quit with `q` leaves its connection held,
  because the shell ends the program with `ctx.kill` and nothing tells `net-stack` its client is gone. At two
  slots the next run's upload was refused (`connection table is full`); `MAX_CONNS` 4 made room beside it.
- What `net-stack` does instead is a guess: a connection unused for `RECLAIM_IDLE_MS` (15 s) is taken when the
  table is full (`services/net-stack/src/main.rs`, `Tcp::reclaim_idle`). Too slow for a holder that died, and
  wrong for one that is alive and quiet.
- The kernel knows and does not say. It records a delegated resource's OWNER (`kernel/src/capability/
  delegated.rs`, `owner_of`, `release_owner`), not how many capabilities to it exist; it removes each one (a
  holder's death empties its table, a move takes it from the sender) without counting.

## Why the kernel (the operator's choice, from first principles, 2026-12-22)

- **Only the kernel holds the fact.** It destroys capabilities; every service can only infer their end.
- **Mechanism, not policy (CLAUDE.md 26.10).** It reports "the last capability to resource N is gone" and
  decides nothing; the owner closes its connection, `fs` its file. Part of the capability lifecycle of 7.10,
  not a seventh responsibility (4.3), but a new row in 4.4's table, so a CLAUDE.md amendment.
- **Capabilities, not identity (invariant 3).** The owner learns WHICH resource, never who held it. The
  supervisor telling `net-stack` a client died was set aside because it needs identity.
- **Precedent:** Fuchsia's channels signal `ZX_CHANNEL_PEER_CLOSED` when the last handle to the other end closes.

## To design, and put to the operator

1. **An exact count.** Per delegated resource, every capability that exists: in tables, in queued messages
   and reply places, made by `DeriveCap`, moved by a send, spent as `ONCE`. A count off by one makes the
   notice a lie, so each place a capability is made or destroyed is listed and checked.
2. **How the owner learns it.** A message pushed into the owner's queue can be lost to a full queue, and the
   kernel must not choose what to drop (Appendix C.2). The likely shape is a flag on the resource the kernel
   sets and the owner reads (a pull query), with a wake. To decide.
3. **Revocation.** A resource the owner revokes is already the owner's to forget; whether its last capability
   going is reported too.
4. **What it costs to re-check.** MISCIS-Lean, the Kani and Creusot proofs of the capability files, and the
   source-order gates (`scripts/source_order_check.py`), then a card on every port.

## Design proposed (2026-12-22, read from the code, NOTHING BUILT)

**What the code says, which the above did not know:**

- **A client's capability cannot move.** SEC-7 takes GRANT off a delegated capability on delivery
  (`narrow_embedded_for_receiver`), and `DeriveCap`, `SendWithCap` and an install each need GRANT. Once delivered
  it stays in one table until it is removed, revoked, or its holder dies.
- **Owners keep no copy.** `net-stack` and `fs` mint, send a duplicate, and remove their own.
- **Correction:** a holder's death does NOT empty its table. The table stays as it was and stops being readable
  (`task_valid` is false for `Dead`) until the slot is reused. A count would have to walk it at death.
- **In flight** a capability sits in a queued message, a reply place or a blocked sender's record, all under the
  routing table's lock.

**A. A count per resource**, as item 1 above has it. Every insert, remove, derive, delivery, drop and death adjusts
it, and so does every place a message is lost: the endpoint drain, `take_blocked_sender`,
`forget_blocked_sender`, `withdraw_blocked_send`, `clear_waiters_for`, a full receiving table. One missed place
makes it wrong for good, and it adds work to the IPC path (a benchmark, CLAUDE.md 21).

**B. Look when asked (recommended).** The owner asks "does any capability to my resource N exist?" and the kernel
looks: the in-flight messages, then every live task's table. No new state, so nothing to drift: the tables are the
one source (Commandment III). No cost to a send. Bounded: 224 tasks of 64 slots, and 96 endpoints.

- **Who may ask:** the resource's owner only, checked as `ResourceRevoke` checks it. The answer is yes or no,
  never who.
- **The one race:** between a message leaving its queue and its capability reaching the receiver's table, it is
  in neither, and "none" would be a lie. The receiving core marks itself as installing, under the routing lock,
  until the install ends; while any core is marked the answer is "yes". It can be late, never early.
- **What it does not do:** it does not wake the owner, which learns when it asks. `net-stack` would ask when its
  table is full and on a slow tick; `fs` when its 64 open files are full. A wake can be added if one is needed.
- **Revocation (item 3):** a revoked resource has no owner, so asking about it is refused.
- **Where it shows:** a new `InspectKernel` query or a syscall, pinned in `COMMANDMENTS.baseline.toml`; a row in
  CLAUDE.md 4.4's table; `RECLAIM_IDLE_MS` stops being a guess about dead holders and can go.
- **Not checked yet** (the Lean half is answered below): what the Lean model must gain (it has `transferDrop`, and
  no "exists" claim), and the look's cost on the Pi 2.

**DECIDED: B** (operator, 2026-12-22: "and B"), without a wake, as proposed: a wake can be added if one is
needed.

## Read again before building (2026-12-23, from the code; NOTHING BUILT)

**The mark must be per TASK, not per core.** The design above has "the receiving core marks itself as installing".
On x86 a receive that had to wait finishes with interrupts on (`arch/x86_64/syscall_entry.rs`, the header above
`USER_COPY_ACTIVE`; backlog/90 D19), so its task can be preempted after `dequeue` has taken the message and before
`install_received_caps` has put the capability in its table. Another task on that core could then receive, set and
clear the core's mark, and a look would answer "none" while the first task was about to hold the capability: early,
the one thing the answer must never be. So:

- the mark belongs to the receiving task's slot, set under the routing lock by the dequeue that takes a message
  carrying a capability, and cleared when `deliver` returns, on its refusals and failed copy too;
- a task's death clears its mark, since a task killed in between never reaches the clear, and a mark left behind
  answers "yes" for ever;
- the look reads the queues, reply places and marks under the routing lock FIRST, then the tables. A capability
  that was not in flight and not marked at that moment is in a table or gone.

**No capability can slip between two tables while they are walked.** That needs a holder to pass one on, which takes
GRANT, and only the owner has it (SEC-7). The owner is the caller, so it is not sending while it asks. On a send the
capability leaves the owner's table only after the message is queued, so it is in both for a moment, never in neither.

**Not another place to look:** the list `TakePendingCap` reads holds slot numbers of capabilities already in the table
(`ipc/receive.rs`), so walking the table finds them.

**The Lean model already has the flight.** `MISCIS/Flight.lean` models capabilities riding in messages, and
`Proofs/Flight.lean` counts the places a capability is in (`places`: `post_moves`, `install_moves`, `discard_drops`).
What it must gain is the look itself and its theorem: once no table and no message holds a capability to a resource,
none ever will again in that resource's life (a copy needs one to copy). Its receive is one step, so the mark above is outside it and
is a source-order rule instead (`scripts/source_order_check.py`), with a mutant.

**Still not checked:** the look's cost on the Pi 2.

## The instrument for the look's cost (2026-12-23)

The kernel feature `look-cost` (off by default, in no release build) does the look every 500 of core 0's ticks, for a
resource nobody holds so that it never ends early, and prints the time of each half:

- **in flight:** every queue, reply place and blocked sender's message, under the routing lock. Every send on every core
  waits for this half, so it is the one that matters.
- **tables:** every live task's capability table, under no lock.
- **a full queue:** 16 messages of four capabilities each, for the bound: 96 endpoints of 17 messages and 224 blocked
  senders is 1,856 messages.

Each is timed as found and again after 1 MiB of other memory has gone through the caches. It leaves out the per-task mark,
which is one store on each side of a receive. The Pi 2 image is `arm_build.py --release --feature look-cost`; it boots in
QEMU, prints its line and lives through `chaos kill-storm events 5`. QEMU's times say nothing about the board.

**Card:** the Pi 2, idle for a minute, then `chaos max-carnage all-services 10`.

## The Pi 2's answer (2026-12-23), and what it changes

28 looks: idle, and either side of a 10-round `max-carnage` (68 kills, 59 floods, no panic, the prompt back). Times in
microseconds:

| | median | most |
|---|---|---|
| in flight, as found (26 to 29 endpoints, 0 to 16 messages) | 94 | 107 |
| in flight, cold | 81.5 | 88 |
| tables, as found (13 to 16 tasks) | 47.5 | 55 |
| tables, cold | 42 | 50 |
| one full queue, warm / cold | 2.5 / 11 | 4 / 13 |

- **An ordinary look is about 0.15 ms**, and 0.1 ms of it would hold the routing lock.
- **The bound is not acceptable under one hold.** 1,856 messages are 116 full queues: about 1.5 ms at the cold figure,
  with every send on every core waiting. Worked out from the full queue, not observed: no look met more than 16
  messages. Every table live (224) is about 0.9 ms by the same arithmetic, under no lock.

**So the lock is taken per endpoint, not across the look.** One hold is then one queue and its reply place, 17 messages,
about 14 us cold. It is safe because a delegated capability in flight never moves from one endpoint to another:

- to be sent it needs GRANT, and the kernel takes GRANT off a delegated capability wherever it is delivered or installed
  (`narrow_embedded_for_receiver`, called by `install_received_caps` and `narrow_installed`), so only the owner can
  send one;
- the owner is the caller, so it is sending nothing while it asks;
- so a capability in flight goes one way: blocked sender's record, that endpoint's queue, the receiver's mark, the
  receiver's table. The look reads in that same order, so one that moves during the look is met later, never missed.

The order is what the answer rests on, so it is a rule in `scripts/source_order_check.py`, with mutants for a stage
moved and for a mark not set under the hold that dequeues.

**To check while building:** whether a port runs the syscall with interrupts masked throughout, which would hold off
that core's tick for the whole look and not one endpoint of it.

## Built (2026-12-23)

The amendment is made (CLAUDE.md 4.4 and 7.10, `docs/constitution-history.md` 7.10). `ResourceHeld` is syscall 58;
`gs::resource::held` is how a service asks. The `look-cost` instrument is out of the tree; commit `94d8a8af` has it.

**What the code settled that the design above had not:**

- **The mark is on the ENDPOINT, not the task.** An endpoint's RECV capability is its one owner's and carries no GRANT,
  and a task takes one message at a time, so "this endpoint is landing one" is the same fact, kept where the lock that
  protects it already is (`RoutingEntry::landing`). Its death and its re-registration clear it.
- **Only a message carrying a DELEGATED capability marks.** Most requests carry a reply capability, which is an
  endpoint's; those receives pay one test and no second hold of the lock.
- **The generation is compared as well as the id.** Ids are reused, so a capability to an id's earlier life, still in some
  table, would otherwise answer "yes" for as long as its holder lives.
- **A spent one-shot is not a holder.** It keeps its slot with no right left.
- **A blocked sender's message is not looked at.** Only the owner can send one, and the owner is asking.

**Who asks:**

- **`net-stack`**, when a connect finds the table full or a listen is refused: it releases each connection and each
  listening port nobody holds, and `RECLAIM_IDLE_MS` is gone. A live program's quiet connection is never taken. A connection its program CLOSED keeps a bound,
  `ORPHAN_MS` (15 s): the first version of this change had none, so a peer reading the last data a byte at a time could
  hold a slot for ever, which the old idle rule had bounded. A review of the commit found it. A peer dialling IN to a full table makes `net-stack`
  look too, at most once a second (`Tcp::wants_room`); before, only an outgoing connect did, so a machine that only serves
  never would have. The
  listener half was not in the design: a killed program's port stayed taken in the same way.
  Only the self-test covers that half; no suite has killed a program that was listening.
- **`fs`**, when its 64 open files are taken. It had no guess at all, so a killed program's file kept its slot until `fs`
  restarted.

**Checked:**

- Host: `tests/host-ipc/tests/t18_resource_held.rs`, over the real routing code (queued, in a reply place, landing, a
  receiver that dies in between, a re-registered id, an earlier life); `owned_life` in `delegated.rs`.
- Source order: five rules, each with a mutant. The gate table pins it as owner-gated, with a mutant.
- Lean: CAP-L15, `gone_final`.
- `osdev test resource-server` 9/9: a non-owner refused; "held" while the client lives; "not held" once it is killed.
- `osdev test net-speed` 21/21 (it now fails if `net-stack`'s own TCP self-test does): four runs quit mid-download, then a whole run at once; four connections released, the
  last 180 ms after it was used.
- `osdev test file-cap` 19/19: `fcap abandon` opens 70 files and closes none; the one still held reads at the end.

**Interrupts during the look.** Every port enters a syscall with interrupts masked, and the look never waits, so that core's tick waits
for the look: about 0.15 ms ordinarily on the Pi 2, 2.3 ms by arithmetic with every queue and table full, against a 10 ms
tick. `fs` asking about 64 files is 64 syscalls with ticks between them, about 10 ms in all, only when it is full.

**The benchmark** (`osdev test perf`, QEMU TCG on one machine, cycles, alternating `main` at `08f029a7` and this):

| | main 1 | main 2 | this 1 | this 2 |
|---|---|---|---|---|
| B1 same-core round trip, p50 | 1,017,260 | 1,982,704 | 826,954 | 1,987,402 |
| B2 cross-core round trip, p50 | 4,845,690 | 3,179,298 | 3,823,434 | 3,918,800 |
| B4 cap validation | 76,110 | 112,111 | 58,899 | 82,118 |
| B5 spawn | 57,811,665 | 54,487,470 | 63,712,278 | 72,046,303 |
| B9 4 KiB message copy | 530,522 | 654,540 | 654,478 | 560,297 |

The IPC figures sit inside the spread of one kernel run twice (2x on B1), so they rule out a large cost and cannot show a
small one. B5 is above both `main` runs in both of these, though nothing here is on the spawn path but one more field
cleared when an endpoint registers, so it was measured again.

**Again, in sixteen interleaved pairs (2026-12-24)**, under KVM in WSL, `08f029a7` against `11b2de1b`, the order swapped
each pair. Six pairs were run for B5; they showed B2 higher too, so ten more were run and are read on their own:

| median, this against `main` | first 6 pairs | slower in | fresh 10 pairs | slower in |
|---|---|---|---|---|
| B5 spawn | -0.8% | 3 | +2.7% | 4 |
| B2 cross-core round trip, p50 | +34.3% | 5 | +9.7% | 6 |
| B1 same-core round trip, p50 | -6.7% | 3 | +11.6% | 6 |
| B3 ten yields | -1.3% | 3 | +20.3% | 8 |
| B10 the same ten yields | +26.0% | 5 | -13.2% | 3 |

B5 did not get slower: the first figures were noise. B3 and B10 run the same loop, so what they differ by is what this
setup cannot see, 20% and more. B2 is inside that and did not repeat, so no cost is shown on it; one smaller than that is
NOT ruled out, and only a board can say.

**The `shutdown` suite** fails two timing checks of 58 here and the same two on `main` at `08f029a7` (`shutdown 20` takes
29.7 s in both), so they are not this change's. Why the emulated clock runs a third slow on this PC is not found.

**Not covered:** a peer whose connection was established and never accepted, because the program that listened ended,
holds its slot until the peer lets go; it has no resource to ask about.

## The cards (2026-12-24, image `11b2de1b`)

`net speed` was quit with `q` until the connection table was full, then run once more and left to finish. Then
`chaos max-carnage all-services 10`, and the same two checks again.

| | Pi 2 | Pi 4 | VisionFive 2 Lite | HP T630 | Dell Wyse 5070 |
|---|---|---|---|---|---|
| `fcap abandon`, before and after chaos | ok, `fs` released 63 | ok, `fs` released 63 | ok, `fs` released 63 | ok, `fs` released 63 | ok, `fs` released 63 |
| dead connections released when a slot was needed | 3, and connected in the same second | 3, and connected in the same second | 3, and connected in the same second | 4, the whole table, and connected in the same second | 4, the whole table, and connected in the same second |
| a full run after it, by cable | 1010 KiB/s down, 663 KiB/s up | 7.1 MiB/s down, 1.8 MiB/s up | 3.9 MiB/s down, 2.4 MiB/s up | 8.2 MiB/s down, 1.7 MiB/s up | 2.6 MiB/s down, 1.2 MiB/s up |
| chaos | 60 kills, no kernel panic | 73 kills, no kernel panic | 64 kills, no kernel panic | 74 kills, no kernel panic | 62 kills, no kernel panic |

The Pi 4's first download after chaos was slow (2.4 MiB/s) for a reason of its own: `backlog/fixed/146`. The
VisionFive's ran at 4.3 MiB/s down and 1.4 MiB/s up, against 4.0 and 1.4 in its first run of the boot; the
T630's at 8.9 and 2.2, against 7.5 and 2.2; the Wyse's at 2.3 and 1.4, against 1.6 and 2.0. The Wyse is the slower of
the two on every image (`backlog/93` item 12).
