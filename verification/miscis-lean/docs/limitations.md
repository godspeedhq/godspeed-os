# Limitations

What the machine-checked results do NOT establish. Read this before citing any of them.

1. **The model is not the code.** Every theorem is about `MISCIS/*.lean`. That it describes the Rust is a
   source-reviewed claim: each definition names the code it models (`file:line` at `d30c6dc7`), and the
   simplifications are listed in `assumptions.md`. No tool checks the correspondence, and a kernel change can make
   the model stale without any build failing. CI re-runs the proofs on a kernel change; it cannot tell whether the
   model still matches.
2. **Six responsibilities, joined into one model since 2026-12-09.** (Until then: two of them joined, and the reply side with them; items 19 to 22 record how each of the others was joined and what each join does not tie.) Capabilities and IPC run together as one kernel
   (`MISCIS/Join.lean`), where every IPC send and receive passes the capability check and every death and spawn
   happens on both sides. Memory isolation, scheduling and interrupt routing each have a model of their own, not
   joined to the others; SMP routing's obligations reduce to those models. That no memory, scheduling or interrupt
   step changes a capability table, and no auxiliary system call writes a MISCIS table except as modelled, is
   source-reviewed (`docs/auxiliary.md`, AUX-1), not machine-checked. In the join a send and the capability
   transfer it carries are two steps, and the join allows some pairings of a capability step with life-cycle IPC
   steps that the kernel never makes; both only let the model do more.
3. **No concurrency.** Each step is atomic (A1). Weak memory ordering, and interleavings across cores, are not
   modelled; the registry's three stated limits stand. One exception, item 23: the kill-and-claim handshake is
   modelled one memory access at a time.
4. **Provenance is proved one step at a time** (2026-12-07, `provenance_step`). Every capability a task holds
   after a step was held before (by it, or by another with GRANT) or was made at one of seven mint sites. The list
   of sites is the model's reading of the code; a mint site the code has and the model lacks would not be caught
   here, only by source review. **Over a whole run since 2026-12-11** (`provenance_run`,
   `MISCIS/Proofs/ProvenanceRun.lean`): every capability a live task holds in a reachable state has an origin, an
   earlier step of the run at which a mint site made a capability on the same resource and generation, no narrower
   (ONCE aside). What it does not say: which chain of copies led from that mint to the holder.
5. **Generation wrap** is modelled as a refused step (A10). The code's counter check happens after the increment;
   the model does not capture another core passing the wrap first.
6. **Liveness is not addressed.** Nothing here says a call returns, a task runs, or the supervisor's respawn
   succeeds. Every theorem is a safety property.
7. **Hardware.** None of these results needs a hardware assumption, and none says anything about DMA, the MMU or
   interrupt delivery.
8. **The kernel defects found in discovery are not fixed** (discovery report, section 12). The model follows the
   code where the code is right for capability state; the spawn-name panic (LIF-L3) is a counterexample to an
   obligation the model does not yet include.
9. **The defects are fixed in the code, not in the model's citations** (2026-12-06). Six of section 12's seven code
   defects are fixed in GodspeedOS (merged at `1ff51477`), and the seventh (SoC device DMA) is recorded
   there; backlog/90 D30-D36 has each with its evidence. The capability model's `file:line` citations are still at
   `d30c6dc7`. Item 8 above describes the code at that commit.
10. **IPC order is modelled by the start number, not the count beside it** (2026-12-07). Oldest-first is proved
    (IPC-L3), with the order the kernel's `seq`. The kernel's `take_oldest` first reads a per-endpoint `waiting`
    count and gives up at zero; the model does not have that count, and takes it to equal the number of records
    (source-reviewed on every path that adds or removes one). `Call` into a full queue and `try_send` are not IPC
    steps.
11. **The reply side is a third model, apart from the other two** (`MISCIS/Reply.lean`, 2026-12-07). It has
    generations and the kernel's sender stamp, which the IPC model lacks, but its queues are unbounded, it has no
    blocked senders, a request's reply cap is held by the target from the moment it is queued, and a
    `CallDeadline` that times out while still sending (the request withdrawn) is not a step. Each of these allows
    more behaviour, not less, so its two safety theorems are not weakened by them; but they are about this model,
    not the IPC model, and nothing yet proves the two agree on the steps they share.
