# The model and the first proofs, in plain English

This walks through what `MISCIS/*.lean` says and why each proof works. It assumes you know the kernel and not the
mathematics; each piece of mathematics is introduced where it is first needed. The discovery report's section 0
has the shortest version of the ideas.

## 1. The problem

The constitution says: no ambient authority (invariant 1); a capability is unforgeable, non-escalating and
revocable (7.3); once a resource's generation moves on, every old capability to it is dead (7.5). The kernel tries
to keep these with code in `capability/`, `syscall/dispatch.rs` and the spawn and kill paths. Tests check that they
hold in the cases someone thought to try. The question this project asks is different: **do they hold after every
possible sequence of system calls an adversary could make?** No test can answer that, because there are infinitely
many sequences. A proof can.

## 2. What the kernel holds: the state

`MISCIS/State.lean`. The part of the kernel's memory that decides authority:

- 224 task slots (`TaskId`, a number below 224), each with a 64-slot capability table, whether it is alive, whether
  it is the supervisor, the names it may acquire, and its own endpoint;
- the global resource table: for each resource id, a record `⟨generation, liveness⟩`, or nothing;
- the generation counter;
- the name directory;
- which endpoint owns each delegated resource (a file or a socket).

A capability is `⟨resource id, rights byte, generation⟩`, exactly the Rust struct.

**Notation.** `Fin 224` is "a whole number below 224": the bound is part of the type, so slot 300 cannot even be
written. `Option Rec` is Rust's `Option<ResourceRecord>`: `some r` or `none`. `BitVec 8` is a byte, with `&&&` for
AND and `|||` for OR.

## 3. What the kernel checks: two questions

`Valid s t i need c` is `CapTable::get`: task `t`'s slot `i` holds capability `c`, the resource is registered and
Alive, its generation equals `c`'s, and `c`'s rights include `need`. Every slot-form gate is this.

`Holds s t rid need` is `holds_resource`: some slot of `t` holds a capability for `rid` with `need`, **with no
generation check**. That looks like a hole; theorem `stable_fixed` (below) is why it is not one.

## 4. What can happen: the steps

`MISCIS/Capabilities.lean`, the `Step` relation. `Step s s'` reads "the kernel can go from state `s` to state `s'`
in one step". There is one kind of step for each thing that changes capability state, with the checks the kernel
makes before allowing it: copy (`DeriveCap`), remove, spend a one-shot capability, transfer one in a message (or
lose it when the receiver is full), acquire by name, mint and revoke a file capability, a task's death, a spawn, and
the kernel creating the supervisor. A twelfth, `refuse`, is every call the kernel turns down: the state does not
change.

**Who chooses.** The arguments of a step (which task, which slot, which name) are not chosen by the kernel. They
are chosen by an adversary: any task may make any call with any arguments at any time, and any live task may die at
any moment. The proofs therefore never assume userspace behaves.

**Where the kernel has a choice the proofs do not care about** (which free slot `insert` picks, the exact
generation an ending resource gets), the step allows any value the code could produce. The model then has MORE
behaviours than the kernel, never fewer; a safety property that holds for every behaviour of the model holds for the
kernel's.

**Reachable.** `Star Step s s'` means `s'` follows from `s` after zero or more steps. A state is `Reachable` if it
follows from `init`, the state at boot. The theorems are about reachable states only: a state no sequence of calls
can produce is not one the kernel can be in.

## 5. The invariant

`MISCIS/Proofs/Capabilities.lean`, `Inv`. Eight facts about a state:

| Name | In English |
|---|---|
| CapGen | every capability a live task holds names a registered resource, at a generation no higher than the resource's |
| EpBelow | every endpoint's generation is below the counter |
| StableFixed | ids 1 to 19 are registered, at generation 0, Alive |
| DirAlive | the name directory names only Alive endpoints |
| OwnerDeleg | only file and socket ids have owners |
| EpIsEndpoint | a live task's endpoint is in the endpoint band |
| ImageSpawnSup | only the supervisor holds IMAGE_SPAWN, and without GRANT |
| OneSup | at most one live supervisor |

