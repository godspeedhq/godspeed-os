# examples/00-hello

The minimal GodspeedOS service: it holds one capability (`log_write`), logs a line, and yields
forever. To write your first service, copy this folder and grow it.

| File | Role |
|------|------|
| `Cargo.toml` | depends only on `godspeed` (`stdlib/rust`), imported as `gs` |
| `build.rs` | links against `services/user.ld` with entry point `service_main` |
| `contracts/hello.toml` | what the service asks for (here only `log_write`) |
| `src/main.rs` | `service_main(ctx: ServiceContext) -> !`, called by the kernel at spawn |

Everything the service can do goes through `ctx`; there are no ambient globals (CLAUDE.md 3.1, 7).

## When changing it

- **Keep `#[no_mangle]` on `service_main`.** Without it the entry address is `0` and the service
  faults silently at spawn. If a new service never logs its first line, check this first.
- Keep `#![deny(unsafe_code)]`, with the one `#[allow(unsafe_code)]` on the entry symbol only
  (CLAUDE.md 18.2).
- Calling what you did not declare fails, correctly: `gs::ipc::try_send` here returns
  `gs::Error::Unreachable`. Add the grant; never work around the check.
- No `static mut`; state lives on the service's stack (CLAUDE.md 3, invariant 9).
- Use `gs` where it has the call (`gs::task::yield_now(&ctx)`, not `ctx.yield_cpu()`);
  `scripts/one_way_check.py` ratchets raw calls.

## The contract

A build-time declaration, not what the kernel reads (CLAUDE.md 13.6): the grant is the service's row
in the supervisor's `IMAGES` table (`services/supervisor/src/main.rs`), reconciled with the contract by
`scripts/contract_check.py`. No `[placement]` means round-robin; `core = N` is strict (CLAUDE.md 9.2).
Keys: `contracts/schema/service.schema.json`. To adapt: add the minimum to the contract and the spawn
row, then handle `gs::Error::Unreachable` (reacquire with `gs::cap::reacquire`) and `gs::Error::Busy`.

Next: `examples/ping` and `examples/pong` (IPC), `examples/cap-grant` and `examples/resource-server`
(capabilities you hand out), `examples/driver-skeleton` (hardware).

## Test

`osdev test examples` boots the examples (supervisor feature `examples-test`) and checks for
`hello: starting` on serial.
