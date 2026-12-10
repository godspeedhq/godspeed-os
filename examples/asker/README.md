# Example: asker

The request/reply CLIENT, the other half of `examples/reply-server` (read that first). asker sends
reply-server a request, blocks for the answer, and checks the answer echoes what it sent. The whole
round-trip is one call:

```rust
gs::call::request_within(&ctx, "reply-server", &request, ASK_SECS)   // Ok(reply) | Err(gs::Error)
```

`stdlib/rust/src/call.rs` does it over the kernel's `CallDeadline` (CLAUDE.md 8.2): a one-shot reply
cap is embedded in the request and the reply matched to it, leaving other messages queued.

| Outcome | Meaning |
|---------|---------|
| `Ok(reply)` | the server answered |
| `Err(PeerDied)` | the server died holding the request (`ReplyDead`, CLAUDE.md 8.6); it may have acted, so NOT re-sent |
| `Err(OutcomeUnknown)` | no reply before the deadline; it may have acted, so NOT re-sent |
| `Err(Unreachable)`, `Err(Busy)` | the request never left; nothing happened |

A server restart before the request arrives is handled inside `request_within` (it reacquires and
sends once more). On any error asker calls `gs::cap::reacquire` and tries again next turn (CLAUDE.md 14.3).

## Testing

`osdev test reply-server` (the `reply-test` build) passes when asker logs
`asker: reply = <N> (echo OK)`. On its third turn asker sends `b"HANG"`, which the server never answers,
and waits up to `HANG_SECS` (600 s); `osdev test reply-dead` kills the server then and checks asker
logs `asker: HANG woke with no reply` (the library reports `PeerDied`) rather than hanging. The long deadline is deliberate: it cannot expire inside the test and
pass for the kernel's wake.

## When changing it

- Check what comes back: a reply arriving is not a correct reply.
- Blocking on the request is safe only because the server replies with a non-blocking send (CLAUDE.md 8.9).
- If retrying your operation is safe, the caller may reacquire and ask again after `PeerDied`;
  `request_within` will not. `services/fs` is the production version of both halves.

See also: `examples/ping` + `examples/pong` (one-way IPC).
