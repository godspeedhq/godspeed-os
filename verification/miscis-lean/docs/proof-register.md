# Proof register

One row per proof obligation of the discovery report (section 11), where each is stated in full with why it
matters, what it assumes and what could break it. Two statuses, kept apart:

- **Proof:** Not modelled / Modelled / Proof pending / **Machine-checked** (about the model) / Counterexample.
- **Correspondence** (does the model match the Rust): Pending / **Source-reviewed** (each definition names the code
  it models and was read against it) / Established (no row can be today; no tool checks it).

Source revision: GodspeedOS `d30c6dc71c0e17f1bb402e8183de9e25c834bdfe`. Assumptions: `assumptions.md` (A1-A13).
Registry: `verification/invariants/registry.md` rows CAP-001, CAP-002 cite these.

## Capabilities (C)

| ID | Constitution / Commandment | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| CAP-L1 | 3.1, 3.3, 7.3 / VII | every capability has a recorded origin | `provenance_step`, `provenance_init` (all authority); over a whole run, `provenance_run`, `no_right_from_nowhere` (2026-12-11); `only_supervisor_holds_image_spawn` (IMAGE_SPAWN) | Machine-checked | Source-reviewed | the seven mint sites are `Minted` in `MISCIS/Proofs/Provenance.lean`; a spawn's send peers are minted from the directory with no holding checked (discovery 12), and the theorem says so rather than hiding it. Stated one step at a time; with `provenance_init`, induction gives every reachable state |
| CAP-L2 | 7.3 | rights never widen on copy, transfer, mint | `derive_sub`, `narrowRecv_sub`, `resourceMint_sub` | Machine-checked | Source-reviewed | about the rights each step computes; spawn installs copy unchanged (by definition in the model) |
| CAP-L3 | 7.5 | a stale capability authorises nothing | `stale_never_valid`, `ended_never_valid` | Machine-checked | Source-reviewed | A1, A9, A10 |
| CAP-L4 | 7.5, D25 | id reuse restores nothing | `stale_never_valid` (with `EpBelow`, `gen_mono_star`) | Machine-checked | Source-reviewed | as CAP-L3 |
| CAP-L5 | 7.5 (the by-holdings gate) | ids 1-19 fixed forever | `stable_fixed` | Machine-checked | Source-reviewed | also means a privilege cannot be revoked (discovery 12, item 9) |
| CAP-L6 | 7.4 | SEND names an endpoint | `message_needs_send_cap`, `blocked_needs_send_cap`, `authorised_target_live` | Machine-checked (joined model) | Source-reviewed | a message enters an endpoint's queue, or waits blocked on it, only from a holder of a valid SEND capability for it, or (a queue only) as a message the kernel makes - an interrupt event or a death notice (`kernelSend`, added 2026-12-07 when the AUX-1 review found the model lacked it); that capability's endpoint is alive to IPC. Which endpoints the kernel's own messages go to (the vector's route holder, the supervisor) is not modelled in the join. A send and the capability transfer it carries are two steps in the join |
| CAP-L7 | 14.1 | spawn does not escalate privileges | `no_privilege_escalation` (from `provenance_step`); `only_supervisor_holds_image_spawn` | Machine-checked | Source-reviewed | about the stable privileges (ids 1-19). Send peers named at spawn are endpoints, not privileges, and are not checked against the spawner (discovery 12) |
| CAP-L8 | 8.2 | a ONCE capability carries one message | `once_step`, `spent_sends_nothing` | Machine-checked | Source-reviewed | never copied, only moved, and spent means ONCE alone. WHEN the kernel spends it is the model's `spendOnce` step; whether a send that blocks and then fails on a dead endpoint was "accepted" awaits a ruling (discovery 12, item 20) |
| CAP-L9 | 7.6, 8.5 | a moved capability is in one place | `post_moves`, `install_moves`, `discard_drops` (the flight model: table, flight, table); `no_duplication` (the IPC messages) | Machine-checked | Source-reviewed | counted in places - live tasks' slots plus capabilities in flight - each move leaves the count unchanged, a drop lowers it; SEC-7's narrowing turns the original into its narrowed form. The flight is a list, not joined to the IPC queues (docs/limitations.md) |
| CAP-L10 | 14.4 | the sender's SERVICE_CONTROL and PACKAGE_CONTROL stamps cannot be forged (backlog/fixed/118) | `sinv_reachable`, `controls_flag_honest`, `queued_flag_honest`, `packages_flag_honest`; tests `reach_k2`, `forged_unreachable` | Machine-checked | Source-reviewed | `MISCIS/Sender.lean` joins one stamp, for a resource it takes as a parameter, to every capability step: a set flag, queued or last received, came from a task that held that resource with WRITE at some moment of the run. Each stamp is computed, carried and read alone, so the one model covers both. A receive may take any message of a queue. That the supervisor ACTS on the flag is the supervisor's code, pinned by A18, not modelled |
| CAP-L11 | 13.6, 14.4 / VII | who can ever hold a privilege: only a task whose spawn row Commandment VII pins it for | `privHeld_reach`, `holder_row`, `usable_never_granted`, `only_shell_powers_off`, `only_shell_reboots`, `service_control_holders`, `package_control_holders`, `console_typists`, `godspeed_pm_cannot_kill`, `keyboard_readers`; tests `reach_shell`, `observe_cannot_name_power_off`, `forged_unreachable` | Machine-checked | Source-reviewed; the table generated and gated | `MISCIS/Grants.lean` records each task's spawn row as a ghost and restricts a spawn to its row's privileges; `gstep_step` shows every such step is a kernel `Step`. `MISCIS/GrantTable.lean` is generated from `COMMANDMENTS.baseline.toml` by `scripts/grant_table_check.py`, which fails the build if it differs and holds the three facts the join rests on (the only three privilege sources, the console flag sites, the delegatable list). Privileges only: send peers are CAP-L12; device classes are not covered. That a pinned grant is DESERVED is review |
| CAP-L12 | 8.5, 14.1 / VII | who can send to whom: a holder of an endpoint is justified by its spawn row, or was handed the capability by a task holding it with GRANT (backlog/fixed/122) | `peerInv_reach`, `obtained_by_granter`, `endpoint_holder`, `endpoint_grant_holder`, `pinned_peer_no_grant`, `supervisor_senders`, `block_driver_senders`; tests `reach_ask`, `observe_cannot_name_supervisor`, `command_cannot_name_supervisor`, `forged_unreachable` | Machine-checked | Source-reviewed; the peers generated and gated | `MISCIS/Peers.lean` adds to the CAP-L11 ghosts each endpoint's name, whether a spawn was on command, and `obtained` (what a task holds from runtime, not from its spawn); `pstep_gstep` shows every step is a `GStep`, so a kernel `Step`. `GrantTable.lean` now carries each row's `peer:` pins, its PEERS_GRANT flag and whether its peers are chosen per spawn, and `scripts/grant_table_check.py` checks the supervisor names peers only from those sources and never `supervisor` on command or for a package. Assumed, not modelled: the kernel installs at spawn only the endpoints the request's peers resolve to (its half of the spawn step). The theorem is provenance, not exclusion: a GRANT holder may hand an endpoint to anyone it can reach, and every task holds its own endpoint with GRANT |
| CAP-L13 | 8.3 | every live endpoint has exactly one owning task (section 22 P5, backlog/fixed/123) | `epOwned_reachable`, `endpoint_one_owner`; tests `restarted_one_owner`, `twoOwners_unreachable` | Machine-checked | Source-reviewed | the owner is the task whose `ep` it is, the routing entry's owning task; a task's reply endpoint is not modelled (limitations). `EpOwned` also says a live task's endpoint is Alive and an Alive endpoint has a live owner |
| CAP-L14 | 14.2 | a name a restart re-points resolves to a newer incarnation (section 22 P8, Tests 6B, 10B and 11; backlog/fixed/123) | `name_repointed_fresh`; tests `reach4`, `restart_repoints`, `restart_name_newer`, `old_cap_not_live` | Machine-checked | Source-reviewed | one step that re-points a name brought a dead slot to life owning the new endpoint, Alive at the counter, above every endpoint generation and every endpoint capability before the step; with CAP-L3 an old capability authorises nothing at the new incarnation, the reused id included. The test run kills a child and respawns it under the same name and id |
| CAP-L15 | 7.10 | when a delegated resource's owner is told nobody holds it, nobody ever will in that life (`ResourceHeld`, backlog/fixed/142) | `gone_step`, `gone_final`, `gone_no_use`; tests `held_in_a_table`, `held_in_flight` | Machine-checked | Source-reviewed; the order and the mark gated | `MISCIS/Proofs/Held.lean` reads the tables and the messages at one instant; the kernel reads the messages first and the tables after, with a mark on an endpoint between a dequeue and its install. That is held by `scripts/source_order_check.py` (heldOrder, heldLands, landSet, landEnds, landRead, each with a mutant) and host-tested over the real routing code (`tests/host-ipc/tests/t18_resource_held.rs`), not proved |