15. **Interrupt routing is modelled on its own** (Phase 7, 2026-12-07); the controller is assumed to mask and
    unmask as asked. Since 2026-12-10 the joined model queues an interrupt only below the reserve and otherwise masks
    the line (`miss`); the owed bit and its one retry (`retry_missed`) are not modelled - any later `deliver` stands
    for it, a superset - and are pinned by the host test `t14_interrupt_route.rs` instead. SMP
    routing has no model of its own: its two obligations reduce to the IPC, memory and scheduling models, and
    SMP-L2 holds there only under sequential consistency for the kill-and-claim handshake, which the code makes
    SeqCst and the models make one step.
14. **Scheduling is modelled on its own** (Phase 6, 2026-12-07), with abstract cores and the claim as one step
    (A20). It models the kill path in the code's order, which is how it found discovery item 28; the fix
    (D37, merged at `1ff51477`) is a boot flag in the model, so the model holds the kernel before and after. SCH-L4 holds only because this model has no
    capability state, and the scheduler is not joined to the capability model.
13. **Memory isolation is modelled on its own** (Phase 5, 2026-12-07). It is not joined to the capability and IPC
    models, so "a dead task's frames are reclaimed" (the frames half of LIF-L2) is proved in the memory model only.
    Page tables are a relation (A14), the TLB is a quiescence flag (A15), and the IOMMU is assumed to do what its
    tables say (A17). The arena zeroing is the D31 fix's (merged at `1ff51477`), after the commit
    this model's other citations are at.
12. **A capability's journey is one model, but not joined to the IPC queues** (CAP-L9, 2026-12-07). The flight
    model (`MISCIS/Flight.lean`) has the capability leave the sender's table into flight and be installed from it,
    as the kernel does, and proves the count of places holding it unchanged by each move. Its flight is a list of
    capabilities, not the IPC model's queues: which message a capability rides in, and that the message reaches the
    receiver the capability is installed for, is the IPC model's (`no_duplication`), not joined to this one.
16. **The wake-pending flag is modelled for one task** (`MISCIS/Wake.lean`, 2026-12-07): ordinary receives, the
    sub-tick sleep and time. Which wake set the flag, other tasks, and the tick-granular sleep (which re-checks) are
    not in it. It shows the early return the code allows and proves the repair; it does not show that nothing else
    consumes or sets the flag, which is source-reviewed.
17. **A full mailbox is modelled for one call** (`MISCIS/Mailbox.lean`, 2026-12-07): one reply, any amount of
    other traffic, and the caller taking its reply. Deadlines, the server's death and the caller's other
    messages are not in it, and the queue is the depth alone; it is not joined to the IPC or reply models.
18. **The repaired reply side is a fourth model, apart from the others** (`MISCIS/ReplyTag.lean`, 2026-12-08). It
    keeps the simplifications of item 11, and adds three. A call's number is its index among every call made, so
    numbers never repeat; the kernel's are per mailbox and 32 bits, unique among one mailbox's calls until its
    counter wraps, after four billion of them. A reply the kernel refuses changes nothing, so it is no step here, and
    the `ReplyDead` its sender is told is not modelled. And `ReplyDead` to the caller still means the CALLED
    incarnation is over: a server that moves the cap to a worker and then dies ends the call though the worker
    might answer, which the model allows and does not call wrong, because CLAUDE.md 8.2 says so.
