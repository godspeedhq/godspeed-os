# 221. A gigabit cable carries a tenth of what it could

**Status: OPEN - recorded 2026-12-30, measured on the T630 and the X201.** Built so far: the kernel, the SDK and `gs` can carry up to 64 KiB beside a call's message, still
copied (`docs/attachment-design.md`, `gs::attach`). No service uses it yet, so no speed has changed.

A gigabit cable carries about 118 MB/s of a file. This is what GodspeedOS moves over one, on a gigabit switch:

| | T630 | X201 |
|---|---|---|
| `serve`, a 10 MB file from the disk to another computer | 9.2 to 10.0 MB/s | 11.1 to 16.0 (before the second line of "What was tried") |
| `net speed`, sending, no disk | 11 to 15 MB/s | 21 to 24 |
| `net speed`, receiving, no disk | 16 to 20 MB/s | 29 to 33 |

The `net speed` rows are `backlog/fixed/217`'s, in megabytes. The link is up at 1000 Mbit/s on the T630, so the limit is in the software. What either machine
reaches under another system is not measured.

## Where the time goes

A 3.5 KiB piece of a file goes through five programs: `block-driver`, `fs`, `server`, `net-stack`, `nic-driver`. On the T630 it took about 0.35 ms:
0.2 to read it, 0.15 to hand it to the network, one after the other. At 118 MB/s a piece may take 0.03 ms. So no single step is the one to mend: all of them
together have to cost a tenth.

Measured inside a program on the T630, the machine otherwise idle, each many hundred times and twice over:

| | |
|---|---|
| Copying 4 KiB in memory | 0.7 us |
| Copying 64 KiB in memory | 11.5 us |
| Building a 4 KiB message | 2.0 us |
| Entering the kernel and coming back | 1.6 to 2.1 us |
| Asking `fs` for something small, and its answer | 50 us |
| Reading 1 byte of a file | 167 us |
| Reading 3556 bytes of it | 214 us |

**One exchange costs as much as copying 4 KiB seventy times.** The first version of this entry gave a copy 0.01 ms, from CLAUDE.md 23.3: that figure is nearly all
the cost of the system call around it. And reading one byte costs four fifths of reading a whole piece. So it is the number of exchanges that is paid for, not the bytes.

## What was tried

- **The disk's services away from the network's.** All four were on core 1. Apart, 6.2 MB/s became 8.0. Kept (`backlog/218`).
- **Looking for frames sooner while somebody is talking to the machine.** An idle `net-stack` looked every 100 ms, so a connection waited 0.2 s before its first
  byte. Every 10 ms for two seconds after a frame for this machine: 0.03 to 0.07 s, and 8 MB/s became 9.6. Kept.
- **Reading 32 KiB from the drive at a time.** Under a tenth faster. Not kept: the drive's own time is not what is waited for.

- **Reading the core's number another way** (`lsl` in place of a table walk, x86). No difference that could be measured. Not kept.

## One exchange, taken apart

Marks put into a throwaway kernel on the T630, on one small question to `fs`. It takes 40 us, 61 with the marks:

| | |
|---|---|
| System calls between the two programs | about 14, 1.5 to 2 us each with the marks |
| Of those, the two sends | 3.7 to 4.4 us each |
| Two switches from one program to the other | 3 to 4 us each |
| The caller's own time between two exchanges | 10.5 us |

Nothing dominates. Two smaller things were measured on the way, both to be done as steps of their own:

- **A message handed about by value** costs 2.35 us each time, and building one 1.2. The same question asked into a small buffer takes 36 to 39 us instead of 45 to 47.
- **The processor's `syscall` instruction works on the T630**, where the SDK's header says it stalls the machine. It saves 0.4 us for each entry over the `ud2` trap used now, 1 to 2 us an exchange
  with only the caller changed. To be tried on every x86 machine before it is kept.

## The way, in order

Each step is measured before and after on the same machine, and kept only if it is worth its code.

1. **Know the cost of each step.** Time spent in each of the five programs, waiting and working apart, for one file. The figures above are totals.
2. **Read the next piece while the last is sent.** The disk and the network are on different cores and take turns today. No kernel change.
3. **Fewer messages for the same bytes.** An acknowledgement is worked through for every one or two frames, and a frame is a message of its own from `net-stack` to
   `nic-driver`. Several frames fit in one message. Cards can also cut a large piece into frames and add the checksums themselves, which is work
   the processor does now; which of our cards can is to be read from their documentation. No kernel change.
4. **A cheaper message.** What the kernel does to wake, switch and copy, for every service at once. `backlog/220` is part of it. A kernel change: the operator's decision, with
   benchmarks before and after and MISCIS-Lean read first.

Step 4 was approved on 2026-12-30 and is being built first, since every other step gains by it.

## Would sharing memory, or handing pages over, do it?

Neither is where the time is. A piece is copied some ten or twenty times on its way: 7 to 14 us of the 350. With every copy gone, 9 MB/s would be under 10.

What a message carries is what matters. At 118 MB/s, 3.5 KiB may take 30 us, which is less than one exchange: no such speed is possible 4 KiB at a time, copied or not. 64 KiB may
take 555 us. Four exchanges are 200 of those and ten copies of it 115, which leaves 240 for the disk, the checks and the frames. On paper it fits, with every byte copied.

**So: a larger message, still copied.** A program that waits in `call` does nothing until it is answered, so its memory holds still. It could name a buffer of its own, and
the kernel copy the answer straight into it, once, up to 64 KiB, out of the one who answers. Nothing is shared, no page changes hands and no queue holds it. It would be part of
IPC, one of the kernel's six responsibilities, and not a seventh. It changes the 4 KiB of CLAUDE.md 8.5, so it is step 4 and the operator's decision, and not before:

- how the kernel checks and walks both programs' memory, and how long that holds a lock or an interrupt off;
- what happens when either dies half way;
- what MISCIS-Lean and the Creusot proofs say of a message's size, read first;
- the same measured with 4 KiB, 16 KiB and 64 KiB.

What was built differs in one point: the bytes wait in a place the kernel holds, and are copied twice instead of once. A caller can give up while the other side is copying, and the
kernel must not then be writing into memory its owner is using again. `docs/attachment-design.md` has the rules and why.

**Handing a page over** (the sender loses it, so it is never shared) is the other way. It costs a change to both programs' page tables for each page, `fs` would still copy, because a
block on the disk is 508 bytes of the file and 4 of checksum, and CLAUDE.md 2.5 refuses it. It could save the 115 us above and nothing more, so it comes after, if at all.

## What it may not cost

Memory shared between programs is refused for good (CLAUDE.md 2.5), and so is putting the disk, the network or the file system into the kernel (4.4). Those are how
other systems get the last part, so the whole 118 MB/s may not be reachable here. How near it gets is what steps 1 to 4 find out.

## Done when

Each step is measured and either kept or recorded as not worth it, and the speeds of a machine with a gigabit card stand in `docs/` with what still limits them.
