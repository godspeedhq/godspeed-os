# 128. One core or many: the same system, and nothing proves it

**Status: CLOSED (2026-12-14).** Raised by the operator the day contract placement became enforceable
(`backlog/fixed/01`): "Godspeed should be able to run on 1 core as easily as very many cores".

## What is wrong

Since `backlog/fixed/01`, a contract can REQUIRE a core (`core = N`), and a machine without that core refuses the
service with `PlacementInvalid`. That is the rule CLAUDE.md 9.2 states, and it is right for a service that cannot run
elsewhere. But it gives the system a new way to be different on a smaller machine, and nothing stops a SYSTEM service
from using it:

- **No gate.** A built-in contract that said `core = 2` would pass every check, and a one-core or two-core machine
  would boot without that service. CLAUDE.md 11.3 says a machine whose APs do not come up "runs as single-core", which
  means the same system on fewer cores, not a smaller system.
- **No test of the system's shape across core counts.** `C1B` (`osdev test chaos`) boots one core and checks only
  `supervisor: ready`. Nothing checks that a one-core boot starts the same services as a four-core boot, or that a
  boot with more cores than any contract names does.
- **A silent cliff past 64 cores on x86.** The timer tables (TIMER_MODE and TIMER_LAST_FIRED, until this item) in `kernel/src/arch/x86_64/boot.rs`
  are fixed 64-entry tables, so a core numbered 64 or more is never checked for a starved timer, the guard found on
  the T630 on 2026-10-08, and nothing says so. IRQ_COUNT and IRQ_LAST_VEC in `arch/x86_64/mod.rs` stop counting
  at the same place; that is a diagnostic, and its comment says so.

## What is true already (read 2026-12-14)

- The core count is discovered at boot and every per-core arena is sized from it (`smp::percpu`, `PerCore`).
- Every built-in that names a core PREFERS it (`prefer_core`), except `ping` (`core = 0`, a test example), and core 0
  exists on every machine.
- Each port's ceiling is said at boot, not silent: x86 starts no core whose APIC id is past 255 (`needs x2APIC`);
  riscv64 starts at most four secondary harts (`more harts than reserved stacks`); the Pis have four cores, which is
  the board.

## The fix

1. **A gate.** `scripts/contract_check.py` fails a built-in contract or a spawn row that REQUIRES a core other than
   0: the system must start whole on one core (CLAUDE.md 11.3). A service that wants a particular core says
   `prefer_core`. An installed package may still require one; refusing it on a machine without that core is the
   package's own stated choice.
2. **A test of the system's shape.** `osdev test cores` boots the daily image at `-smp 1`, `4` and `16`, types
   `status` at each prompt, and fails unless every boot reaches the prompt, runs the same set of services, and
   prints no `PlacementInvalid`.
3. **No silent cliff on x86.** The timer tables become per-core arenas sized from the core count, as every other
   per-core table is, so the starvation guard covers every core x86 can start. Before the arenas exist only the
   boot core runs, and it is treated as today's "unset". The IRQ diagnostic follows, for the same reason.

## Not in this item, recorded (26.7)

- x86 past APIC id 255 needs x2APIC; riscv64 past five harts needs its secondary stacks allocated rather than taken
  from a four-slot arena. Both are said at boot. Neither board this project runs on reaches either.
- `riscv-single-hart` remains a build flag that forces one hart on the VisionFive, whose firmware cannot be told to
  report fewer. It is a diagnostic and does not change what the system is on one core.

## Closed 2026-12-14

All three built, in QEMU:

- `scripts/contract_check.py` fails a contract in the tree that requires a core other than 0; shown to fire by
  setting `events` to `core = 2`.
- `osdev test cores`: PASS, the same 13 services on 1, 4 and 16 cores, none refused for its core.
- The x86 timer and interrupt tables are per-core arenas (`boot::TIMER`, `IRQ_DEBUG`); `osdev test identity`
  25 passed, and `kinds`, `audio` and `driver-packages` all passed on the same tree.

CLAUDE.md 9.2 records the rule. The x86 arena change is in every x86 boot, so the next T630 card covers it.
