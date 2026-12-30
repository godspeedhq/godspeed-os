# kernel/src/ipc/

Synchronous message passing (CLAUDE.md 8): the routing table of endpoints and their bounded queues
(`routing.rs`), the `Message` type, and the kernel name directory (`names.rs`, CLAUDE.md 6.1). No
`unsafe`. `routing_model.rs` and `names_model.rs` are host-test models only.

- **A message is copied by its length, not its size** (`Message::copy_from`): it is passed by reference and copied
  once into its place and once out. A slot outside the queue's indices keeps old bytes that nothing reads.
- **Send (8.4):** after the cap check, `routing::enqueue` hands back a blocked receiver to wake; on a full
  queue the sender is recorded as blocked, and a freed slot takes the oldest waiter's message first.
- **Call and reply (8.2, `docs/reply-design.md`):** `begin_call` numbers the call, the reply cap carries
  the number, and the reply lands in the endpoint's one-message reply place, outside the queue, only
  while that call is awaited.
- **Attachments (8.5, `docs/attachment-design.md`):** `attach.rs` says who may use one of the eight places for up to 64 KiB beside a
  call's message, and when; the bytes are in `memory/attach.rs`. A call takes a place before it sends, `Held` gives it
  back on every exit, and a `Claim` is one copy in progress. A task that dies gives up both (`task_gone`).
- **Death (8.6):** `kill_endpoint` marks the entry dead, bumps its generation and drains it; the kill path
  wakes blocked senders with `EndpointDead` and awaiting callers with `ReplyDead`.
- **Reply mailboxes** (`try_register_optional`) are refused once free slots fall to a reserve kept for primary
  endpoints; on board images the last services spawned may get none (`backlog/not_required/74`).

## Before changing it

- **Never print while holding `TABLE`**: every send on every core waits on it. Record, then log after.
  `TABLE` and `NAMES` are taken with `lock_irq`; `PENDING` only while `TABLE` is held.
- This is the IPC fast path: a change needs a benchmark (CLAUDE.md 20, 21).
- `tests/host-ipc` compiles the real `routing.rs`, `queue.rs`, `message.rs`, `endpoint.rs` and `names.rs`
  by `#[path]`, with its fixed defects kept as regressions (`tests/creusot` compiles `message.rs` and
  `queue.rs` too); `scripts/host_test_check.py` runs it on every build.
