# 134. The Wyse double-faulted half a second into `chaos max-carnage`, beside a core that did not know its own id

**Status: OPEN (2026-12-17). Seen once in two 100-round runs; not understood. Both reports now say enough to place it the next time (step 2 built, QEMU-verified); the Wyse runs chaos until it does.** Found on the Dell Wyse 5070 card for
the `backlog/133` image (`1129ab08`, whose `tcp.rs` is `ef9fd959`'s; the kernel is the same).

## What was seen

Everything before chaos passed: `net`, `net dns example.com` (172.66.147.243), `net speed` (below), and the
shutdown timer (`shutdown 5m` set, `shutdown 2m` refused while it was pending, `shutdown cancel`). `xhci: port power
control no`. No `Enable Slot - no completion` line before chaos (`backlog/13` part B counted 105 on this board).

`chaos max-carnage all-services 100 yes` (seed 226450318165483) killed `control`, `hw-enumerator`, `block-driver`,
`fs`, `shell`, `xhci`, `audio-driver` and `nic-driver` in its first round; each that came back said so. Then, at
10:21:27.919, as the kernel was logging `task: 'xhci' spawned OK on core 2 (slot 10)`, two cores wrote to serial
at once through the lock-free writer, and the machine stopped. The two lines, separated (every character of the
first is in order in the garbled text, and what is left is the second):

```
KERNEL PANIC: double fault - most likely a kernel stack overflow into its guard page (backlog/90 D20)
smp: LAPIC id 0x00000002 matches no ready core - it runs as core 0, on core 0's per-cor   [cut off]
```

- The first is `df_handler` (`kernel/src/arch/x86_64/boot.rs`), which says the least it can and halts every
  core. It does not say which core faulted, at what address, or on whose stack.
- The second is `check_this_core_known` (`kernel/src/smp/core.rs`, backlog/90 D28), said from a core's tick.
  At boot the Wyse reported LAPIC ids 0, 2, 4 and 6 and `smp: 4 cores ready`, and nothing in the kernel clears
  a core's ready flag. So a core whose id register read 2 found no ready core with that id, which should not be
  possible after bring-up, and then ran as core 0, on core 0's per-core state.

## What is not known

- **Which came first.** If the id miss came first, a core running on core 0's per-core state (its current task
  and kernel stack among it) would explain a double fault. If the double fault came first, the miss is a second
  symptom of whatever corrupted memory. One corruption of the per-core arena (`CORES` or `CORE_LAPIC_ID`) would
  give both. None of this is shown.
- **Whether it is new.** The Wyse passed `chaos max-carnage 100` at `6a13ef46` (2026-10-31); 62 kernel commits
  since, among them the placement and device-choice changes of `backlog/130` (`ea2a18f4`, `df08321e`). The T630
  passed 100 rounds on this kernel (`0573c6e8`, `backlog/fixed/131`).
- **Whether it repeats.** The seed replays chaos's draws, not their timing.

## Step 1: the rerun (2026-12-17)

The same image, `chaos max-carnage all-services 100`, a new seed drawn (215601152267340, not the crash's
226450318165483): 100 rounds, 320 deaths recovered, no panic, no id miss, every service alive after
(`observe now`, 15 live). So it does not come on demand; it has to be caught when it comes.

## Step 2: reports that place it (built 2026-12-17, QEMU-verified)

- **The double fault** (`df_handler`, `kernel/src/arch/x86_64/boot.rs`) keeps its first line and adds a second:
  this core's LAPIC id and the ready core that has it, or `NO ready core has this id`; the RIP and RSP the CPU
  saved in the #DF frame, which `df_stub` now passes; and CR2, the last page fault's address, which for a stack
  overflow is in the guard page. Still fixed strings and hex through the lock-free writer; no new `unsafe`
  block, the reads are inside the handler's one.
- **The id miss** (`check_this_core_known`, `kernel/src/smp/core.rs`) prints, after its line, the table it
  searched: each core's index, its recorded id and its ready flag. Ids zeroed or a ready flag gone would mean
  the per-core arena (carved once at boot, never freed) was overwritten; all ready with this id among them would
  mean the read itself was wrong. `ready_core_of` is the lookup both reports use: unlike `lapic_to_core_id` it
  answers a miss as none, not core 0.
- **Shown in QEMU** with `kstack-overflow-test` and `lapic-miss-test` together, `-smp 4`: the miss printed four
  rows, ids 0 to 3, all ready; the overflow printed `double fault: LAPIC id 0x0 (core 0x0), RIP
  0xffffffff801163a8, RSP 0xffffffff8071dc50, CR2 0xffffffff8071dc48`, CR2 8 bytes below the saved RSP, in the
  guard page. Plain build with every gate; `osdev test identity` 25 passed, `osdev test chaos` 8 passed.

## Next

Chaos on the Wyse with this image until it crashes again; then read the two reports.

## The Wyse's `net speed` on this image

| link | download | upload |
|------|----------|--------|
| cable (RTL8168), two runs | 2.7, 2.2 MiB/s | 697, 417 KiB/s |
| USB radio, two runs | 458, 496 KiB/s (25 s cap) | 609, 529 KiB/s |

The cable is well under the T630's 6.5 to 7.7 MiB/s on the same chip; why is not looked at here.