19. **The reply side is joined, and four things about it are not tied** (`MISCIS/JoinReply.lean`, 2026-12-09). The
    reply model runs inside the joined kernel and agrees with IPC on which endpoints are alive (J-7), and a reply lands
    only after a SEND check (J-8). Since 2026-12-10 the capability model's transfer makes `Call`'s copy one-shot as the
    kernel does; its call number is still the reply side's alone. Not tied: (a) the reply side's reply cap is not the capability model's capability,
    so the check is on ANY SEND capability for the caller's mailbox, not on the numbered cap the kernel moved with the
    request; (b) the capability model's transfer of that cap to the replier is a separate step, and no joined test run
    builds it, so a joined run where a reply actually lands is not constructed (`Tests/JoinReply.lean` shows the
    refusal instead); (c) who awaits a reply is matched at `Call` and its return, timeout and `ReplyDead`, but not kept
    as an invariant between the two sides: IPC wakes a caller at its target's death, and the reply side ends that
    call only when its `dead` step runs; (d) IPC's messages carry no call number, so `ipcOnly` admits a send on a
    numbered reply cap as an ordinary `sendRoom` into the caller's queue, which the kernel never does (a numbered send
    goes to the reply place, `land`, or is refused with `ReplyDead`; 2026-12-10). This only ADDS runs: every kernel
    send still has its step (a numbered one `land`, an ordinary one `sendRoom`), so every claim, being over all
    reachable states, holds of the kernel's, which are among them; liveness, which an extra run could break, is not
    claimed (item 6). Memory, scheduling and interrupts are still not joined (item 2).
    **(a), (b) and (d) are closed, 2026-12-11** (`MISCIS/JoinReplyCap.lean`, item 24): the reply cap is the capability
    model's capability, a joined run where a reply lands is built (`Tests/JoinReplyCap.lean`, `returned`), and a
    numbered send never reaches a queue. That model sits beside `Sys3` and projects onto it (`j3c_base_reachable`);
    the joins above `Sys3` (`Sys4` to `Sys6`) are built on `Sys3`. **For the whole joined kernel they are closed too,
    2026-12-12** (`MISCIS/JoinAll.lean`, J-26, item 26): the whole kernel with actors (`Sys6a`) and the record, its
    kernel-with-reply-side moving only as `Sys3c` does, reaches only states both reach, and a reply lands in it
    (`Tests/JoinAll.lean`).
    **(c) is closed, 2026-12-11, in `Sys3` itself and so in every join above it** (`MISCIS/Proofs/JoinReplyAwait.lean`,
    J-22, J-23): a life step's effect on who awaits a reply is framed as the death path does it (`AwFrame`: IPC drops
    a caller's wait only at its target's death or with the call's end; the reply side ends a call only for a caller
    IPC has stopped waiting on), and in every reachable state the two sides agree, the one gap being a caller IPC
    woke at its target's death, whose call can always end. Closing it found a run the model lacked: a reply that
    landed before its target died could not be returned, because `ret` required IPC still awaiting; `call_dequeue`
    takes the reply place before it looks for `ReplyDead` (`routing.rs:927`), so `ret` now does not require it.
20. **Interrupt routing is joined by liveness, not by ownership** (`MISCIS/JoinIrq.lean`, 2026-12-09). Routes stay on
    live endpoints, or a dying task's (J-10), and a delivered interrupt is IPC's kernel message in the same step. Not
    tied: the interrupt model's owner of an endpoint id is its own record, not the capability model's task endpoint,
    and its life steps (allocate, kill, release, free, reap) are required only to keep routes on live endpoints, not to
    match the capability model's spawn and death one for one. **The owner is tied, 2026-12-11**
    (`MISCIS/Proofs/JoinIrqOwn.lean`, J-24): `register` now also asks what the spawn does (the task live in the
    capability model, the endpoint its own), and in every reachable state a route's owner, while live, is the
    capability model's live task whose own endpoint the route names; so the model's owner check on `IrqUnmask` is the
    kernel's own-endpoint check. Nothing more is asked of the life steps. **Both points left open here are closed,
    2026-12-12** (item 28): the life steps one for one with spawn and death, and a dying owner's unmask, which passes
    the kernel's own-endpoint check because `TASK_ENDPOINT` still holds the routed endpoint. Memory and scheduling are still not joined (item 2).
