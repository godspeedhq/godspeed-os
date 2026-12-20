# 109. Memory's own steps were not tied to the task a core is running (MISCIS-Lean)

**Status: FIXED (2026-12-12),** `d2bf23b6` on `feat/v1-groundwork`, pushed. `scripts/check.sh` audits 241
theorems at that commit, no axiom beyond `propext`, `Classical.choice` and `Quot.sound`.

## What was open

`verification/miscis-lean/docs/limitations.md` item 22. Memory agreed with IPC on who is live, and a core the
scheduler had on a task was one memory knew was running. But memory's own steps, a task's `AllocMem` and its own
stores, named no task, so the whole kernel allowed an allocation by a task no core had picked.

## The fix

`MISCIS/JoinMemAct.lean`, `MISCIS/Proofs/JoinMemAct.lean`, `Tests/JoinMemAct.lean` (proof register J-28; recorded
in limitations item 22 itself). Memory's steps now carry their actor (`MemAct`). An allocation and a store name
the task that makes them; a page loaded or a window granted at spawn is the kernel's, and a DMA write a device's,
and those name no task. The `mem` step of `Sys6a` needs a core on its actor.

Proved: a task that writes its memory or allocates is on its pinned core, and memory holds it running
(`j6a_mem_by`). `memAct_own` shows each such step is still a step of the memory model. In `Tests/JoinMemAct.lean`,
`untied_alloc` and `no_alloc_unpicked'` show an `AllocMem` before any core picks the task is a step of `Sys6` and
not of `Sys6a`; `alloc_on_core` reaches one on core 0. Every model built on `Sys6a` (107, 108, 110) has the tie.

## What still does not hold (limitations item 22)

The tie between cores runs one way, from the scheduler to memory, and the other way is not the kernel's.
Memory's `running` is "a core is running OR LEAVING it" (`CORE_LEAVING`), and the scheduler model has no leaving.
So a task memory holds running with no core on it is the leaving window, which only delays a reclaim. The
handshake model covers that window (limitations item 23, and 111).
