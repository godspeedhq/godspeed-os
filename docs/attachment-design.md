# A call with an attachment: 64 KiB in one exchange, still copied

**Status: decided 2026-12-30, being built (`backlog/221`).** The operator approved a larger message that is still copied, instead of shared memory. This note is
the design, what it was chosen over, and what has to be true before it is kept.

## Why

A gigabit cable carries 118 MB/s of a file. GodspeedOS moves 8 to 16. The bytes are not what costs: on the T630 copying 4 KiB takes 0.7 us, and one exchange with another
service takes 40 to 50. At 118 MB/s, 3.5 KiB may take 30 us, so no such speed is possible 4 KiB at a time, whether copied or not.

Where one exchange goes was traced in the kernel, entry by entry, on the T630. Nothing stands out: about 14 system calls of 1.5 to 2 us each, two switches of 3 to 4 us, and some
messages of 4 KiB handed about by value. Each can be trimmed and some will be, but trimming gives a third, not a tenfold. Carrying sixteen times as much in each exchange does.

## What it is

A `Call` may carry an **attachment**: up to 64 KiB beside its message, one way or both.

- The caller names a piece of its own memory to send, and a piece to be answered into. Either may be empty.
- The kernel copies what is sent into a **place** of its own, and the message goes as it always did, with the reply capability.
- Whoever holds the reply capability may, until it answers, copy out what was sent and copy in what is to be answered. Then it replies, as always.
- The caller wakes, and the kernel copies the answer from the place into the memory it named.

The message still says what the bytes are. A server that knows nothing of attachments never sees one.

| | |
|---|---|
| `CallAttached` (60) | `CallDeadline`, with the two pieces of memory, on an endpoint or on a resource a service minted (a file, a connection) |
| `Attachment` (61) | for the holder of the reply capability: copy out of what was sent, or into the answer |

**The authority is the reply capability.** It is unforgeable, it cannot be copied, it carries the number of one call, and it is dead when that call is over. So nobody but the program
that was asked can touch the bytes, and only while it is being asked. No new capability and no new right.

## The rules

1. **A place belongs to one call.** It is taken before the request is sent and given back when the call ends, however it ends: answered, given up, or either side dead.
2. **One program at a time.** A copy claims the place; the claim is released when the copy ends, or when the copier dies. A call that ends while the other side is copying leaves
   the place taken until that copy is over, so no place is given to another call with somebody still writing in it.
3. **Nobody reads what was not written.** What was sent can be read only up to its length. An answer is written from its start without gaps, and the caller gets only what was
   written. A place is therefore never cleared, and never shows one program another's bytes.
4. **There are eight places**, 512 KiB, for the whole machine, fixed at build. A program has one call in flight, so it can hold one. With all eight taken the call is refused before anything
   is sent, as a full queue is, and `gs` then does the same work in 4 KiB pieces. It is slower and says nothing false.
5. **Copied in pieces of 4 KiB.** Interrupts are off for one piece at a time, as for a message today, and no lock is held while a byte is copied.
6. **The queue is untouched**: 16 messages of 4 KiB. An attachment is never queued and never blocks a sender.

A program that is asked and never answers holds a place until its caller's deadline. Eight such calls at once make everybody else use 4 KiB pieces. That is slower, not broken, and it is
recorded as the cost of a fixed bound.

## What it costs

64 KiB is copied twice for each step instead of once: 23 us on the T630. An exchange is 40 to 50. So 64 KiB should cost 80 to 100 us for a step, where 4 KiB pieces cost 750.
These are expectations. The measured ones replace them here.

## What it was chosen over

| | Why not |
|---|---|
| **Memory shared between programs** | Refused for good (CLAUDE.md 2.5). A program could change the bytes while the other reads them, and nothing in the kernel could say who did. |
| **Handing pages over** | Both programs' page tables change for every page, on every core, which CLAUDE.md 10.5 does without today. `fs` would copy anyway: a block is 508 bytes of the file and 4 of checksum. It would save the 23 us. |
| **Copying once, straight into the waiting caller** | The caller's deadline can pass while the other side copies, and the kernel would then be writing into memory its owner is using again: shared memory by accident. Preventing that needs a claim on a live program's page table, held across its death. It saves 11 us of about 90. |
| **Sixteen messages for one answer** | No kernel change, but each is two system calls and two copies in and out of a queue: about 130 us a step by the same measurements, and the queue is full, so nobody else can be heard. |
| **A larger message for everybody** | Every queue holds 16 and every endpoint a reply place: 64 KiB each would be 100 MB. |

## What it does to MISCIS and to the law

It is IPC, which the kernel already owns: no seventh responsibility. Nothing about files or networks enters the kernel; it never knows what the bytes are. There is no shared memory, and
invariant 2 stands as it is. CLAUDE.md 8.2 gains the two system calls and 8.5 the attachment beside its 4 KiB. MISCIS-Lean models messages without their size, so its theorems stand as
they are; what is new is the life of a place (rules 1 to 3), which gets host tests over the real code first.

## What has to be true before it is kept

- Host tests of the rules: an answer after the call is over, either side dying before, during and after a copy, all eight taken, a gap refused, a length past the end refused.
- In QEMU, a program that breaks each rule and is refused by name.
- Every QEMU suite that passes today passes after it, on every port that has one, and a call without an attachment costs what it did, measured before and after.
- On the T630: the same exchange with 4, 16 and 64 KiB, and then `serve`, `download` and `net speed`. If a step does not get faster, that is written here and it is not kept.

## The order

1. The kernel, the SDK, and the tests above.
2. `gs`: a request with an attachment, a server that reads and answers one, and `gs::fs` reading and writing larger pieces through them, so every program gains without being changed.
3. `block-driver` to `fs`, `fs` to its readers, a program to `net-stack`, `net-stack` to `nic-driver`. Each measured by itself.
