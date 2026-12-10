# Example: resource-server

MINT a capability for a resource your service owns: the mechanism that makes a file a capability
(CLAUDE.md 7.10). The kernel mints, validates, routes and revokes the cap and never learns what the
resource means. Capability examples in order: use (`examples/00-hello`, `examples/ping`), transfer
(`examples/cap-grant`), mint (here). Its client is `examples/holder`.

| Step | Code |
|------|------|
| Mint, READ \| GRANT | `gs::resource::mint(&ctx, gs::cap::READ \| gs::cap::GRANT)` returns `(resource_id, cap)` |
| Hand a copy over | `gs::cap::duplicate`, `gs::cap::acquire(&ctx, "holder")`, `gs::ipc::send_granting` |
| Drop our own cap | `gs::cap::remove`; the owner serves by the badge, as `fs` does |
| Serve | `gs::ipc::recv`, then `gs::resource::last_badge(&ctx)` gives the kernel-set `(resource_id, right)` |
| Check `op <= right` | the `needed & right == 0` test, on top of the kernel's own check |
| Answer | `gs::ipc::reply`, which also frees the one-shot reply cap |
| Revoke on `OP_CLOSE` | `gs::resource::revoke(&ctx, rid)`, a generation bump (CLAUDE.md 7.5) |

The protocol is one byte (`OP_READ`, `OP_WRITE`, `OP_CLOSE`); the reply is `OK` or `DENIED`. A message
with no badge is not an invocation: it is logged and ignored, and any cap it carried removed.

## Testing

`osdev test resource-server` (the `resource-test` build spawns holder, then resource-server) asserts
holder's three lines: `read OK`, `write denied (non-escalation)`, `revoked (CapRevoked)`.

## When changing it

- Minting needs `RESOURCE_MINT` in the supervisor's spawn row for the service; the contract's
  `resource_mint = true` only states it for review (CLAUDE.md 13.6, 14.1). Without it `mint` returns
  `Err(PermissionDenied)` and the service logs and parks. Keep row and contract in agreement.
- Non-escalation is checked twice, by the kernel (`CapInsufficientRights`) and by the owner. Keep both.
- `services/fs` is this shape grown up; the shell's `fcap` proves it (`osdev test file-cap`, CLAUDE.md
  22 Test 14).

See also: `examples/holder`, `examples/cap-grant`.