21. **Scheduling is joined by death, not by running** (`MISCIS/JoinSched.lean`, 2026-12-09). IPC and the scheduler agree
    on which tasks are dead (J-13), which is what slot reuse and D37 turn on. **Since 2026-12-11**
    (`MISCIS/JoinSchedAct.lean`, J-20, J-21): every step a task makes itself (an IPC call, a reply landing or moved,
    a call's end, `IrqUnmask`) is made while a core is on it, its pinned core, and an IPC call while the scheduler
    holds it running; it sits beside `Sys5`, and `MISCIS/JoinMemAct.lean` joins memory to it as `Sys6` joins memory to
    `Sys5`, so the tie holds of all six together (`j6a_syscall_running`). IPC's blocked states are
    tied to the scheduler's `blocked` since 2026-12-12, in the form the kernel holds (item 27). Capability steps carry their actor since 2026-12-11
    (item 25). Memory is the one responsibility still not joined (item 2).
22. **Memory is joined by life and by cores, and with that all six run as one model** (`MISCIS/JoinMem.lean`,
    2026-12-09). Memory agrees with IPC on who is live (J-15), and a core the scheduler has on a task is one memory
    knows is running, so a reclaim waits for every core to leave (J-16). **Memory's own steps carry their actor since
    2026-12-12** (`MemAct` in `MISCIS/JoinMemAct.lean`, J-28): a task's `AllocMem` and its own stores are made only
    while a core is on it, so in the whole kernel with actors a task that writes or allocates is on its pinned core
    and memory holds it running (`j6a_mem_by`); a page loaded or a window granted at spawn is the kernel's, and a DMA
    write a device's, and those name no task. Every model built on `Sys6a` (items 26 and 27) has the tie. The tie
    between cores still runs one way, from the scheduler to memory, and the other way is not the kernel's: memory's
    `running` is "a core is running OR LEAVING it" (`CORE_LEAVING`), and the scheduler model has no leaving, so a task
    memory holds running with no core on it is the leaving window, which only delays a reclaim (item 23 models it). The joins are layered, each adding one part to
    the one before (`Sys3` to `Sys6`), and each proves its theorems by projection onto the parts it adds to; so every
    earlier theorem holds of the whole, and every agreement listed in items 19 to 22 holds at once in every state the
    whole reaches. The limits of each join (items 19 to 22) and items 1, 3, 6 and 7 still stand: the model is not the
    code, steps are atomic, liveness is not addressed, and the hardware is assumed.
23. **The kill-and-claim handshake is interleaved, under sequential consistency, in a model of its own**
    (`MISCIS/Handshake.lean`, 2026-12-09). One core switches from `p` into `n` while another kills one of them; each
    access is a step, so every interleaving of the two is in the model, and the killer never frees a task the core
    is still on (`handshake_safe`, SMP-L3). Not covered: weak memory (the accesses are SeqCst in the code, and the
    model assumes exactly that, so item 3 stands for every port); the switch-in modelled is `yield_current`'s, and
    `timer_tick_from_irq`, `run` and `block_and_reschedule` are source-reviewed to make the same accesses in the same
    order; one switching core, one claim, one killer (a second killer of the same task finds it Dead under the slot
    lock and returns); `claimed_is_ours`'s pin check is a step that makes the re-read fail, not a model of the pin;
    the abandoned kill (a wait that times out frees nothing) is not a step, which only removes frees. **Joined to
    the scheduler model 2026-12-12** (item 29): every interleaving reads as a run of it.
24. **The reply cap is tied to the capability model by a ghost record of its slot** (`MISCIS/JoinReplyCap.lean`,
    2026-12-11). The kernel keeps a call's number in the capability (`Capability::call`); the model keeps, per call,
    the task and slot its reply cap is in (`loc`). Where this allows more than the kernel, each only adding runs, so
    every safety claim holds of the kernel's: a capability step of another kind (a remove, an ordinary transfer, a
    spend) may act on a call's slot without the record changing, after which no reply lands through it, which only
    removes replies (the kernel's own transfer of a reply cap is the model's `move`); and a slot the record names may
    come to hold another capability with SEND and ONCE for the same mailbox, through which a reply may then land
    while that call is the one awaited. It sits beside `Sys3`, not under `Sys4` to `Sys6`; item 26 joins the two.
