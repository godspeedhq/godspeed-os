# examples/pong

The demo server of the first milestone (CLAUDE.md 23), paired with `examples/ping`. It logs
`pong: ready on core N`, then loops on `gs::ipc::recv`, logging `pong: received "..."` per message.
It sends nothing and holds no state, so a restart reconstructs nothing.

- **Placement is preferred, not pinned.** The contract has no `[placement]`; the supervisor's spawn
  row prefers core 1 and falls back to core 0 (an `EXAMPLE_EXEMPT` entry in
  `scripts/contract_check.py`). `osdev restart pong --core 2` moves it; `ping` never learns the core
  (CLAUDE.md 3 invariant 11, 9.2).
- **It does not register itself.** The kernel name directory records `pong` at spawn and re-points it
  on every restart (CLAUDE.md 14.2).
- Spawned before `ping` (see `examples/ping/README.md`); on `bare-metal`, `spawn pong` from the shell.

## Strings the identity tests match (`osdev/src/validator.rs`)

| String | Test |
|--------|------|
| `pong: ready on core` | 9A |
| `pong: received` | 9A |
| `pong: ready on core 2` | 10A |
