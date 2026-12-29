# Refinement table: what links each model step to the Rust

The proofs in this folder are about a model. Each model step names the kernel code it stands for, and the proof
register calls that link **Source-reviewed**: someone read the step against the code. This table asks the next
question, step by step: **what, if anything, checks that link mechanically today**, and which tool would close it.

Taken at GodspeedOS `d524357f` (2026-12-10), the first commit with the model, every D30 to D41 fix and the reply
tag on one branch. Since `d30c6dc7`, where the model's citations were written, 14 commits touched `kernel/src`.

## How to read a row

- **Link today**, what checks the Rust half of the step:
  - **pinned** - a Creusot contract, a Kani harness, or a host test (`cargo test -p kernel --lib`, `tests/host-ipc`) checks the property the step relies on.
  - **partial** - part of the step is pinned and the rest is review.
  - **review** - nothing mechanical. The reading is the only link.

  In every row, the last link is review: no tool reads the Lean and the Rust together.
- **Citation**, the step's own citation against today's code:
  - **current** - the code is where and what the citation says.
  - **moved** - the code is unchanged but sits elsewhere.
  - **changed** - the code now behaves differently from the step.
  - **superseded** - the step models code that a fix replaced.
- **Close with**:
  - **creusot** - a contract on a pure function.
  - **kani** - bounded checking: never panics, small tables.
  - **host test**.
  - **model** - the model must change, not the tool.
  - **hard** - statics, locks, the scheduler, per-arch assembly. No tool here reaches it without restructuring the kernel.

## The count

| Group | Rows | Pinned | Partial | Review | Changed | Superseded |
|---|---|---|---|---|---|---|
| Capabilities, flight, join, joined reply (`Basic`, `State`, `Capabilities`, `Flight`, `Join`, `JoinReply`) | 71 | 35 | 10 | 25 | 5 | 0 |
| IPC and replies (`IPC`, `Reply`, `ReplyTag`, `Mailbox`, `Wake`) | 71 | 38 | 0 | 22 | 2 | 11 |
| Memory, scheduling, interrupts, the handshake and their joins | 115 | 0 | 5 | 105 | 12 | 0 |
| **All** | **257** | **73** | **15** | **152** | **19** | **11** |

Five of the memory-group rows are the handshake's counterfactual steps (the orders the kernel does NOT use), which
have no Rust by design. They are counted under review.

**The count is as taken at `d524357f`.** Rows whose link has moved since say so in their Link column, with the date;
the count is not re-taken row by row, because a row below often groups several of the counted steps.

**The shape of it.** Capabilities and IPC are well pinned: the capability files are under Kani and Creusot, and
`tests/host-ipc` compiles the real routing, queue and name code. Memory, scheduling and interrupts are almost
entirely review. That is where the kernel's statics, locks and per-arch code live, and no tool in this
repository reaches them today.

**Since then (2026-12-10).** Every row now says how it is closed, or is recorded `hard` with the reason, except the
superseded reply rows, kept as the record of the old code. What closed the memory, scheduling and interrupt rows
was mostly not a tool reaching the statics but a smaller claim held where it lives: the orders the proofs rest on,
in `scripts/source_order_check.py` (scheduler, dispatch and allocator, each rule failing on its own mutant); the
pure arithmetic pulled out where Kani or a host test can run it as it ships (`task/budget.rs`,
`ipc/receive.rs`); and the model's own constants checked against the kernel's (`scripts/facts_check.py`). The
`hard` rows are what is left: state behind the scheduler lock that only the QEMU suites exercise.

## What the table found

None of these is a defect in the kernel. Each is a place where the model and the code no longer say the same thing,
and each is recorded for the model to follow.

1. **The reply side is ReplyTag's now.** Today's kernel is `MISCIS/ReplyTag.lean`'s, not `Reply.lean`'s. A reply
   goes to the endpoint's reply place, matched by call number, so the eleven `Reply.lean` and `Mailbox.lean` rows
   about the old path are superseded. Those files stay as the record of what the old code did, and of the two
   defects they found. A full mailbox no longer loses a `Call`'s reply (host test
   `t12d_a_reply_is_not_lost_to_a_full_mailbox`), so `bounds.md`'s fourth exception is closed. The queue's
   `dequeue_matching`, which the old path used, has no caller left in the kernel.
