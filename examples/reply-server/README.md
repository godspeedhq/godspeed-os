# Example: reply-server

The server half of request/reply, the shape of most real services (`services/fs`,
`services/block-driver`): own an endpoint, take a request, do the work, answer over the reply
capability the request carries, the server's only way back to the client. Its client is `examples/asker`.

| Step | Code |
|------|------|
| Own an endpoint | `SPAWN_FLAG_REQ_RECV` in its spawn row (`ipc_receive` in the contract states it) |
| Block for a request | `gs::ipc::recv(&ctx)` |
| Take the reply cap | `gs::ipc::take_sent_cap(&ctx)`, the one-shot cap the client embedded (CLAUDE.md 8.2, 8.5) |
| Compute the reply | an echo of the payload; real logic goes here |
| Reply, non-blocking | `gs::ipc::try_send_to(&ctx, reply_cap, &reply)` |
| Free the slot | `gs::cap::remove(&ctx, reply_cap)`, or every request leaks a cap-table slot |

`gs::ipc::reply` does the last two steps in one call (`examples/resource-server` uses it). A request
with no reply cap is logged and dropped, never a panic.

**The `b"HANG"` hook.** A request whose payload is exactly `HANG` is never answered: the reply cap is
removed and the client left blocked, so `osdev test reply-dead` can kill the server and check the client
wakes with `ReplyDead` (CLAUDE.md 8.6). Only `asker` sends it.

## Testing

`osdev test reply-server` (the `reply-test` build spawns reply-server, then asker) asserts
`reply-server: replied to a request` and asker's `echo OK`. No other build starts it.

## When changing it

- Never reply with a blocking `send`: two services block-sending to each other deadlock, and the kernel
  does not detect it (CLAUDE.md 8.9). The cost is that a reply to a full or dead client is dropped with
  an error; the server keeps serving.
- The contract has no `ipc_send`; there is no "reply to the sender".
- For several operations, put an operation code in the payload and branch on it.

See also: `examples/cap-grant` (embedded caps), `examples/ping` + `examples/pong`, CLAUDE.md 8.