25. **A capability step a task makes names no actor** (`MISCIS/JoinSchedAct.lean`, 2026-12-11). `DeriveCap`,
    `SendWithCap`, `AcquireSendCap` and `SpawnImage` are life steps of `MISCIS/Join.lean`, whose `Step` carries no
    task, so the actor tie (item 21) does not reach them: in the model, such a step needs no core on the task whose
    capability it uses. The kernel runs each in its caller's context, as the tied IPC steps. **Closed the same day**
    (`MISCIS/StepAct.lean`): `StepAct` is `Step`, generated from it, with each step's actor (the caller of
    `DeriveCap`, `RemoveCap`, a ONCE send, `SendWithCap` and its drop, `AcquireSendCap`, `ResourceMint`,
    `ResourceRevoke`, `SpawnImage`; none for a refused call, a death, or the kernel's creation of the supervisor), and
    the tagged joins' life steps carry it, so J-21 covers them. A death names its cause too (J-25,
    `MISCIS/Proofs/KillAct.lean`): the victim itself (a fault on its core, `Exit`) or a `Kill` by a SERVICE_CONTROL
    holder, the kernel's three paths to `kill_task_by_slot`; so in the tagged joins a task dies only while something
    that may end it is running. The untagged `Step.kill` keeps its assumption that any live task may die at any step,
    and every theorem proved over it stands.
26. **The reply cap is a capability in the whole joined kernel, by lockstep** (`MISCIS/JoinAll.lean`, 2026-12-12). A
    state is the whole kernel with actors (`Sys6a`) and item 24's record. A step either leaves the kernel with its
    reply side alone (a pick, a scheduler or memory step) or is a step of `Sys3c` that the whole kernel makes as a
    run of its own steps ending where `Sys3c`'s does: a `Call` is the capability model's transfer of the reply cap
    and then IPC's call, a landing is the reply and then the spend, each made by a task a core is on; an interrupt
    delivery is `Sys3c`'s kernel send. So every theorem of `Sys6a` and of `Sys3c` holds of every state reached
    (J-26). Not claimed: the states inside such a run are `Sys6a`'s and nothing is proved of them here (the kernel
    makes a `Call`'s transfer and its queueing under one lock, `do_call`, so no other task sees between them); and
    that every step of the kernel has its step here is argued, not proved: `Sys3c`'s steps are the kernel's (item
    24), and each kind is shown made by the whole kernel's steps in `Tests/JoinAll.lean` (spawn, call, landing,
    return), not as a theorem for every state. Item 24's allowances (more than the kernel) carry over unchanged.
27. **No wakeup is lost: IPC's waits are tied to the scheduler's `blocked`** (`MISCIS/JoinBlock.lean`, 2026-12-12).
    The kernel's tie is not "waiting if and only if blocked": a receiver registers its wait before it blocks and may
    be preempted between the two (`TASK_WAKE_PENDING`), a receiver may be woken with no message and looks again,
    and a task blocks for reasons IPC does not know (a sleep, `Park`). What it holds is that IPC wakes every task it
    releases. The model records, as a ghost, whether IPC held a task waiting when it blocked, and a step is one step
    of the whole kernel with actors followed by any number of the scheduler's wakes, a task IPC releases that was
    blocked on IPC being woken in it; so the scheduler never holds a task blocked on IPC that IPC has let go
    (`jb_blocked_waits`, J-27), and every theorem of `Sys6a` still holds (`jb_6a_reachable`). Spurious wakes stay
    allowed. Not claimed: that a blocked task is ever woken while IPC still holds it waiting (a liveness claim,
    item 6), or anything of the states between the release and its wake (the kernel makes both under one lock);
    the reason is the model's ghost, the kernel's `TaskState` (`BlockedOnRecv`, `BlockedOnSend`) being the code's
    form of it, and the requirement that IPC's releases bring their wakes is source-reviewed, not derived. This
    sits beside item 26's model, not joined to it: each is a lockstep on `Sys6a`, and a model with both ghosts is
    not built.