2. **A reply cap carries a call number** (`Capability.call`, from the reply tag), which `Basic.Cap` lacks. The
   capability model's `transfer` and `post` move a cap unchanged, while the kernel's `Call` posts its reply cap with
   ONCE added and its number stamped. So a kernel state after a `Call` is not exactly a capability-model state.
   JoinReply models the number on its own side (limitation 19). Closing it is a model change.
   **Closed for ONCE 2026-12-10; the number is abstracted, by record.** `transfer` and Flight's `post` take a `once`
   flag (`onceIf`), so `Call`'s copy arrives one-shot as in the kernel; every theorem re-proves, CAP-L8's "moved"
   case now says the move may make the copy one-shot, and `call_copy_is_one_shot` (`Tests/Once.lean`) shows a
   server cannot derive a second copy. The number stays out of `Cap`: no capability-model rule reads it, the reply
   side models it (`ReplyTag.lean`), and Creusot proves the kernel's narrowing and copying keep it. A kernel state
   is now a capability-model state with each cap's number forgotten.
   **Tied for the reply side 2026-12-11** (`MISCIS/JoinReplyCap.lean`): a ghost record of which slot holds each
   call's reply cap stands for the number, so a reply lands only through that capability and spends it
   (limitations item 24).
3. **A task marked dead still takes steps until it leaves its core.** `Sched.lean` models exactly this, but the
   memory and interrupt models require a live task for `allocMem`, `write` and `unmask`. The kernel lets a dying
   task still on its core run `AllocMem` (`current_task_claim_alloc` checks the slot is valid, not live) and
   `IrqUnmask` (the gate is the route naming its endpoint, with no liveness check), and store to its own memory.
   Read against the code, all three look contained: a frame it maps is reclaimed after it leaves its core, and an
   unrouted line is masked again on delivery.
   **Modelled 2026-12-10.** Memory's `allocMem` and `write` take `Mem.acts` (live, or dead while a core still runs
   it), and interrupts' `unmask` takes a live or dying owner. Every theorem was re-proved unchanged except two whose
   statements widened to say so: `who_writes` (MEM-L7) names a task that `acts`, and `unmask_by_owner` a live or
   dying owner. `Tests/Memory.lean` part 4 reaches the window: a dead task on its core allocates, and reclaim still
   returns the frame (`dying_alloc_is_returned`).
4. **Arena zeroing is decided by name in the code, by device class in the model.** The kernel skips zeroing only
   when another live task has the same name (a live handover). The model allows skipping when another live task
   drives the same class. The model is the looser of the two, and the code zeroes in every case the model requires,
   so `zero_on_handout` (MEM-L3) still describes the code. It is recorded as an approximation.
5. **Interrupt delivery keeps half the queue in reserve.** The kernel enqueues an interrupt event only below half
   the queue's depth (`IRQ_NOTIFY_RESERVE`). Otherwise it masks the line and owes the notice, retried on the tick
   (`note_missed`, `retry_missed`). The model enqueues whenever there is room and has no owed notice. Closing it is a
   model change, then a host test of `interrupt/route.rs`.
   **Closed 2026-12-10.** The host test (`t14_interrupt_route.rs`) pins the code: reserve, owed, paid once, dropped
   with its route. The joined model's `deliver` now queues only below `IRQ_NOTIFY_RESERVE`, and `miss` masks the
   line and queues nothing (`deliver_within_reserve`). The owed bit stays abstract: the model lets any later
   `deliver` stand for the tick's retry, a superset.
6. **A memory budget starts at the base footprint.** The kernel charges the image, stack and context pages to a
   task's budget at spawn, and charges `AllocMem` before mapping. The model starts at zero and so allows more. The
   model is looser, so nothing proved is wrong, but the limit it describes is not the kernel's.
7. **Two citations were wrong before any drift**, at `d30c6dc7` itself: the rights constants (the cited lines are a
   proptest) and `SUPERVISOR_NAME` (the cited line is a struct field). The code they mean is unchanged.
