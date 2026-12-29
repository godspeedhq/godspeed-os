# MISCIS-Lean

A mathematical model of MISCIS, the six responsibilities of the GodspeedOS kernel (`CLAUDE.md` 4.3), written in
[Lean 4](https://lean-lang.org/), with machine-checked proofs of what the kernel guarantees, and explicit records
of what it does not.

**Lean is not part of GodspeedOS.** Nothing here is built into an image, no GodspeedOS build reads this folder,
and the operating system builds and runs without Lean installed. The proofs live beside the code they describe so
that a kernel change and the model's update can be one pull request.

## Status

| Phase | State |
|---|---|
| 1. Discovery | done: [`docs/discovery.md`](docs/discovery.md), reviewed 2026-12-06 |
| 2. Foundations | done: the capability state, every capability step, boot |
| 3. Capabilities (first milestone) | done, machine-checked: see below |
| 4. IPC | done for queues and waits, and for which message a `Call` returns (IPC-L5), machine-checked: see below, oldest-first included |
| Joining capabilities and IPC | done, machine-checked: see below (the reply model stays apart) |
| 5. Memory isolation | done, machine-checked: see below (frames as a relation; TLB as quiescence) |
| 6. Scheduling | done, machine-checked: see below; it found a slot-reuse race (discovery item 28), now fixed (D37) |
| 7. Interrupts and SMP routing | done: interrupt routing machine-checked; SMP routing's two obligations reduce to proved ones, under sequential consistency (see the proof register) |
| The repaired reply side | done, machine-checked (2026-12-08): the per-call number and the reply place, `docs/reply-design.md` on `feat/v1-groundwork` |
| All six joined | done, machine-checked (2026-12-09): the reply side, interrupt routing, scheduling and memory added to the join one at a time |
| The kill-and-claim handshake, interleaved | done, machine-checked under sequential consistency (2026-12-09) |

**What is machine-checked** (all at GodspeedOS `d30c6dc7`, every theorem resting only on Lean's three standard
axioms):

- an invariant of eight parts holds in **every state the kernel can reach from boot**, over every capability
  operation an adversarial userspace can perform (`inv_reachable`);
- a stale capability (one whose resource has moved on) **never authorises anything again**, whatever happens
  next, including the id being freed and reused (`stale_never_valid`, `ended_never_valid`);
- **only the supervisor ever holds IMAGE_SPAWN**, the authority to start arbitrary code (`only_supervisor_holds_image_spawn`);
- at most one live supervisor (`at_most_one_supervisor`);
- the stable gate resources never change, which is what makes the kernel's generation-free privilege check sound
  (`stable_fixed`);
- rights never widen on a copy, a transfer or a mint (`derive_sub`, `narrowRecv_sub`, `resourceMint_sub`);
- **every capability has an origin** (CAP-L1): after any step, each capability a task holds was already held - by
  that task, or by another WITH GRANT - on the same resource and generation with rights no wider, or was made at
  one of eight listed mint sites under that site's condition (`provenance_step`; nothing is held at boot,
  `provenance_init`);
- **a spawn never escalates** (CAP-L7): a newly live task holds a privilege only by rule (the log capability,
  DEVICE_POWER, DEVICE_PORT), from a task that held it with GRANT, or from the supervisor's catalogue while no supervisor lives
  (`no_privilege_escalation`);
- **a ONCE capability is never copied**, and a spent one sends nothing (CAP-L8): a ONCE capability after any step
  was there before, or is the slot's own capability spent down to ONCE alone, or is a fresh one-shot made from a
  capability without ONCE, or was moved out of a slot left empty, made one-shot on the way when it is `Call`'s reply
  cap (`once_step`, `spent_sends_nothing`, `call_copy_is_one_shot`).
- **the sender's stamps cannot be forged** (CAP-L10, backlog/fixed/118): a message's SERVICE_CONTROL flag and its
  PACKAGE_CONTROL flag, set by the kernel and read by the supervisor before it restarts, starts or installs
  anything, are each set only for a task that held that resource with WRITE at some moment of the run. The model
  takes the resource as a parameter (`controls_flag_honest`, `queued_flag_honest`; `packages_flag_honest` for
  PACKAGE_CONTROL by name).
