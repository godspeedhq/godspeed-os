# kernel/src/task/

Tasks, spawn, death and the per-core scheduler (CLAUDE.md 9, 14). `mod.rs` spawns: the supervisor
directly (`spawn_supervisor`, and its respawn), every other task from the supervisor's `SpawnImage`
(`spawn_from_image`); it also holds the kernel stack pool, device classes and the privilege bits.
`scheduler.rs` holds per-task and per-core state, the 10 ms tick, blocking and waking, the kill path,
memory budgets, the power-off/reboot deadline, and the `current_task_*` accessors syscalls gate on.
Both are grandfathered `unsafe` floors (18.5): new `unsafe` goes in a permitted layer.

- **Spawn (14.1)** takes everything from the spawn request and reads no contract (13.6); it refuses any
  privilege the caller lacks (`privileges_caller_lacks`).
- **Placement** (`resolve_spawn_core`): the task goes on the core the request names, or the spawn
  fails with `PlacementInvalid`. Which core, a preference that is down or no core asked for, is the
  supervisor's choice (9.2, `backlog/fixed/130`); the kernel keeps no round-robin.
- **Death (6.2, 14.5)**: a fault, `Kill` and `Exit` all reach `scheduler::kill_task_by_slot` with a
  `Cause`. It releases the device and IRQ routes first, kills the endpoints, waits until no core is
  running or leaving the task (`core_still_using`), then frees. A `SPAWN_FLAG_WATCHED` task's death is
  reported to the supervisor; the supervisor's own death flags the kernel's respawn of it (6.2).

## Before changing it

- **A task that kills itself still has its page-table root installed**, so the root waits in
  `CORE_PENDING_PML4` until `drain_pending_kstack` runs after the core switched away.
- **A lock the timer ISR takes is masked everywhere**: `alloc_kstack` and `free_kstack` hold
  `KSTACK_USED` inside `without_interrupts`.
- **`SERVICE_CTX_VA` and the service context layout** must match `ServiceContextData` in
  `sdk/rust/src/service_context.rs`.
- **The kernel knows one service by name, the supervisor.** Grants, restarts and the display follow the
  spawn request (device kind, `SPAWN_FLAG_WATCHED`), never a name.