**Proof by induction.** This is the one idea the whole method rests on:
1. `inv_init`: the eight hold at boot. (Nothing is alive, so most hold trivially; the stable ids are registered.)
2. `inv_step`: if the eight hold before ANY step, they hold after it. One lemma per kind of step.
3. `inv_reachable`: so they hold in every reachable state. A reachable state is boot followed by some number of
   steps; the first step starts from a state where `Inv` holds (1), and each step hands `Inv` to the next (2).

It is the same reasoning as a loop invariant, and Lean checks every case: twelve kinds of step, eight facts each.

**Why each fact is there.** Most are what another fact's proof needs. `EpBelow` is the clearest example: when a
spawn gives a freed endpoint id a new life, CapGen needs every OLD capability for that id to be below the new
generation. The new generation is the counter's value, and EpBelow says the old one is below it. Without EpBelow,
CapGen cannot be proved, and that is the D25 defect (`backlog/90`) seen from the mathematics: it was a real bug when
the ended generation could equal a value the counter would issue again.

## 6. The theorems

**`stale_never_valid` (CAP-L3, CAP-L4).** If a capability's generation is below its resource's in some reachable
state, it never passes `Valid` again, after anything.
- *Why it is true:* generations never go down (`gen_mono_step`, one case per step, then `gen_mono_star` over any
  number of steps). To pass, the resource's generation would have to equal the capability's, but it is above it
  and can only rise.
- *What it means:* revoke and death are permanent; a freed id reused by another service restores nothing to anyone
  holding an old capability.

**`ended_never_valid`.** When a step ends a resource (a revoke or a death), every capability from that life or an
earlier one is refused forever. *Why:* ending always raises the generation (`end_raises_gen`), then the previous
theorem applies.