- **who can ever hold a privilege** (CAP-L11): a privilege capability that can be used (READ or WRITE) never carries
  GRANT, so it never moves from the task a spawn put it in, and a spawn names only what its row pins. The rows are
  `MISCIS/GrantTable.lean`, generated from Commandment VII's pinned grants (`scripts/grant_table_check.py` fails the
  build when they differ). So, in every reachable state: only the shell, as `shell` or `remote-shell`, can power off or reboot
  (`only_shell_powers_off`, `only_shell_reboots`); SERVICE_CONTROL is held by the supervisor, the shell, `chaos`,
  `control` and the probes (`service_control_holders`); `godspeed-pm` can never `Kill` (`godspeed_pm_cannot_kill`);
  the keyboard is read by the shell, `chaos`, `observe-live` and installed apps (`keyboard_readers`). The one
  assumption, read in the supervisor's source and not proved: a spawn names only its row's privileges.
- **who can send to whom** (CAP-L12, backlog/fixed/122): a live task holding a live capability to an endpoint is
  its owner, the supervisor, a task whose row pins ACQUIRE_ANY, or one whose spawn could name that endpoint as a
  peer (its row's `peer:` pins, or any name but `supervisor` for a spawn on command, a probe or an installed
  package); otherwise it obtained the capability at runtime, and another live task holding it with GRANT handed it
  over (`endpoint_holder`, `obtained_by_granter`). Held WITH GRANT, the peer case needs a PEERS_GRANT row
  (`endpoint_grant_holder`, `pinned_peer_no_grant`), true since the kernel takes GRANT off a capability the
  spawner installs. So `supervisor_senders` lists the rows that can reach the supervisor and
  `block_driver_senders` those that can reach `block-driver`. Assumed, read in the source: a spawn names only
  peers its row allows, and the kernel installs only what it resolved for them.
- **every live endpoint has one owner** (CAP-L13, section 22 P5): an endpoint whose record is Alive is the own
  endpoint of exactly one live task (`endpoint_one_owner`).
- **a restart re-points a name to a newer incarnation** (CAP-L14, section 22 P8): a step that makes a name point
  somewhere new brought a task to life owning that endpoint, at a generation above every endpoint capability held
  before it (`name_repointed_fresh`). `Tests/Owner.lean` kills a child and respawns it under the same name and
  endpoint id, and the supervisor's capability to the old one is not live.
- **"nobody holds it" is final** (CAP-L15, CLAUDE.md 7.10): once no live task's table and no message holds a usable
  capability to a delegated resource in its present life, no step makes one (`gone_final`), so no task uses it again
  in that life (`gone_no_use`). It is what lets an owner act on `ResourceHeld`'s "no".

And for IPC (Phase 4, a separate model; every theorem rests on `ipcInv_reachable`):

- no queue ever holds more than sixteen messages (`queue_bounded`);
- a task blocked sending is never orphaned: its message is held, on a live endpoint whose queue is full
  (`blocked_sender_not_orphaned`);
- nothing ever waits on a dead endpoint, whether sending to it, receiving on it or awaiting its reply
  (`no_wait_on_dead`);
- no receiver sleeps beside a message (`no_lost_wakeup`);
- re-registering an endpoint id never finds a blocked sender on it (`reregister_finds_no_sender`);
- blocked senders are served **oldest first**: no two share a start number (`seq_distinct`), there is always an
  oldest to serve (`promote_enabled`), and a younger sender never leaves its wait with success while an older one
  on the same endpoint still waits (`no_overtaking`);
- **no message is ever duplicated**: a step adds at most one place holding a message, and only by sending it;
  promoting a blocked sender moves its message rather than copying it (`no_duplication`);
