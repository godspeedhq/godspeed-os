# Assumptions

Everything the machine-checked results rest on beyond the Lean proofs themselves. A result holds for the kernel
only where every assumption it uses holds.

## Trusted axioms

Every theorem in `Audit.lean` rests on at most these three, the foundations of ordinary Lean mathematics:

| Axiom | In plain terms |
|---|---|
| `propext` | two statements that imply each other are the same statement |
| `Classical.choice` | from "something exists" one may pick one (used through `if` on a statement) |
| `Quot.sound` | values that are equal under an equivalence are equal in its quotient (used by `funext` in core) |

Refused by `scripts/check.sh`: `sorryAx` (an unfinished proof), `Lean.ofReduceBool` (trusts the compiled code
rather than the kernel, which is why the rights lemmas avoid `bv_decide`), and any axiom declared in the sources.

## Modelling choices (abstractions)

| # | Choice | Code | What it could hide |
|---|---|---|---|
| A1 | Each step is one indivisible change | the capability table changes under GLOBAL_RESOURCES and the per-task table has one writer (`capability/table.rs`, `task/scheduler.rs:1412-1490`) | an interleaving between a capability check and its use on another core; for capability state the code re-checks at the use (the routing generation for a send, CLAUDE.md 8.7) |
| A2 | A transfer moves the capability straight from sender to receiver | in the code it rides a queued message and is installed at receive (`install_received_caps`) | a capability sitting in a queue, or dropped at receive. Modelled since 2026-12-07 by the flight model (`MISCIS/Flight.lean`: `post`, `install`, `discard`), in which every capability theorem resting on `Inv` still holds (`finv_reachable`); the capability model itself keeps the atomic step, which the flight model also allows |
| A3 | A dead task's table is cleared at death | the code leaves it and zeroes it at the slot's reuse (`task/scheduler.rs:1299`) | nothing, provided a Dead task never runs again (SCH-001, not yet proved here) |
| A4 | One endpoint per task | a task may also have a reply endpoint with the same lifecycle (`task/mod.rs:1767-1769`) | a property specific to the reply endpoint; it is minted, ended and freed the same way |
| A5 | Death may happen at any step, gated by nothing | `Kill` needs SERVICE_CONTROL; a fault or `Exit` needs nothing | nothing: the model allows more deaths than the code |
| A6 | Where the code takes a value the proofs do not depend on, any value meeting its constraint is allowed | `CapTable::insert`'s first free slot; `ended_generation`'s `max(g+1, counter)` for a delegated resource at death | nothing for safety: the model's behaviours include the code's |
| A7 | A spawn's child table is any table each entry of which follows a mint rule (`ChildEntry`) | the code fills it in a fixed order | nothing for safety, as A6 |
| A8 | The supervisor's table is any subset of the catalogue (`SupEntry`) | the code mints the whole catalogue | as A6 |
| A9 | `refuse` stands for every rejected call and for every step of the other five responsibilities | the other five are not yet modelled | **a step elsewhere in the kernel that changes capability state**. For IPC this is discharged (2026-12-07): in the joined model (`MISCIS/Join.lean`) every IPC step leaves the capability state alone and every joined run is a capability run (`join_cap_reachable`). For memory, scheduling and interrupt routing, whose models have no capability state, and for the auxiliary system calls, it is discharged by source review (`docs/auxiliary.md`, AUX-1, 2026-12-07): none writes a capability table, a resource record, the counter, the directory or an owner. Until it is discharged, the theorems hold for the kernel only if no IPC, scheduling, memory, interrupt or auxiliary step changes a capability table, a resource record, the counter, the directory or an owner. The discovery report (section 4) lists the auxiliary operations that write MISCIS state; none found writes these tables except spawn, death and the supervisor's creation, which are modelled |
| A10 | Generations are natural numbers with every step refused at 2^32 | `Generation` is a `u32`; `bump` and `next_generation` panic at the top | a wrap the code does not perform. One gap: `next_generation`'s check is after a Relaxed `fetch_add`, so another core can pass the wrap first (discovery report, section 12, suspected) |
| A11 | Resource ids are natural numbers | `u64`, every issued id below 6144 plus a 32-entry overflow | nothing: no id is computed by arithmetic that can wrap |
| A12 | The stable ids are registered at boot and the counter starts at 1 | `capability/mod.rs:182-193`, `capability/generation.rs:66` | nothing |
| A13 | A name is a number | names are byte strings (`ipc/names.rs`) | nothing for authority: only equality of names matters |
| A14 | The user page tables are a relation, task maps frame with W and X | per-port tables, four formats (`arch/*/page_tables.rs`, `ptables.rs`) | an encoding bug in one port (a wrong bit); that each port's tables encode the relation is source-reviewed, the reclaim filters included |
| A15 | "No core can still use the translation" is a `running` flag that reclaim waits for | `core_still_using`, `CORE_LEAVING` and the invalidation on every switch (CLAUDE.md 10.5) | a stale TLB entry after the flag clears; the per-port invalidation is source-reviewed, and the speculative residuals CLAUDE.md 10.5 records are outside the model |
| A16 | An arena handover is detected by device class | the code asks for a live task of the same NAME (`find_task_by_name_excluding`) | two drivers of one class under different names; in-tree each class has one driver name |
| A17 | A confined device's DMA stays inside its arena | AMD-Vi (`arch/x86_64/iommu.rs`), and only where the kernel confined the device | an IOMMU that does not do what its tables say; on every non-x86 board nothing is confined, and the model says so |
| A19 | A task marked Dead may still execute its current system call on its core, and so write its own records, until the core leaves it | syscalls run with interrupts masked, so the stop IPI waits; `block_and_reschedule` on a Dead task fails its state change and returns (`task/scheduler.rs`) | nothing the model omits: this is the window it is built to show |
| A20 | Claiming a task for a core is one step | `pick_next`, the Ready-to-Running CAS, `claimed_is_ours` and the Dekker handshake with the kill path (`task/scheduler.rs`) | an interleaving inside the claim, in every model but one. Since 2026-12-09 `MISCIS/Handshake.lean` makes each access of the switch-in and of the kill path's store and spin a step of its own, so every interleaving of the two is in that model, and the killer never frees a task the core is on (`handshake_safe`, SMP-L3); the pin check in `claimed_is_ours` is a give-back step there, and D11's test feature covers the rest. Since 2026-12-12 `MISCIS/JoinHandshake.lean` proves every interleaving of that model reads as a run of the scheduler model, the claim landing as its one-step `pick` at the re-read (J-30) |
| A18 | Page-table frames, kernel stacks and IOMMU tables are not frames in the model | they are allocator RAM the kernel uses for itself | a page-table frame reachable from a user mapping; none is user-mapped in the code (source-reviewed) |

## Environment

These capability results are pure logic over kernel state: they need no assumption about the MMU, the IOMMU,
interrupts or memory ordering beyond A1. Later responsibilities will need them (discovery report, section 9).
