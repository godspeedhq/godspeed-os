# 107. Five MISCIS-Lean models were joined only partly, and their gaps were recorded, not closed

**Status: FIXED (2026-12-12),** five commits on `feat/v1-groundwork`, all pushed: `e878f496`, `7cf9f48c`,
`d2bf23b6`, `dc94e0ee`, `294928ef`. `scripts/check.sh` audits 259 theorems, no axiom beyond `propext`,
`Classical.choice` and `Quot.sound`.

## What was open

`verification/miscis-lean/docs/limitations.md` recorded five places where two models of the kernel ran side by
side without being tied to each other:

1. Item 19: the joins above the reply side (`Sys4` to `Sys6`) were built on `Sys3`, not on `Sys3c`, where the
   reply cap is a capability of the capability model. So the whole kernel did not have the reply-cap theorems.
2. Item 21: IPC's blocked states were not tied to the scheduler's `blocked`.
3. Item 22: memory's own steps (`AllocMem`, a task's stores) were not tied to the task a core is running.
4. Item 20: the interrupt model's life steps were not one for one with spawn and death, and an `IrqUnmask` by a
   dying owner was allowed whatever the kernel's endpoint record then said.
5. Item 23: the access-by-access kill-and-claim handshake was not joined to the scheduler model, where the claim
   is one step (assumption A20).

## The fix

Each gap is a model, its proofs and a test run, in `verification/miscis-lean/`:

| Gap | Commit | Files | Proof register |
|-----|--------|-------|----------------|
| 1 | `e878f496` | `MISCIS/JoinAll.lean`, `Tests/JoinAll.lean` | J-26, limitations item 26 |
| 2 | `7cf9f48c` | `MISCIS/JoinBlock.lean`, `Tests/JoinBlock.lean` | J-27, limitations item 27 |
| 3 | `d2bf23b6` | `MISCIS/JoinMemAct.lean` (`MemAct`), `Tests/JoinMemAct.lean` | J-28, limitations item 22 |
| 4 | `dc94e0ee` | `MISCIS/JoinIrqLife.lean`, `Tests/JoinIrqLife.lean` | J-29, limitations item 28 |
| 5 | `294928ef` | `MISCIS/JoinHandshake.lean`, `Tests/JoinHandshake.lean` | J-30, limitations item 29 |

The proofs for each are in `MISCIS/Proofs/` under the same name.

1. The reply-cap theorems hold of the whole kernel with actors (`jall_6a_reachable`, `jall_3c_reachable`,
   `jall_land_through_reply_cap`).
2. No wakeup is lost: the scheduler never holds a task blocked on IPC that IPC has let go (`jb_blocked_waits`).
   `lost_wakeup_6a` and `lost_wakeup_refused` show a delivery without the wake is a step of `Sys6a` and not here.
3. A task that writes its memory or allocates is on its pinned core, and memory holds it running (`j6a_mem_by`).
4. Interrupt life is one for one with spawn and death (`jI_stage_agree`, `jI_ep_agree`). A route's live or dying
   owner has the routed endpoint in `TASK_ENDPOINT` (`jI_unmask_own`), so its unmask passes the own-endpoint check
   in `handle_irq_unmask` (`kernel/src/syscall/dispatch.rs`). `death_coupled` (`MISCIS/Proofs/Join.lean`) names
   IPC's side of a death, and `dying_unmask` runs the first death through every layer.
5. Every interleaving of the handshake is a run of the scheduler model from boot (`refine_step`,
   `handshake_sch_reachable`). The claim lands as the scheduler's `pick` at the re-read, and the free as its
   `release` with no core on the slot (`free_is_release`). `bad_unreachable` in `Tests/JoinHandshake.lean` shows the code without the re-read
   reaching a state the scheduler model never does.

## What still does not hold (recorded in `docs/limitations.md`)

- Items 26, 27 and 28 are lockstep models beside `Sys6a`, each extending it, not a replacement for it.
- Item 22: the reverse core tie is not the kernel's. Memory holds a task running through the `CORE_LEAVING`
  window with no core on it.
- Item 29: the scheduler model has no `CORE_LEAVING`, so the window after the re-read, with the core still on the
  old task's stack, is covered by `handshake_safe` alone.
- Method limits, not gaps, and left for the operator to decide: liveness, weak memory, and the `do_call` refactor,
  which needs a benchmark first. The remaining open MISCIS work is `backlog/104`.