- **a transferred capability is moved, never copied** (CAP-L9, `MISCIS/Flight.lean`): it leaves the sender's table
  into flight and is installed from there, as the kernel does, and each move leaves the count of places holding it
  unchanged (`post_moves`, `install_moves`); every capability guarantee holds with capabilities in flight
  (`finv_reachable`), and one whose resource ended while it was in flight authorises nothing on arrival
  (`flight_stale_never_valid`).

And for the reply side of `Call` (IPC-L5, `MISCIS/Reply.lean`, a third model; both rest on `rInv_reachable`):

- a `Call` that returns hands back a message sent by the **incarnation it called**: never another endpoint's,
  never a dead predecessor's on a reused id (`call_returns_called_incarnation`);
- `ReplyDead` is never premature: once it applies, nothing from that incarnation ever reaches the caller
  (`replyDead_final`).

And one thing that is **not** true, shown by reachable runs in `Tests/Reply.lean`: a `Call` does not always return
its own answer. The kernel matches a reply by who sent it, not by the reply cap it came on, so a late reply to an
earlier, timed-out call, or an ordinary message from the target, is returned instead; and a reply sent by a worker
the reply cap was moved to is never returned at all. `docs/discovery.md` (status, 2026-12-07) has both.

And with the capability and IPC models run as one kernel (`MISCIS/Join.lean`, every IPC send and receive gated by
the capability check, every death and spawn carried out on both sides):

- every run of the joined kernel is a run of each model, so **every capability theorem and every IPC theorem above
  holds of the joined kernel** (`join_cap_reachable`, `join_ipc_reachable`);
- the two always agree on which tasks and endpoints are alive (`join_coupled`), and every capability step the
  capability model allows, the joined kernel can take (`join_follows_cap_step`);
- a message enters a queue, or a sender comes to wait blocked, only from a task holding a valid SEND capability
  for that endpoint at that moment - or, for a queue, as a message the kernel makes itself (an interrupt event, a
  death notice), which no task's authority stands behind (`message_needs_send_cap`, `blocked_needs_send_cap`);
- a capability that passes the check names an endpoint IPC sees alive: the generation check is the liveness check
  (`authorised_target_live`), and the endpoint's two generations - the resource table's, which the capability
  check reads, and the routing entry's, which the send path checks - agree whenever a capability passes, so the
  second check never disagrees with the first (`routing_check_agrees`, discovery 7.2);
- **a death reclaims everything** the model holds (LIF-L2): afterwards the task's table is empty, no capability for
  its endpoint or a resource it owned validates, no name points at its endpoint, IPC sees the endpoint dead, and
  nobody holds a record for it or waits on it (`death_reclaims`); and in the memory model its reclaim leaves it mapping
  nothing, with every RAM frame it had back in the allocator (`reclaim_returns_frames`);
- **a send has exactly one outcome** (IPC-L2): refused, delivered or blocked, decided by the state; never two
  (`send_outcome_exhaustive`, `send_outcome_exclusive`), and a delivered send's message is in the queue
  (`delivers_step`, `blocks_step`).

And for memory isolation (Phase 5, `MISCIS/Memory.lean`; every theorem rests on `memInv_reachable`):

- **no RAM frame is ever shared**: two tasks map one frame only if it is a device window or an arena frame both
  hold for the same device class, a handover's two instances (`mem_disjoint`, MEM-L1);
- a free frame is mapped by no task, and a frame becomes free only by reclaiming a dead task no core is running,
  which alone mapped it (`free_unmapped`, `freed_only_by_reclaim`, MEM-L2);
- a frame newly mapped into a task holds zeros, unless it is a device window or a handover's shared arena
  (`zero_on_handout`, MEM-L3); the kernel before D31 broke this, shown in `Tests/Memory.lean`;
- no task maps a kernel frame (`no_kernel_frame`), and every port's user-pointer range check accepts only ranges
  wholly below that port's user limit, wraparound included (`x86_sound`, `a64_sound`, `rv64_sound`, `arm_sound`,
  MEM-L4);
- no user mapping is writable and executable, and the loader's flag rule guarantees it for every ELF flags word
  (`w_xor_x`, `elf_wx`, MEM-L5); `AllocMem` never passes the limit (`within_budget`, MEM-L6);
