# 111. The kill-and-claim handshake model was not joined to the scheduler model (MISCIS-Lean)

**Status: FIXED (2026-12-12),** `294928ef` on `feat/v1-groundwork`, pushed. `scripts/check.sh` audits 259
theorems at that commit, no axiom beyond `propext`, `Classical.choice` and `Quot.sound`.

## What was open

`verification/miscis-lean/docs/limitations.md` item 23. `MISCIS/Handshake.lean` steps the switch-in and the kill
path one memory access at a time, and proves the killer never frees a task a core is still on (`handshake_safe`,
SMP-L3). The scheduler model (`MISCIS/Sched.lean`) claims a task for a core in one step (assumption A20). Nothing
tied the two.

## The fix

`MISCIS/JoinHandshake.lean`, `MISCIS/Proofs/JoinHandshake.lean`, `Tests/JoinHandshake.lean` (limitations item
29, proof register J-30). Each handshake state is read as a scheduler state:
- `p` and `n` are two slots pinned to core 0;
- a slot is in use until the killer frees it;
- core 0's CORE_CURRENT is `n` from the re-read that confirms the claim on, and `p` before it;
- a task the scheduler would call Running with no core on it is Ready.

Proved: every step the kernel's code allows is zero, one or two scheduler steps (`refine_step`). The claim is
`pick` at the re-read; the store of Dead is `kill` then `tidy`; the free is `release`, its guard (no core on the
slot) met (`free_is_release`). The start is reached from boot (`sch_init`), so every handshake state is a
scheduler state reached from boot (`handshake_sch_reachable`), and the scheduler model's theorems hold of it
(`handshake_cur_valid` is one). A20's one-step claim is thereby a proved abstraction of the access-by-access one,
for this race. `docs/assumptions.md` A20 says so.

In `Tests/JoinHandshake.lean`, the kernel's run that frees `p` after the core has left it is a scheduler run
(`good_reachable`, `good_state`). The code without the re-read reaches a state with core 0 on a released slot,
which no run of the scheduler model reaches (`bad_unreachable` in that file; `Tests/Capabilities.lean` has an
unrelated theorem of the same name).

## What still does not hold (limitations item 29)

- The scheduler model has no CORE_LEAVING. It cannot see the core still on `p`'s stack after the re-read, and
  would allow a release of `p` there that the handshake never takes. That window is `handshake_safe`'s alone,
  which is why the handshake model stays beside the scheduler's, not inside it.
- The join is for the handshake's one core, one claim and one killer (limitations item 23), and is not carried
  up into `Sys5` or `Sys6`, whose scheduler steps stay whole.
- Weak memory, as item 23 records: the model assumes the SeqCst accesses the code makes.
