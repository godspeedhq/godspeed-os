# tests/qemu/identity/

Maps each identity test of CLAUDE.md 22 to the code that runs it. The cases are `TestSpec` entries in
the `TESTS` table of `osdev/src/validator.rs`, each naming its `spec_ref`; the in-OS side is the
`probe` service in identity modes. If any fails, the system is no longer the one the constitution
describes (CLAUDE.md 22.1).

## `osdev test identity`

| Case(s) | Spec | Kind (command sent on COM2) |
|---------|------|-----------------------------|
| `1A` / `1B` | Test 1 | `WatchSerial` / `WithBadTcb` |
| `2A`-`3B`, `5A`-`5B`, `7A`-`9B` | Tests 2, 3, 5, 7, 8, 9 | `WatchSerial` |
| `4A` / `4B` | Test 4 | `WatchSerial` / `WithRestart` (`KILL probe-4b-recv`) |
| `6A` / `6B` | Test 6 | `WithRestart` (`RESTART pong 1`) |
| `10A` / `10B` | Test 10 | `WithRestart` (`RESTART pong 2`) |
| `11` | Test 11 | `WithRestart` (`KILL block-driver`) |
| `15` | Test 15 | `WithRestart` (`KILL supervisor`) |
| `IR1A` / `IR1B` | CLAUDE.md 12.2, 12.3 | `WithRestart` (`FIRE_IRQ 33` / `FIRE_IRQ 34`) |

Tests 12, 13 and 14 have their own subcommands: `osdev test iommu`, `osdev test fs-restart` and
`osdev test file-cap` (`osdev/src/main.rs`, `osdev/src/shell_test.rs`). Timeouts are in each
`TestSpec`; the harness is described in `tests/qemu/harness/README.md`.

The suite builds once with `cmd_build_identity` (the supervisor's `identity-only` feature spawns pong,
ping and the identity probes, so `supervisor: ready` comes within seconds); `1B` builds its own
corrupt-supervisor kernel. Restart cases wait for `supervisor: ready`, or for the line that arms
their scenario, so a command never lands mid-spawn.

## Adding a case

Tests 1-10 each have a positive and a negative case (CLAUDE.md 22.5); 11 and 15 are single recovery
scenarios. Add a case here only if it pins an invariant of CLAUDE.md 3 or 6; a regression test for a
bug goes in the suite whose surface it exercises. A change that invalidates an identity test changes
the system and needs the constitution amended first (CLAUDE.md 22.1).
