# 134. The Wyse double-faulted half a second into `chaos max-carnage`, beside a core that did not know its own id

**Status: FIXED (2026-12-17), Wyse-verified at `ff54d949`: five 100-round `chaos max-carnage all-services` runs, no crash, no ready flag lost, nothing written to page 0. The cause was where the core table lay, at physical 0, which firmware called usable; x86 now hands out nothing below 1 MiB. Who wrote page 0 is not known.**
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

## The second crash, on the step 2 image (`5c58ecbd`, 2026-12-17)

`chaos max-carnage all-services 100`, seed 261159505790497. Under a second into chaos, at 11:01:59.772, the id
miss said, with its new table:

```
smp: LAPIC id 0x00000002 matches no ready core - it runs as core 0, on core 0's per-core state (backlog/90 D28; said once)
smp:   core 0x0000 has id 0x00000000, ready 0
smp:   core 0x0001 has id 0x00000002, ready 0
smp:   core 0x0002 has id 0x00000004, ready 1
smp:   core 0x0003 has id 0x00000006, ready 1
```

- **The ids are right and two ready flags are gone.** The read was not wrong: core 1's id register said 2 and
  its recorded id says 2. The ids and the flags live in two arenas: the ids in `CORE_LAPIC_ID` (4 bytes per
  core), the flags in `CORES` (8 bytes per core: a core index, then the flag). `mark_ready` sets a flag once and
  nothing in the kernel clears one, so the first two entries of `CORES` were written by something else, while
  `CORE_LAPIC_ID` was not touched. What else in those 16 bytes changed is not known; the report prints only the
  flag.
- **The supervisor saw it too.** Its next placement said `nic-driver's preferred core 1 is not ready - placing
  it on core 2 instead`; it reads the ready flags through InspectKernel query 31. So the kernel's table really
  changed; the report did not misread it.
- **Then the machine stopped.** At 11:02:00.019 a `USER PF: fault_addr=0x0 ... GS.base=0xffff80000000a000`
  (separated from `nic-driver`'s boot lines that were written into it): a task read address 0 on a core using
  core 0's syscall slot (`0x...a000`; core 1's is `0x...a010`), so the core running as core 0. Then `???` and
  three `EXCEPTION:` reports written over one another. That is the ordinary end of `halt_all_cores`: each `?` is
  one core taking the halt NMI in `exception_halt`, and each `EXCEPTION:` is its report (the same three lines
  follow every halt in QEMU). So one core halted the other three, and the only line it said before was the
  `USER PF`. `pf_handler` halts after a ring-3 fault only if `kill_current` comes back, and it said nothing when
  it did. On a core running as core 0, `current_task_slot` is core 0's task: it would kill that one, not the
  task that faulted, and come back. That fits; it is not shown. No double-fault line this time.
- **What this explains of the first crash.** A core whose flag is gone runs as core 0: on core 0's current task,
  syscall slot and kernel stack, beside core 0 itself. Two cores on one kernel stack is how the first crash
  double-faulted. The corruption is the cause; the faults are what follows from it.
- **What it does not say:** who wrote the table. It is carved once at boot from `alloc_contiguous` and never
  freed; it is the kernel's alone, mapped only through the direct map.
- **A lead, not shown: both crashes came as `xhci` was respawned.** The first at the line `task: 'xhci' spawned
  OK on core 2`; the second 23 ms after `xhci`'s spawn (its DMA arena at phys `0x3f31000`, bus mastering enabled
  at 11:01:59.749, the miss at .772). The Wyse has no IOMMU the kernel drives, so `xhci`'s controller can write
  any physical address, and an xHCI TRB is 16 bytes, the size of the two entries cleared. In QEMU the per-core
  arenas sit below 1 MiB (`0x6a000` to `0x87000`); where they sit on the Wyse is what step 3 prints first.

## Step 3: watch the table for the writer (built 2026-12-17)

- **Each arena's address at boot.** `percpu::alloc_arena` says each per-core arena's type, page count and
  physical address, so the next report can be set beside what sits next to the table.
- **A free of an arena frame is refused and said.** Unlike a DMA arena, a per-core arena had no protection from
  `free_frame`, so a kill-path reclaim walking a stale page table could hand one back to the pool, and its next
  owner would write it. `allocator::free` now asks `percpu::arena_of` and refuses such a free with a
  `free_frame: REFUSED to free phys ..., a frame of per-core arena #N` line (the first, then every 512th). If this
  line appears, it names the cause; if the refusal also stops the crash, that is the fix.