8. **The handshake matches the code exactly.** Every modelled load and store in `MISCIS/Handshake.lean` is in
   today's code in the same order and with the same ordering (SeqCst), and today's kernel is `Code.kernel`. D37's
   fix is the `fixed` setting of `Sched.lean`. Its two clears run just after the slot is published, which is
   harmless because nothing writes those records before the task is committed.

## What closes first

In order: where the model found a defect, where a citation is `changed`, and what is cheapest.

| # | Link | Tool | Rows |
|---|---|---|---|
| 1 | `SpawnImage` decoding never panics (LIF-L3, the D30 class) | **kani: done** - `kernel/src/syscall/spawn_request.rs`, harnesses in `tests/kani/src/spawn.rs` | `Step.spawn` |
| 2 | A dead task's steps until it leaves its core | **model: done** - `Mem.acts`, the dying `unmask`; re-proved | finding 3 |
| 3 | A reply cap's call number | **model: done** - `transfer` and `post` take `once`; the number is abstracted (ReplyTag models it, Creusot pins it) | finding 2 |
| 4 | D37's two-phase clear (kill, then reserve) | **host test: done** - `tests/host-ipc/tests/t13_reuse_clears_a_late_registration.rs` | `LifeStep.killTask`, `SchStep.reserve` |
| 5 | Interrupt routing (`interrupt/route.rs`) | **host test and model: done** - `tests/host-ipc/tests/t14_interrupt_route.rs`, the real `route.rs` beside the real `routing.rs`; the joined `deliver` keeps the reserve, `miss` masks only | IRQ rows, finding 5 |
| 6 | `Capability::narrow_for_grant` and `without_grant` keep `call` | **creusot: done** - both proved, with resource, generation and no widening | `ReplyTag.move` |
| 7 | `handle_derive_cap`'s rule (GRANT required, not ONCE, may add ONCE) | **creusot: done** - factored as `Capability::derived` and proved | `Step.derive` |
| 8 | The orders the proofs rest on: the handshake's four, D37's clears, and the kill path's unregister before free | **done** - `scripts/source_order_check.py`, in every build, with its own mutants | handshake rows |
| 9 | The short sleep that ended early (D40) | **QEMU test: done** - `scripts/arm_sleep_check.py`, dwc2's back-to-back sleeps on ARMv7; fails on the pre-fix loop (every minimum under 100 us) | `Wake.sleep` |

## The rows

Dated evidence, like `discovery.md`: correct at `d524357f`, and kept as found, with a dated note when a link
closes. Rows whose state is the same are grouped. `sched` is `kernel/src/task/scheduler.rs`, `dispatch` is
`kernel/src/syscall/dispatch.rs`, and `routing` is `kernel/src/ipc/routing.rs`.

### Capabilities (`Basic`, `State`, `Capabilities`)