**`only_supervisor_holds_image_spawn` (CAP-L1, for one authority).** In every reachable state, a task that holds
IMAGE_SPAWN is the supervisor.
- *Why it is true:* every way a capability moves (copy, transfer, a spawn's install) requires GRANT, and the
  supervisor's IMAGE_SPAWN capability is minted without GRANT. Spawn's privilege list excludes IMAGE_SPAWN, and the
  directory names only endpoints. So no step can put it anywhere else.
- *What it means:* the step C widening (CLAUDE.md 14.1, "starting arbitrary bytes is a different authority") is
  confined to one principal, whatever every other task does.
- *Its limit:* it is about IMAGE_SPAWN. The general form is the next theorem.

**`provenance_step` (CAP-L1).** After any step, every capability a live task holds is one of two things. Either it
was already there: some live task held a capability on the same resource at the same generation, with rights at
least as wide, and if that task is a different one it held it WITH GRANT. Or it was made at one of eight mint
sites, each with the condition it checks: the log capability every task gets; DEVICE_POWER and DEVICE_PORT by device class; a
capability for a fresh endpoint; a privilege the spawner holds with GRANT and may delegate; SEND to an endpoint the
name directory points at; a new delegated resource with no owner; and the supervisor's catalogue, only while no
supervisor lives.
- *Why it is true:* one case per step, reading off what each step writes. Most write a capability they were handed
  with GRANT, or nothing.
- *What it means:* nothing in the system holds authority that did not start at one of those eight places. With
  `provenance_init` (nothing is held at boot) the induction runs back from any reachable state to boot.
- *Checking it means something:* `Tests/Provenance.lean` shows that in the reachable state after a spawn, no
  step at all can give the child IMAGE_SPAWN. The supervisor holds it, but without GRANT, and none of the eight
  sites makes it.
- *Its limit:* the eight sites are the model's list. One of them, SEND to a named endpoint at spawn, checks
  nothing the spawner holds (discovery report, section 12), and the theorem records that rather than hiding it.

**`no_privilege_escalation` (CAP-L7).** A corollary of `provenance_step`. A task that was not alive before a step,
and is after it, holds a privilege (one of the stable ids) only if it is the log capability, DEVICE_POWER or DEVICE_PORT,
which a spawn may give by rule, or some live task held that privilege with GRANT before the step, or no supervisor was
alive and the kernel was creating one. So a spawn passes on what its spawner may give, and never mints a privilege.

**`once_step` (CAP-L8).** A ONCE capability is a one-shot: it carries one message and is never copied. After any
step, a capability carrying ONCE that a task holds is one of four things: the same one, in the same slot, as before;
the slot's own capability after a send, cut down to ONCE alone (`spent_sends_nothing`: ONCE alone has no SEND, so
it can never send again); a fresh one-shot that `DeriveCap` made from a capability WITHOUT ONCE; or one moved out of
a slot that is empty afterwards, possibly made one-shot on the way (`Call`'s reply cap, `onceIf`).
- *Why it is true:* `DeriveCap` refuses a ONCE source, a spawn's installs refuse one, and a transfer empties the
  sender's slot. Every other step that writes a capability writes one whose rights have no ONCE bit.
- *Checking it means something:* `Tests/Once.lean` has the supervisor make a one-shot, then drop the capability it
  made it from. In that reachable state no step at all can give the supervisor a second copy.
- *Its limit:* WHEN a send spends the capability is the model's `spendOnce` step. Whether a send that blocked on a
  full queue and then failed, because the endpoint died, was "accepted" is the open question in the discovery
  report (section 12, item 20).

**`at_most_one_supervisor` (SUP-L1).** The kernel only creates a supervisor when none is alive, and a spawn
request's child is never one.

**`stable_fixed` (CAP-L5).** Ids 1 to 19 never change. *Why it matters:* the kernel's privilege gates
(`holds_resource`) skip the generation check. That is safe exactly because these records cannot change, and the
code's `assert!(id.0 >= 100)` in `bump_generation` is what keeps it so. The theorem shows no modelled step ends
them; the discovery report (section 12, item 9) records that it also means a privilege cannot be revoked short of
killing its holder.

**A transfer in two steps (CAP-L9, `MISCIS/Flight.lean`).** The capability model moves a transferred capability
from one table to another in one step. The kernel does it in two: the send takes it out of the sender's table into
the message, and the receive installs it in the receiver's - or the message is dropped, and the capability with it.
The flight model adds that middle place. It is built on top of the capability model without changing it: a flight
state is a capability state plus the list of capabilities riding in messages. Every capability step is a flight
step, plus `post`, `install` and `discard`. Two things are proved. The capability invariant still holds in every
flight state (`finv_reachable`), with one more fact - a capability in flight names a registered resource and is not
IMAGE_SPAWN. And a transfer never makes a second copy: count the places holding a capability, live tasks' slots
plus the flight, and a post or an install leaves the number unchanged (`post_moves`, `install_moves`), a drop lowers
it. The counting needs one fact about sums: changing one term of a sum over a list without repeats changes the sum
by that term alone.

**Rights never widen (CAP-L2).** `derive_sub`, `narrowRecv_sub`, `resourceMint_sub`: each way the kernel computes
a new capability's rights from an old one gives a subset of the old rights (plus ONCE at most, which only limits).
Proved bit by bit: two bytes are equal when their eight bits are.

## 7. Checks that the proofs mean something

A theorem "every reachable state satisfies P" is worthless if no interesting state is reachable, or if every state
satisfies P anyway. `Tests/Capabilities.lean` rules both out:

- boot, then the kernel creates the supervisor, then the supervisor spawns a child: each a real `Step`. In that
  state the supervisor holds IMAGE_SPAWN and the child holds a valid capability, so the theorems are about real
  holders;
- `bad`, a state where an ordinary task holds IMAGE_SPAWN, breaks `Inv`, so `Inv` rules something out, and
  `bad_unreachable` says the kernel can never be in it.

## 8. IPC: queues and the tasks waiting on them (Phase 4)

**The state.** Four tables: which endpoints are alive; each endpoint's queue, as a list with the oldest message
first; for each task, its blocked send (the endpoint, and the message that did not fit); and what each task is
doing - ready, dead, or waiting on one endpoint in one of three ways: sending to it, receiving on it, or awaiting
its reply. A message is just a number here, because no property below depends on what it says. And for each
blocked send, a start number from one counter that only goes up, so "oldest" can be said.

**The steps.** Eleven, each one path through the kernel: register an endpoint; send into room, or into a full
queue (which blocks the sender); call; a reply arriving; receive from an empty queue (which blocks), or take the
oldest message with no sender blocked, or with one blocked (whose message then moves into the queue and who is
woken); an endpoint dying (everybody waiting on it is woken and its queue emptied); a task dying; a task spawned.
The capability check every syscall makes first is assumed passed: that question is the capability model's.

**The invariant, `IpcInv`,** has six parts, each a sentence from CLAUDE.md 8:

1. no queue holds more than sixteen;
2. a task is blocked sending to `e` **exactly when** it holds a send record for `e` - "if and only if", written
   `↔`, so there is no waiting task with nothing recorded, and no record without a waiting task;
3. a send record waits only on a live endpoint whose queue is full;
4. every wait is on a live endpoint;
5. a task blocked receiving on `e` sees `e`'s queue empty;
6. a dead endpoint's queue is empty.

The proof is the same induction as section 5: true at boot, kept by each of the eleven steps, so true in every
reachable state. The interesting steps are the ones that touch several parts at once. A receive with a sender
blocked takes one message out and puts the sender's in, so a full queue stays full - which is exactly what part 3
needs for any OTHER sender still blocked. An endpoint's death empties its queue and wakes every task whose wait is
on it, which keeps parts 2, 4, 5 and 6 together.

**What it buys.** The five IPC theorems in the README read straight off the invariant. One is worth spelling out.
The fix for discovery item 7 (D36) makes `register` wake any sender still recorded as blocked on the id it is
bringing back. `reregister_finds_no_sender` shows there is never one: a record is only ever on a LIVE endpoint
(part 3), and `register` only runs on a DEAD one. So the fix guards against a missed drain on the kill path, not
against anything the model's kernel can do.

**Checking that it means something.** `Tests/IPC.lean` drives the model by real steps to a queue holding exactly
sixteen and a seventeenth sender blocked, then has a receive move that sender's message in. And it models the
kernel before the `ReplyDead` amendment, whose endpoint death left a caller awaiting a reply asleep:
`old_kill_breaks_inv` shows one step of that kernel, from a reachable state, breaks part 4.

**Nothing is duplicated** (`no_duplication`, CAP-L9 for the leg in flight). Count, for a message and an endpoint,
the places that hold it: copies in the endpoint's queue, plus blocked senders' records carrying it. Every step adds
at most one, and a step that adds one is a send of that message to that endpoint. A receive that promotes a blocked
sender takes one record away and adds one queue entry: a move. Deaths and registrations drain. The proof needs one
counting fact: changing a yes-or-no question about ONE task changes how many tasks answer yes by at most one, which
holds because the list of task slots has no repeats.

**Oldest first.** A receive that moves a blocked sender's message in must choose the sender with the smallest
start number. Three facts make that rule a guarantee rather than a hope. No two waiting senders ever share a number
(`seq_distinct`): a new one always takes the counter's next value, which is above every number in use, so "the
oldest" is always exactly one task. There is always an oldest to choose (`promote_enabled`): the numbers are
natural numbers, and any non-empty set of them has a least one - proved by the "strong induction" argument, which
says: if a sender is not the least, there is a smaller one, and you cannot go down forever. And nobody overtakes
(`no_overtaking`): checking each of the eleven steps, none lets a younger sender leave its wait with success while
an older one on the same endpoint is still waiting. `Tests/IPC.lean` blocks two senders on one endpoint and shows
the older is served and the younger cannot go first.

**What it does not cover.** The kernel's `take_oldest` reads a per-endpoint count before it looks for the oldest;
the model takes that count as equal to the number of records.
Endpoints have no generation here; "a Call returns only its target's current reply" is section 9's model. And the
two models are separate here; section 10 joins them.

## 9. Which message a `Call` returns (IPC-L5)

**The question.** A caller blocked in `Call` waits on its own endpoint, which other tasks also send to. When
something arrives, the kernel has to decide whether it is the reply. Getting this wrong was a real bug: `fs` once
took a shell request as a block-driver reply. The constitution says the kernel takes the reply "matched to the
reply cap". The code does something narrower, and this section is about the difference.

**What the kernel actually does.** Every message carries a stamp the kernel writes and a task cannot forge: the
sender's own endpoint, and that endpoint's generation. An endpoint's generation changes every time it dies and comes
back, so the pair names one life of it, an *incarnation*. A caller that called endpoint 20 in its life number 1 takes
the oldest message stamped (20, 1). If there is none and (20, 1) is no longer the live incarnation, it gets
`ReplyDead`.

**The model.** `MISCIS/Reply.lean` keeps exactly what that rule reads: generations, the stamp on each queued
message, each task's own endpoint, and the calls in flight. It adds one thing the kernel does not have, a *ghost*
field: for each message, which call (if any) it was sent to answer. The kernel never reads it; it exists so a
theorem can ask "was that the answer?" and get a true or false.

**What is proved.** Two theorems, by the same method as before (an invariant true at boot and kept by each of the
ten steps).

1. `call_returns_called_incarnation`: whatever a `Call` returns was sent by the incarnation it called. Not by a
   different endpoint, and not by an earlier life of the same id that died with a reply still on the way. This is
   the fix recorded as backlog/90 D5, now proved for the model.
2. `replyDead_final`: `ReplyDead` is never told too soon. The proof needs one fact about generations: the kernel
   hands them out from one counter that only goes up, so a life that has ended never starts again. Then a message
   stamped with an ended life can never be created, because the kernel stamps only with the sender's live one. So
   once nothing from it is queued, nothing from it ever will be.

**What is shown false, and how.** A theorem cannot say "and the message is the answer to this call", because it
is not true. `Tests/Reply.lean` builds three runs, each a chain of real steps from boot:

- a `CallDeadline` gives up, the server replies late, the caller calls again, and that second call returns the
  first call's reply (`late_reply_returned`);
- the server sends the caller an ordinary message, the caller calls the server, and the call returns that message
  before the server has even read the request (`notice_returned`);
- the server moves the reply cap to a worker, as CLAUDE.md 8.2 allows, and the worker replies; the answer sits
  in the caller's mailbox and no step can return it, because it carries the worker's stamp, not the server's
  (`worker_reply_never_returned`).

The first two are why userspace tags its requests; the third is a pattern the constitution describes that the
kernel does not support. `docs/discovery.md` (status, 2026-12-07) records both for the operator.

**What it does not cover.** This model stands apart from the IPC model of section 8: its queues are unbounded and
it has no blocked senders (section 8 proves those). Each simplification lets more happen, never less, so the two
safety theorems are not weakened by them, but nothing yet proves the two models agree.

## 10. The two models as one kernel

**The problem.** Each model so far assumed the other away. The capability model let `refuse` stand for every IPC
step, which is only right if no IPC step changes capability state. The IPC model let any task send anywhere, which
is only right if the kernel's capability check happens first. Both assumptions are true of the code, so the honest
thing is to stop assuming them: run the two together and prove what was assumed.

**The joined state** is simply the pair: a capability state and an IPC state. **A joined step** is one of two
things. Either a capability step, carried out together with whatever IPC steps keep the two sides in agreement (for
a death, the endpoint dies and the task dies; for a spawn, the task starts and its endpoint is registered; for
everything else, nothing). Or an IPC step, allowed only when the capability check passes: SEND for a send or a
call, RECV for a receive.

**What "agreement" means** is `Coupled`: IPC sees an endpoint alive exactly when the capability model's record of
it is Alive, and IPC sees a task dead exactly when the capability model does. In the kernel these are not two facts
kept in step; they are the same fact, written in two tables on the same path. Here they are two tables, and the
proof shows every step keeps them equal.

**What is proved.**

1. *Each side of a joined run is a run of that side's model* (`join_cap_reachable`, `join_ipc_reachable`). This
   is the payoff: every theorem in sections 6, 8 and 9 that starts "in every reachable state" now holds of the
   joined kernel, with nothing assumed about the other side. The proof is short, because each joined step is made
   of the two models' own steps; that is the point of building it that way.
2. *The two always agree* (`join_coupled`). Proved by the usual induction. The IPC steps change no endpoint's
   liveness and never bring a dead task back, and a capability step only joins when the agreement holds after it.
3. *The join never blocks a capability step* (`join_follows_cap_step`). Without this, (1) could be true for a
   cheap reason: a joined kernel that simply cannot die or spawn. So for each of the twelve capability steps the
   proof constructs the IPC side that keeps the agreement. Most need none. A death needs its endpoint killed and
   the task killed; the proof checks that ends exactly the right endpoints, which needs one fact from the
   capability invariant (only delegated resources have owners, so a death ends no other endpoint). A spawn needs
   the task started and the endpoint registered; the proof checks that registering wakes nobody, which needs one
   fact from the IPC invariant (no send record names a dead endpoint).
4. *Authority* (`message_needs_send_cap`, `blocked_needs_send_cap`): a queue grows, or a sender starts waiting, only
   by a send from a task holding a valid SEND capability for that endpoint at that moment, or (a queue only) by a
   message the kernel makes - an interrupt event for the driver holding the vector, a death notice for the
   supervisor. Deaths, spawns, receives and replies never add a message. And `authorised_target_live`: a capability that passes the check names an
   endpoint IPC sees alive, so the kernel's single generation comparison also answers "is it alive?" - which is
   how 8.7 says the send-during-restart race is closed.

5. *A send has exactly one outcome* (IPC-L2). For a slot of a task, exactly one of three holds: it holds no valid
   SEND capability for an endpoint (refused: no send step exists); it does, and the queue has room (delivered: the
   step appends the message, so "Ok" means it is in the queue); or it does, and the queue is full (blocked: the
   step records the message and blocks the sender). Never two, because a slot holds one capability, naming one
   endpoint, whose queue has room or does not; and always one, because no queue holds more than sixteen.

6. *A death reclaims everything* (LIF-L2, `death_reclaims`). If a step takes a live task to dead, then afterwards
   its capability table is empty, no capability for its endpoint or for a resource it owned validates for anyone,
   no name points at its endpoint, IPC sees the endpoint dead, nobody has a send record for it or waits on it, and
   the task itself is dead with no record. The proof first shows the step was the task's death (`only_kill_ends`:
   no other capability step ends a task), which settles the capability side; the IPC side then needs no look at
   the IPC steps at all - it follows from the agreement and the IPC invariant in the state after. Frames are not
   modelled yet.