- **A hardware write watch on the table, on every x86 core.** Each core points DR0 to DR3 at the table's first
  four entries, data writes only, on its first tick once it is ready (`boot::arm_core_state_watch`, from
  `note_irq`); its own `mark_ready` was the last legitimate write. A CPU store there raises #DB, and `db_handler`
  says DR6 (which entry), the LAPIC id, the RIP after the writing instruction, CS and RSP, then halts every core.
  If the flags are cleared and the watch does not fire, the writer is not a CPU store through the kernel's own
  address for the table: a device's DMA, or a second mapping of the frame.
- **The miss table shows each entry's index too**, the entry's own first word, set to the core's number at
  boot and never written: if it changed as well, the entry was overwritten whole.
- **A fault handler whose `kill_current` comes back says so** (`say_kill_returned`, in `pf_handler`,
  `gpf_handler` and `exc_dispatch`) with this core's id and whether a ready core has it, before it halts every
  core, rather than halting in silence.
- **A #DB from ring 3 is still the task's.** Two holes the commit security review found, both closed: the new
  #DB stub halted for any #DB, so a task's `int1` stopped the machine (it now goes on to `exc_stub_noec` and
  kills only that task); and SYSCALL cleared only IF, so a task that set the trap flag and executed `syscall`
  took its single step on the kernel's first instruction, in ring 0, which halted every core before the
  watch existed too (`SFMASK` now clears TF, DF, NT and AC as well). A14 runs both (`adv-fault-db`,
  `adv-fault-tf`), and `db_handler` reads DR6 so a ring-0 #DB that is not a watch hit is said as that.
