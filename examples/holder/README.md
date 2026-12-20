# Example: holder

The client half of `examples/resource-server` (read that first): the service GIVEN a capability to a
resource it does not own, which proves the cap behaves like a real one (CLAUDE.md 7.3, 7.10).

| Property | What holder does | Log line |
|----------|------------------|----------|
| Use | invoke READ; the owner serves it | `holder: read OK` |
| Non-escalation | invoke WRITE on the read-only cap; the KERNEL refuses (`CapInsufficientRights`) | `holder: write denied (non-escalation)` |
| Revocable | send `OP_CLOSE` so the owner revokes, then READ again | `holder: revoked (CapRevoked)` |

holder takes the cap with `gs::ipc::recv` and `gs::ipc::take_sent_cap`, then calls `invoke`, which wraps
`ctx.resource_invoke` with a one-shot reply cap (`gs::cap::duplicate_once` of `gs::cap::self_grant`).
The kernel checks generation and right and routes the operation to the owner; holder never names it. A
revoked read arrives as `EndpointDead` or `CapRevoked`; holder accepts either.

## Testing

`osdev test resource-server` (the `resource-test` build) asserts all three log lines.

## When changing it

- On `Ok` the wait must be bounded (`gs::ipc::recv_within(INVOKE_SECS)`): an invoke is a send, so the
  kernel cannot wake holder with `ReplyDead` if the owner dies. The reply cap went with the send.
- On `Err` no reply is coming: do NOT `recv`, and remove the unused reply cap with `gs::cap::remove`.
- `invoke` is written out by hand to be visible; a real program should not copy it. `gs::file::File` is
  the wrapped form for files, and an ordinary program reads `gs::Error` rather than `gs::ipc::exact`.
- The contract has NO `ipc_send`: holder acts only through the cap it was given.

The production version is the shell's `fcap` against `services/fs` (`fc_invoke` in `services/shell`;
`osdev test file-cap`). See also: `examples/cap-grant`.