| Model | Rust | Citation | Link today | Close with |
|---|---|---|---|---|
| `CAP_SLOTS` | `capability::table::CapTable` | current | pinned: host `cap_table_full_rejects_next_insert` | - |
| `GEN_LIMIT`, `KillGens` | `Generation::bump`, `next_generation`, `table::ended_generation` | current | pinned: Creusot `bump`, Kani `generation_bump_never_wraps`, host tests | - |
| `DELEGATED_BASE/END`, `isDelegated` | `delegated::DELEGATED_BASE`, `is_delegated` | current | pinned: host `is_delegated_band_bounds` | - |
| `has`, `sub`, `without` | `Rights::contains`, `narrow`, `without` | current | pinned: Creusot and Kani | - |
| rights constants | `Rights::{READ, ..., ONCE}` | moved (wrong at `d30c6dc7`) | **pinned 2026-12-10**: all seven bits, `ONCE` included, against `Basic.lean` on every build (`scripts/facts_check.py`, `lean_constant_problems`); host `the_named_rights_are_the_six_low_bits` | - |
| `Liveness`, `Rec`, `Valid`, `Holds`, `Live` | `table::Liveness`, `ResourceRecord`, `CapTable::get`, `holds_resource` | current | pinned: Kani `captable_get_refuses_a_cap_after_revoke_or_death_*`, host tests | - |
| `Cap` | `capability::cap::Capability` | **changed**: the kernel's has `call` | abstracted by record **2026-12-10**: no capability rule reads it (finding 2) | - |
| `MAX_TASKS`, `ENDPOINT_BASE`, `isEndpoint`, `stableIds`, `delegatable`, `bootRes`, `init` | `sched::MAX_TASKS`, `ipc::alloc_endpoint_id`, `capability::init`, `task::SUPERVISOR_DELEGATABLE` | current | the numbers **pinned 2026-12-10** (`scripts/facts_check.py`, `lean_constant_problems`: every constant, rights bit and stable gate id in the model against the kernel's, and no stable id the model does not name; it catches its own mutants on every run); `delegatable`, `bootRes` and `init` are review (`init`: partial) | hard (sets built in code) |
| `privRight`, `SUPERVISOR_NAME`, `SupEntry`, `ChildEntry`, `PrivsOK` | the privilege mints and the catalogue refusal in `task::spawn_service_with_image` and `spawn_from_image`; `task::privileges_caller_lacks` | moved (`SUPERVISOR_NAME` wrong at `d30c6dc7`) | review; the privilege table **pinned 2026-12-11** by a compile-time assertion in `task/mod.rs` (`PRIVILEGE_CHECKS`: one bit a row, no shared bit or resource, exactly `privbits::KNOWN`, and every `SUPERVISOR_DELEGATABLE` pair its bit's row; four mutants each fail the build), and that a spawn mints each privilege as the resource it was checked against **pinned 2026-12-11** (`scripts/source_order_check.py`, privMint, three mutants) | hard for the rest (a function of over 1,000 lines) |
| `State`, `Task` | `table::GLOBAL_RESOURCES`, `NEXT_GENERATION`, `names::NAMES`, `delegated::BAND`, `sched::TASK_VALID` | current or moved | review | hard (statics) |
| `narrowRecv` | `delegated::narrow_embedded_for_receiver` | current | pinned: host `sec7_strips_grant_from_a_delegated_cap_and_only_from_one` | - |
| `EpFree` | `ipc::alloc_endpoint_id`, `free_endpoint_id` | current | pinned **2026-12-10**: host `t15_endpoint_ids.rs` runs the real allocator (reuse last-freed first, reserved and delegated ids refused, bounded under churn, the drop past 128) | - |
| `killRes`, `killState`, `Step.kill` | `sched::kill_task_by_slot` and what it calls | moved (D39) | partial: host `release_owner_reclaims_exactly_what_the_owner_held` | hard |
| `Step.refuse` | every refusing path in `dispatch` | - | review (`auxiliary.md`) | hard |
| `Step.derive` | `dispatch::handle_derive_cap`, `Capability::derived` | moved | pinned **2026-12-10**: Creusot proves `derived` (the rule); the GRANT gate is `syscall_gate_check`'s | - |
| `Step.remove`, `Step.spendOnce` | `CapTable::remove`, `spend_once` | current | pinned: Kani `captable_insert_then_remove_round_trips`, host `a_spent_cap_is_refused_and_keeps_its_slot` | - |
| `Step.transfer` | `handle_send_with_cap`, `install_received_caps`, `do_call` | **changed** for `Call` (finding 2) | modelled **2026-12-10** (`once`); host sec7 test; `Call`'s copy numbered and `ONCE` **pinned 2026-12-10** (`scripts/source_order_check.py`, callOnce), the move by capMoves, the receive by host `tests/host-ipc/tests/t16_received_caps.rs` | - |
| `Step.transferDrop` | the drop branches of `install_received_caps` (now `ipc::receive::install`) and `dispatch::deliver` | moved | the install drops **pinned 2026-12-10** (host `tests/host-ipc/tests/t16_received_caps.rs`: whole or nothing, each drop said); `deliver`'s order (refuse whole, copy, then badge and caps, so a failed copy drops the message and leaves the receiver as it was) **pinned 2026-12-10** (`scripts/source_order_check.py`, deliverOrder) | - |
| `Step.acquire` | `handle_acquire_send_cap`, `names::lookup` | moved | partial: `tests/host-ipc/tests/t7_names.rs` | hard |
| `Step.resourceMint`, `resourceRevoke` | `handle_resource_mint`, `handle_resource_revoke`, `delegated::allocate_for`, `revoke_owned` | moved, current | pinned: the allocator by host tests in `capability/delegated.rs` (mint and revoke), the gate by `scripts/syscall_gate_check.py`, and `handle_resource_mint`'s mask and its release on a refused mint by `scripts/source_order_check.py` (mintExact, 2026-12-10) | - |
| `Step.spawn` | `handle_spawn_image`, `task::spawn_from_image`, `spawn_service_with_image` | moved; D41 brought the code into line with `dir nm := e` | partial: `tests/host-ipc/tests/t8_names_full.rs`; **decoding pinned 2026-12-10** by Kani (`spawn.rs`) | hard for the rest |
| `Step.supervisor` | `task::spawn_supervisor`, `poll_supervisor_respawn` | moved | review | hard |

### The capability's journey and the join (`Flight`, `Join`, `JoinReply`)

| Model | Rust | Citation | Link today | Close with |
|---|---|---|---|---|
| `FStep.cap` | as `Step` | - | inherits | - |
| `post` | `handle_send_with_cap`, `do_call` | **changed** for `Call` | modelled **2026-12-10** (`once`) | - |
| `install`, `discard` | `install_received_caps` via `dispatch::deliver`; `routing::kill_endpoint` | moved, current | partial: host sec7, `t12f_the_reply_place_dies_with_its_endpoint`; `discard` at an endpoint's death **pinned 2026-12-11** (host `tests/host-ipc/tests/t17_queue_dies_with_endpoint.rs`: the queue is empty at the death, a carried cap included, and the next owner of the id gets the whole queue; shown to bite with the drain removed) | hard for the rest (`install` through the scheduler) |
| `Coupled`, `SysStep.life`, `LifeStep.spawnTask` | `kill_task_by_slot` and `spawn_service_with_image` as a pair; `reserve_task_slot`, `commit_task` | current | review | hard (two tables, two locks) |
| `LifeStep.register` | `routing::try_register`, `take_stale_waiters`, `task::wake_stale_senders` | current (D36) | pinned: host `t11_a_reregistered_id_hands_back_its_stale_blocked_sender` | - |
| `LifeStep.killEp` | `routing::kill_endpoint` | current | pinned: host t0, t1b | - |
| `LifeStep.killTask` | `kill_task_by_slot`, and since D37 `reserve_task_slot` | **changed**: cleared twice, at death and at reuse | partial: host t6; the order, **pinned 2026-12-10** by host t13 | - (the clear at reuse is shown to find nothing in the model, `respawn_finds_no_sender`, 2026-12-10: there a kill is one step) |
| `sendRoom` | `handle_send`, `routing::enqueue` | **changed**: a numbered reply goes to the reply place | pinned: Creusot `enqueue`, host t0, t2a | - (said why, 2026-12-10: limitations item 19 (d), the extra runs only add behaviours, and no claim is liveness; **closed in `Sys3c` 2026-12-11**, item 24) |
| `kernelSend`, `sendFull`, `call`, `reply`, `recvEmpty`, `recvNone`, `recvPromote` | `routing::enqueue_from_interrupt`, `block_sender`, `begin_call`, `call_dequeue`, `dequeue`, `promote_waiter`, `take_oldest` | current | pinned: host t0, t1a-t1d, t2a, t2c, t12, t9; Creusot `dequeue` | - |
| JoinReply `spawn`, `kill`, `call`, `land`, `move`, `ret`, `timeout`, `dead` | `routing::try_register`, `kill_endpoint`, `take_call_waiter`, `begin_call`, `place_reply_locked`, `call_dequeue`, `end_call`, `withdraw_receiver` | current | pinned: host t3, t5a-c, t9, t12a-f | - |
| JoinReply `Sys3Step.life`, `ipcOnly` | as Join's `life` | current | review | hard |

### IPC and replies (`IPC`, `ReplyTag`, `Reply`, `Mailbox`, `Wake`)

| Model | Rust | Citation | Link today | Close with |
|---|---|---|---|---|
| `QUEUE_DEPTH`, `Ipc.q` | `ipc::queue::QUEUE_DEPTH`, `MessageQueue` | current | pinned: Creusot `is_full`, `enqueue`, `dequeue` (bounds, and since 2026-12-10 the contents in order, through `MessageQueue::at`; since 2026-12-27 a message is copied by its length, and the copy is proved to be the same message, `Message::copy_from`); proptest `fifo_order_preserved_for_any_fill` | - |
| `Ipc.live`, `gen`, `blk`, `seq`, `next` | `RoutingEntry`, `check_live`, `PendingSends`, `take_oldest` | current | pinned: host t0, t1a-t1d, t6 | - |
| `Run`, `Ipc.run` | `task::state::TaskState`, `sched::TASK_STATE`, `routing::CALL_AWAIT_EP` | current | review | hard |
| `Ipc.init` | `routing::TABLE` | current | pinned **2026-12-10**: host `t15_routing_boots_empty` | - |
| `register`, `dropOn`, `wakeRecv`, `wakeOn`, `killEp`, `killTask` | `routing::register`, `take_oldest`, `enqueue_locked`, `kill_task_by_slot` | current | pinned on the routing half: host t0, t1b, t3, t9, t11 | hard (the kill path) |
| `sendRoom`, `sendFull`, `recvEmpty`, `recvNone`, `recvPromote` | `handle_send`, `block_sender`, `handle_recv`, `dequeue_locked`, `promote_waiter` | current | pinned: host t0, t1a, t1c, t1d, t2a-c | - |
| `kernelSend` | `interrupt::route::deliver`, `routing::enqueue_from_interrupt` | current (the half-queue reserve modelled 2026-12-10) | pinned **2026-12-10**: host t14 delivers through `enqueue_from_interrupt` | - |
| `call` | `dispatch::do_call` | current, but a `Call` that blocks on a full queue awaits its reply once promoted, where `recvPromote` makes it plain ready | review (`do_call` is not host-compiled) | hard; host test if its routing sequence is factored out |
| `reply` | `place_reply_locked`, `call_dequeue` | current | pinned on the routing half: host t12a-d | - |
| `spawnTask` | `reserve_task_slot`, `commit_task` | current | review | hard |
| ReplyTag `Rt`, `spawn`, `kill`, `send`, `reply`, `timeout`, `ret`, `dead`, `recv` | `RoutingEntry.awaited_call`, `next_call`, `reply`; `try_register`, `kill_endpoint`, `place_reply_locked`, `end_call`, `call_dequeue` | current | pinned: host t3, t5a-c, t9, t10, t12a-f | - |
| ReplyTag `call` | `do_call`, `routing::begin_call` | current | partial: `begin_call` host t12; that `do_call` ends the call on every exit after `begin_call` **pinned 2026-12-10** (`scripts/source_order_check.py`, callEnds, two mutants); the rest of `do_call` (the numbered `ONCE` copy, the send) is review | hard (statics) |
| ReplyTag `move` | `handle_send_with_cap`; `Capability::narrow_for_grant`, `without_grant` | current | partial: the copy keeps the call number, **proved 2026-12-10** by Creusot; the move (out of the sender's table on each arm `enqueue` accepted, on no other) **pinned 2026-12-10** (`scripts/source_order_check.py`, capMoves, in `handle_send_with_cap` and `do_call`) | - |
| ReplyTag `TStamp`, `Rt.init` | `dispatch::build_message`, `TABLE` | current | partial: `Rt.init`'s empty table **pinned 2026-12-10** (host `t15_routing_boots_empty`); `TStamp` is review: two stores from the task's own records (`current_task_endpoint`, `_gen`), set at spawn | hard (per-task statics) |
| Reply `RMsg`, `Rp`, `call`, `reply`, `timeout`, `ret`, `takeFrom`; Mailbox `M`, `Mb`, `reply`, `take` | the pre-reply-tag path, and `MessageQueue::dequeue_matching` | **superseded** (finding 1) | - | kept as the record of the old code |
| Reply `Inc`, `CallRec`, `alive`, `spawn`, `kill`, `send`, `dead`, `recv`, `move`, `Stamp` | as ReplyTag's | current | as ReplyTag's | - |
| Wake `Phase`, `W`, `tick`, `recvBlock`, `recvWake`, `fire` | `sched::TASK_WAKE_PENDING`, `block_and_reschedule`, `wake_by_slot`, `arch::arm::irq::hires_fire` | current | review | hard |
| Wake `sleep` | `dispatch::handle_sleep`, `arch::arm::irq::hires_pending` | **changed**: since D40 (`5554f546`) the kernel is the `fixed` branch | pinned **2026-12-10** by `scripts/arm_sleep_check.py` (QEMU ARMv7, run by hand) | - |

### Memory (`Memory`, `JoinMem`)

| Model | Rust | Citation | Link today | Close with |
|---|---|---|---|---|
| `Perm` | `PageFlags`; `elf_flags::segment_writable`, `segment_no_exec`, `segment_is_wx` | current | pinned: host `wx_is_forced_noexec_and_flagged` and three more | - |
| `allocPage` | `memory::allocator::alloc_zeroed_placed` via `loader::load_from` | current (D34) | the W^X half; the frame taken free, zeroed, then placed, and returned if placing fails, **pinned 2026-12-10** (`scripts/source_order_check.py`, zeroFirst, on `alloc_zeroed_placed`) | - |
| `spawn` | `spawn_service_with_image`, `set_task_memory_budget` | **changed**: the budget starts at the base footprint (finding 6) | review: the seeding is two stores to per-task records; the arithmetic it feeds is kani-checked (`allocMem` row) | hard (statics) |
| `allocMem` | `handle_alloc_mem`, `sched::current_task_claim_alloc` | **changed**: charged before mapping, and a dying task may call it (finding 3) | the dying caller **modelled 2026-12-10** (`Mem.acts`); the claim's arithmetic **kani 2026-12-10** (`budget::claim`, `tests/kani/src/budget.rs`: within the limit, whole pages, refused only past it, at every limit since backlog/90 D43 was fixed 2026-12-11); the charge order **pinned 2026-12-10** (`scripts/source_order_check.py`, chargeFirst) | - |
| `grantArena`, `grantArenaHandover` | the arena step in `spawn_service_with_image`, `allocator::zero_frame`, `publish_dma_arena` | **changed**: decided by name, not class (finding 4) | review: the predicate is one scheduler lookup (`find_task_by_name_excluding`), no arithmetic for Kani; the model's class test is the looser, so MEM-L3 holds of the code (finding 4) | hard (statics) |
| `write` | a user store through the MMU | **changed**: a dying task still on its core may store (finding 3) | modelled **2026-12-10** (`Mem.acts`) | - |
| `Kind`, `Stage`, `Mem`, `boot`, `setMap`, `grantDev`, `dmaWrite`, `runOn`, `leave`, `kill`, `reclaim` | `allocator::alloc_dma_arena`, `map_fixed_device`, `reclaim_user_frames`, `core_still_using`, `core_release_current`, `kill_task_by_slot`, `iommu::confine_device` | current | review | hard (statics, per-arch tables, the IOMMU) |
| `MemAgree`, `Cover` | `TASK_VALID` with `TASK_STATE`; `core_still_using` | current | holds by construction (one byte, one predicate) | - |
| `MemLife`, `MemOwn`, `Sys6Step` | the rows above, composed | as above | review | hard |

### Scheduling (`Sched`, `JoinSched`)

| Model | Rust | Citation | Link today | Close with |
|---|---|---|---|---|
| `TS`, `Sch`, `boot` | `TaskState`; `TASK_VALID`, `TASK_STATE`, `TASK_CORE`, `CORE_CURRENT`, `TASK_WAKE_PENDING`, and the routing records | current | review | hard (statics) |
| `reserve` | `sched::reserve_task_slot` with `clear_call_await`, `forget_blocked_sender` | current, the `fixed` setting (D37) | **pinned**: host t13 replays the kill-then-reserve order, and `scripts/source_order_check.py` (reuseClears, with its mutant) holds that `reserve_task_slot` makes both calls | - |
| `commit`, `abort`, `pick`, `preempt`, `block`, `own` | `commit_task`, `cleanup_partial_spawn`, `pick_next`, the Ready-to-Running CAS, `block_and_reschedule`, `set_wake_deadline` | current | review | hard |
| `wake`, `deliver` | `sched::wake_by_slot`, `push_pending_recv_cap` | changed, but the model is the looser | review: per-task statics behind the scheduler lock, nothing pure to extract; the model being looser, its proofs hold of the code. The use `install` makes of the unclaimed list (full means the slot is cleared) is **pinned 2026-12-10** (host `tests/host-ipc/tests/t16_received_caps.rs`) | hard (statics) |
| `kill`, `tidy`, `leave`, `release` | `kill_task_by_slot`, `core_release_current`, `release_dead_slot` | moved (the header's line numbers) | review (`tidy`: partial, host t5, t6, t12); the orders the proofs rest on **pinned 2026-12-10** (`scripts/source_order_check.py`: killOrder, leavingFirst; with mutants) | hard (the rest is statics) |
| `DeadAgree`, `Sys5Step` | IPC and the scheduler read one `TASK_STATE` byte | current | holds by construction | - |

### Interrupts (`Irq`, `JoinIrq`)

| Model | Rust | Citation | Link today | Close with |
|---|---|---|---|---|
| `Irq`, `boot`, `register`, `deliver`, `release`, `freeId`, `alloc` | `interrupt::route::IRQ_TABLE`, `register`, `deliver`, `unregister_endpoint`; `ipc::alloc_endpoint_id`, `free_endpoint_id` | current or moved | partial: route's half (`register`, `deliver`, `unregister_endpoint`, masking, the EOI) **pinned 2026-12-10** by host t14; the endpoint ids by host t15 | - |
| `unmask` | `dispatch::handle_irq_unmask`, `route::registered_endpoint` | **changed**: no liveness check (finding 3) | modelled **2026-12-10** (a dying owner may unmask); **pinned**: the route lookup by host `tests/host-ipc/tests/t14_interrupt_route.rs` (a routed vector names its driver, an unrouted one none, a dead driver's routes end), the gate by `scripts/syscall_gate_check.py` (`IrqUnmask` is OWNER(irq-route), refusing with a return) | - |
| `JoinIrq.deliver` | `route::deliver`, `try_notify`, `enqueue_from_interrupt` | **changed**: the half-queue reserve and the owed notice (finding 5) | the code **pinned 2026-12-10** by host t14 (reserve, owed, paid once, dropped with its route); the reserve **modelled 2026-12-10** (`miss`), the owed bit abstracted | - |
| `IStage`, `kill`, `reap`, `RoutesLive`, `quiet`, `life` | `kill_task_by_slot` (unregister before the endpoint dies), `release_dead_slot` | current | review; `RoutesLive`'s orders **pinned 2026-12-11** (`scripts/source_order_check.py`: killOrder holds routes, then endpoint, then id, so no route names a dead endpoint; releaseMasks holds that `unregister_endpoint` masks every line it released, `IrqLife.release`; each with mutants) | hard for the rest (`reap`, `quiet`: statics) |

### The handshake (`Handshake`)

| Model | Rust | Citation | Link today | Close with |
|---|---|---|---|---|
| `Code.kernel` and every step it allows (`cas`, `casFail`, `rel1`, `rel2`, `pass`, `fail`, `enter`, `settle`, `abortP`, `abortN`, `abort2`, `leave`, `land`, `clear`, `mark`, `load1`, `load2`, `retry`, `other`) | the Ready-to-Running CAS; `core_release_current`, `core_abort_claim`, `core_finished_leaving`, `claimed_is_ours`; the killer's Dead store and `core_still_using` | current: every load and store in the same order, SeqCst (finding 8) | the four choices **held 2026-12-10** by `source_order_check.py`; that they suffice is the model's proof | - |
| `rel1'`, `rel2'`, `pass'`, `abortP'`, `abortN'` | none: the orders the kernel does not use | counterfactual | - | - |