## Supervisor and lifecycle

| ID | Statement | Lean | Proof | Correspondence |
|---|---|---|---|---|
| SUP-L1 | at most one live supervisor; same authority after respawn | `at_most_one_supervisor`; `Step.supervisor` with `SupEntry`; `provenance_step` (`Minted.catalogue`) | Machine-checked (uniqueness); at each creation, boot or respawn, its table is drawn from the catalogue and from nothing else (the step's condition), and the catalogue mints only while no supervisor lives (`provenance_step`) | Source-reviewed |
| LIF-L1 | a failed spawn leaves no trace | `refuse` (a refused spawn changes nothing) | Holds by construction in the model: a spawn is one atomic step, so a refused one is `refuse` | Source-reviewed: the code's cleanup after a spawn that fails part-way is discovery defect 5 (frames leaked), fixed (merged at `1ff51477`); frames are memory isolation's, not yet modelled |
| LIF-L2 | death reclaims everything | `death_reclaims`, `only_kill_ends` (joined model); `reclaim_returns_frames` (memory model) | Machine-checked, the frames in the memory model | Source-reviewed |
| LIF-L3 | spawn decoding is total (no panic) | - | **Counterexample in the code** at `d30c6dc7`: the 65-128 byte name panic (discovery 12, item 1). Fixed in the code (2026-12-06, backlog/90 D30); not modelled. **Checked by Kani since 2026-12-10**: the decoding is `kernel/src/syscall/spawn_request.rs`, and `tests/kani/src/spawn.rs` proves it never panics on any request bytes | - |

## IPC (I), Phase 4

The model is `MISCIS/IPC.lean`; the proofs `MISCIS/Proofs/IPC.lean`. Every theorem below rests on `ipcInv_reachable`
(the six-part `IpcInv` holds at boot and is kept by all eleven steps). Tests: `Tests/IPC.lean` reaches a full queue
and a blocked sender by real steps, and shows the kernel before the `ReplyDead` amendment breaks `IpcInv`.

IPC-L5 is a third model, `MISCIS/Reply.lean`, with proofs in `MISCIS/Proofs/Reply.lean`: endpoint generations, the
kernel's stamp on every message, and the calls in flight. Its invariant `RInv` (six parts) holds at boot and is kept by
all ten steps (`rInv_reachable`). `Tests/Reply.lean` reaches every case below by real steps.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| IPC-L1 | 8.5 | a queue holds at most 16 | `queue_bounded` | Machine-checked **for the bound** | Source-reviewed | the queue is a list; that the ring buffer is one (head, occupied slots) is Creusot's (`tests/creusot`) |
| IPC-L2 | 8.2, 8.6 | a send has exactly one outcome | `send_outcome_exhaustive`, `send_outcome_exclusive`, `delivers_step`, `blocks_step` (joined model) | Machine-checked | Source-reviewed | three outcomes: refused, delivered, blocked. Which error code a refusal returns is not modelled |
| IPC-L3 | 8.4, D1, D3 | blocked records match blocked tasks; blocked senders are served oldest first | `blocked_sender_not_orphaned`, `IpcInv.blkRun`; `seq_distinct`, `promote_enabled`, `no_overtaking` | Machine-checked | Source-reviewed | order is by the record's start number (`PendingSend.seq`); the per-endpoint `waiting` count `take_oldest` reads first is taken to equal the number of records, which each path keeps (`MISCIS/IPC.lean`) |
| IPC-L4 | 8.6 | nothing waits on a dead endpoint, and its queue is empty | `no_wait_on_dead`, `IpcInv.deadEmpty`, `IpcInv.blkFull` | Machine-checked | Source-reviewed | covers send records, receivers and reply-awaiters (`Run.ep`) |
| IPC-L5 | 8.2, 8.6 | a Call returns only its target's current reply | `call_returns_called_incarnation`, `replyDead_final` | Machine-checked **for the incarnation, not the call** | Source-reviewed | in `MISCIS/Reply.lean`, apart from the IPC model. What is proved: the message returned was sent by the called incarnation, and `ReplyDead` is never premature. What is false: that it is THIS call's answer (IPC-R1, IPC-R2) |
| IPC-L6 | 2.5, 8.5 | IPC shares no memory | - | Holds by construction in the model (a message is a value); reviewed in the code | Source-reviewed: no IPC path maps memory (`ipc/routing.rs`, `queue.rs`, `message.rs` call no mapping function); a message is copied in by `read_user_bytes` into a kernel `Message` and out by `write_user_bytes` (`build_message`, `copy_out`) | the memory model has no IPC step, so the two are not joined; the review is the evidence |
| IPC-X1 | 8.6 | no receiver sleeps beside a message | `no_lost_wakeup` | Machine-checked | Source-reviewed | new; not in section 11 |
| IPC-R1 | 8.2 (2026-08-21 amendment) | a Call dequeues "the REPLY specifically (matched to the reply cap)" | `late_reply_returned`, `notice_returned` | **Counterexample in the model** | Source-reviewed | the kernel matches by the sender's endpoint and generation (`dequeue_matching`), so a late reply to a timed-out earlier call, or an ordinary message from the target, is returned as the answer. The SDK detects it by tags and drains (`service_context.rs`); the constitution's wording is what overstates |
| IPC-R2 | 8.2 (2026-11-01 amendment) | a reply cap "may still be MOVED, so a server can hand a request to a worker" | `worker_reply_never_returned` | **Counterexample in the model** | Source-reviewed | the worker's reply is stamped with the worker's endpoint, so the caller's `Call` never takes it: it waits until its deadline or the server's death, then reports `ReplyDead` with its answer in its mailbox. No in-tree service moves a reply cap (searched 2026-12-07) |
| IPC-X2 | D36 | re-registering an id finds no blocked sender | `reregister_finds_no_sender` | Machine-checked | Source-reviewed | so D36's fix is defence in depth: it acts only if the kill path's drain is missed |
| IPC-X3 | D37 | reusing a dead slot finds no blocked-send record for it | `respawn_finds_no_sender` | Machine-checked | Source-reviewed (`reserve_task_slot` makes the call: `scripts/source_order_check.py`, reuseClears) | so the clearing at reuse is defence in depth in the model, where a kill is one step; the kernel needs it because its kill is not (D37) |
| IPC-R3 | 8.2, 8.6 | a Call returns its reply, or `ReplyDead` | `dropped_never_received` (`MISCIS/Mailbox.lean`); `reply_lost` reaches it (`Tests/Mailbox.lean`) | **Counterexample in the model** | Source-reviewed | `gs::ipc::reply` sends by `try_send` and removes the cap either way, so a reply refused by a mailbox full of other traffic is never received: the call ends at its deadline, or for a plain `Call` at the server's death. One call, one mailbox; the repair is the operator's (`docs/discovery.md`) |
| IPC-L5T | 8.2 (amendment 2026-12-08) | a Call returns THIS call's reply - a message sent on its reply cap, by whoever held it | `tcall_returns_its_reply`, `tplace_is_awaited` | Machine-checked | Source-reviewed | in `MISCIS/ReplyTag.lean`, the kernel after the repair (`docs/reply-design.md`); `Tests/ReplyTag.lean` reaches a worker's reply taken, a late reply with no place, and a notice not taken - the three runs IPC-R1 and IPC-R2 reached on the old kernel |
| IPC-L7 | 8.5 (amendment 2026-12-08) | while a call is awaited, its reply cap's holder can always answer it, and the answer lands whatever the queue holds | `treply_lands` | Machine-checked | Source-reviewed | the reply goes to the endpoint's one reply place, never its queue, so IPC-R3's loss cannot happen; the place's size (one message) is the code's, the model's is one value |

**IPC-R1, IPC-R2 and IPC-R3 are closed by the 2026-12-08 repair** (`docs/reply-design.md`, chosen by the operator; the
rows above are left as found, about the kernel at `d30c6dc7`). A `Call` stamps its one-shot reply cap with a number,
a reply carries it, and it lands in a reply place that admits only the number awaited: IPC-L5T and IPC-L7 are those
two sentences, proved of `MISCIS/ReplyTag.lean`. The old models stay, as the record of what was wrong.

## Joining (J), 2026-12-07

The joined model is `MISCIS/Join.lean`; the proofs `MISCIS/Proofs/Join.lean`. Tests: `Tests/Join.lean` runs the
capability tests' boot as a joined run, makes an authorised send, shows no step can queue a message for an endpoint
nobody holds SEND for, and shows a capability-side death with no IPC side breaks the agreement.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| J-1 | A9 (for IPC) | no IPC step changes capability state, and the capability theorems hold of the joined kernel | `join_cap_reachable` | Machine-checked | Source-reviewed | IPC steps leave the capability state alone by construction; what is proved is that every joined run projects to a capability run |
| J-2 | the IPC model's assumption | the IPC theorems hold of the joined kernel | `join_ipc_reachable` | Machine-checked | Source-reviewed | |
| J-3 | 8.6, 7.5 | the two models agree on which tasks and endpoints are alive | `join_coupled` | Machine-checked | Source-reviewed | death and spawn bring their IPC steps (`LifeStep`); the joined model also allows life steps the kernel never pairs, which only allows more |
| J-4 | | the join never refuses a capability step | `join_follows_cap_step` | Machine-checked | Source-reviewed | all twelve capability steps, death and spawn included |
| J-5 | 7.5, 8.7; discovery 7.2 | an endpoint's two generations never disagree in a way that authorises a send | `routing_check_agrees`; `Coupled.gen` | Machine-checked | Source-reviewed: spawn seeds both from one value (`task/mod.rs`), death bumps the routing one by 1 (`kill_endpoint`) and gives the record a fresh one | while an endpoint is alive the two are equal; when it is dead they may differ, and neither check passes |

**The reply side, joined (2026-12-09).** `MISCIS/JoinReply.lean` runs the repaired reply model (`MISCIS/ReplyTag.lean`)
inside the joined kernel as a third part: a life step brings the reply side's own registrations and deaths with it,
`Call` and its return, timeout and `ReplyDead` move IPC and the reply side together, and a reply LANDS only after the
replier's SEND check on the caller's mailbox. Proofs in `MISCIS/Proofs/JoinReply.lean`; `Tests/JoinReply.lean` runs the
boot and a call as a joined run, and shows that in that reachable state no step can land a reply, because nobody holds
SEND for the caller's mailbox.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| J-6 | 8.2 (amendment 2026-12-08) | a `Call` returns its own reply, and a reply always lands, in the joined kernel | `j3_call_returns_its_reply`, `j3_reply_lands`, by `j3_rt_reachable` | Machine-checked | Source-reviewed | the joined kernel also reaches only what `MISCIS/Join.lean` reaches (`j3_sys_reachable`), so J-1 to J-5 hold of it |
| J-7 | 8.6 | the reply side and IPC agree on which endpoints are alive | `j3_live_agree` | Machine-checked | Source-reviewed | liveness only; who awaits a reply is tied at `Call` and its return, not kept as an invariant (limitations, item 19) |
| J-8 | 3.1, 8.2 | a reply reaches a reply place only by a task holding a valid SEND capability for that mailbox | `j3_land_needs_send_cap`; `no_land_without_cap` reaches the refusal | Machine-checked | Source-reviewed: `do_call` checks the reply cap's endpoint, `current_task_lookup_cap` the replier's | the SEND capability checked is any to the mailbox, not the numbered reply cap itself (item 19) |

**Interrupt routing, joined (2026-12-09).** `MISCIS/JoinIrq.lean` runs the interrupt model beside the joined kernel and
its reply side: a step that changes which endpoints are alive brings the interrupt model's life steps (an id allocated;
a task killed, its routes released, its ids freed) and must leave every route on a live endpoint or a dying task's; a
route is registered only on a live endpoint; and a delivered interrupt masks the line and queues the event at the
routed endpoint in one step. Proofs in `MISCIS/Proofs/JoinIrq.lean`; `Tests/JoinIrq.lean` registers a route and
delivers an interrupt in a reachable run, and shows a route on a gone task's dead endpoint breaks the agreement.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| J-9 | 12.2 | the interrupt theorems (INT-L1 to INT-L3) and every joined theorem hold of the joined kernel with interrupts | `j4_irq_reachable`, `j4_sys3_reachable`, `j4_sys_reachable`, `j4_freed_id_unrouted` | Machine-checked | Source-reviewed | |
| J-10 | 12.2, 8.6 | a route names an endpoint IPC holds alive, or one whose task is dying and has not released it | `j4_routes_live`; `gone_breaks` shows it rules something out | Machine-checked | Source-reviewed: `unregister_endpoint` in the kill path before `free_endpoint_id` | the interrupt model's owners are its own, not the capability model's task endpoints (limitations, item 20) |
| J-11 | 12.2 | a delivered interrupt is one step: the line masked and the event queued at the routed endpoint | `Sys4Step.deliver`; `delivered` reaches it | By construction | Source-reviewed: `route::deliver` | |