7. *Two generations, one answer* (`routing_check_agrees`, discovery report 7.2). The kernel keeps an endpoint's
   generation twice: in the resource table, which the capability check compares, and in the routing entry, which
   the send path compares again. A spawn sets both from one value; a death moves them differently - the routing one
   up by one, the record to a fresh counter value. The agreement now has a third part: while an endpoint is alive,
   its two generations are the same number. So a capability that passes the first check passes the second, and a
   stale one fails both. Without this, "a stale capability cannot send" would rest on one check and assume the
   other.

**Checking that it means something.** `Tests/Join.lean` runs the capability tests' boot (supervisor, then a child)
as a joined run; the supervisor sends the child a message through the capability the spawn gave it; in that state
no task holds SEND for the supervisor's own endpoint, and the gate theorem shows no task can queue a message
there - only the kernel's own notices can arrive; and a death carried out on the capability side only is shown to break the agreement.

**What it does not cover.** A send and the capability transfer it carries are two joined steps, not one. The join
allows a capability step to bring any life-cycle IPC steps that end in agreement, including some the kernel never
makes; that only allows more. The reply model (section 9) is not part of the join. And the other four
responsibilities, and the auxiliary system calls, are still outside every model.

## 11. Memory isolation (Phase 5)

**What the kernel keeps, and what it does not.** The kernel has no table saying which task owns a frame: a frame
belongs to whoever's page table maps it. So the model does not invent an owner. It keeps the page tables as a
*relation* - a list of facts "task t maps frame f, writable or not, executable or not" - and proves that the
relation stays sensible at every step. Each frame also has a fixed *kind* from boot: ordinary RAM, a DMA arena
frame belonging to one device class, a device window, or the kernel's own.

