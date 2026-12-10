# examples/upper

A pipe **filter**: receives text and sends it on with ASCII uppercased, from anywhere in a chain such
as `echo hi | upper | write /f.txt`. How pipes work: `docs/pipes.md`.

- **Input:** `gs::ipc::recv(&ctx)` on its own endpoint (spawn row flag `SPAWN_FLAG_REQ_RECV`). The
  kernel name directory records `upper` at spawn; the shell resolves it to route the upstream stage.
- **Transform:** into a fixed `[u8; 4096]` buffer, one message's worth (CLAUDE.md 8.5).
- **Output:** `gs::ipc::send_to` over `gs::ipc::peer_at(&ctx, 0)`, the cap the shell delegated; with
  none, the message is dropped.
- **End of stream:** a lone `0x04` (EOT) is forwarded unchanged, then it waits for the next stream.

The contract declares only `log_write`: the shell brokers both ends, so the filter has no standing
authority and fits any position in any chain (CLAUDE.md 3.1, Appendix D.3).

## When changing or copying it

- No global `stdin`/`stdout`: read with `gs::ipc::recv`, write to `peer_at(&ctx, 0)`.
- Never swallow EOT; downstream sinks would wait forever.
- Never grow the buffer; chunk a larger transform (CLAUDE.md 26.6.1).

## Tested by

The shell pipe self-checks in `osdev/src/shell_test.rs` (`echo ... | upper`,
`echo ... | upper | write`, `greet | upper | write`).