- a frame's contents change only by a task that maps it writable and can still run (live, or dead while a core has
  not yet left it), or a device of a held class - inside its
  arena if confined; an unconfined device can write any task's private frame, which is why it is in the TCB
  (`who_writes`, MEM-L7).

And for scheduling (Phase 6, `MISCIS/Sched.lean`; every theorem rests on `schInv_reachable`):

- a Dead task stays Dead within its life: only the commit of a just-reserved slot takes it out (`dead_stays_dead`,
  SCH-L1);
- a core runs only tasks pinned to it, so a task runs on one core and never migrates (`runs_on_pinned`,
  `one_core`, SCH-L2);
- a reused slot starts with no wake flag, deadline, badge or pending capability from its previous life
  (`reserve_resets`, SCH-L3), and - with the D37 fix (merged at `1ff51477`) - no call-await or blocked send
  either (`reserve_inherits_nothing`). Before that fix, a task killed while still executing on its core could
  register either after the kill path cleared it, and the next task in the slot inherited it (`Tests/Sched.lean`,
  discovery item 28).

And for interrupt routing (Phase 7, `MISCIS/Irq.lean`; every theorem rests on `irqInv_reachable`):

- a vector routes to one endpoint, owned by a live or dying task (`route_owned`, INT-L1);
- once a dead task's routes are released, no vector reaches its endpoints and every unrouted line is masked
  (`death_clears_routes`, INT-L2);
- an endpoint id is freed only when no vector routes to it, so its next owner inherits no interrupt line
  (`freed_id_unrouted`, INT-L3) - the order the kill path keeps, and `Tests/Irq.lean` shows what the other order
  would do;
- only a line's route owner can reopen it, live or dying with its route still registered (`unmask_by_owner`).

For the reply side as the kernel does it after the 2026-12-08 repair (`MISCIS/ReplyTag.lean`; `tInv_reachable`):

- **a `Call` returns its own reply**: what it returns was sent on the reply cap of that call, by whoever holds the
  cap, and nothing else (`tcall_returns_its_reply`);
- **a reply always lands**: a reply to the call its caller still awaits goes to the caller's reply place, which a
  full queue cannot refuse (`treply_lands`), and the place holds only the awaited call's reply (`tplace_is_awaited`).

And with all six as one kernel (`MISCIS/JoinReply.lean` to `MISCIS/JoinMem.lean`, each layer adding one model to the
one before):

- every run of the whole is a run of each model, so **every theorem above holds of the whole kernel**
  (`j3_sys_reachable` to `j6_mem_reachable`, by projection);
- the parts agree where they meet: the reply side and IPC on which endpoints are alive (`j3_live_agree`); a reply
  lands only after a SEND check (`j3_land_needs_send_cap`); a route names a live endpoint or a dying task's
  (`j4_routes_live`); IPC and the scheduler on which tasks are dead (`j5_dead_agree`); memory and IPC on which are
  live (`j6_mem_agree`);
- **a dead task's memory is reclaimed only once no core is on it** (`j6_reclaim_quiescent`, CLAUDE.md 10.5).

And for the one place the kernel's correctness turns on two cores interleaving (`MISCIS/Handshake.lean`):

- in every interleaving of a core switching into a task with a kill on another core, each memory access a step,
  **the killer frees a task only when the core is off it** (`handshake_safe`, SMP-L3); reversing any of four choices
  the code makes breaks it (`Tests/Handshake.lean`).