**Death in two steps.** A task's death and the reclaiming of its memory are separate steps, because between them a
core may still be running or leaving it. Reclaim may only happen once no core is (the `running` flag). Reclaim gives
every RAM frame the task mapped back to the allocator, and skips arena and device frames, as the code does.

**The invariant** has eight parts, among them: no RAM frame is mapped by two different tasks; a free frame is mapped
by nobody; only RAM is ever free; no mapping is writable and executable; no task maps a kernel frame; an arena frame
is mapped only by a driver of its own class.

**The theorems**, each read off the invariant or a look at what each step can change:

- *Disjointness* (`mem_disjoint`): two tasks share a frame only if it is a device window, or an arena both hold for
  the same class (a handover). Never RAM. The interesting step is reclaim: it frees the dead task's RAM, and the
  proof needs that nobody ELSE maps it - which is the disjointness part of the invariant, used to keep itself.
- *No free while reachable* (`freed_only_by_reclaim`): a frame becomes free only when a dead, no-longer-running task
  that alone mapped it is reclaimed.
- *Zero on handout* (`zero_on_handout`): a frame newly mapped into a task holds zeros, except a device window or a
  handover's arena. `Tests/Memory.lean` runs the kernel as it was before the D31 fix - an arena handed to a new
  driver without zeroing - and shows the previous driver's data reaching an unrelated successor.
