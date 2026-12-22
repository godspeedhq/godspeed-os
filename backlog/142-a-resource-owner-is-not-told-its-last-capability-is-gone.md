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

**Next step:** the design of 1 and 2, written here and put to the operator.
