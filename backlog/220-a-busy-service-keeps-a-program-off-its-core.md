# 220. A busy service keeps a program off its core

**Status: OPEN - recorded 2026-12-30, measured, the last step of the cause not proven.** `net speed` to a computer on the same gigabit switch,
one run on each core, Mbit/s down and up, with the network driver moved by hand to a core of its own:

| | the program on another core | the program on the driver's core |
|---|---|---|
| T630, `nic-driver` on core 2 | 103 to 186, 83 to 110 | 158, **9** |
| X201, `nic-driver` on core 3 | 216 to 310, 164 to 220 | **76**, 223 |

It is not how a machine starts: `nic-driver` prefers core 1, with `net-stack`, and there every core gives about the same
(`backlog/fixed/217`). `restart nic-driver 2` is enough to get it.

## What is known

- A task that would wait returns at once when a wake for it is already pending (`block_and_reschedule`), and `pick_next` takes the
  task another core has just woken before the next in turn. So a service that another core keeps busy hardly leaves its core, and
  a program beside it waits for the 10 ms tick.
- `nic-driver` gives its core up after each batch of frames it hands over (`give_way`). With `net-stack` on the same core that is enough.
  With `net-stack` on another core it is not, on the T630's uploads: probably because the wake that core sends is taken first
  again. That is read from the code, not measured.

## To decide

Whether the scheduler should let the next in turn go first after a yield. That is the kernel's fair turn (CLAUDE.md 9.1), not policy, but it is on
the path of every wake: benchmarks before and after, and MISCIS-Lean's scheduler model read first.