- *Kernel frames and user pointers* (`no_kernel_frame`, `x86_sound` and its siblings): no task maps a kernel frame;
  and each port's pointer check, transcribed with the 64-bit overflow behaviour, accepts only a range wholly below
  that port's limit. The overflow matters: adding a huge length to a pointer can wrap past 2^64 to a small number,
  which is exactly how a caller would try to sneak past, and the check's `checked_add` refuses it.
- *W^X* (`w_xor_x`, `elf_wx`): the loader's flag rule makes a writable segment non-executable for every flags word.
- *Budget* (`within_budget`).
- *What can write a frame* (`who_writes`): a task that maps it writable and can still run (`Mem.acts`: live, or
  marked dead while a core still runs it), or a device of a class some driver
  holds - inside its arena if the IOMMU confines it. Without confinement, a device can write any task's private
  frame; `Tests/Memory.lean` shows it, and that is CLAUDE.md 6.4's reason an unconfined DMA driver is in the TCB.

**What it does not cover.** It is not joined to the other two models. The page-table formats, the TLB and the IOMMU
are taken as doing what their tables say (assumptions A14, A15, A17).

## 12. Scheduling (Phase 6)

**The state.** Each task slot: in use or not, its state (Ready, Running, blocked, Dead), whether it was just
reserved and not yet committed, the core it is pinned to; for each core, the task it is on; and each slot's
per-life records - four that reserving a slot resets (a wake flag, a deadline, the last badge, pending capabilities)
and two that the kill path clears (the call a task awaits, its blocked send).