28. **Interrupt life is one for one with spawn and death, and a dying owner's unmask is the kernel's**
    (`MISCIS/JoinIrqLife.lean`, 2026-12-12). A ghost per task slot stands for `TASK_ENDPOINT`: set when the
    capability model brings a task to life, kept through its death until the slot is used again, as the kernel keeps
    it until a spawn rewrites it. Each step of the whole kernel with actors must bring the interrupt model's life
    steps with the capability model's: a task is live for interrupts exactly when it is for capabilities, an id is
    given to a task only in the step that spawns it. Proved (J-29): the two agree on who is live; a live task's
    `TASK_ENDPOINT` is its endpoint; and a route's live or dying owner has the routed endpoint in `TASK_ENDPOINT`, so
    every `IrqUnmask` the model allows, a dying owner's included, passes `handle_irq_unmask`'s check, though the
    capability model has forgotten the dead task's endpoint. `Tests/JoinIrqLife.lean` builds the first death through
    every layer (the supervisor faults on its core) and its dying unmask. Not claimed: that the kernel refuses
    nothing the model allows the other way (a task whose `TASK_ENDPOINT` names a route it does not own in the
    interrupt model is refused by the model, which only removes runs); the ids a spawn takes beyond the task's
    own endpoint are not matched to anything in the capability model, which has one endpoint per task. Like items
    26 and 27 it is a lockstep on `Sys6a`, beside them.
29. **The interleaved handshake refines the scheduler model** (`MISCIS/JoinHandshake.lean`, 2026-12-12). Each
    handshake state is read as a scheduler state: `p` and `n` are two slots pinned to core 0, a slot is in use until
    the killer frees it, core 0's CORE_CURRENT is `n` from the re-read that confirms the claim on and `p` before it,
    and a task the scheduler would call Running with no core on it is Ready. Proved (J-30): every step the kernel's
    code allows is zero, one or two scheduler steps (the claim is `pick` at the re-read, the store of Dead is `kill`
    then `tidy`, the free is `release` with its guard met), so every handshake state is a scheduler state reached
    from boot and the scheduler model's theorems hold of it. A20's one-step claim is thereby a proved abstraction of
    the access-by-access one, for this race. `Tests/JoinHandshake.lean` shows the code without the re-read reaching
    a state the scheduler model never does (core 0 on a released slot). Not claimed: the scheduler model has no
    CORE_LEAVING, so it cannot see the core still on `p`'s stack after the re-read, and would allow a release of `p`
    there that the handshake never takes; that window is `handshake_safe`'s alone, which is why the handshake model
    stays beside the scheduler's, not inside it. The join is for the handshake's one core, one claim and one killer
    (item 23), and is not carried up into `Sys5` or `Sys6`, whose scheduler steps stay whole.
30. **Who can send to whom is provenance, not exclusion** (CAP-L12, `MISCIS/Peers.lean`, 2026-12-13). Proved: an
    endpoint holder is its owner, the supervisor, an ACQUIRE_ANY row, a row whose spawn could name the endpoint, or
    was handed it at runtime by a live task holding it with GRANT. Not claimed: that nobody else ever reaches it,
    which is false by design (every task holds its own endpoint with GRANT and makes reply capabilities from it;
    the supervisor holds each child's with GRANT). The spawn step takes two things as given: that the supervisor
    names only peers its row allows (gated by `grant_table_check.py`, not proved of the Rust), and that the kernel
    installs only capabilities on those peers' endpoints, without GRANT unless the row is PEERS_GRANT (read in
    `spawn_service_with_image` and `narrow_installed`, not modelled). An endpoint's name is a ghost fixed when it
    is made; the directory is proved to agree with it.
31. **`ResourceHeld` is modelled as one look at one instant** (CAP-L15, `MISCIS/Proofs/Held.lean`, 2026-12-23). The
    kernel looks at the messages, one endpoint per hold of the routing lock, and then at the tables, while other cores
    run. That a capability moving meanwhile is met later, and is never in neither place, rests on the order and on the
    `landing` mark, which source-order rules and a host test hold and nothing proves.
