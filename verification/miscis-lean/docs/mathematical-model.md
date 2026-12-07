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
- *Its limit:* it is about IMAGE_SPAWN. The same argument covers any capability without GRANT; a general
  provenance theorem for every authority is still to do (proof register, CAP-L1).

**`at_most_one_supervisor` (SUP-L1).** The kernel only creates a supervisor when none is alive, and a spawn
request's child is never one.

**`stable_fixed` (CAP-L5).** Ids 1 to 19 never change. *Why it matters:* the kernel's privilege gates
(`holds_resource`) skip the generation check. That is safe exactly because these records cannot change, and the
code's `assert!(id.0 >= 100)` in `bump_generation` is what keeps it so. The theorem shows no modelled step ends
them; the discovery report (section 12, item 9) records that it also means a privilege cannot be revoked short of
killing its holder.

**Rights never widen (CAP-L2).** `derive_sub`, `narrowRecv_sub`, `resourceMint_sub`: each way the kernel computes
a new capability's rights from an old one gives a subset of the old rights (plus ONCE at most, which only limits).
Proved bit by bit: two bytes are equal when their eight bits are.

## 7. Checks that the proofs mean something

A theorem "every reachable state satisfies P" is worthless if no interesting state is reachable, or if every state
satisfies P anyway. `Tests.lean` rules both out:

- boot, then the kernel creates the supervisor, then the supervisor spawns a child: each a real `Step`. In that
  state the supervisor holds IMAGE_SPAWN and the child holds a valid capability, so the theorems are about real
  holders;
- `bad`, a state where an ordinary task holds IMAGE_SPAWN, breaks `Inv`, so `Inv` rules something out, and
  `bad_unreachable` says the kernel can never be in it.

## 8. IPC: queues and the tasks waiting on them (Phase 4)

**The state.** Four tables: which endpoints are alive; each endpoint's queue, as a list with the oldest message
first; for each task, its blocked send (the endpoint, and the message that did not fit); and what each task is
doing - ready, dead, or waiting on one endpoint in one of three ways: sending to it, receiving on it, or awaiting
its reply. A message is just a number here, because no property below depends on what it says.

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

**What it does not cover.** Which blocked sender a receive serves is left free, so oldest-first is not proved.
Endpoints have no generation here; "a Call returns only its target's current reply" is section 9's model. And the
two models are separate: proving that no IPC step changes capability state, and the reverse, is obligation AUX-1.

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

## 10. What a proof here rests on

- **Lean's kernel**, the small program that checks every proof step, and **three axioms** every ordinary Lean proof
  uses (propositional extensionality, choice, quotient soundness). `Audit.lean` prints each theorem's axioms;
  `scripts/check.sh` fails on any other, and was shown to fail on an unfinished proof.
- **The model being the code.** Nothing checks that automatically. Each definition names the Rust it models, and
  `docs/assumptions.md` lists every simplification. That is the weakest link and is stated as such.