**The kill path, in the code's order.** Mark the task Dead; send its core a stop interrupt; clear its two IPC
records; end its endpoints; wait until no core is on it; release the slot. The model keeps that order, and one more
fact: a task marked Dead may still be in the middle of a system call on its own core, because system calls run with
interrupts masked and the stop interrupt waits.

**What is proved.** Dead is final within a life (`dead_stays_dead`): only committing a freshly reserved slot takes
it out of Dead. A core runs only tasks pinned to it, so no task runs on two cores or moves (`runs_on_pinned`). A
reused slot starts without the previous life's wake flag, deadline, badge or pending capabilities
(`reserve_resets`).

**What is found.** The two IPC records are cleared EARLY - before the kill waits for the dying task's core. In that
gap the dying task, still executing, can register a call-await or a blocked send again, and nothing clears them
afterwards: not the release, and not the next reservation. `Tests/Sched.lean` builds exactly that run and shows the
slot's next task starting life with both. The kernel now clears them when the slot is reserved, as it already
cleared the other four (backlog/90 D37, merged at `1ff51477`). The model has a switch for that change, and
with it on, `reserve_inherits_nothing` proves the next life inherits neither; with it off, the same run still shows
the old kernel's fault.

## 13. Interrupt routing and SMP routing (Phase 7)

**Interrupts.** The kernel keeps one table: vector to endpoint id, with no generation. So whether a reused id could
receive its previous owner's interrupts depends entirely on the ORDER of a death's steps. The model keeps the table,
each line's mask, which task owns each endpoint id, and each task's routing life: live, dying, gone (routes
released). An id may go back to the free list only once its task is gone.

The invariant has three parts: a routed vector reaches an endpoint whose owner is live or dying; an unrouted line is
masked; an owned id's task is not an empty slot. From it: one owner per vector (`route_owned`); after a death no
route reaches the dead task, and its lines are masked (`death_clears_routes`); an id is freed only with no route to
it, so its next owner starts with none (`freed_id_unrouted`); and only a line's live owner can reopen it
(`unmask_by_owner`). `Tests/Irq.lean` shows the kernel's order leaving the next owner with no line, and the other
order - free the id, then release the routes - handing it the dead driver's vector.

