# kernel/src/invariants/

Runtime checks of constitutional invariants (CLAUDE.md 3), one function each in `assertions.rs`. They run
in release builds: if one fires, the system is in a state the constitution says cannot exist, and a panic
is the right response (CLAUDE.md 25).

| Function                            | Pins       | Called from |
|-------------------------------------|------------|-------------|
| `assert_no_mid_execution_migration` | 3.11, 9.1  | `task/scheduler.rs`, before every switch to a ring-3 task |
| `assert_cap_table_consistent`       | 7.8        | `syscall/dispatch.rs`, after `Kill` and in `Exit` |

`assert_cap_table_consistent` panics only on the caller's own table. Other tables are read without a lock
while their owners change them, so a violation there is logged, not fatal: a userspace `kill` must never
be able to panic the kernel.

## Adding one

Only for a check that is cheap where it is called and can actually fail; a walk of global state on a hot
path belongs in the test suite (CLAUDE.md 22). Name the section it pins in its doc comment, call it from
the path it guards, add a row above, and add a test that would catch the violation.
