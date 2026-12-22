# 142. A resource's owner is not told when the last capability to it is gone

**Status: OPEN (2026-12-22).** Opened on the operator's word, choosing the kernel over the shell for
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
- **Not checked yet:** what the Lean model must gain (it has `transferDrop`, and no "exists" claim), and the
  look's cost on the Pi 2.

**DECIDED: B** (operator, 2026-12-22: "and B"), without a wake, as proposed: a wake can be added if one is
needed.

**Next step:** build B, after the release, as the operator ordered it ("a release pre-kernel change").