**SMP routing.** It needs no model of its own. A cross-core send passes the same checks as a same-core one,
because no step in any model looks at the sender's core - the tables are global, and the core only decides who
wakes. And a slot's memory is freed only after no core holds it: the memory model frees frames only once the task
is not running (`freed_only_by_reclaim`), and the scheduler releases a slot only once no core is on it. Both rest on
treating the kill-and-claim handshake as one step, which is sequential consistency; the code makes those accesses
SeqCst, and the report says to state it as a hypothesis, which assumptions A15 and A20 do. Section 16 takes that
one step apart.

## 14. The reply side, repaired

Section 9's model is the kernel before 2026-12-08, and its tests show a `Call` returning something other than its
own reply. The kernel now numbers each call. The reply cap carries the number; the caller's mailbox records the
number it awaits; a send on the cap goes to the mailbox's one reply place, never its queue, and only while that
number is the one awaited. `MISCIS/ReplyTag.lean` models that. Its invariant says every number in a place or on a
cap belongs to a call that was made, and that a place holds only the awaited call's reply; from it, a call returns
only what was sent on its own cap (`tcall_returns_its_reply`), and a reply to an awaited call always lands
(`treply_lands`), because while a call's cap is unspent its place is empty.

## 15. All six as one kernel

Section 10 runs capabilities and IPC as one kernel. The other four were added the same way, one at a time, each
as a layer on the one before: the reply side (`Sys3`), interrupt routing (`Sys4`), scheduling (`Sys5`), memory
(`Sys6`). A step of a layer is either a step of the layer below with the new model's matching steps, or a step of
the new model alone that changes nothing below. So every run of the whole projects to a run of each part, and every
theorem of every part holds of the whole without being proved again.

Each layer also states where its new part meets the rest, and proves it holds in every state: the reply side and
IPC agree on which endpoints live; a route names a live endpoint, or one whose task is dying; IPC and the scheduler
agree on which tasks are dead; memory and IPC agree on which are live, and a core the scheduler has on a task is
one memory knows is running. That last one gives 10.5's "reclamation waits for quiescence" across the join
(`j6_reclaim_quiescent`). Each agreement has a test showing a state it rules out. What each join does not tie is
in `docs/limitations.md`, items 19 to 22.

## 16. The handshake, one access at a time

A kill on one core and a switch into the same task on another must not both miss each other, or the killer frees
page tables a core is about to load. The code's answer is a Dekker handshake: the switching core claims the task,
publishes it as current, then re-reads its state; the killer stores Dead, then waits while any core has the task as
current or as the one it is leaving. Every other model makes that one step.

`MISCIS/Handshake.lean` makes each access a step: one core switching from `p` into `n`, one killer of either. The
steps of the two interleave freely, which is exactly sequential consistency, and the code's accesses are SeqCst.
The invariant records what the core's two words hold at each point of its path, and two facts: a core inside or
past the switch into `n` has any killer of `n` still waiting, because its re-read saw `n` Running, so the store of
Dead came after the publish and the wait sees it; and a killer of `p` whose first load saw the current word off
`p` will, on its second, see the leaving word on `p` until the core is off it, because the leaving word was stored
first and the current word never returns to `p`. So the killer frees a task only when the core is not on it
(`handshake_safe`).

The tests reverse four choices and each frees a task under a core: publishing current before leaving; loading
leaving before current; an abort that claims leaving whatever current held (the kernel before D7); and no re-read.
The second is the only one the code does not say: it gets the order right, through the left-to-right `||` in
`core_still_using`, but its comments argue only the stores.

## 17. What a proof here rests on

- **Lean's kernel**, the small program that checks every proof step, and **three axioms** every ordinary Lean proof
  uses (propositional extensionality, choice, quotient soundness). `Audit.lean` prints each theorem's axioms;
  `scripts/check.sh` fails on any other, and was shown to fail on an unfinished proof.
- **The model being the code.** Nothing checks that automatically. Each definition names the Rust it models, and
  `docs/assumptions.md` lists every simplification. That is the weakest link and is stated as such.
