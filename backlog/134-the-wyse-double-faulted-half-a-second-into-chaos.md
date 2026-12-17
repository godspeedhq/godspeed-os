# 134. The Wyse double-faulted half a second into `chaos max-carnage`, beside a core that did not know its own id

**Status: OPEN (2026-12-17). Seen once; not yet reproduced or understood.** Found on the Dell Wyse 5070 card for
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

## Next

1. Rerun on the Wyse, the same image and seed, to see whether it repeats.
2. Make the two reports say enough to place it, in QEMU first: the double fault names its core's LAPIC id and
   the faulting RSP and RIP from its frame, through the same fixed-format, lock-free writer as the miss line;
   the miss line prints the id table and ready flags it searched.

## The Wyse's `net speed` on this image

| link | download | upload |
|------|----------|--------|
| cable (RTL8168), two runs | 2.7, 2.2 MiB/s | 697, 417 KiB/s |
| USB radio, two runs | 458, 496 KiB/s (25 s cap) | 609, 529 KiB/s |

The cable is well under the T630's 6.5 to 7.7 MiB/s on the same chip; why is not looked at here.
