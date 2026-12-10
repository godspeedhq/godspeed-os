# BND-L1: every table's bound, and what happens at it

Discovery report, BND-L1: "For every table in section 7.1: the bound holds in every reachable state, and reaching it
produces a defined refusal, never a panic." This is the table-by-table answer at GodspeedOS `d30c6dc7` (with
the fixes merged at `1ff51477` where they change the answer). "Proved" names a Lean theorem; "reviewed" means read in the
code, not machine-checked.

| Part (section 7.1) | Bound | At the bound | Defined? | Evidence |
|---|---|---|---|---|
| Task slots | 224 | `reserve_task_slot` returns `None`; the spawn fails `NoMemory` (`task/mod.rs:1586`) | yes | reviewed |
| Per-task capability tables | 64 | `CapTable::insert` refuses (`capability/table.rs:119`), returned as `CapNotHeld` - a defined code, if not the clearest | yes | reviewed |
| Global resource table | 8192 direct + 32 overflow | overflow full is an `assert!` panic (`capability/table.rs:263`); only ids at or above 8192 use it, and every endpoint and delegated id is below 6144, so only the kernel's own self-test ids can reach it | yes for every id a task can cause | reviewed |
| Routing table | 96 | full at boot panics (`ipc/routing.rs:421`), by design - the boot services must register; at run time `try_register` fails, the spawn is refused and its id freed (`task/mod.rs:1676-1684`), and a reply endpoint is refused earlier, once the table nears full (`try_register_optional`) | yes after boot | reviewed |
| Blocked-send records | 224, one per task | one record per task by construction; a second would replace the first and is said (`block_sender`, `DEFERRED_REPLACED`) | yes | `blocked_sender_not_orphaned` (proved), reviewed; cleared when a slot is reserved (D37, `reserve_inherits_nothing`) |
| Call-await records | 224, one per task | one per task by construction | yes | reviewed; a record surviving a slot's reuse was discovery item 28, fixed (D37, merged at `1ff51477`): cleared when the slot is reserved (`reserve_inherits_nothing`) |
| Name directory | 128 | at `d30c6dc7`, `register` logs "table full, cannot register" and the name is not recorded (`ipc/names.rs:151`); the service runs but cannot be found by name. Since D41 (merged at `1ff51477`) `register` returns whether it recorded the name, and the spawn is refused (`NoMemory`) and unwound; a re-point succeeds when full | yes since D41; logged only at `d30c6dc7` | reviewed; tested by `tests/host-ipc/tests/t8_names_full.rs` |
| Endpoint id allocator | ids below 4096, free list 128 | the counter panics at 4096 (`ipc/mod.rs:61`) - **unreachable**: it advances only when the free list is empty, so it never passes 100 plus the ids out at once, about a hundred; a freed id is never dropped | yes, the panic cannot be reached | `endpoint_ids_bounded`, `never_drops` (proved, given at most 128 ids out at once, which the 96-entry routing table and the kill window bound: reviewed) |
| Pending received capabilities | 4 per task | `push_pending_recv_cap` returns false and the capability is dropped, said in the log (`install_received_caps`) | yes | `transferDrop` (model), reviewed |
| Interrupt routes | 256 | the vector is a `u8`; the table has a slot for every value | yes | by type |
| Frame allocator | RAM | `alloc_frame` returns `None`; `AllocMem` refuses, a spawn fails and frees what it took (`alloc_zeroed_placed`, D33) | yes | `freed_only_by_reclaim`, `free_unmapped` (proved), reviewed |
| Page tables | RAM | as the frame allocator | yes | reviewed |
| Memory budget | per task limit | `AllocMem` refuses at the limit (`AllocDenied`) | yes | `within_budget` (proved) |
| Delegated band | 2048 ids | `allocate_for` returns `None`; `ResourceMint` refuses (`capability/delegated.rs:64`) | yes | reviewed |
| Per-core state | one per core | fixed arrays sized at boot | yes | reviewed |
| Generation counter | 2^32 | `next_generation` panics on wrap (`capability/generation.rs:71`), deliberately: a reused generation would revive stale capabilities, and 2^32 generations is about 136 years at one spawn per second | a panic, by design | the model refuses the step (A10); reviewed |
| Supervisor respawn flags | one | a flag, not a count | yes | reviewed |
| Power deadline | one | earliest wins; a second of the other kind is refused (CLAUDE.md 12.3) | yes | reviewed |
| IPC queues | 16 per endpoint | a full queue blocks the sender, or `TrySend` / a kernel message is refused | yes | `queue_bounded`, `send_outcome_exhaustive` (proved); a refused reply is lost to its caller (`dropped_never_received`; `docs/discovery.md`, "A Call's reply cannot enter a full queue") |

## Result

Every bound holds, and reaching it is a defined refusal, with four exceptions found, each recorded rather than hidden; two are now closed:

1. **The generation counter panics at 2^32, on purpose.** Wrapping would let a stale capability match a new
   resource, which is worse than stopping; the time to reach it is measured in centuries.
2. **The routing table panics if full at boot**, on purpose: the services boot needs cannot run without their
   endpoints.
3. **A full name directory logs and drops the name** instead of refusing the spawn. The service runs but cannot be
   found by name. It is loud, but the spawner is not told; that is a candidate for a refusal, and is for the
   operator.
   **Refused since 2026-12-08, on the operator's word** (backlog/90 D41, merged at `1ff51477`): the spawn fails
   `NoMemory` and is unwound. Closed.
4. **A full mailbox refuses a Call's reply, and the reply is lost.** The refusal is defined, so the bound holds,
   but the caller waits out its deadline for an answer the server did send (`docs/discovery.md`, `MISCIS/Mailbox.lean`).
   **Closed by the reply tag** (`d6f1cf6b`, 2026-12-08): a reply goes to its endpoint's reply place, which holds
   only the reply its owner's call awaits and never fills, so a full queue cannot lose it (CLAUDE.md 8.5; host test
   `t12d_a_reply_is_not_lost_to_a_full_mailbox`; `MISCIS/ReplyTag.lean`). `Mailbox.lean` stays as the record of the
   old path.

So of the four exceptions, two remain: 1 and 2.

The panics the discovery report listed as reachable are, on this reading: the global table's overflow (unreachable
from any task's id), the endpoint ids at 4096 (unreachable, proved given the bound on ids out), the generation
counter (by design, above), and the name buffer (fixed, backlog/90 D30, and checked
by Kani since 2026-12-10: `tests/kani/src/spawn.rs`).