- **Every kernel entry clears the direction flag.** The third finding of that review, and older than this
  entry: exception and interrupt delivery leave RFLAGS.DF as the task set it, so a task that executed `std`
  and then trapped in by `ud2` (the SDK's syscall path) ran the kernel's Rust with DF=1, where a compiled
  `rep movs` copies backwards through kernel memory. Each of the 17 x86 entry stubs that calls Rust starts
  with `cld`. A14's monitor logs a line with DF set across the trap (`x86::log_with_direction_flag`) and A14
  expects it word for word. Whether this ever happened in chaos is not known; no service sets DF.
- **Proved to fire** with `core-state-write-test`: core 1's 300th tick clears its own flag with an ordinary store.
  In QEMU, `-smp 4`: `write watch: DR6 0x00000000ffff0ff2 (bit k: entry k, ...), LAPIC id 0x1, the instruction
  before RIP 0xffffffff8010b500, CS 0x8`: bit 1, core 1's entry, from core 1, in ring 0. Then every core halted.

## The Wyse's `net speed` on this image

| link | download | upload |
|------|----------|--------|
| cable (RTL8168), two runs | 2.7, 2.2 MiB/s | 697, 417 KiB/s |
| USB radio, two runs | 458, 496 KiB/s (25 s cap) | 609, 529 KiB/s |

The cable is well under the T630's 6.5 to 7.7 MiB/s on the same chip; why is not looked at here.

## Step 3 on the Wyse (`fccfc741`, 2026-12-17): the table was at physical 0

`chaos max-carnage all-services 100`, seed 229894136514318: 100 rounds, 727 kills, the kernel alive, no write
watch, no refused free, no id miss. It did not come. But the boot said where the arenas were:

```
percpu: arena #0 kernel::smp::core::CoreState - 1 page(s) at phys 0x0
percpu: arena #1 core::sync::atomic::Atomic<u32> - 1 page(s) at phys 0x2000
...
percpu: arena #26 kernel::arch::x86_64::boot::Tss - 1 page(s) at phys 0x1e000
```

So the 16 bytes cleared in the second crash, core 0's and core 1's entries, were physical `0x0` to `0xF`: the
first four vectors of the real-mode interrupt vector table. Firmware reported that page usable, and the
allocator, which had no low-memory rule at all, handed it out first. That memory is the PC's legacy low
memory, which firmware still writes behind the OS (SMM handlers, legacy-USB emulation), and which any device
given a null DMA address writes too. Linux reserves the first 1 MiB on x86 for that reason. In QEMU the arenas
sat at `0x6a000` up, also below 1 MiB, but not at 0. Which writer it was is not shown; that both crashes came
as `xhci` was respawned still points at a controller DMA to address 0, or the firmware's USB handoff.

## Step 4: keep out of the first 1 MiB, and watch what was left (built 2026-12-17)

- **The allocator hands out no frame below `page_tables::FIRST_ALLOCATABLE_PHYS`**, a constant every port
  answers: x86 1 MiB, every other port 0. Said once at boot, with the lowest frame the map called usable.
- **x86 watches the first 64 bytes of that lowest usable frame** when it is below the floor (physical 0 on
  the Wyse), on core 0's tick (`boot::check_low_memory`), reading only. A change is said with the old and
  new words, up to 8 times: so if a writer is still there, the log names when, to set beside `xhci`'s
  respawns. The frame must be usable because Limine's direct map covers usable regions, not every kind.
- **Shown in QEMU**, `-smp 4`: the floor moved arena #0 from `0x6a000` to `0x100000`; QEMU's lowest usable
  frame is `0x6a000` (page 0 is not usable there, which is why the arenas never sat at 0 in QEMU), and with
  `lowmem-write-test` (core 0's 300th look writes one word at offset 0x8):

  ```
  allocator: no frame below phys 0x100000 is handed out - firmware writes there (backlog/fixed/134); the lowest usable frame is 0x6a000
  percpu: arena #0 kernel::smp::core::CoreState - 1 page(s) at phys 0x100000
  lowmem: watching phys 0x6a000..0x6a040, which the kernel no longer uses (backlog/fixed/134)
  lowmem: phys 0x000000000006a000 changed (backlog/fixed/134; change 0x0000000000000001 of at most 8 said): [+0x0000000000000008] 0x0000000000000000 -> 0x5eed000000000134
  ```

**What closes this entry:** chaos runs on the Wyse with the floor, with no ready flag lost and no double
fault, over at least the four runs it took to see the crash twice. A `lowmem:` line in those runs names the
writer's timing; none says only that nothing wrote while watched.

## Post-mortem (2026-12-17): five clean runs on the Wyse

`ff54d949` on the Dell Wyse 5070, one boot, five runs of `chaos max-carnage all-services 100` (seeds
271590056388364, 223143184354611, 263423952103880, 277087239141165, 239544821583302): 500 rounds, 3631 kills,
the kernel alive after each. The boot said the floor and the watch:

```
allocator: no frame below phys 0x100000 is handed out - firmware writes there (backlog/fixed/134); the lowest usable frame is 0x0
percpu: arena #0 kernel::smp::core::CoreState - 1 page(s) at phys 0x100000
lowmem: watching phys 0x0..0x40, which the kernel no longer uses (backlog/fixed/134)
```

No `lowmem:` change, no `write watch:`, no refused free, no id miss, no "preferred core is not ready". Before
the floor it crashed in two of four runs; five clean runs by chance alone would be about 3 in 100.

**What it was.** Every core finds itself in a table of per-core state carved at boot from the first free
frames. On the Wyse the firmware's memory map calls physical page 0 usable, the allocator had no low-memory
rule, and the table landed there. Something cleared 16 bytes of it, two cores' ready flags; a core whose flag
was gone matched no ready core, ran as core 0 on core 0's task and kernel stack, and two cores on one stack
double-faulted. QEMU's map reserves page 0, so QEMU never showed it.

**What is not known: the writer.** It was not a kernel store the write watch saw, and in 31 minutes of chaos
nothing wrote page 0 once the kernel left it. Both crashes followed an `xhci` respawn, so a controller DMA to
a null address, or firmware's legacy-USB handling, remains the likeliest; neither is shown. The `lowmem:`
watch stays in, so a later write to page 0 on any x86 machine is said with its time.

**What this left in the kernel**, all kept:

- `page_tables::FIRST_ALLOCATABLE_PHYS` (x86 1 MiB, the rest 0) and the allocator's refusal below it.
- `boot::check_low_memory`, the page-0 watch, and `lowmem-write-test`.
- The core table's debug-register write watch and `core-state-write-test`; the arena list and refused-free
  check (`percpu::arena_of`); the index column in the id-miss table; `say_kill_returned`.
- Three ring-3 holes the commit reviews found on the way, each with an A14 case: a ring-3 `#DB` kills the task
  (`adv-fault-db`), SYSCALL clears TF (`adv-fault-tf`), and every entry clears DF
  (`x86::log_with_direction_flag`).
