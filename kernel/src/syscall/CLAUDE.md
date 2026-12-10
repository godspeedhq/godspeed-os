# kernel/src/syscall/ - edit-time traps

- Gate every arm with `current_task_lookup_cap`, `current_task_holds_resource` or an ownership check, or list it in `ALLOW_UNGATED` with a reason, or `scripts/syscall_gate_check.py` fails (S2; CLAUDE.md 21).
- Put no call with a side effect before an arm's gate, and make a failing gate return, or `syscall_gate_check` fails (S3, S4).
- Gate on a constant `Rights::X`; a right computed at runtime needs an `ALLOW_RUNTIME_RIGHT` entry or `syscall_gate_check` fails (S5).
- An error path that returns 0 or discards a result (`Err(..) => 0`, `let _ = ...`) needs an `ALLOW_ZERO` entry, or `syscall_gate_check` fails (S8).
- After a deliberate gate change, regenerate `GATE_PIN` with `python scripts/syscall_gate_check.py --print-pin`, or it fails (S9).
- A new syscall needs its name and number under `[kernel.syscalls]` in `COMMANDMENTS.baseline.toml`, or `scripts/commandments.py` fails (I-syscalls; CLAUDE.md 4.3).
- A new `InspectKernel` query goes in `introspect_queries` there (and `introspect_ungated` plus `ALLOW_UNGATED_QUERY` if ungated), or both checkers fail.
- Add no `unsafe` to `dispatch.rs`: it is a grandfathered floor and `scripts/unsafe_check.py` fails if the count rises (CLAUDE.md 18.5). Put it in `arch/` or `memory/`.

More: README.md in this directory.
