# Replies that reach their caller: two decisions

**Status: decided 2026-12-08 - the operator chose B and B - and built on `fix/reply-tag`; the hardware card is owed ("Built", at the end).** Written for the decision: Two defects in how a `Call` gets its
reply were found by MISCIS-Lean and machine-checked there (on the `feat/miscis-lean` branch: its discovery report, items 26
and 27, and "A Call's reply cannot enter a full queue"). Both are recorded rather than fixed because the repair is a
design choice. This note puts the choices side by side. Both must be settled before the v1 soak (`backlog/71`), because
the repairs change how `gs::call` behaves at its edges.

## What is wrong today

**1. A reply is matched by who sent it, not by which call it answers.** CLAUDE.md 8.2 says `call` dequeues "the REPLY
specifically (matched to the reply cap)". The kernel does not look at the reply cap. `call_dequeue` takes the oldest
message in the caller's mailbox whose sender endpoint and generation are the target's (the reply lookup in `ipc/routing.rs`,
`MessageQueue::dequeue_matching`). Three things follow:

- **A late reply answers the wrong call.** A `CallDeadline` gives up; the server answers after all; the caller's next
  call to the same server takes that old answer as its own (a reachable run in the Lean reply model).
- **An ordinary message is taken as the answer.** Anything the server sends the caller that is not the reply (a
  notice, an event) matches too (also a run in the reply model).
- **A worker's reply is never taken.** CLAUDE.md 8.2 (amendment 2026-11-01) says a reply cap "may still be MOVED, so a
  server can hand a request to a worker". The worker's reply is stamped with the WORKER's endpoint, so it never
  matches: the caller waits until its deadline, or with plain `Call` until the server dies, and then reports
  `ReplyDead` with its answer sitting in its mailbox (a run in the reply model).

Today the protocols work around the first two by hand: `fs` tags its block requests so it can tell its answers apart,
and the SDK's abortable request drains its reply mailbox before each call. No in-tree service moves a reply cap, so the
third breaks nothing yet. A contributor writing a new protocol would have to know all of this.

**2. A reply sent into a full mailbox is lost.** `gs::ipc::reply` uses `try_send`, as it must (a server must never
block on a client, 8.9), so a reply to a mailbox already holding 16 messages is refused. The reply cap is removed
either way, so the server cannot retry. The caller searches only its queue, so it waits until its deadline, or with
plain `Call` until the server dies (a run in the Lean mailbox model, which
proves it stays lost). It needs the
caller's mailbox to be full of other traffic: a service that awaits replies on the endpoint its clients send to, or a
mailbox filled with late replies from problem 1.

## Decision 1: how a reply is matched

| | **A. Narrow CLAUDE.md 8.2** | **B. A per-call tag in the kernel** |
|---|---|---|
| What changes | The sentence says what the code does: a reply is the oldest message from the target's current incarnation. The worker sentence is withdrawn. | Each `Call` stamps its reply cap with a fresh number; a send on that cap carries it; the caller takes only a message carrying its current number. |
| Late reply | Still answers the next call; each protocol tags its own requests | Never matches; dropped when the caller next dequeues, so it cannot fill the mailbox |
| Ordinary message from the server | Still taken as the answer | Never taken as the answer; stays queued for the ordinary receive |
| Worker reply | Not supported (sentence withdrawn) | Works: the tag travels with the moved cap |
| Kernel cost | None | One `u32` on `Capability` (0 on every ordinary cap), a per-task counter and awaited number, one compare at dequeue in place of two |
| Proof | IPC-L5 is proved for the narrowed text as it stands | The Lean reply model already has the reply-cap holder; the theorem becomes "a `Call` returns only the reply to that call" |

**How B works, in detail.**
- When `Call` embeds the caller's reply cap, the kernel sets the cap's `call` field to the next number from the
  caller's per-task counter (never 0) and records that number as the one the caller awaits, beside `CALL_AWAIT_EP`.
- The cap is `ONCE`, so it cannot be copied (8.2, amendment 2026-11-01). It can be moved, and the number moves with it.
  There is always exactly one holder.
- A send on a cap whose `call` field is set stamps the message with it. Like `sender_ep`, the stamp is kernel-internal
  and never crosses to user space, so the ABI does not change.
- `call_dequeue` takes the oldest message carrying the awaited number. A queued message carrying an older number of
  this caller's is a reply to a call that is over: it is dropped there, and the drop is logged (rate-limited, like
  the other IPC refusals).
- **`ReplyDead` is unchanged: it fires when the called target dies.** If a server hands the cap to a worker and then
  dies, the caller gets `ReplyDead` even though the worker might still answer, and that answer is dropped by its number.
  That is a loud failure, not a hang. Waking the caller exactly when the cap's last holder dies would need the kernel to
  follow the cap through queues, tables and pending transfers; that is not proposed.
- The counter is per task and 32 bits. A reply would have to sit unread for four billion of one task's calls to be
  mistaken for a current one. It is reset when a slot is reused, as D37 resets the slot's other call records.

**The cost, honestly.** `Capability` is 16 bytes today (a `u64`, a `u8`, a `u32`). A `u32` more makes it 24, so every
capability table and every message's capability array grows. The estimate is about 115 KiB across the 224 task tables
of 64 slots, and less in the queues; the real figure is measured when it is built. The Kani and Creusot harnesses and
the Lean models that describe a capability all have to follow.

**Recommendation: B.** It makes the constitution's sentence true instead of narrowing it, it lets every protocol drop
its hand-made tags, and it is what a contributor will assume `call` already does. A is honest but leaves the trap in
place for every new protocol.

