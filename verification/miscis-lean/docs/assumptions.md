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
| A2 | A transfer moves the capability straight from sender to receiver | in the code it rides a queued message and is installed at receive (`install_received_caps`) | a capability sitting in a queue, or dropped at receive. The model's `transferDrop` covers dropping; the queued interval is IPC's, to be modelled with it |
| A3 | A dead task's table is cleared at death | the code leaves it and zeroes it at the slot's reuse (`task/scheduler.rs:1299`) | nothing, provided a Dead task never runs again (SCH-001, not yet proved here) |
| A4 | One endpoint per task | a task may also have a reply endpoint with the same lifecycle (`task/mod.rs:1767-1769`) | a property specific to the reply endpoint; it is minted, ended and freed the same way |
| A5 | Death may happen at any step, gated by nothing | `Kill` needs SERVICE_CONTROL; a fault or `Exit` needs nothing | nothing: the model allows more deaths than the code |
| A6 | Where the code takes a value the proofs do not depend on, any value meeting its constraint is allowed | `CapTable::insert`'s first free slot; `ended_generation`'s `max(g+1, counter)` for a delegated resource at death | nothing for safety: the model's behaviours include the code's |
| A7 | A spawn's child table is any table each entry of which follows a mint rule (`ChildEntry`) | the code fills it in a fixed order | nothing for safety, as A6 |
| A8 | The supervisor's table is any subset of the catalogue (`SupEntry`) | the code mints the whole catalogue | as A6 |
| A9 | `refuse` stands for every rejected call and for every step of the other five responsibilities | the other five are not yet modelled | **a step elsewhere in the kernel that changes capability state**. For IPC this is discharged (2026-12-07): in the joined model (`MISCIS/Join.lean`) every IPC step leaves the capability state alone and every joined run is a capability run (`join_cap_reachable`). For the other four and for auxiliary system calls it is obligation AUX-1, open. Until it is discharged, the theorems hold for the kernel only if no IPC, scheduling, memory, interrupt or auxiliary step changes a capability table, a resource record, the counter, the directory or an owner. The discovery report (section 4) lists the auxiliary operations that write MISCIS state; none found writes these tables except spawn, death and the supervisor's creation, which are modelled |
| A10 | Generations are natural numbers with every step refused at 2^32 | `Generation` is a `u32`; `bump` and `next_generation` panic at the top | a wrap the code does not perform. One gap: `next_generation`'s check is after a Relaxed `fetch_add`, so another core can pass the wrap first (discovery report, section 12, suspected) |
| A11 | Resource ids are natural numbers | `u64`, every issued id below 6144 plus a 32-entry overflow | nothing: no id is computed by arithmetic that can wrap |
| A12 | The stable ids are registered at boot and the counter starts at 1 | `capability/mod.rs:182-193`, `capability/generation.rs:66` | nothing |
| A13 | A name is a number | names are byte strings (`ipc/names.rs`) | nothing for authority: only equality of names matters |

## Environment

These capability results are pure logic over kernel state: they need no assumption about the MMU, the IOMMU,
interrupts or memory ordering beyond A1. Later responsibilities will need them (discovery report, section 9).
