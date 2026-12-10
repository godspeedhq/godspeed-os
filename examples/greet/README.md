# examples/greet

A pipe **producer**: sends three text lines into a capability-mediated pipe, then yields forever. Run
it as `greet | upper` or `greet | write /f.txt`. How pipes work: `docs/pipes.md`.

It sends each line (with its own `\n`; the shell adds no separators) as one message with
`gs::ipc::send_to` over `gs::ipc::peer_at(&ctx, 0)`, the SEND cap the shell delegated at spawn, and
ends with a one-byte EOT (`0x04`). With no delegated cap it logs that and sends nothing.

There is no `stdout`: the contract declares only `log_write`, so `greet` can reach only the sink the
shell wired it to (CLAUDE.md 3.1, Appendix D.3). Its spawn row names `pong` solely for the shell's
`spawnwired` self-check (an `EXAMPLE_EXEMPT` entry in `scripts/contract_check.py`).

## When changing or copying it

- Never look up a consumer by name and send to it; let the shell broker the link.
- Always end with EOT, or a sink draining until EOT waits forever.
- Build each chunk in a fixed-size buffer (CLAUDE.md 26.6.1).
- A new producer must also be listed in the shell's `is_pipe_producer_service`
  (`services/shell/src/main.rs`).

See also `examples/upper` (a filter) and `examples/roster` (typed records).

## Tested by

The shell pipe self-checks in `osdev/src/shell_test.rs` (`greet | write`, `greet | upper | write`,
`greet | count`, `greet | match ...`).