**Scheduling, joined (2026-12-09).** `MISCIS/JoinSched.lean` runs the scheduler model, with the D37 change, beside the
joined kernel, its reply side and its interrupt table: a step that ends or begins a task's life brings the scheduler's
life steps (reserve and commit or abort; kill, tidy, leave, release) and must leave the two agreeing on who is dead; the
scheduler's own steps (pick, preempt, block, wake, a task's own records) run beside the rest. Proofs in
`MISCIS/Proofs/JoinSched.lean`; `Tests/JoinSched.lean` spawns and picks the supervisor in a reachable run, and shows a live
task the scheduler holds dead breaks the agreement.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| J-12 | 9.1, 9.2 | the scheduling theorems (SCH-L1 to SCH-L4, D37's slot reuse) and every joined theorem hold of the joined kernel with scheduling | `j5_sch_reachable`, `j5_fixed`, `j5_sys4_reachable` | Machine-checked | Source-reviewed | |
| J-13 | 9.1, 8.6 | IPC and the scheduler agree on which tasks are dead; a task making a system call is not dead to the scheduler | `j5_dead_agree`, `j5_syscall_not_dead`; `unscheduled_breaks` shows it rules something out | Machine-checked | Source-reviewed | agreement on death only; IPC's blocked states and the scheduler's are not matched one for one (limitations, item 21) |

**Memory, joined: all six in one model (2026-12-09).** `MISCIS/JoinMem.lean` runs the memory model beside the joined
kernel with its reply side, interrupt table and scheduler, which makes it one model of the whole of MISCIS (SMP
routing's obligations reduce to the IPC and scheduling models, discovery report 7). A step that ends or begins a task's
life brings memory's life steps (spawn, kill, reclaim) and must leave memory and IPC agreeing on who is live; a core
picking a task is the scheduler's step and memory's `runOn` together; and memory's `leave`, which a reclaim needs, is
allowed only when the scheduler has no core on the task. Proofs in `MISCIS/Proofs/JoinMem.lean`; `Tests/JoinMem.lean`
spawns and picks the supervisor through the whole join, and shows memory cannot let it go while core 0 runs it.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| J-14 | 10.1-10.5 | the memory theorems (MEM-L1 to MEM-L7) and every joined theorem hold of the whole joined kernel | `j6_mem_reachable`, `j6_sys5_reachable` | Machine-checked | Source-reviewed | |
| J-15 | 10.1 | memory and IPC agree on which tasks are live | `j6_mem_agree` | Machine-checked | Source-reviewed | |
| J-16 | 10.5 | a dead task's memory is reclaimed only when the scheduler has no core on it | `j6_reclaim_quiescent`, from `j6_cover`; `no_leave_while_running`, `idle_breaks` show both rule something out | Machine-checked | Source-reviewed: `core_still_using`, `CORE_LEAVING` before reclaim (`task/scheduler.rs`) | the scheduler's "on a core" and memory's "running or leaving" are tied in one direction (a core on a task is known to memory); limitations, item 22 |

**The reply cap, as a capability (2026-12-11).** `MISCIS/JoinReplyCap.lean` closes three of limitation 19's four gaps.
It keeps, as a ghost, the slot each call's reply cap is in. `Call` moves the caller's reply cap, one-shot, into the
table of the target's owner, as the capability model's transfer, in the same step as IPC's call and the reply side's.
A reply lands only through that slot, which must hold a valid SEND capability for the mailbox carrying ONCE, and the
landing spends it. Moving the cap to a worker is the capability model's transfer of that slot. An ordinary send, a
blocking send or a `Call` may not go out through such a slot. Proofs in `MISCIS/Proofs/JoinReplyCap.lean`;
`Tests/JoinReplyCap.lean` runs boot, a call, the child's reply through the moved cap and the call's return, and shows
that the joined IPC model's ordinary send through the reply cap is not a step here.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| J-17 | 8.2 | every joined theorem holds with the reply cap tied: each step is one or two steps of `MISCIS/JoinReply.lean` | `j3c_base_reachable` | Machine-checked | Source-reviewed | |
| J-18 | 8.2, 7.6 | a reply lands only through the slot holding that call's reply cap, a valid SEND capability for the mailbox carrying ONCE, and the landing spends it; the slot's holder is the one the reply side names | `j3c_land_through_reply_cap`, `j3c_loc_holder`; `returned` reaches a landed reply and its return | Machine-checked | Source-reviewed: `do_call` posts the cap with ONCE and its number, `place_reply_locked` takes a numbered send, `spend_once` | the record is a ghost of `Capability::call`; limitations item 24 says where it allows more than the kernel |
| J-19 | 8.2 | a numbered send never reaches a queue | `Sys3cStep.ipcOnly`, `Sys3cStep.call` (by construction); `numbered_send_is_ipc` and `numbered_send_refused` show the guard rules a step out | By construction | Source-reviewed: `place_reply_locked` or `ReplyDead`, never `enqueue` | |

**Scheduling, with each step's actor (2026-12-11).** `MISCIS/JoinSchedAct.lean` tags every joined step a task makes
itself with that task, and allows it only while a core is on it. `Tests/JoinSchedAct.lean` has the running supervisor
send on core 0, and shows the same send before any core picks it is a step of `MISCIS/JoinSched.lean` but not of this.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| J-20 | 9.1, 9.2 | every joined theorem with scheduling holds when each step a task makes needs a core on that task | `j5a_sys5_reachable` | Machine-checked | Source-reviewed | |
| J-21 | 9.1, 9.2, 4.3 | whoever makes a step runs on its pinned core; an IPC call is made by a task the scheduler holds running | `j5a_actor_pinned`, `j5a_syscall_running`; `sender_on_core0` reaches one, `untied_step` and `no_step_unpicked` show the tie rules a step out | Machine-checked | Source-reviewed: `handle_send`, `do_call`, `dequeue`, `call_dequeue`, `end_call` and `IrqUnmask` run in the caller | a death names no killer (limitations item 25) |
| J-21a | 9.1, 9.2, 10 | J-20 and J-21 hold of all six responsibilities together: memory joined to the tagged scheduling join, as `Sys6` is to `Sys5` | `j6a_sys6_reachable`, `j6a_syscall_running` | Machine-checked | Source-reviewed | |
| J-25 | 14.4, 14.5, 3.1 | a step that ends a live task is made by a task running on a core: the victim itself, or a holder of SERVICE_CONTROL with WRITE; of all six together too | `stepAct_death`, `j5a_death_by`, `j6a_death_by`; `no_death_unscheduled` rules a death out | Machine-checked | Source-reviewed: the three callers of `kill_task_by_slot` (`kill_current`, `handle_exit`, `kill_by_name` from `handle_kill`, gated at `dispatch.rs:1181`) | |
| J-26 | 8.2, 7.6, 4.3 | J-17 to J-19 hold of the whole joined kernel with actors: each state reached is one `Sys6a` reaches and, with the record, one `Sys3c` reaches; a reply lands only through its call's reply cap, which it spends | `jall_6a_reachable`, `jall_3c_reachable`, `jall_loc_holder`, `jall_land_through_reply_cap`; `Tests/JoinAll.lean` `reach_A7`, `returned_all`, `landed_all` run boot, spawn, a call, the landing and the return through every layer | Machine-checked | Source-reviewed: `do_call` makes the transfer and the queueing under one lock | a `Call` is one step here and a run of two in `Sys6a`; limitations item 26 |
| J-27 | 8.4, 8.6, 9.1 | no wakeup is lost: the scheduler never holds a task blocked on IPC that IPC has let go; every theorem of the whole kernel with actors still holds | `jb_blocked_waits`, `jb_6a_reachable`; `Tests/JoinBlock.lean` blocks the supervisor in `recv` and wakes it with an interrupt (`woken`), and `lost_wakeup_6a`, `lost_wakeup_refused` show the same delivery without the wake is a step of `Sys6a` and not of this | Machine-checked | Source-reviewed: `wake_by_slot` on IPC's release paths, `TASK_WAKE_PENDING` in `block_and_reschedule` | the reason a task blocked is a ghost; limitations item 27 |
| J-28 | 10.1, 10.3, 9.1 | a task that writes its memory or allocates is on its pinned core, and memory holds it running | `j6a_mem_by` (the `mem` step of `Sys6a` needs a core on its actor, `MemAct`); `Tests/JoinMemAct.lean`: `untied_alloc` and `no_alloc_unpicked'` show an `AllocMem` before any core picks the task is a step of `Sys6` and not of `Sys6a`, `alloc_on_core` reaches one on core 0 | Machine-checked | Source-reviewed: `AllocMem` and a user store run in the task's own context; `SpawnImage` maps and grants before the task first runs | the reverse core tie is the leaving window; limitations item 22 |
| J-29 | 12.2, 6.2, 3.1 | interrupt life is one for one with spawn and death, and every `IrqUnmask` the model allows, a dying owner's included, passes the kernel's own-endpoint check | `jI_stage_agree`, `jI_ep_agree`, `jI_unmask_own`, `jI_6a_reachable`; `death_coupled` names IPC's side of a death; `Tests/JoinIrqLife.lean`: `dying_unmask` (a death through every layer, then the dying owner's unmask), `irq_kill_untied` and `irq_kill_refused` | Machine-checked | Source-reviewed: `handle_irq_unmask` compares `current_task_endpoint` (`TASK_ENDPOINT`, kept while the slot is valid) with `registered_endpoint` | `TASK_ENDPOINT` is a ghost; limitations item 28 |
| J-30 | 9.1, 10.5, SCH-001 | every interleaving of the kill-and-claim handshake reads as a run of the scheduler model: the claim is its one-step `pick` at the re-read, the store of Dead its `kill` and `tidy`, the free its `release` with no core on the slot | `refine_step`, `sch_init`, `handshake_sch_reachable`, `handshake_cur_valid`, `free_is_release` (`MISCIS/Proofs/JoinHandshake.lean`); `Tests/JoinHandshake.lean`: `good_reachable`, `good_state`, `bad_unreachable` (without the re-read, core 0 lands on a released slot) | Machine-checked | Source-reviewed: as SMP-L3 | the scheduler model has no CORE_LEAVING; one core, one claim, one killer; limitations item 29 |

**Who awaits a reply, agreed (2026-12-11).** `MISCIS/Proofs/JoinReplyAwait.lean` proves IPC's awaiting callers and
the reply side's awaited calls agree in every reachable state of `Sys3`, so of every join above it. `Tests/JoinReplyAwait.lean`
reads the agreement off a call in flight, and shows a life step that wakes the caller early is not a frame.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| J-22 | 8.2, 8.6 | whoever IPC has awaiting an endpoint, the reply side has awaiting a call to it; whoever the reply side has awaiting a call, IPC has awaiting its target, or that target's incarnation is over | `j3_await_agree`; `in_flight` reads it off a call in flight, `early_wake_breaks` shows the frame rules a step out | Machine-checked | Source-reviewed: `begin_call`, `take_call_waiter`, `clear_call_await`, `kill_task_by_slot` | a life step's effect is framed (`AwFrame`), the death path's reading |
| J-23 | 8.2, 8.6 | a call the reply side holds and IPC no longer waits on can always end, with its landed reply or with `ReplyDead` | `j3_woken_call_ends` | Machine-checked | Source-reviewed: `call_dequeue` takes the place (`routing.rs:927`), then `ReplyDead` (`routing.rs:937`) | no concrete run kills a target mid-call |

**A route's owner, tied to the capability model (2026-12-11).** `MISCIS/Proofs/JoinIrqOwn.lean`; `Tests/JoinIrqOwn.lean`
reads it off the child's routed vector, before and after an interrupt is delivered on it.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| J-24 | 12.2, 3.1 | a route's owner, while live, is the capability model's live task, and the route names its own endpoint; every route names a live task's own endpoint or a dying task's | `j4_route_owner_task`, `j4_route_is_own_or_dying`; `route_is_childs_own`, `still_owned` | Machine-checked | Source-reviewed: `route::register(irq, ep_id)` at spawn (`task/mod.rs:1835`), `handle_irq_unmask` (`dispatch.rs:630`) | a dying owner's unmask is the interrupt model's check (limitations item 20) |

## Memory isolation (M), Phase 5, 2026-12-07

The model is `MISCIS/Memory.lean`; the proofs `MISCIS/Proofs/Memory.lean` and `MISCIS/Proofs/UserPtr.lean`. Every
theorem below but the pointer and ELF ones rests on `memInv_reachable` (eight parts, kept by all thirteen steps).
Tests: `Tests/Memory.lean` reaches a handover sharing an arena, shows the pre-D31 grant leaking a dead driver's
data, and shows an unconfined device writing another task's private frame.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| MEM-L1 | 3.2 | no two tasks map one RAM frame | `mem_disjoint` | Machine-checked | Source-reviewed | the permitted sharing is the model's reading of discovery item 21: device windows, and a DMA arena between two instances of one class (a handover); RAM never |
| MEM-L2 | 10.5 | no frame is freed while reachable | `free_unmapped`, `freed_only_by_reclaim` | Machine-checked | Source-reviewed | "no core can still hold a translation" is the `running` flag (A15): reclaim waits for it, and the per-switch invalidation is source-reviewed |
| MEM-L3 | 10.1, D31 | a newly mapped frame is zeroed | `zero_on_handout` | Machine-checked **with the D31 fix** | Source-reviewed | false at `d30c6dc7` for DMA arenas (`old_grant_leaks`); a handover's arena and device windows are exempt by design |
| MEM-L4 | 3.2, 18 | no kernel frame is user-mapped; user pointers stay below the limit | `no_kernel_frame`; `x86_sound`, `a64_sound`, `rv64_sound`, `arm_sound`, `wrap_refused` | Machine-checked | Source-reviewed: each check is transcribed from its port | a range check, not a mapping check; ARMv7 accepts an empty range at any address up to the limit, null included |
| MEM-L5 | H4a | W^X | `w_xor_x`, `elf_wx`, `elf_perm_wx` | Machine-checked | Source-reviewed | the loader's rule over every flags word; the encoding into each port's page-table bits is not modelled |
| MEM-L6 | 10.2 | `AllocMem` within the limit | `within_budget` | Machine-checked | Source-reviewed | image, stack, arena, MMIO and page-table frames are not counted, as the code does not count them (discovery 12) |
| MEM-L7 | 6.4 | DMA confined where confined | `who_writes`; `unconfined_reaches_private`; `dying_alloc_is_returned` | Machine-checked, given the IOMMU (A17) | Source-reviewed | the IOMMU's confinement is assumed; an unconfined device reaching any frame is shown, which is 6.4's TCB statement |

## Scheduling (S), Phase 6, 2026-12-07

The model is `MISCIS/Sched.lean`; the proofs `MISCIS/Proofs/Sched.lean` (`SchInv`, seven parts, three of them
under the proposed kill-path change). Tests: `Tests/Sched.lean`.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| SCH-L1 | 9.1, SCH-001 | Dead is final within a life | `dead_stays_dead` | Machine-checked | Source-reviewed | `wake_by_slot` returns on Dead; the kill path's second Dead store is not needed in the model |
| SCH-L2 | 9.1 | a task runs only on its pinned core | `runs_on_pinned`, `one_core` | Machine-checked | Source-reviewed | the claim protocol (`claimed_is_ours`, the Dekker handshake) is one step here |
| SCH-L3 | SCH-002 | a reused slot inherits nothing | `reserve_resets` (four records); `reserve_inherits_nothing` (the two IPC records, with the change) | Machine-checked, all six records with the D37 fix (merged at `1ff51477`) | Source-reviewed | a counterexample for the kernel before the fix (`zombie_records_survive`, discovery item 28) |
| SCH-L4 | 4.3 | scheduling grants nothing | - | Holds by construction: the scheduler model has no capability state | - | not joined to the capability model; the scheduler code writes no capability table (source-reviewed) |
| SCH-R1 | 9.1, 26.7 | a sleep returns no earlier than its deadline | `sleep_on_time` (`MISCIS/Wake.lean`, with the sleep re-checking the time); `second_sleep_early` (`Tests/Wake.lean`, the code as it is) | **Counterexample in the model** for the code; machine-checked for the repair | Source-reviewed | only the sub-tick sleep (`Armed::Pending`, today the Pi 2's) blocks once and returns: every other receive-type wait re-checks. The model is one task; the repair is not applied (`docs/discovery.md`) |

## Interrupt routing (I/R) and SMP routing, Phase 7, 2026-12-07

The model is `MISCIS/Irq.lean`; the proofs `MISCIS/Proofs/Irq.lean` (`IrqInv`, three parts, kept by all eight steps).
Tests: `Tests/Irq.lean`.

| ID | Constitution | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| INT-L1 | 12.2 | one owner per vector, live or dying | `route_owned` | Machine-checked | Source-reviewed | a second claim overwrites the first and is said (SEC-16); the model allows it, as the code does |
| INT-L2 | 12, 6.2 | death clears routes and masks lines | `death_clears_routes` | Machine-checked | Source-reviewed | the masking is at the controller (`mask_vector`); that the controller does it is a hardware assumption |
| INT-L3 | 12 | a reused id receives no old interrupt | `freed_id_unrouted`; `early_free_hands_line` | Machine-checked | Source-reviewed: the kill path releases routes (3107-3108) before freeing ids (3149, 3263), the failed-spawn path likewise | routes are keyed on the bare id, so this rests on that ORDER; the test shows the other order breaks it |
| SMP-L1 | 8.3 | a cross-core send obeys the same rules | the joined model's send steps | Holds by construction | Source-reviewed: the routing tables are global, the core only decides who wakes | no step in any model depends on the sender's core |
| SMP-L2 | 10.5, SCH-001 | a slot's memory is freed only after no core holds it | `freed_only_by_reclaim` (frames wait for `running`); `SchStep.release` (the slot waits for every core) | Machine-checked in two models | Source-reviewed | **under sequential consistency**, stated as hypothesis A15 and A20: the kill-and-claim handshake is SeqCst in the code (`task/scheduler.rs`, V3) and is one step in the models; the handshake itself is interleaved access by access in its own model (SMP-L3) |
| SMP-L3 | 10.5, SCH-001 | in every interleaving of a core's switch-in with a kill on another core, the killer frees a task only when that core is not on it | `handshake_safe`, from `inv_reachable` (`MISCIS/Proofs/Handshake.lean`); `store_order`, `load_order`, `old_abort` and `no_recheck` show each of four choices reversed breaks it; `recheck_saves`, `frees_after` | Machine-checked | Source-reviewed: `core_release_current`, `core_abort_claim`, `core_finished_leaving`, `core_still_using`, `yield_current`, `kill_task_by_slot` | under sequential consistency, which the code's SeqCst accesses give; one switching core and one killer; joined to the scheduler model by J-30 |

## Auxiliary (AUX), 2026-12-07

| ID | Statement | Evidence | Proof | Limits |
|---|---|---|---|---|
| AUX-1 | each auxiliary system call changes no MISCIS table, or is modelled with the change it makes | `docs/auxiliary.md`: all 45 dispatch arms, each modelled or reviewed | Source-reviewed (the modelled half by its Lean steps) | the review found one write the models lacked - `FireIrq`'s interrupt event, a kernel-made message - now `kernelSend` |

## Bounds (BND), 2026-12-07

| ID | Statement | Evidence | Proof | Limits |
|---|---|---|---|---|
| BND-L1 | every table's bound holds, and reaching it is a defined refusal | `docs/bounds.md`, all eighteen parts of section 7.1 plus the queues | Reviewed per table; proved where a theorem exists (`queue_bounded`, `within_budget`, `free_unmapped`, and `endpoint_ids_bounded` / `never_drops`: the 4096 panic is unreachable given at most 128 ids out) | four exceptions found, two remaining: the generation counter panics at 2^32 and the routing table panics if full at boot, both by design. Closed: a full name directory now refuses the spawn (D41), and a Call's reply goes to its reply place, which a full queue cannot fill (the reply tag; IPC-R3) |

## Not yet modelled

None. Every obligation of the discovery report, section 11, is above: machine-checked, shown false by a
counterexample, held by construction, or reviewed in the code with the review named.

## Invariant parts (supporting)

`CapGen`, `EpBelow`, `StableFixed`, `DirAlive`, `OwnerDeleg`, `EpIsEndpoint`, `ImageSpawnSup`, `OneSup`: each
proved to hold in every reachable state (`inv_reachable`). They are lemmas for the rows above, not obligations of
their own; `EpBelow` is the mathematical form of the D25 fix.
