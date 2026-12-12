# 107. The reply cap was a capability only below the whole joined kernel (MISCIS-Lean)

**Status: FIXED (2026-12-12),** `e878f496` on `feat/v1-groundwork`, pushed. `scripts/check.sh` audits 230
theorems at that commit, no axiom beyond `propext`, `Classical.choice` and `Quot.sound`.

## What was open

`verification/miscis-lean/docs/limitations.md` item 19. Its points (a), (b) and (d) were closed on 2026-12-11 in
`MISCIS/JoinReplyCap.lean` (item 24): there the reply cap is the capability model's capability, and a numbered
send never reaches a queue. But that model, `Sys3c`, sits beside `Sys3`, and the joins above it (`Sys4` to `Sys6`,
interrupts, scheduling, memory) were built on `Sys3`. So the whole kernel did not have the reply-cap theorems.

## The fix

`MISCIS/JoinAll.lean`, `MISCIS/Proofs/JoinAll.lean`, `Tests/JoinAll.lean` (limitations item 26, proof register
J-26). A state is the whole kernel with actors (`Sys6a`) and item 24's record of where each call's reply cap is.
A step either leaves the reply side alone (a pick, a scheduler or memory step), or is a step of `Sys3c` that the
whole kernel makes as a run of its own steps ending where `Sys3c`'s does. A `Call` is the capability model's
transfer of the reply cap and then IPC's call; a landing is the reply and then the spend.

Proved: every state reached is one `Sys6a` reaches (`jall_6a_reachable`) and one `Sys3c` reaches
(`jall_3c_reachable`); a reply lands only through its call's reply cap, which it spends
(`jall_land_through_reply_cap`, `jall_loc_holder`). `Tests/JoinAll.lean` runs boot, spawn, a call, the landing and
the return through every layer (`reach_A7`, `returned_all`, `landed_all`).

## What still does not hold (limitations item 26)

- Nothing is proved of the states inside a run that stands for one `Sys3c` step. The kernel makes a `Call`'s
  transfer and its queueing under one lock, `do_call`.
- That every step of the kernel has its step here is argued, not proved. Each kind is shown in the test, not as a
  theorem for every state.
- Item 24's allowances, where the model allows more than the kernel, carry over unchanged.
