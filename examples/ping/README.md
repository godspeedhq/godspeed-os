# examples/ping

The demo client of the first milestone (CLAUDE.md 23), paired with `examples/pong`. Pinned to core 0,
it sends a counter to `pong` with `gs::ipc::try_send` on every tick, then `gs::task::yield_now`, and
logs `ping: sent 20 messages` once. It survives `pong` restarting.

## The restart pattern (CLAUDE.md 14.2, 14.3)

- `gs::Error::Unreachable`: `pong` died or its name does not resolve, and nothing was sent.
  `gs::cap::reacquire(&ctx, "pong")` gets a fresh cap from the kernel name directory, on whatever core
  `pong` now runs. A failed reacquire is logged and retried next tick.
- `gs::Error::Busy`: `pong` is alive with a full queue; nothing to repair.

`try_send`, not a blocking send, so a restarting `pong` never blocks it. The reacquire is allowed only
because the contract's `ipc_send = ["pong"]` and the spawn row name `pong` as a peer.

## Spawning

The supervisor spawns `pong`, then `ping` (ping's cap to pong is wired at spawn), in every build
except `bare-metal`, `idle-only`, `bp2-only` and `perf-iso`. On `bare-metal`, run `spawn pong` then
`spawn ping` in the shell.

## Strings the identity tests match (`osdev/src/validator.rs`)

| String | Test |
|--------|------|
| `ping: sent 20 messages` | 8B |
| `ping: pong endpoint dead, reacquiring via the kernel name directory` | 6B, 10B |
| `ping: pong cap reacquired, resuming` | 6B, 10B |
