# Example: cap-grant

How one service gives another the right to do something: it hands over a capability and the kernel
moves it. No flag, no shared memory, no trusted-service list (CLAUDE.md 7.4, 7.6, 8.5).

| Step | Code | What happens |
|------|------|--------------|
| Hold a grantable cap | `gs::cap::self_grant(&ctx)` | our SEND\|GRANT cap to our own endpoint (the spawn row sets `SPAWN_FLAG_REQ_RECV`) |
| Copy it | `gs::cap::duplicate(&ctx, self_cap)` | same rights; rights never widen (CLAUDE.md 7.3) |
| Find the peer | `gs::cap::acquire(&ctx, "receiver")` | allowed because the spawn row grants `ACQUIRE_ANY` |
| Transfer | `gs::ipc::send_granting(&ctx, receiver, gift, &note)` | the kernel checks GRANT and moves the cap out of our table |

Without GRANT the kernel refuses (`CapNotGrantable`, reported as `Error::PermissionDenied`) and the cap
stays ours; any failed send leaves it ours, so reclaim it with `gs::cap::remove`. The receiver side:

```rust
let _carrier = gs::ipc::recv(&ctx);
if let Some(granted) = gs::ipc::take_sent_cap(&ctx) {
    let _ = gs::ipc::send_to(&ctx, granted, &Message::from_bytes(b"thanks"));
}
```

## Testing

`osdev test examples` (the `examples-test` build) only checks it starts. No `receiver` exists there, so
it logs `'receiver' not registered (expected when run standalone)`.

## When changing it

- The contract (`contracts/cap-grant.toml`) has no `ipc_send`: `ACQUIRE_ANY` has no contract key. The
  contract is for review; the spawn row is the grant (CLAUDE.md 13.6).
- Give away a copy and keep the original, so you can re-grant after the receiver restarts.
- `Ok` means queued, not acted on (CLAUDE.md 8.6). Run the three checks in CLAUDE.md 8.5 before
  sending any cap.

See also: `examples/resource-server` (minting), `examples/reply-server` (a cap as a reply channel).
