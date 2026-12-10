# examples/

Small, working services that each teach one pattern, and why the architecture asks for it. Each folder is a
complete crate with a contract; its `README.md` explains the pattern, the Commandments behind it and what not to
do (`stdlib-hello` explains itself in the header of `src/main.rs`). They are written on `gs`, the standard library.

## Reading order

1. `00-hello` - the anatomy of a service: `Cargo.toml`, `build.rs`, the contract, `service_main`.
2. `stdlib-hello` - real work through `gs::fs`: write a file larger than one IPC message and read it back.
3. `ping` / `pong` - one-way cross-core IPC, and reacquiring a peer by name after it restarts.
4. `reply-server` / `asker` - request and reply, and the deadlock rule (CLAUDE.md 8.9).
5. `cap-grant` - moving authority: transferring a capability with the GRANT right.
6. `resource-server` / `holder` - minting authority: a delegated resource capability (CLAUDE.md 7.10).
7. `greet` -> `upper` -> `roster` - pipes: a producer, a filter and a typed-record producer.
8. `counter` - state that survives a restart: persist to `fs`, recover on spawn.
9. `driver-skeleton` -> `e1000` - a driver as an ordinary, restartable, `unsafe`-free service.

Together they cover a service, both IPC directions, the three capability operations (use, transfer, mint),
composition, state across restart and hardware. Past them, CONTRIBUTING.md "Learn from a real change" points at
full-size code in the tree.

## What runs them

| Example | Run by |
|---|---|
| `ping` / `pong` | `osdev test identity` |
| `counter` | `osdev test counter` |
| `reply-server` / `asker` | `osdev test reply-server` |
| `resource-server` / `holder` | `osdev test resource-server` |
| `greet` / `upper` / `roster` | the shell, whenever a pipe names them (`osdev test shell`, `selfcheck`) |
| `00-hello`, `stdlib-hello`, `cap-grant`, `e1000`, `driver-skeleton` | `osdev test examples` |

The last five also run on the other ports: build with `--examples` (`py scripts/arm_build.py --release --examples`,
and the same flag on `pi4_build.py` and `riscv_build.py`), then boot with the matching `*_run.py`. Without the
flag the board images are unchanged.

**Two gaps.** In `osdev test examples` the two drivers are granted no device, so only their degrade path runs:
granting `e1000` the NIC would put two drivers on one controller. `nic-driver` exercises the same register
path on every boot. And `cap-grant`'s transfer has no receiver there; `resource-server` granting to `holder`
covers it.

Every example, like every service, is expected to survive `chaos max-carnage`.