## Decision 2: a reply when the mailbox is full

| | **A. Leave it, and say so** | **B. Room for the awaited reply** | **C. Retry in the library** |
|---|---|---|---|
| What changes | CLAUDE.md 8.6 gains a row: a reply refused by a full mailbox is lost, and the caller's deadline is its bound | Each endpoint keeps one place outside its 16 for the one reply its owner's `Call` awaits. Only a message carrying the awaited number (decision 1 B) may use it | `gs::ipc::reply` retries `try_send` for a bounded time before giving up |
| Lost reply | Still lost | Never lost: a task has at most one call in flight, so one place is always enough | Lost if the mailbox stays full |
| Server cost | None | None: the send never blocks | Up to the retry bound per reply, and a server answering many clients stalls on the slowest |
| Kernel cost | None | One message per endpoint: 96 endpoints of about 4.2 KiB, about 400 KiB on every port. The queue bound becomes "16, plus the one reply a blocked `Call` awaits" | None |
| Needs | Nothing | Decision 1 B | Nothing |

Blocking the replier until there is room is not an option: it lets any client stall a server by filling its own
mailbox, which is the deadlock 8.9 forbids.

**Recommendation: B**, built after decision 1 B. The memory is real but bounded and fixed, and the guarantee is
absolute rather than probable. C puts a policy (how long to retry) in a library, still fails, and costs the server; A is
honest but leaves `gs::call` reporting a timeout for a request the server answered.

## What it would take, if both are B

1. **The tag** (decision 1 B): the kernel change, host tests in `tests/host-ipc` for the three runs above (late reply,
   ordinary message, worker), the Lean reply model updated and the three runs turned into proofs that they cannot happen.
2. **The reply place** (decision 2 B): the kernel change, a host test filling a mailbox and showing the reply still
   delivered, and the Lean mailbox model turned from a counterexample into a proof.
3. **CLAUDE.md**: an 8.2 amendment for the tag and the worker pattern, and an 8.5 amendment for the queue bound. Both are
   IPC mechanism the kernel already owns, so MISCIS is unchanged.
4. **A benchmark before and after** (20): B1, B2 and B9 in QEMU on the same machine right before the change and right
   after, and BP1 on the T630. The expectation is no measurable change; a change outside the noise is reported, not
   explained away.
5. **QEMU suites, then a card on all five boards.**

None of this changes the surface v1 covers (`docs/compatibility.md`): the kernel and the SDK are outside it, and
`gs::call` only stops returning answers to the wrong question.

## Built (2026-12-08)

Both B's, as above, with one change the build found. **The kernel makes the reply cap one-shot instead of requiring
it to be.** `driver-packages` installs two USB driver packages that were built and signed before reply caps were
one-shot (CLAUDE.md 8.2, amendment 2026-11-01), and they pass an ordinary cap: requiring `ONCE` refused every call they
made (`call: godspeed/kind-usb refused ...`, 4 of 38 checks failed). `ONCE` only takes authority away, so the kernel
now sets it on the numbered copy it sends, and refuses only a reply cap that names another endpoint than the one the
call waits on, which nothing in the tree or in those packages does. The refusal is said in the log.

**What it costs, measured.** On the host, `Capability` is 24 bytes (16 before) and a table slot, `Option<Capability>`,
is 32 (24 before); a `Message` is 4,272 bytes (40 more: the wider capability array and the `call` number). So the 224
task tables of 64 slots grow by about 112 KiB, the 96 queues of 16 and the 224 blocked-send records by about 70 KiB,
and the 96 reply places add about 400 KiB: **about 580 KiB of kernel memory on every port.**

**The benchmark, before and after** (`osdev test perf`, QEMU TCG on the same machine, cycles, two runs each):

| | before 1 | before 2 | after 1 | after 2 |
|---|---|---|---|---|
| B1 same-core round trip, p50 | 1,284,668 | 996,368 | 1,185,956 | 1,027,410 |
| B2 cross-core round trip, p50 | 5,400,045 | 2,542,354 | 6,169,750 | 2,862,681 |
| B4 cap validation | 114,094 | 79,800 | 107,240 | 70,728 |
| B7 cap table | 15,572 | 46,320 | 17,316 | 41,186 |
| B9 4 KiB message copy | 680,447 | 553,512 | 581,846 | 628,489 |

Two runs of the SAME kernel differ by up to 3x (B7) under emulation, so these say only that nothing moved by more than
the noise; B2's first after-run is above both before-runs, inside a spread of 2x. They cannot show a small cost. The
T630's BP1 on the hardware card is the number that can, and it is owed with the card.

**Verified.** Host tests `tests/host-ipc/tests/t12_reply_finds_its_call.rs` (six; t12a fails with the number
unchecked) and every older host test, four of them changed to make the call they model. QEMU x86: identity 24/0, adv
17/0, reply-dead 5/0, fs-restart 11/0, file-cap 16/0, iommu, kinds 20/0, driver-packages 38/0. Pi 2: `selfcheck` with a
USB stick, 205 checks before the run's bound, none failed. RISC-V: `selfcheck` 613/0. Pi 4: boots and runs everything
but storage, which QEMU's Pi 4 does not emulate. No `ReplyDead` refusal of a late reply and no reply-cap refusal
appeared in any run. MISCIS-Lean models the result (`feat/miscis-lean`, its reply-tag model): a `Call` returns its
own reply, and a reply always lands.
