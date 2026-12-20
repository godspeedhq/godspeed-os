# 108. Nothing proved that a wakeup is never lost between IPC and the scheduler (MISCIS-Lean)

**Status: FIXED (2026-12-12),** `7cf9f48c` on `feat/v1-groundwork`, pushed. `scripts/check.sh` audits 237
theorems at that commit, no axiom beyond `propext`, `Classical.choice` and `Quot.sound`.

## What was open

`verification/miscis-lean/docs/limitations.md` item 21: IPC's blocked states were not tied to the scheduler's
`blocked`. The two models agreed on which tasks are dead, and a task's own steps were made while a core was on it.
But nothing said that a task IPC releases from a wait is woken by the scheduler.

## The fix

`MISCIS/JoinBlock.lean`, `MISCIS/Proofs/JoinBlock.lean`, `Tests/JoinBlock.lean` (limitations item 27, proof
register J-27). The kernel's tie is not "waiting if and only if blocked":
- a receiver registers its wait before it blocks, and may be preempted between the two (`TASK_WAKE_PENDING`);
- a receiver may be woken with no message, and then looks again;
- a task blocks for reasons IPC does not know (a sleep, `Park`).

What the kernel holds is that IPC wakes every task it releases. The model records, as a ghost, whether IPC held a
task waiting when it blocked. A step is one step of the whole kernel with actors, followed by any number of the
scheduler's wakes; a task IPC releases that was blocked on IPC must be woken in it.

Proved: the scheduler never holds a task blocked on IPC that IPC has let go (`jb_blocked_waits`), and every
theorem of `Sys6a` still holds (`jb_6a_reachable`). `Tests/JoinBlock.lean` blocks the supervisor in `recv` and
wakes it with an interrupt (`woken`). `lost_wakeup_6a` and `lost_wakeup_refused` show the same delivery without
the wake is a step of `Sys6a` and not of this model.

The test needed one fixture change: `Tests/JoinReplyCap.lean` gives the supervisor a receive capability
(`mineRecv`), and `Tests/JoinSchedAct.lean` takes the matching extra case.

## What still does not hold (limitations item 27)

- That a blocked task is ever woken while IPC still holds it waiting: that is a liveness claim (item 6).
- Anything of the states between a release and its wake. The kernel makes both under one lock.
- The reason a task is blocked is the model's ghost. The kernel's form of it is `TaskState` (`BlockedOnRecv`,
  `BlockedOnSend`), and the requirement that IPC's releases bring their wakes is source-reviewed, not derived.
- It sits beside 107's model, not joined to it. A model with both ghosts is not built.
