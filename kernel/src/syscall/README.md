# kernel/src/syscall/

The syscall entry point. `dispatch.rs` holds `SyscallNumber`, the stable ABI and the full list of numbers,
and `syscall_handler(number, arg0, arg1, arg2)`, the one neutral entry every port's trap path calls. An
unknown number returns -1; a removed number is never reused. `dispatch.rs` is a grandfathered `unsafe`
floor (CLAUDE.md 18.5).

`python scripts/syscall_gate_check.py --report` prints every arm with its number, gate and handler. That
is the current list; this file does not repeat it.

## Validate a capability before acting (CLAUDE.md 3.1, 21)

Every arm reaches its resource only after one of three gates:

- **By slot**: `scheduler::current_task_lookup_cap(slot, Rights::X)`, for a syscall that takes a cap.
- **By holdings**: `scheduler::current_task_holds_resource(rid, Rights::X)`, for one whose arguments
  carry no slot (`Kill`, `Reboot`, `PowerOff`, `InspectKernel`'s gated queries, ...). It skips the
  generation check, so it is only for the stable resources (`kernel/src/capability/README.md`,
  `docs/introspection-capability.md`).
- **By ownership**: `IrqUnmask` (the IRQ is routed to the caller) and `ResourceRevoke` and `ResourceHeld` (the caller owns
  the delegated resource).

The only ungated arms act on the caller alone (`Yield`, `Exit`, `AllocMem` within its own budget, ...),
each listed with its reason in `ALLOW_UNGATED` in `scripts/syscall_gate_check.py`; ungated
`InspectKernel` queries are in `ALLOW_UNGATED_QUERY`.

## Adding a syscall

Add the number to `SyscallNumber` and a `handle_<name>` arm; gate first, with nothing that has a side
effect before the gate. Then record it in the gate checker and pin it in `COMMANDMENTS.baseline.toml`
(the `CLAUDE.md` beside this file lists what fails otherwise), and say in the change why it is mechanism
within the six responsibilities (CLAUDE.md 4.3), not a seventh.

## Untrusted arguments

Arguments are raw register values from user code. Never treat one as a kernel pointer: reach user memory
only through `arch::imp::read_user_bytes`, `write_user_bytes` and `validate_user_ptr`, which check the
range, and check cap slots and lengths before use.

Testing: fuzz tests F1, F2, F7 and the adversarial suite (CLAUDE.md 22.2) attack this file in QEMU; the
gate checker runs its own mutants on every build.