**What that does not mean.** These are facts about the MODEL. That the model matches the Rust is established by
source review and traceability (every definition names the code it models), not by a tool. All six responsibilities
are modelled and run as one model, but each join ties only what it states (limitations, items 19 to 22); steps are
atomic except in the handshake model, which interleaves the one split SMP routing rests on, under sequential
consistency (item 23); and every auxiliary system call is reviewed against MISCIS state
(`docs/auxiliary.md`, AUX-1), and every table's bound against what happens at it (`docs/bounds.md`, BND-L1;
the endpoint-id panic at 4096 is proved unreachable, `endpoint_ids_bounded`). [`docs/limitations.md`](docs/limitations.md) is the full
list, and [`docs/proof-register.md`](docs/proof-register.md) tracks every obligation from the discovery report.
[`docs/refinement.md`](docs/refinement.md) goes one step further: for every model step, what checks its link to the
Rust mechanically today (Creusot, Kani, a host test, or review alone), and which link to close next.
[`docs/test-map.md`](docs/test-map.md) takes each section 22 test (CLAUDE.md 22, `osdev/src/validator.rs`) and says
whether its claim is proved here, partly, or outside the model, with the theorems; `scripts/test_map_check.py`
holds it in `osdev`'s build (backlog/fixed/123).

## Reading it

Start with [`docs/mathematical-model.md`](docs/mathematical-model.md): it explains the model and each proof in
plain English, with the mathematics introduced as it is needed. Then the files, in this order:

