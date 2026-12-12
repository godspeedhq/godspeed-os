# 110. Interrupt life was not one for one with spawn and death, and a dying owner's unmask was open (MISCIS-Lean)

**Status: FIXED (2026-12-12),** `dc94e0ee` on `feat/v1-groundwork`, pushed. `scripts/check.sh` audits 250
theorems at that commit, no axiom beyond `propext`, `Classical.choice` and `Quot.sound`.

## What was open

`verification/miscis-lean/docs/limitations.md` item 20, two points:
1. The interrupt model's life steps (allocate, kill, release, free, reap) were required only to keep routes on
   live endpoints, not to match the capability model's spawn and death.
2. `IrqUnmask` by a dying owner, a task marked dead that is still on its core, was allowed by the interrupt
   model's own record. The kernel checks the caller's own endpoint (`handle_irq_unmask`,
   `kernel/src/syscall/dispatch.rs`), and the capability model forgets a task's endpoint when it dies. So nothing
   said what that check then sees.

## The fix

`MISCIS/JoinIrqLife.lean`, `MISCIS/Proofs/JoinIrqLife.lean`, `Tests/JoinIrqLife.lean` (limitations item 28,
proof register J-29). A ghost per task slot stands for `TASK_ENDPOINT`. It is set when the capability model brings
a task to life and kept through its death until the slot is used again, as the kernel keeps it until a spawn
rewrites it. Each step of the whole kernel with actors must bring the interrupt model's life steps with the
capability model's: a task is live for interrupts exactly when it is for capabilities, and an id is given to a
task only in the step that spawns it.

Proved:
- the two models agree on who is live (`jI_stage_agree`);
- a live task's `TASK_ENDPOINT` is its endpoint (`jI_ep_agree`);
- a route's live or dying owner has the routed endpoint in `TASK_ENDPOINT` (`jI_unmask_own`), so every
  `IrqUnmask` the model allows, a dying owner's included, passes the kernel's own-endpoint check;
- every state reached is one `Sys6a` reaches (`jI_6a_reachable`).

`death_coupled` (`MISCIS/Proofs/Join.lean`) was factored out of `join_follows_cap_step` so a test can name IPC's
side of a death. `Tests/JoinIrqLife.lean` builds the first death through every layer (the supervisor faults on its
own core) and then its dying unmask (`dying_unmask`). `irq_kill_untied` and `irq_kill_refused` show an interrupt
kill with no death is a step of `Sys6a` and not of this model.

## What still does not hold (limitations item 28)

- That the kernel refuses nothing the model allows the other way. A task whose `TASK_ENDPOINT` names a route it
  does not own in the interrupt model is refused by the model, which only removes runs.
- The ids a spawn takes beyond the task's own endpoint are not matched to anything in the capability model, which
  has one endpoint per task.
- Like 107 and 108 it is a lockstep model beside `Sys6a`, not joined to them.
