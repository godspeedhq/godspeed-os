# 221. A gigabit cable carries a tenth of what it could

**Status: OPEN - recorded 2026-12-30, measured on the T630 and the X201. Nothing here is built.**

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

Two numbers from the T630 that bound what is possible (CLAUDE.md 23.3; the first was measured with other work running):

- A request and its answer on one core: about 0.05 ms.
- Copying 4 KiB: about 0.01 ms. Each program a piece passes through costs at least one such copy.

## What was tried

- **The disk's services away from the network's.** All four were on core 1. Apart, 6.2 MB/s became 8.0. Kept (`backlog/218`).
- **Looking for frames sooner while somebody is talking to the machine.** An idle `net-stack` looked every 100 ms, so a connection waited 0.2 s before its first
  byte. Every 10 ms for two seconds after a frame for this machine: 0.03 to 0.07 s, and 8 MB/s became 9.6. Kept.
- **Reading 32 KiB from the drive at a time.** Under a tenth faster. Not kept: the drive's own time is not what is waited for.

## The way, in order

Each step is measured before and after on the same machine, and kept only if it is worth its code.

1. **Know the cost of each step.** Time spent in each of the five programs, waiting and working apart, for one file. The figures above are totals.
2. **Read the next piece while the last is sent.** The disk and the network are on different cores and take turns today. No kernel change.
3. **Fewer messages for the same bytes.** An acknowledgement is worked through for every one or two frames, and a frame is a message of its own from `net-stack` to
   `nic-driver`. Several frames fit in one message. Cards can also cut a large piece into frames and add the checksums themselves, which is work
   the processor does now; which of our cards can is to be read from their documentation. No kernel change.
4. **A cheaper message.** What the kernel does to wake, switch and copy, for every service at once. `backlog/220` is part of it. A kernel change: the operator's decision, with
   benchmarks before and after and MISCIS-Lean read first.

## What it may not cost

Memory shared between programs is refused for good (CLAUDE.md 2.5), and so is putting the disk, the network or the file system into the kernel (4.4). Those are how
other systems get the last part, so the whole 118 MB/s may not be reachable here. How near it gets is what steps 1 to 4 find out.

## Done when

Each step is measured and either kept or recorded as not worth it, and the speeds of a machine with a gigabit card stand in `docs/` with what still limits them.