| File | What it is |
|---|---|
| `MISCIS/Basic.lean` | the vocabulary: bounds, rights, capabilities, resource records, the stable ids |
| `MISCIS/State.lean` | the kernel's capability state, the two checks it makes (`Valid`, `Holds`), boot |
| `MISCIS/Capabilities.lean` | every step that changes who holds what (`Step`), and reachability |
| `MISCIS/Proofs/Capabilities.lean` | the invariant, its proof for every step, and the milestone theorems |
| `MISCIS/IPC.lean` | endpoints, their queues and the tasks waiting on them (`IpcStep`) |
| `MISCIS/Proofs/IPC.lean` | the IPC invariant, its proof for every step, and the IPC theorems |
| `MISCIS/Reply.lean` | the reply side of `Call`: generations, stamps, and which message a call returns (`RStep`) |
| `MISCIS/Proofs/Reply.lean` | its invariant, and the two reply theorems |
| `MISCIS/Join.lean` | the two models as one kernel: gated IPC steps, deaths and spawns on both sides (`SysStep`) |
| `MISCIS/Proofs/Join.lean` | the agreement invariant, the projections, and the authority theorems |
| `MISCIS/Memory.lean` | frames, the page tables as a relation, reclaim after quiescence (`MemStep`) |
| `MISCIS/Proofs/Memory.lean` | the memory invariant and MEM-L1 to MEM-L7 |
| `MISCIS/Proofs/UserPtr.lean` | each port's user-pointer range check, and the loader's W^X rule, as the code is |
| `MISCIS/Sched.lean` | task slots, their states, pinned cores, per-life records, the kill path in the code's order (`SchStep`) |
| `MISCIS/Proofs/Sched.lean` | the scheduler invariant and SCH-L1 to SCH-L3 |
| `MISCIS/Irq.lean` | the vector-to-endpoint table, line masks, id ownership (`IrqStep`) |
| `MISCIS/Proofs/Irq.lean` | the routing invariant and INT-L1 to INT-L3 |
| `MISCIS/Flight.lean`, `MISCIS/Proofs/Flight.lean` | capabilities in flight: a transfer in two steps, and CAP-L9 |
| `MISCIS/Proofs/Held.lean` | "nobody holds it" is final for a delegated resource (CAP-L15, `ResourceHeld`) |
| `MISCIS/Wake.lean`, `MISCIS/Proofs/Wake.lean`, `Tests/Wake.lean` | the wake-pending flag and a sub-tick sleep: every other one returns at once on the Pi 2, and the repair (`docs/discovery.md`) |
| `MISCIS/Mailbox.lean`, `MISCIS/Proofs/Mailbox.lean`, `Tests/Mailbox.lean` | a Call's reply refused by a full mailbox is never received (`docs/discovery.md`) |
| `MISCIS/ReplyTag.lean`, `MISCIS/Proofs/ReplyTag.lean` | the reply side after the 2026-12-08 repair: a number per call, a reply place per mailbox (`TStep`) |
| `MISCIS/JoinReply.lean`, `JoinIrq.lean`, `JoinSched.lean`, `JoinMem.lean` (and their proofs) | the joins, one model at a time (`Sys3` to `Sys6`): the agreement each adds, and the projections |
| `MISCIS/JoinReplyCap.lean`, `MISCIS/Proofs/JoinReplyCap.lean`, `Tests/JoinReplyCap.lean` | the reply cap as a capability: `Call` moves it one-shot, a reply lands only through it and spends it, a numbered send never reaches a queue (`Sys3c`) |
| `MISCIS/Handshake.lean`, `MISCIS/Proofs/Handshake.lean` | the kill-and-claim handshake, one memory access per step (`Step`, `handshake_safe`) |
| `MISCIS/Proofs/JoinReplyAwait.lean` | IPC and the reply side agree on who awaits a reply; a woken caller's call can always end (J-22, J-23) |
| `MISCIS/JoinMemAct.lean` (and its proofs), `Tests/JoinMemAct.lean` | memory joined to the tagged scheduling join: the actor tie of all six together (J-21a), memory's own steps included (J-28) |
| `MISCIS/Proofs/KillAct.lean` | every death has a running cause: the victim, or a SERVICE_CONTROL holder (J-25) |
| `MISCIS/JoinAll.lean`, `MISCIS/Proofs/JoinAll.lean`, `Tests/JoinAll.lean` | the whole joined kernel with the reply cap a capability: `Sys6a` and `Sys3c` in lockstep, and a run where a reply lands (J-26) |
| `MISCIS/JoinBlock.lean`, `MISCIS/Proofs/JoinBlock.lean`, `Tests/JoinBlock.lean` | IPC's waits tied to the scheduler's `blocked`: a task IPC releases is woken, no wakeup is lost (J-27) |
| `MISCIS/JoinHandshake.lean`, `MISCIS/Proofs/JoinHandshake.lean`, `Tests/JoinHandshake.lean` | every interleaving of the kill-and-claim handshake is a run of the scheduler model (J-30) |
| `MISCIS/JoinIrqLife.lean`, `MISCIS/Proofs/JoinIrqLife.lean`, `Tests/JoinIrqLife.lean` | interrupt life one for one with spawn and death; a dying owner's unmask passes the kernel's own-endpoint check (J-29) |
| `MISCIS/Proofs/JoinIrqOwn.lean` | a route's owner is the capability model's live task, the route its own endpoint (J-24) |
| `MISCIS/JoinSchedAct.lean` (and its proofs) | the scheduling join with each step's actor, capability steps included (`MISCIS/StepAct.lean`): a system call is made by a task a core runs (J-20, J-21) |
| `MISCIS/Proofs/ProvenanceRun.lean` | CAP-L1 over a whole run: every capability held traces to a mint, no narrower (`provenance_run`) |
| `MISCIS/Proofs/Bounds.lean` | the endpoint-id allocator: its counter never reaches the panic |
| `MISCIS/Proofs/Owner.lean`, `Tests/Owner.lean` | one owner per live endpoint, and a restart's name at a newer incarnation (CAP-L13, CAP-L14) |
| `docs/test-map.md` | each section 22 test: proved, partly, or outside the model, and by which theorems |
| `docs/auxiliary.md`, `docs/bounds.md` | the AUX-1 and BND-L1 reviews, call by call and table by table |
| `Tests.lean` and `Tests/` | non-vacuity, one file per model: interesting states are reachable, and each invariant can fail |
| `Audit.lean` | which axioms each theorem rests on |

## Running it

Lean is installed with [elan](https://github.com/leanprover/elan); `lean-toolchain` pins the exact version
(4.36.0), so `elan` fetches it on first use. There are no other dependencies.

```bash
bash verification/miscis-lean/scripts/check.sh
```

builds everything, refuses any `sorry`, `admit` or declared `axiom`, and refuses a theorem that rests on any axiom
beyond the three standard ones. CI runs the same script (`.github/workflows/verify-miscis.yml`).

On Windows it runs in WSL, beside Kani and Creusot (`verification/README.md`).
