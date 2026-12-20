# MISCIS-Lean, Phase 1: discovery report

**Status: for review. No Lean has been written.** This report says what the kernel is, what it promises, what
a mathematical model of it would have to say, and what was found on the way. Phase 2 starts only when the
operator has read it and decided the open questions in section 16.

**Source revision.** GodspeedOS `feat/v1-groundwork` at `d30c6dc71c0e17f1bb402e8183de9e25c834bdfe` (2026-12-06).
Every `file:line` below is at that commit; paths are relative to `kernel/src/` unless they start with a top-level
folder.

**How this was done.** The constitution (`CLAUDE.md`), `COMMANDMENTS.md`, the invariant registry
(`verification/invariants/registry.md`), `backlog/90` and `audits/2026-10-16-kernel-verification.md` were read in
full or in the relevant parts. The kernel source was read in five parts (capabilities; memory and DMA; IPC and SMP;
scheduling, lifecycle, supervisor and interrupts; the syscall surface and the existing assurance). The findings
that matter most were then re-read in the source by hand; those are marked **(re-read)**. A finding not so marked is
from the source reading and should be re-read before anything is built on it.

**What this report is not.** It is not a second constitution. Where it describes the kernel, it describes what the
code does at the revision above; where that differs from `CLAUDE.md`, the difference is listed in section 12 for
the operator to rule on, and nothing here decides which is right.

---

## 0. The mathematics this project uses, introduced by the problem it solves

You do not need any of this before reading the report; each idea is explained again where it is first used.

**A state machine.** The kernel is a big piece of memory (its tables) plus a set of things that change it (system
calls, interrupts, the timer, a core starting). Mathematically that is a *state* `s` and a *step relation*
`step s s'`, read "the kernel can go from `s` to `s'` in one step". Every system call, every interrupt and every
tick is one kind of step.

**An invariant.** A property `P` of a state, like "no task holds a capability to a dead endpoint at the endpoint's
current generation". `P` is an *invariant* if it holds in every state the kernel can ever reach.

**Proof by induction over steps** is how an invariant is proved, and it has exactly two parts:
1. `P` holds in the first state (boot).
2. If `P` holds in some state `s`, and the kernel takes any step to `s'`, then `P` holds in `s'`.

From those two, `P` holds in every reachable state, by the same reasoning as a loop invariant: true on entry,
preserved by each iteration, so true forever. Lean checks both parts mechanically, for **every** possible step,
including the rejected and error ones. That "every" is the difference from a test, which checks the steps it
happened to try.

**A quantifier** is "for all" (written `∀`) or "there exists" (`∃`). "For every task `t` and every slot `i`..." is
a `∀`. Most kernel properties are `∀` statements, which is why tests cannot settle them: a test samples, a `∀` covers
everything.

**Safety and liveness.** A *safety* property says something bad never happens ("a dead task never runs"). A
*liveness* property says something good eventually happens ("a woken task eventually runs"). Safety is proved by the
induction above. Liveness needs assumptions about the future (fairness: "the scheduler keeps running every ready
core"), and is much harder; the kernel's own promises are mostly safety, and this project should be too.

**An abstraction** replaces a concrete thing with a simpler mathematical one: a `u32` generation counter becomes a
number below 2^32, a spinlock-protected table becomes a value that changes in one indivisible step. Every
abstraction is a claim ("this simplification loses nothing that matters"), and each one this project makes is
listed in section 14 with what it could hide.

---

## 1. The actual MISCIS architecture

`CLAUDE.md` 4.3 defines the kernel's scope as exactly six responsibilities, in an order chosen to spell MISCIS, and
`scripts/commandments.py` (`I-responsibilities`) reads those six bullets as the authority and fails a kernel module
that serves anything else. The kernel anti-scope (4.4) and Commandment I ("It is complete. Use a service.") forbid a
seventh.

**What the code is.** About 19,000 lines of architecture-neutral kernel (`kernel/src/` outside `arch/`), plus one
directory per instruction set (`arch/x86_64` 9,000 lines, `arch/arm` 8,600, `arch/aarch64` 11,500, `arch/riscv64`
11,400; three stubs boot and print). The neutral modules and their responsibility:

| Module | Lines | Responsibility |
|---|---|---|
| `capability/` (cap, rights, table, generation, delegated) | 1,900 | Capabilities |
| `ipc/` (message, queue, routing, names) | 2,100 (+500 of host test models) | IPC, SMP routing |
| `smp/` (core, ipi, percpu, spinlock, names) | 1,000 | SMP routing |
| `task/` (mod, scheduler, state) | 6,800 | Scheduling, lifecycle (spawn, kill), memory and capability minting at spawn |
| `memory/` (allocator, frame, page) | 1,000 | Memory isolation |
| `interrupt/route.rs` | 280 | Interrupt routing |
| `syscall/dispatch.rs` | 2,900 | The entry point for all six, and for the auxiliaries |
| `loader.rs`, `elf_flags.rs` | 620 | Memory isolation (loading an image, W^X) |
| `log.rs`, `bootcon/`, `clock.rs` | 1,040 | Auxiliary (section 4) |

`task/scheduler.rs` (4,000 lines) and `task/mod.rs` (2,800) are where the six meet: spawn and kill touch every
table. A model will be organised by the six, but the proofs that matter most cross them, at spawn and death.

---

## 2. The six responsibilities, as the code implements them

Each is stated as the constitution defines it, then as the code does it.

### M - Memory isolation

**Constitution:** per-service address spaces and page tables (4.3); a protection violation kills the service
(10.3); no shared mutable memory by default (invariant 2); W^X (18.5's worked example); DMA bounded by an IOMMU
where one confines it, and trust-critical where none does (6.4).

**Code:** a bitmap frame allocator behind one lock (`memory/allocator.rs:86-120,441-498`); one page-table root per
task, with the kernel half shared (`arch/x86_64/page_tables.rs:110,131-141`); an ELF loader with checked arithmetic
and W^X (`loader.rs:207-365`, `elf_flags.rs`); a per-task byte budget (`task/scheduler.rs:891-897`); `AllocMem`
(syscall 6) mapping zeroed frames into the caller only (`syscall/dispatch.rs:2046-2090`); device windows (MMIO) and
DMA arenas granted at spawn (`task/mod.rs:2092-2376`); reclamation only after no core runs or is leaving the task
(`task/scheduler.rs:72,3550-3630`); AMD-Vi confinement on x86 only (`arch/x86_64/iommu.rs`), and a `false` stub on
every other port. **There is no authoritative record of which task owns a frame**: ownership is whatever page table
maps it (`memory/frame.rs:5-7`). That matters for the model (section 14).

### I - IPC

**Constitution:** synchronous message passing, bounded queues of 16, 4 KiB messages, copy semantics, embedded
capabilities moved with GRANT, defined failure codes, `Call` with a one-shot reply capability and `ReplyDead`,
`CallDeadline` (8.1-8.7 and amendments).

**Code:** one global routing table of 96 entries behind one lock (`ipc/routing.rs:26,313`), each with its own
16-deep queue (`ipc/queue.rs:13`); a per-task blocked-send record (`ipc/routing.rs:84-100`); a per-task call-await
record (`:334`); the name directory (`ipc/names.rs`, 128 entries); the send, receive and call system calls
(`syscall/dispatch.rs:371-1817`). An endpoint has **two** generation counters, one in the capability table and one
in the routing entry, equal only while it is alive (section 7.2).

### S - Scheduling

**Constitution:** multi-core, per-core run queues, round-robin, 10 ms preemption, static placement, no migration,
yield advisory (9.1-9.5).

**Code:** one flat table of 224 task slots shared by every core, each slot pinned to a core
(`task/scheduler.rs:32,193`); `pick_next` scans for a ready slot pinned to the current core, after a wake hint
(`:3948`). Five states (`task/state.rs:10-21`). **There are no per-core run queues** (section 12).

### C - Capabilities

**Constitution:** a capability is resource id + rights + generation; unforgeable, non-escalating, revocable,
generationed; checked on every privileged system call (7.1-7.10).

**Code:** `Capability { resource_id: u64, rights: u8, generation: u32 }` (`capability/cap.rs:11-24`); a 64-slot table
per task (`capability/table.rs:26-30`); one global resource table (generation and liveness per id, `:284`); ids
1-19 are fixed privilege resources, 100-4095 endpoints, 4096-6143 resources a service mints (files); a
`ONCE` bit that makes a capability carry one message (`capability/rights.rs:226-235`).

### I - Interrupt routing

**Constitution:** the kernel routes a device interrupt to the driver service's endpoint as an IPC message (12.2).

**Code:** a 256-entry table from vector to endpoint id (`interrupt/route.rs:26`), registered only at spawn from the
device class (`:41`); delivery masks a level-triggered line and queues a one-byte message unless the owner's queue
is half full, retrying missed ones on core 0's tick (`:122,250`); the routes of a dead task are removed and masked
(`:84`).

### S - SMP routing

**Constitution:** endpoint id to core map, cross-core wake by IPI (4.2, 8.3, 9.4).

**Code:** the routing table is global (not per core); its `core_id` field is **written and never read**
(`ipc/routing.rs:42,406,584`, **re-read**). A wake targets the task's pinned core from `TASK_CORE`, and sends an
IPI only when that core is not the current one; the IPI shortens latency, and correctness rests on the idle loop
re-checking (`task/scheduler.rs:2718-2797,651-655`). Cross-core safety rests on spinlocks (acquire/release
ordering, `smp/spinlock.rs:229-294`), a sequentially consistent handshake between a killer and a core claiming the
task (`task/scheduler.rs:3021-3029,3812-3822`), and one seqlock (`smp/names.rs:147-191`).

---

## 3. MISCIS and the wider kernel

The kernel is MISCIS plus a set of privileged operations the constitution admits by amendment. The boundary is
real but not tidy: some auxiliary operations write MISCIS state, and those are inside the model's reach whether or
not they are inside MISCIS.

**The surface.** 45 system calls (`syscall/dispatch.rs:22-116`, pinned in `COMMANDMENTS.baseline.toml` and
`scripts/syscall_gate_check.py`) and 29 kernel queries (`InspectKernel`, 17 of them ungated). Classified:

| Serves | System calls |
|---|---|
| IPC / SMP | Send 1, Recv 2, TrySend 3, TryRecv 34, RecvTimeout 35, SendWithCap 11, Call 41, CallDeadline 50 |
| Capabilities | AcquireSendCap 10, TakePendingCap 12, QueryCapRights 14, RemoveCap 15, DeriveCap 29, ResourceMint 30, ResourceInvoke 31, ResourceRevoke 32, LastRecvBadge 33 |
| Scheduling | Yield 4, Park 21, Sleep 37, Exit 57 |
| Memory | AllocMem 6 |
| Interrupts | IrqUnmask 36, FireIrq 51 (test) |
| Several (lifecycle) | Kill 8, SpawnImage 52 |
| Auxiliary | Log 5, InspectKernel 13, TaskStat 16, TaskCaps 28, the console calls 17/20/22-27/40, Reboot 18, Gpio 45, PciCfgRead 53, DevicePower 54, CpuClock 55, PowerOff 56 |

Each auxiliary call is admitted by a dated amendment (11.4 for the log and boot console, 12.3 for DevicePower,
CpuClock and PowerOff, 7.10 and 13 for introspection, and so on). None of them is a seventh responsibility by the
constitution's own argument; the model needs them only where they write MISCIS state (section 4).

---

## 4. Auxiliary privileged operations

Every privileged kernel activity outside the six, what it can change, and whether that change reaches MISCIS
state. "Writes MISCIS state: yes" means the model must include it.

| Operation | Why it exists | Writes MISCIS state? |
|---|---|---|
| **Supervisor creation** (`task/mod.rs:2571`, from `main.rs:392` and each port's entry) | the kernel's one direct spawn (11.1, 2026-06-21) | **yes, all of it**: a task slot, page tables, capability table (with authority no one else has), an endpoint, a name |
| **Supervisor respawn** (`task/mod.rs:2646`, from core 0's scheduler loop, `task/scheduler.rs:1893`) | the kernel is the one unkillable thing (6.2) | **yes**, as creation, repeatedly, unbounded |
| **Spawn internals**: privilege minting, interrupt registration, boot console handover, fixed device power-up, IOMMU confinement, PCI power and bus-master writes (`task/mod.rs:1492-2548`) | the grant made usable (12.3 amendments) | **yes**: capabilities, interrupt routes, page tables, IOMMU, device state |
| **Death path**: IOMMU release, bus-master clear, boot console reclaim, death notice to the supervisor (`task/scheduler.rs:2993-3332`) | reclamation (6.4 2026-10-03, 6.2 2026-10-11) | **yes** |
| **Core 0's tick**: timed wakes, the power-off deadline, missed-interrupt retry, IOMMU event log, UART input, liveness watchdog (`task/scheduler.rs:613-680,2090-2115`) | 12.3 2026-10-14/15, D18, 11.4 | **yes**: wakes tasks (scheduler state); the deadline halts or resets every core |
| **Boot**: memory map, kernel page tables, W^X, kernel stack guards, IDT/GIC, PCI scan, ACPI/IVRS, IOMMU setup, starting other cores | 11.1, and per port | **yes**: establishes the initial state |
| **Panic path** (`main.rs:454`): boot console reclaim, log, halt every core | 19, 11.4 | ends the system (no further steps) |
| **Log ring and boot record** (`log.rs`) | 11.4 | no |
| **Boot console blit** (`bootcon/`) | 11.4, 2026-08-17 | the framebuffer mapping (memory) at handover and reclaim |
| **Console input ring and foreground** (syscalls 17, 20, 24-27, 40) | B.3 note, 6.4 SEC-2 | **yes**: wakes the waiting reader (scheduler state) |
| **InspectKernel query 13** (ungated) | 11.4 | **yes**: on arm and the Pi 4 it releases a lapsed foreground claim and wakes a task (recorded A8-19) |
| **InspectKernel query 19** (ungated) | hardware RNG | device writes on the Pi 4 (recorded F-q19); no MISCIS table |
| **Reboot, PowerOff, CpuClock, DevicePower, Gpio, PciCfgRead** | 12.3 amendments, 2026-12-04 | the machine's power and clock, a pin, PCI configuration (shared with the spawn and kill paths); PowerOff's deadline halts every core |

The supervisor's operations, the spawn and death internals, core 0's tick and boot are the four the model must
contain. The rest can be modelled as steps that leave every MISCIS table unchanged, **and that claim must itself
be checked** (section 11, obligation AUX-1), not assumed.

---

## 5. Supervisor creation and recovery

**Creation.** The kernel spawns the supervisor directly on core 0 from an image built into the kernel
(`SUPERVISOR_ELF`, `task/mod.rs:385-387,2571`), bypassing placement. Its authority comes from a table keyed by
**name** (`service_privileges`, `task/mod.rs:1146-1215`): SPAWN, IMAGE_SPAWN, INTROSPECT, SERVICE_CONTROL and
ACQUIRE_ANY, plus GRANT-only capabilities for the 12 privileges it may delegate and for console reading
(`:1109-1122,1838-1848`). It is the only task that holds IMAGE_SPAWN, and the only one whose authority is not
derived from a spawner. A failure to create it panics the kernel (11.3).

**Recovery.** The kill path notices the supervisor by name and flags a respawn (`task/scheduler.rs:3381`); core 0's
scheduler loop runs it (`task/mod.rs:2646`); a failure re-arms the flag and it is tried again, forever (6.2 says the
unbounded respawn is deliberate). The new supervisor has a new endpoint id at a fresh generation, the same
authority, and must rebuild its view by adopting running services through the name directory (6.2).

**What survives.** Every other task, its capabilities and its name entries. Death notices queued to the old
supervisor's endpoint are lost with it; notices sent while no supervisor endpoint exists are dropped and logged,
and the new supervisor's reconcile sweep is the recovery (`task/scheduler.rs:3332`, `services/supervisor` reconcile).

**Safety versus recovery.** What the kernel can be shown to guarantee: at most one live task is named `supervisor`;
its old endpoint is dead and its name cleared before a new one exists; the new one's authority equals the old one's
(no more); no other task's state is touched. What it does **not** guarantee, and the model must not claim:
that the respawn succeeds (it needs memory and core 0's loop to keep running), that the supervisor's
reconciliation is correct (userspace), or that the system is available afterwards.

---

## 6. The trusted computing base

Two different things, kept apart:

**The system's TCB** (what must be correct for GodspeedOS's guarantees to hold), per `CLAUDE.md` 6:
- the kernel: MISCIS, the auxiliaries of section 4, and the `arch/` directory for the machine;
- the supervisor: trusted, restartable; it supplies every image and every spawn request, so a compromised
  supervisor can run anything (14.1, step C, recorded);
- on a machine with no IOMMU, or for a device left unconfined, every DMA-capable driver (6.4): today every driver on
  the Pis and the VisionFive, and on x86 every device but `xhci`, `audio-driver` and (asked for, card owed)
  `nic-driver`;
- every holder of CONSOLE_PUSH (the USB hosts), inside the shell's trust perimeter (6.4 SEC-2);
- the bootloader (Limine on x86; firmware on the others), the CPU, MMU, IOMMU, interrupt controllers;
- the compiler (rustc nightly, pinned) and the linker.

**The verification's TCB** (what must be correct for a Lean proof to mean what it says):
- Lean's kernel (the small proof checker) and the axioms the proofs use (section 13);
- the correspondence between the Lean model and the Rust code, which no tool checks: today that is source review
  and traceability, not proof (section 13);
- for Kani and Creusot (existing): CBMC, Why3 and the solvers, and the `#[path]` inclusion that makes the host build
  the same code as the kernel build.

How each part is evidenced today, for the record the brief asks for:

| Component | Formally modelled | Formally verified | Source-reviewed | Tested | Assumed |
|---|---|---|---|---|---|
| Rights algebra, generation bump, queue ranges | Kani, Creusot | bounded (Kani), against contracts (Creusot) | yes | host + QEMU | |
| Capability table `get` | Kani (3 concrete ids) | bounded | yes | QEMU | |
| IPC routing, blocked senders, names | host test models | no | yes | host-ipc t0-t10, QEMU | |
| Scheduler, kill/claim handshake | no | no | yes (audit) | QEMU, cards | sequential consistency |
| Page tables, loader | no | no | yes | QEMU P4, P7 | MMU |
| IOMMU | no | no | yes | Test 12 (x86 QEMU, T630) | AMD-Vi |
| Interrupts | no | no | yes | IR1A/B, D18 | controller semantics |
| Supervisor | no | no | partly | identity 15, chaos | |
| Compiler, bootloader, hardware | no | no | no | indirectly | yes |

---

## 7. Kernel state and its transitions

### 7.1 The state

What a model's state record must hold, with the concrete bound:

| Part | Concrete | Bound | Authoritative or derived |
|---|---|---|---|
| Task slots | `TASK_VALID`, `TASK_STATE`, `TASK_CORE`, contexts | 224 | authoritative |
| Per-task capability tables | `[Option<Capability>; 64]` per slot | 64 × 224 | authoritative (who holds what) |
| Global resource table | generation + liveness per id | 8192 direct + 32 overflow (full overflow panics) | authoritative (is it alive, which generation) |
| Routing table | id, generation, liveness, queue, blocked receiver, waiting count | 96 entries | authoritative except `waiting` (derived, corrected) and `core_id` (dead) |
| Blocked-send records | `{ep, seq, msg}` per task | 224 | authoritative |
| Call-await records | target endpoint id per task | 224 | derived (a mirror of blocked state) |
| Name directory | name to endpoint id | 128 | authoritative |
| Endpoint id allocator | counter + free list | ids < 4096, free list 128 | authoritative |
| Pending received capabilities | per task | 4 | authoritative |
| Interrupt routes | vector to endpoint id | 256 | authoritative |
| Frame allocator | free bitmap, kernel page-table bitmap, DMA reserves | RAM size, 6 reserves | authoritative for free/used, **no owner record** |
| Page tables | per task root | RAM | authoritative for what a task can reach |
| Memory budget | bytes allocated, limit, next VA | per task | authoritative |
| Delegated band | owner and generation per id | 2048 ids | authoritative |
| Per-core | current task, leaving task, pending slot/root/stack, wake hint | per core | authoritative for reclamation |
| Generation counter | `NEXT_GENERATION: u32` | 2^32 | authoritative |
| Supervisor respawn flags | pending, in progress | core 0 | authoritative |
| Power deadline | one word | one | authoritative |

### 7.2 Two generations for one endpoint

An endpoint's generation lives in two places: the capability table checks the one in the global resource table,
and a send checks the one in the routing entry (`ipc/routing.rs:1051`). Spawn seeds both from one value
(`task/mod.rs:1665-1676`); death bumps the routing one by 1 (`ipc/routing.rs:1002`) and gives the resource record a
fresh value from the counter (`capability/table.rs:278,331`). They agree only while the endpoint is alive. The code
argues this is safe because each check is the authoritative one for its own question. A model must hold both and
prove they never disagree in a way that authorises a send, or the property "a stale capability cannot send" is
being assumed rather than proved.

### 7.3 Transitions

Every transition a model must have, grouped. "Rejected" paths are listed because the brief requires them and
because that is where defects have been found.

- **Boot**: build the initial state, start the other cores, create the supervisor.
- **Each system call**, success and every rejection (45 calls; the rejections are the error codes in
  `syscall/dispatch.rs:2880-2900`).
- **Spawn** (`SpawnImage` and the supervisor's direct spawn): about 20 refusals (`syscall/dispatch.rs:961-1281`), a
  reserve, minting, mapping, a commit, and `cleanup_partial_spawn` on any failure after the reserve
  (`task/mod.rs:1428`).
- **Death** (kill, exit, fault): eleven ordered steps (`task/scheduler.rs:2993-3630`), including an abandoned kill
  when another core does not leave the task within a budget.
- **Interrupt delivery** and **the timer tick**, per core.
- **The cross-core wake** and **the claim** (a core taking a ready task).
- **Supervisor respawn.**
- **Reclamation deferred to a core** (self-kill: the root and stack freed later by that core).

---

## 8. Security and isolation boundaries

- **Task / task:** separate page tables; capabilities are per task; IPC copies.
- **Task / kernel:** the user/supervisor bit (x86 U/S, AArch64 AP[1] and UXN/PXN, RISC-V U, ARM32 PL0), and the
  kernel's validation of user pointers (range-checked with checked arithmetic on every port; on AArch64, RISC-V and
  ARM32 also checked against the page tables' user permission).
- **Device / memory:** the IOMMU where it confines (AMD-Vi, x86 only); nothing elsewhere.
- **Supervisor / everyone:** the supervisor's authority is a superset of what it delegates; the kernel refuses a
  spawn that asks for a privilege the caller lacks (`task/mod.rs:1070-1094`), so a service can never gain more than
  the supervisor has.
- **Old life / new life of a slot or id:** generations, the claim handshake, and resets at reserve.

---

## 9. Hardware and environmental assumptions

A proof about a model holds only where these hold. Each is how the engineering side checks or fails to check it.

| Assumption | Used for | Where it is checked or relied on |
|---|---|---|
| The MMU enforces the page tables written, including the user bit and NX | M | per-port page-table code; Test 7, P7 |
| A page-table switch invalidates the switching core's TLB; no PCID/ASID in use | M (reclamation) | 10.5 amendment; a port that adopts PCID/ASID breaks this |
| The IOMMU enforces its tables and invalidations complete | M (DMA) | Test 12 live fault (x86 QEMU, T630); the drain timeout case is unchecked (section 12) |
| Interrupt controllers mask and deliver as documented | I (interrupts) | IR1A/B; D18 |
| Spinlock acquire/release give acquire/release ordering; atomics are what the code says | SMP | `smp/spinlock.rs`; **weak memory is checked on no port** (registry) |
| Sequential consistency for the kill/claim handshake (SeqCst on x86; on ARM and RISC-V the SeqCst operations must compile to the right barriers) | S, SMP | argued, not checked (SCH-001) |
| The CPU executes correctly; memory does not flip bits | everything | assumed |
| The bootloader hands over a correct memory map and starts cores correctly | boot | assumed |
| rustc compiles the code to what its source says | everything | assumed; nightly is pinned |
| Interrupts are disabled where the code assumes (kill under the slot lock, section 12) | S | argued |

The proofs will state each such assumption as an explicit hypothesis or a documented modelling choice, never as a
fact.

---

## 10. Constitutional invariants that apply

From `CLAUDE.md` section 3 and the sections it governs, those a model of the kernel can address:

| Invariant | Applies to the kernel model? |
|---|---|
| 1. No ambient authority | yes: every privileged step needs a capability or a recorded rule |
| 2. No shared mutable memory by default | yes, with the device-window and handover exceptions (section 12) |
| 3. All authority is explicit | yes: the same as 1, plus provenance of every capability |
| 4. Kernel remains tiny | not a mathematical property; the gates (`commandments.py`) are its evidence |
| 5. Unsafe isolated and audited | not mathematical; `unsafe_check.py` |
| 6. Services restartable | partly: the kernel side (a death leaves state a respawn can use); whether a service restarts is the supervisor's |
| 7. Contracts enforced, not interpreted | not in the kernel: contracts are read by the supervisor (13.6) |
| 8. State explicit and owned | partly: the kernel's tables are owned; frame ownership is implicit (section 2, M) |
| 9. No unowned global mutable state | review, not mathematics (`VI-static-mut`) |
| 10. Understandable | not mathematical |
| 11. Identity stable, location not | yes: names and generations across restart |
| 12. Failures loud | partly: every rejection returns a defined code (provable); "logged" is not |

Plus the derived ones the sections state: generation validation (7.5), non-escalation (7.3), queue bounds (8.5),
endpoint death semantics (8.6), the reply-cap rule (8.2), static placement (9.1-9.2), memory limits (10.3), no stale
translation after death (10.5), the supervisor's unbounded respawn (6.2), DMA confinement where confined (6.4).

---

## 11. Proposed proof obligations

Each has an identifier, the plain-English statement, why it matters, what it assumes, what could break it, and how
it relates to the code. They build on the nine rows of `verification/invariants/registry.md` (named in brackets)
rather than replace them; a Lean result would become a new line in that row's table.

The first milestone is marked **M1**.

### Capabilities (first)

**CAP-L1 Provenance (M1).** Every capability any task holds was created by one of an enumerated list of mint sites,
each with its stated condition, or copied, moved or narrowed from one it already held. [CAP-001]
- *Why:* this is "no ambient authority" stated as mathematics: authority has a recorded origin.
- *Assumes:* the list of mint sites is complete (it is derived from the code: spawn minting by rule, the supervisor's
  catalogue, `AcquireSendCap`, `ResourceMint`, `SpawnImage`'s returned capability, transfer and `DeriveCap`).
- *Could break it:* a mint site the list misses; a privilege minted from a flag without the caller holding it (D22
  was exactly that, fixed).
- *Code:* `capability/table.rs:315,326`; `task/mod.rs:1590-2040,1838-1848`; `syscall/dispatch.rs:1399-1480,1496,1528,1852-1905`.

**CAP-L2 Rights never widen (M1).** A copy, move or install has a subset of the source's rights, plus at most the
ONCE limit. [CAP-001]
- *Why:* non-escalation (7.3).
- *Assumes:* nothing beyond the code. Already proved for the rights functions by Kani and Creusot; Lean would prove it
  for every operation that moves a capability.
- *Could break it:* an install path that sets bits (none found).

**CAP-L3 A stale capability authorises nothing (M1).** If a capability's generation differs from its resource's
current generation, or the resource is not Alive, every use of it is refused. [CAP-002]
- *Why:* revocation and restart (7.5) rest on this.
- *Assumes:* generations do not wrap (`Generation::bump` panics at the top, `capability/generation.rs:35`; the
  counter's wrap is an explicit bound on the number of spawns and deaths in one boot, about 4 billion).
- *Could break it:* the two endpoint generations disagreeing (section 7.2); the HOLD-style gates, which skip the
  generation check (they are sound only because privilege resources never change generation, CAP-L5).

**CAP-L4 Id reuse restores nothing.** A reused endpoint or delegated id starts at a generation above every earlier
one, so no capability from an earlier life validates. [CAP-002, SCH-002]
- *Code:* `capability/table.rs:278` (D25), `ipc/mod.rs:43-107`, `capability/delegated.rs:153-166`.

**CAP-L5 Privilege resources are fixed.** Ids 1-19 are present, Alive and at generation 0 forever.
- *Why:* this is what makes `holds_resource` (which skips the generation check) sound. It is also why a privilege
  cannot be revoked except by killing its holder, which the constitution does not say (section 12).
- *Code:* `capability/table.rs:154,238`.

**CAP-L6 SEND names an endpoint.** Any capability with SEND has an endpoint id, so a send handler that reads the id
as an endpoint is right. *Code:* the send handlers do not check this (`syscall/dispatch.rs`), they rely on it.

**CAP-L7 Spawn does not escalate.** A child's privileges are a subset of what its spawner holds with GRANT; only the
supervisor holds IMAGE_SPAWN. *Code:* `task/mod.rs:1070-1094`. *Limit:* send peers named at spawn are not checked
against anything the caller holds (section 12), so the statement must say "privileges", not "authority".

**CAP-L8 ONCE.** After an accepted send, a ONCE capability's rights are only ONCE; nothing copies a ONCE capability.
*Could break it:* the QueueFull-then-death case (section 12).

**CAP-L9 Conservation under transfer.** A moved capability is in exactly one place at any time: the sender's table,
a queued message, the receiver's pending list or table, or dropped with a log line. Never two.

### Memory isolation

**MEM-L1 Frame disjointness.** Two different live tasks never map the same RAM frame, except frames recorded as
device-shared. [MEM-001]
- *Why:* invariant 2, "no shared mutable memory".
- *Assumes:* the MMU reaches exactly what the tables say.
- *Could break it:* the allocator handing out a mapped frame (a double free that lands on a live frame is silently
  absorbed, `memory/allocator.rs:378-391`); a driver handover, where two instances share a device's window (section 12).
- *Limit:* the kernel keeps no owner record, so the model must **add** one as ghost state (state that exists only in
  the proof) and prove it consistent with the page tables. That is a modelling choice, stated.

**MEM-L2 No free while reachable.** A frame returns to the allocator only when no live root reaches it and no core
can still hold a translation to it. [MEM-001, 10.5]
- *Assumes:* TLB invalidation on a root switch; no PCID/ASID.

**MEM-L3 Zero on handout.** Every RAM frame newly mapped into a task is zeroed first.
- *Status:* **false for DMA arenas** at this revision (section 12). The obligation is stated as the constitution
  intends and would fail; that is the point of stating it.

**MEM-L4 User/kernel separation.** No kernel frame is mapped with user permission, and every kernel access made for
a user pointer stays inside `[p, p+n)` below the user limit, checked without overflow.

**MEM-L5 W^X.** No user mapping is both writable and executable. *Code:* `elf_flags.rs`, `loader.rs:276-287`.

**MEM-L6 Budget.** A task's allocated bytes never exceed its limit through `AllocMem`. *Limit:* the spawn footprint
and DMA, MMIO and page-table frames are not counted (section 12); the honest statement is narrower than 10.2.

**MEM-L7 DMA confined where confined.** For a device the kernel confined, every DMA is inside the arena.
*Assumes:* AMD-Vi semantics. Everywhere else the model must say the opposite: an unconfined DMA driver can write any
RAM, so it is in the TCB.

### IPC

**IPC-L1 Queue integrity.** Length at most 16, head in range, and the occupied slots are exactly those the length
says. [IPC-001; Creusot proves the first two, not the third]

**IPC-L2 Send outcomes are exact.** A send returns exactly one defined result; Ok means the message is in the queue
or handed to the receiver. [IPC-001]

**IPC-L3 Blocked records are consistent.** Every blocked-send record names a task blocked sending to that endpoint
in its current life; blocked senders are served oldest first. [IPC-002]

**IPC-L4 A dead endpoint is empty.** After a death completes: its queue is empty, no receiver is registered, and no
blocked-send or call-await record names it. [IPC-002]

**IPC-L5 Reply integrity.** A Call returns only a reply stamped by its target's current life, or ReplyDead only when
that life has ended. [IPC-001, SCH-002]

**IPC-L6 No shared memory by IPC.** A message is a copy; nothing a send does maps memory.

IPC *liveness* (a blocked sender eventually wakes, a Call eventually returns) is **not proposed** as a first
obligation: section 12 lists cases where it does not hold, and it needs a fairness model.

### Scheduling

**SCH-L1 Dead is final within a life.** No step moves a Dead task to Ready except a fresh reserve and commit.
[SCH-001]

**SCH-L2 Only the pinned core runs a task.** A running task runs on exactly one core, its pinned one; the pinned
core never changes while the slot is valid (no migration).

**SCH-L3 A reused slot inherits nothing.** A newly reserved slot has no wake record, deadline, badge, pending
capability or reply correlation from its previous life. [SCH-002]

**SCH-L4 Scheduling grants nothing.** No scheduler step changes any capability table.

### Interrupt routing

**INT-L1 One owner per vector.** A vector routes to at most one endpoint, and that endpoint belongs to a live or
dying task. [INT-001]

**INT-L2 Death clears routes.** After a death, no vector routes to the dead task's endpoints and its lines are
masked. [INT-001]

**INT-L3 No route survives an id's reuse.** A reused endpoint id cannot receive another task's interrupts.
*Could break it:* routes and `IrqUnmask` are keyed on the bare endpoint id (section 12).

### SMP routing

**SMP-L1 Cross-core sends obey the same rules.** A send to a task on another core passes exactly the checks a
same-core send does and changes state the same way. (The code makes this easy: the tables are global; the core only
decides who wakes.)

**SMP-L2 Kill and claim.** A slot's memory is freed only after no core holds it as current or leaving. [MEM-001,
SCH-001] *Assumes:* sequential consistency for the handshake; this is the one obligation where the assumption is
load-bearing and should be stated as a hypothesis.

### Lifecycle and supervisor

**LIF-L1 Failed spawn leaves no trace.** A refused or failed spawn leaves every table as it was.

**LIF-L2 Death reclaims everything.** After a completed death, no table names the task: no capability to its
endpoints validates, no route, no name, no blocked record, no frames.

**LIF-L3 Spawn decoding is total.** No input to `SpawnImage` can panic the kernel. *Status:* **false** at this
revision (section 12, the name-length panic).

**SUP-L1 One supervisor, same authority.** At most one live task named `supervisor`; after a respawn, its authority
equals the catalogue's, no more; nothing else changes.

### Auxiliary

**AUX-1 Auxiliaries leave MISCIS alone, or are modelled.** Each auxiliary system call either changes no MISCIS
table (stated and proved per call) or is modelled with the change it makes (query 13's wake, the console waiter, the
power deadline).

### Bounded behaviour (BND)

**BND-L1** For every table in section 7.1: the bound holds in every reachable state, and reaching it produces a
defined refusal, never a panic. *Status:* several are panics today by design or by accident (the overflow region of
the global table, endpoint ids reaching 4096, generation overflow, the name buffer); each is listed in section 12.

---

## 12. Discrepancies found

Grouped by who must decide. **Nothing here has been changed.** Each is either a code defect, a place where the
constitution and the code disagree, or a constitutional statement mathematics cannot accept as written.

### Code defects (the code contradicts its own stated intent)

1. **A kernel panic reachable from a spawn request (re-read).** `SpawnImage` accepts a name of 1..=128 bytes
   (`syscall/dispatch.rs:1105`, `task/mod.rs:231`) and copies it into a 64-byte buffer (`:1110-1111`). A name of
   65 to 128 bytes panics the kernel. Only the supervisor can call it, but installed packages run under
   `publisher/name`, which may be up to 128 bytes, so an install with a long name could reach it. 14.1 says the
   name is 1..=64. Found independently by two readings.
2. **DMA arenas are never zeroed (re-read).** `alloc_dma_arena` does not zero (`memory/allocator.rs:263,305`), and
   a respawned driver reuses the same arena (`task/mod.rs:2296`). A driver package that takes a device over can read
   what the previous driver, or the previous use of that RAM, left there. Against invariant 2's intent and the
   loader's own zeroing discipline.
3. **A Call installs a reply's capabilities before refusing it for size (re-read).** `syscall/dispatch.rs:1771-1782`.
   The same defect was fixed for the receive paths (D27); this path was missed. The capabilities are installed, then
   the caller gets MessageTooLarge and the reply is gone.
4. **SoC devices are not stopped when their driver dies.** The bus-master clear and IOMMU release return at once for
   a device with no PCI address, which is every device on the Pis and the VisionFive (`task/mod.rs:678-732`).
5. **Frames leak when a mapping fails during spawn** (`loader.rs:313,347,351`; `task/mod.rs:1560-1572,2402-2500`).
   Reachable only by a supervisor-supplied image that overlaps a fixed address.
6. **A copy-out failure after a receive loses the message** with its capabilities already installed, and returns -1,
   which is not a defined error code (`syscall/dispatch.rs:498,546,599,1785`).
7. **`register` drops stale blocked-sender records without waking them** (`ipc/routing.rs:286-297,412`). Stated as
   cannot-happen in a comment; if it can, a sender stays blocked forever.

**Status, 2026-12-06** (added after this report; the list above is left as found). The operator approved fixing
all seven. On the GodspeedOS branch `fix/discovery-defects`, one commit each, QEMU-verified (x86 suites; Pi 2, Pi 4
and RISC-V virt boots), no hardware yet; backlog/90 D30-D36:
- 1, 2, 3, 5 and 7 are fixed as described.
- 6 is fixed in part: the receiver is left unchanged and the drop is said, but the result is still -1, the code
  every syscall returns for a bad user pointer.
- 4 is recorded, not fixed: stopping a SoC device's DMA takes its own registers, which are its driver's (4.4).
  The death path now says so, and the arena is never freed, so the DMA reaches only memory its next driver resets.
- Phase 4 proves item 7 cannot arise in the model (`reregister_finds_no_sender`), so its fix is defence in depth.

**Status, 2026-12-07: IPC-L5, and two places the constitution says more than the kernel does.** The reply model
(`MISCIS/Reply.lean`) proves the half of IPC-L5 the code keeps: a `Call` returns only a message stamped by the
incarnation it called, and `ReplyDead` is never premature. It also shows, by reachable runs, two statements in
CLAUDE.md 8.2 that the code does not meet. Neither is a code change made here; both are for the operator.

26. **"Matched to the reply cap" is matched to the sender** (8.2, amendment 2026-08-21). `call_dequeue` takes the
   oldest message in the caller's mailbox stamped with the target's endpoint and generation
   (`MessageQueue::dequeue_matching`). The reply cap plays no part. So a reply that arrives after its
   `CallDeadline` gave up is returned to the caller's NEXT call to the same target, and an ordinary message the
   target sent the caller is returned as the answer (`late_reply_returned`, `notice_returned`). The SDK already
   knows this: `fs` tags its block requests, and `request_with_reply_abortable` drains its reply mailbox first
   (`sdk/rust/src/service_context.rs`, which calls the remaining window "a race that cannot be won"). What
   overstates is the constitution's sentence. Either the sentence is narrowed to what the code does, or the
   kernel matches the reply cap (a per-call tag the reply carries), which would close the window for every caller.
27. **A reply cap moved to a worker carries a reply the caller never takes** (8.2, amendment 2026-11-01, "It may
   still be MOVED, so a server can hand a request to a worker"). The worker's reply is stamped with the WORKER's
   endpoint, so the caller's `Call` never matches it: it waits until its deadline, or, with plain `Call`, until the
   server dies, and then reports `ReplyDead` with its answer sitting in its mailbox (`worker_reply_never_returned`).
   No in-tree service moves a reply cap, so nothing is broken today; the amendment describes a pattern that does
   not work. The same fix as item 26 closes it, or the sentence is withdrawn.

**Status, 2026-12-07: Phase 5, and item 21 read rather than ruled.** The memory model (`MISCIS/Memory.lean`) needs
the list of permitted sharing that item 21 says the constitution does not give. It uses this reading, pending the
operator's ruling: RAM is never shared between two tasks; a device window may be (the device's holders, a
handover's two instances); a DMA arena may be shared only by two instances of one device class during a handover;
the framebuffer is a device window; the context page is the task's own RAM. Under that reading MEM-L1 is proved
(`mem_disjoint`). MEM-L3 holds with the D31 fix and is shown false without it (`old_grant_leaks`). ARMv7's pointer
check accepts an empty range at any address up to the limit, null included, where the other ports refuse length 0;
it reads nothing, so it is recorded, not a defect.

**Status, 2026-12-07: Phase 6 found a slot-reuse race (item 28, new).** (Items 26 to 28 continue this section's
numbering; they were first written as 8 to 10, which clashed with the items above.)

28. **A task killed mid-syscall can re-register a call-await or a blocked send after the kill path cleared them,
    and the slot's next task inherits it.** `kill_task_by_slot` marks the task Dead (`task/scheduler.rs:3028`),
    sends its core the stop IPI (3045), clears `CALL_AWAIT_EP[slot]` and the `PENDING` record (3060, 3064), and
    only much later waits for the core to let go (3411-3460) and releases the slot. The victim's core runs system
    calls with interrupts masked, so it finishes what it is doing first: in `do_call`, `call_dequeue` registers the
    call-await again; in a send to a full queue, `block_sender` records the blocked send again; then
    `block_and_reschedule` finds the task Dead, fails its state change, re-enables interrupts, and the IPI takes
    the core away. `reserve_task_slot` resets four per-life records but not these two, and `release_dead_slot`
    only clears the valid bit. Consequences for the slot's next task: when the endpoint the dead task awaited
    later dies, the kill path's `take_call_waiter` wakes the new task with `ReplyDead`, a wake it never asked
    for; and the dead task's blocked message stays recorded on its target, so the next receive there promotes a
    message from a dead sender into the queue and wakes the new task with 0 (or, if the new task blocks a send of
    its own first, `block_sender` replaces the record and says so, leaving the endpoint's `waiting` count one too
    high). The window is a cross-core kill landing while the victim is inside one of those two system calls, and
    the kill path running from line 3060 to the victim's endpoint deaths (3119, 3154) before the victim's core
    re-registers; narrow, SMP only, and not observed. Shown in the model (`Tests/Sched.lean`,
    `zombie_records_survive`). Two repairs, either sufficient in the model: clear the two records after the wait
    for the core instead of before, or reset them in `reserve_task_slot` with the other four. **Fixed 2026-12-07,
    the second way, on the operator's word** (`fix/discovery-defects` `b9372434`, backlog/90 D37):
    `reserve_task_slot` clears both after claiming the slot, outside the slot lock (`forget_blocked_sender` may
    print, and nothing prints under a lock the tick takes). QEMU suites green; the race is not reproduced; hardware
    card owed. The model's `fixed` flag is that change, and `reserve_inherits_nothing` holds with it.

**Status, 2026-12-07: section 7.2 settled.** The two generations of one endpoint are both in the joined model now,
and `routing_check_agrees` proves they are equal whenever a capability for the endpoint passes the check: the
routing entry's generation is the routing model's `gen`, seeded at registration from the spawn's value and bumped by
one at death, exactly as section 7.2 describes.

**Status, 2026-12-07: AUX-1 and BND-L1 reviewed.** Every system call is accounted for (`docs/auxiliary.md`); the
review found the models lacked kernel-made messages (`FireIrq`'s interrupt event, death notices), now added. Every
table's bound is accounted for (`docs/bounds.md`): the endpoint-id panic at 4096 is proved unreachable, and the
global table's overflow is unreachable from any id a task can cause. One behaviour is a candidate for the operator:
a full name directory logs and drops the name rather than refusing the spawn (`ipc/names.rs:151`), so the service
runs but cannot be found by name, and its spawner is not told.

Suspected (not yet confirmed; each needs a test or a closer read):
- a stale timed wake can wake a blocked sender with 0, so a plain send reports delivered while its message is still
  in the blocked record (`task/scheduler.rs:670-685`);
- a wake of a sender leaves `TASK_WAKE_PENDING` set, so the next `sleep` or `park` returns early;
- a Call's reply cannot enter a full queue, and only the queue is searched for it, so a Call can wait until its
  deadline or the target's death;
- `free_io_table` frees I/O page-table frames even when the IOMMU invalidation timed out;
- interrupt routes and `IrqUnmask` are keyed on a bare endpoint id, which is reused;
- the generation counter's overflow check happens after the wrap, with other cores possibly past it;
- `kill_task_by_slot` takes the slot lock without masking interrupts, while the tick takes the same lock.

**Resolved, 2026-12-07** (by reading the code at `d30c6dc7`; the list above is left as found):
- *Stale timed wake of a blocked sender* - **not reachable.** Every wait that arms a deadline clears it on every exit
  (`RecvTimeout`, `syscall/dispatch.rs:616`; `Sleep`, 682 and 697; `CallDeadline`, 1726, 1734 and 1810); a task
  killed mid-wait is Dead, which the scan skips, and reserving its slot resets the deadline.
- *A sender's wake leaves `TASK_WAKE_PENDING` set* - **real, and it matters only on the Pi 2.** `wake_by_slot` sets
  the flag on every wake, and only a receive-type block consumes it, so waking a blocked sender leaves it set. The
  next receive-type block returns at once. Receives, `RecvTimeout`, `Call` and `Sleep`'s tick path loop and
  re-check, so for them it is one extra iteration. `Park` re-parks. But `Sleep` under 10 ms on ARMv7 - the one port
  with a high-resolution timer (`arch/arm/irq.rs`, `hires_arm`) - blocks once and returns: that sleep ends at once,
  and a driver timing a device's settle delay with it gets no delay that time.

  **Corrected the same day: it is wider than a sender's wake, and on the Pi 2 it is every other short sleep.** The
  flag is consumed only when a receive-type block DECLINES to block. A task that does block and is woken normally
  resumes inside `block_and_reschedule` with the flag still set, because `wake_by_slot` set it and nothing on the way
  back clears it. The sub-tick timer wakes a sleeper through `wake_by_slot` too (`hires_fire`). So any short sleep
  that really blocked leaves the flag set, and the next one returns at once; so does the first short sleep after
  any ordinary receive that blocked. Two 500 us sleeps in a row give one of 500 us and one of none. Machine-checked
  (`MISCIS/Wake.lean`): `Tests/Wake.lean` `second_sleep_early` is that run, and with the sleep re-checking the time
  after consuming the flag, `sleep_on_time` proves no short sleep returns before its deadline. Not changed: for
  the operator.
- *A Call's reply cannot enter a full queue* - **real, under one condition.** `gs::ipc::reply` uses `try_send`, so a
  reply to a full mailbox is refused and dropped (the server is told); the caller's `call_dequeue` searches only its
  queue, so it waits until its deadline, or with plain `Call` until the server dies. It needs the caller's mailbox to
  be full of other traffic: a service that awaits replies on the endpoint its clients send to, or a dedicated reply
  mailbox filled with late replies (item 26). Machine-checked (`MISCIS/Mailbox.lean`): `Tests/Mailbox.lean`
  `reply_lost` fills the mailbox with sixteen other messages and has the reply refused, and
  `dropped_never_received` proves the caller never receives it after that. The kernel would accept a retry (a
  refused one-shot cap stays usable), but `gs::ipc::reply` removes the cap either way. Repairs are a design choice
  and for the operator: keep room for a call's reply, hold the reply outside the queue, or have `reply` retry
  while the caller still waits.
- *`free_io_table` after a timed-out invalidation* - **real.** `invalidate_device` only logs when the command buffer
  does not drain (`arch/x86_64/iommu.rs:626`), and `unconfine` frees the I/O page-table frames regardless (804), so a
  device could walk a stale cached translation into frames the allocator has handed out again.

  **Checked the same day: it is wider than a timeout.** The head register advances when the IOMMU FETCHES a
  command, not when it has carried it out; the specification's completion-wait command (opcode 0x1) is the command that
  completes only after every command before it, and signals that by a store to memory or an interrupt. Linux and
  Xen both end an invalidation with one and wait on its store. `invalidate_device` sends none, so even when the
  head catches the tail, `unconfine` may free the I/O page-table frames while the invalidation is still in flight.
  The window is short and needs a device still issuing DMA as its driver dies, so it is unlikely; it is not
  excluded. Sources: the OSDev wiki's AMD-Vi notes (the head counts fetched commands), the Xen series "AMD/IOMMU:
  redo awaiting of command completion" and the Linux driver's completion wait; the AMD specification itself
  (publication 48882) was not read. The repair - a completion wait with a store, polled, after the two
  invalidations - is a kernel change, and for the operator.
- *Interrupt routes keyed on a bare id* - **not reachable**, because of the order the kill path keeps: routes are
  released (`task/scheduler.rs:3107-3108`) before ids are freed (3149, 3263). Proved in the model as
  `freed_id_unrouted`; `Tests/Irq.lean` shows what the other order would do.
- *The generation counter checks after the wrap* - **real, unreachable in practice.** The core that draws 0 panics;
  another may draw 1, 2, ... in the instant before the halt reaches it. It takes 2^32 generations.
- *`kill_task_by_slot` takes the slot lock without masking interrupts* - **not reachable today, by the callers'
  discipline, not the lock's.** The tick does take that lock (`release_dead_slot`, from `drain_pending_kstack`), but
  every path into `kill_task_by_slot` - the `Kill` and `Exit` system calls, neither of which blocks first, and the
  user-fault handlers - runs with interrupts masked, and the kill path does not unmask them. A future caller that
  did not would deadlock its core against the tick. `reserve_task_slot` and `release_task_slot` mask around the same
  lock; `kill_task_by_slot` could do the same.

**Status, 2026-12-08: three of the items above fixed, the name directory refuses, and all of it on hardware.** On
the operator's word, each on `fix/discovery-defects`, one commit each and QEMU first (the lists above are left as
found):
- *`free_io_table` after an unconfirmed invalidation* - **fixed** (backlog/90 D38). Each submission ends with a
  completion-wait command that stores a fresh sequence number, polled with a bound in TSC cycles, as Linux and Xen
  do. A wait that is not confirmed frees nothing: the table is left allocated, loudly. On the T630 three devices
  confined, each release and re-confine confirmed, including 1,000 rounds of `chaos max-carnage`, with no IOMMU fault.
- *`kill_task_by_slot` without masking interrupts* - **fixed** (D39). The claim runs inside `without_interrupts`,
  as `reserve_task_slot` and `release_task_slot` do. It was not reachable, so the T630 card is a regression check.
- *Every other short sleep on the Pi 2 ending at once* - **fixed** (D40). The sleep loops until its own compare
  entry has fired (a new query on ARMv7's timer, on that branch only), and the tick backstop is one tick past the deadline, so neither the stale flag
  nor the tick can end it early. That is the shape `sleep_on_time` assumes, a sleep that re-checks before it
  returns; whether the model matches the code line for line was not re-checked. On the Pi 2 the shortest of the
  boot's back-to-back sleeps went from about 31 us to 148 us for 125 us and to 2,023 us for 2,000 us.
- *A full name directory drops the name* (BND-L1, `docs/bounds.md` exception 3) - **now a refusal** (D41).
  `names::register` says whether the name was recorded; a spawn whose name cannot be recorded is refused
  (`NoMemory`) and unwound like one the routing table refuses, and a re-point still succeeds when full. Host test
  `tests/host-ipc/tests/t8_names_full.rs`; a card cannot reach 128 names.

One image at `183afd7f` carried D30 to D41 to all five boards on 2026-12-08: T630, Wyse 5070, Pi 2, Pi 4 and
VisionFive 2 Lite each passed `selfcheck` (673, 673, 670, 679 and 677, none failed), a 10-round kill-storm of its
USB host, and a network check, with no kernel panic. For the items above with no hardware symptom (D37's race, D39,
D41) that is a regression check, not a reproduction. Item 4 of the first list stays recorded, not fixed, and the
reply lost to a full mailbox stays the operator's design choice.

**Status, 2026-12-08, later: items 26 and 27, and the lost reply, repaired** (`docs/reply-design.md`, the operator's
choice of both recommendations, on the GodspeedOS branch `fix/reply-tag`). A `Call` stamps its one-shot reply cap with
a number its mailbox awaits; a reply carries the number, whoever sends it, and lands in the mailbox's one reply place,
never its queue; anything else carrying a number is refused with `ReplyDead` to its sender. `MISCIS/ReplyTag.lean`
models the kernel after it, and `tcall_returns_its_reply` and `treply_lands` are the two sentences the old models
showed false. Host tests `tests/host-ipc/tests/t12_reply_finds_its_call.rs`; QEMU suites green; hardware card owed.

### The constitution and the code disagree

8. **Per-core run queues and the routing map** (4.2, 8.3, 9.1). The code has one shared task table filtered by
   core, and the routing table's core field is never read; a wake uses the task's pinned core.
9. **"Every privileged syscall checks the generation"** (7.5, 4.3). Privilege gates (`Kill`, `Reboot`, `PowerOff`,
   `InspectKernel`, `TaskStat`, `ResourceMint`, `PciCfgRead`, `DevicePower`, `CpuClock`, `Gpio`, `FireIrq`) check that
   the resource is held, not its generation. Sound because those resources never change; but it also means a
   privilege cannot be revoked short of killing its holder, which 7.3 ("Revocable") does not carve out.
10. **"`service_control` held only by supervisor"** (14.4). `chaos` and `control` hold it too (6.2 names them).
11. **"Limit = maximum permitted"** (10.2). The spawn footprint is not checked against the limit, and DMA, MMIO and
    page-table frames are not counted.
12. **"No shared memory" in the live handover amendment** (2.5, 2026-10-17). A driver handed over shares its
    device's window and arena between two live instances (`task/mod.rs:1342-1359`).
13. **The spawn name length** (14.1 says 1..=64; the code accepts 128).
14. **Boot order** (11.1 starts the other cores before the supervisor; `main.rs:392-393` does the opposite).
15. **The service registers its name** (14.1 step 7); the kernel does it at spawn (`task/mod.rs:1690`).
16. **Strict placement** (9.2, 13.2); a contracted core that is not ready is rerouted (known, `backlog/01`; fixed 2026-12-14 by `core` and `prefer_core`, `backlog/fixed/01`).
17. **"One memcpy"** (20); a message is copied four times.
18. **P7 still says "after unmap + TLB shootdown"** (22); the broadcast was removed (10.5, 2026-10-10).
19. **Counts:** Appendix C.2 says 28 queries with 16 ungated (there are 29 and 17); the baseline comment says 49
    syscalls (there are 45).

### Statements mathematics cannot accept as written (for architectural review)

20. **"A send that fails leaves the [ONCE] cap usable"** (8.2, 2026-11-01). A blocking send that queues as a
    waiting sender spends the cap at once (`syscall/dispatch.rs:400-402`, re-read); if the endpoint then dies, the
    send fails with the cap spent and nothing delivered. Whether "queued as a waiting sender" is "accepted" is not
    defined, so the property cannot be stated until it is.
21. **"No shared mutable memory by default"** (invariant 2). "By default" has no definition. A proof needs the exact
    list of permitted sharing: device windows, DMA arenas, the framebuffer, handover twins, the context page.
22. **"Every privileged syscall"** (4.3, 7.5). The constitution does not define which system calls are
    "privileged"; nine are ungated by record. The gate checker's list is the working definition, and it should
    probably be the constitution's.
23. **"Bounded" without a stated response to the bound** (26.6). Several tables panic when full (section 11, BND-L1).
    The constitution allows a loud failure; whether a kernel panic counts as one for a table a userspace caller can
    fill is not said.

### Interface and conformance discrepancies

24. **GDCS's Stage 2 probes now pin kernel refusal codes** (forged capability, kernel pointer, gated query, reboot,
    acquire). Those codes became an external contract without being listed as covered surface in
    `docs/compatibility.md`.
25. **The kernel does not force ONCE on a Call's reply capability**; that is the SDK's promise (8.2 note). A package
    using raw SDK calls is not bound by it.

---

## 13. Existing assurance, and how this project fits

| Layer | What exists | Evidence kind |
|---|---|---|
| Architectural gates | `commandments.py` (21 checks), `syscall_gate_check.py` (45 arms, 18 mutants), boundary, seam, scope, unsafe checkers; `commandments_redteam.py` on every build | static enforcement |
| Host tests | `cargo test -p kernel --lib`; `tests/host-ipc` (the real routing, queue and names files, t0-t10, each pinning a fixed defect) | tested |
| Bounded model checking | `tests/kani`: 15 harnesses (rights, cap, generation, capability table at three concrete ids) | proved within stated bounds |
| Deductive proof | `tests/creusot`: 9 production functions against contracts | proved against contracts |
| QEMU suites | identity 24, property P1-P10, fuzz F1-F8, stress S1-S10, adversarial A1-A17, chaos C1-C7, perf B1-B10, and scenarios; **x86 QEMU only** | tested |
| Hardware | five boards, cards recorded per fix | tested |
| Registry | `verification/invariants/registry.md`, nine rows, five result words, "checks weaker than their names" | the index |
| Audit | `audits/2026-10-16-kernel-verification.md`, defects D1-D26, proof gaps, not examined | review |

Gaps that bear on this project: only the Kani job runs automatically and it is not a required check; Creusot has no
CI; there is no concurrent model of IPC wake and block; weak memory is checked nowhere; the arm, aarch64 and riscv64
kernels are exercised at runtime only by the hardware cards.

**Where Lean fits.** Kani and Creusot prove properties of individual production functions. Lean would prove
properties of the **whole state machine**: that every step, composed with every other, keeps the invariants. That is
exactly what is missing (the registry's "Not established" lines are mostly whole-system statements). It does not
replace any layer: a Lean proof is about the model, and the model's correspondence to the Rust is evidenced by the
other layers and by review.

**Correspondence, honestly.** No tool will check that the Lean model is the Rust code. Three things can make the
link stronger than review alone, in order of value:
1. **Traceability**: every Lean definition names the Rust it models (`file:function`), and CI flags a change to that
   Rust (section 15).
2. **Differential testing**: Lean definitions can be executable. The host-ipc scenarios (t0-t10) can be replayed
   against the Lean model and the results compared with the real Rust's. A disagreement is a found bug in one or the
   other. This is the cheapest strong evidence available, and is recommended for Phase 4.
3. **Shared contracts**: where Creusot already proves a Rust function against a contract, the Lean model can use the
   same contract as its definition of that function, so the two proofs meet at a stated interface.

---

## 14. Abstractions, and what each could hide

| Abstraction | Why | What it could hide | Mitigation |
|---|---|---|---|
| Each system call is one atomic step | the lock discipline makes most of them so | interleavings between a capability lookup and the enqueue (a revoke in between still delivers, section 12); kill on another core mid-syscall | model the known split points as two steps; state the rest as an assumption |
| Sequential consistency | the code argues under it | reordering on AArch64 and RISC-V | state as a hypothesis on SMP-L2; do not claim weak-memory results |
| Bounded integers as Lean `Fin` / `UInt32` (not unbounded `Nat`) | wraparound matters (generations) | nothing, if done; using `Nat` would hide the wrap | use the concrete widths for generations and ids; prove the overflow refusal or state the bound |
| Tables as finite maps with their concrete sizes | the bounds are part of the behaviour | nothing, if the sizes are kept | keep 224, 64, 96, 16, 128, 256, 4096 as constants from the source |
| Page tables as a relation "task maps frame with permissions" | the per-port formats are irrelevant to isolation | a per-port encoding bug (a wrong bit) | the per-port reclaim filters differ (section 12); model the relation, and record the per-port mapping as review-only correspondence |
| A ghost owner per frame | the kernel has none | a model that "proves" disjointness the kernel does not keep | prove the ghost state consistent with the page tables at every step |
| Userspace as an adversary choosing any system call with any arguments at any time | the brief's threat model | nothing: it is the strongest model | this is the default |
| Hardware as perfect enforcers of their tables | otherwise nothing can be said | a hardware or firmware defect | section 9; never claim past it |
| One architecture-neutral model | MISCIS is neutral | per-port differences (ARM32 syscalls are not preempted; x86 has an IOMMU) | parameters for the port facts that matter (IOMMU present, preemptible syscalls) |

**On Mathlib.** Nothing proposed so far needs it. Finite maps, bounded integers and induction are in Lean's core
library. Recommended: start without it, and add it only when a proof needs something it provides.

---

## 15. Recommended plan

**Phase 2: foundations.** In `verification/miscis-lean/`: `lean-toolchain` pinned, `lakefile.toml` with no
dependencies, and nothing referenced by any GodspeedOS build. Model the state of section 7.1 with the concrete bounds,
the identifiers and generations at their concrete widths, and the initial state after boot and supervisor creation.
Prove the initial state is well-formed and that it is reachable and non-trivial (there are reachable states with a
live task holding a capability, so no theorem holds vacuously). Each definition carries its source reference and a
plain-English comment. **Lean is not installed on this machine yet**; installing it (elan, in WSL like Kani and
Creusot) is the first step and needs your approval.

**Phase 3: capabilities (M1).** Model the capability table, the global resource table and the endpoint generation in
the routing entry; the steps that mint, copy, move, narrow, spend, revoke and end a capability; spawn minting and the
supervisor's catalogue as mint sites. Prove CAP-L1, CAP-L2 and CAP-L3 by induction over every step, including every
rejection. That is the first non-trivial result: "no task can use a capability it was not given, and a stale one
authorises nothing", for every sequence of system calls an adversarial userspace can make, under the stated
assumptions. Then CAP-L4 to CAP-L9.

**Phase 4: the rest, in dependency order.** IPC (it moves capabilities, so it needs Phase 3), then lifecycle (spawn
and death, which touch everything), then scheduling, interrupts, memory, and the auxiliaries of section 4. Add the
differential tests of section 13 as each part lands.

**Phase 5: composition.** The global invariant is the conjunction of the parts; prove it is preserved by every step,
because the parts' proofs each assume the others' invariants.

**Phase 6: adversarial review** of the model itself: every theorem's hypotheses checked for satisfiability, every
step listed against the 45 system calls and the auxiliaries, `#print axioms` on every theorem.

**Phase 7: the v1 evidence report**, against the registry's five result words, with Lean added as a sixth kind of
evidence (machine-checked about the model) and never presented as more.

**CI.** A separate workflow, `verify-miscis.yml`, building the Lean project, rejecting `sorry` and `admit`, auditing
axioms against a written list, running the differential tests, and triggered by changes to `kernel/**`,
`verification/miscis-lean/**` and `CLAUDE.md`. It is not part of the GodspeedOS build.

**The register.** `docs/proof-register.md`, one row per obligation of section 11, with the brief's columns and
separate mathematical and correspondence statuses; the existing registry rows link to it.

---

## 16. Decisions needed before Phase 2

1. **The section 12 defects.** Some are kernel bugs (1 to 7). This project does not change the kernel. Do you want
   them fixed now (each its own change, on its own branch, with a test and a QEMU run), recorded in `backlog/90` for
   later, or left for the proofs to pin?
2. **The section 12 constitutional points** (8 to 23). Each needs a ruling or an amendment before the corresponding
   obligation can be stated. The ones that block Phase 3 are 9 (privilege revocation) and 20 (ONCE on a queued send).
3. **Installing Lean** (elan and the pinned toolchain) in WSL Ubuntu, beside Kani and Creusot.
4. **The first milestone**: CAP-L1 to CAP-L3 as proposed, or a different first property.
5. **Scope of the model's concurrency**: one atomic step per system call with the known split points (recommended to
   start), or a finer model from the beginning.

**Status, 2026-12-09: the six responsibilities are one model.** Capabilities and IPC were joined on 2026-12-07; on
2026-12-09 the repaired reply side, interrupt routing, scheduling and memory were added to that join, one at a time
(`MISCIS/JoinReply.lean`, `JoinIrq.lean`, `JoinSched.lean`, `JoinMem.lean`), each with the agreement that ties it to the
rest and a test that the agreement rules something out. Every theorem of every model holds of the whole joined kernel,
by projection. `docs/proof-register.md` J-6 to J-16; `docs/limitations.md` items 19 to 22 say what each join does not tie.

**Status, 2026-12-09, later: the kill-and-claim handshake is interleaved** (`MISCIS/Handshake.lean`, decision 5's
"known split points" for the one split SMP-L2 rests on). Each access of a core's switch-in and of the kill path's
store and spin is a step, and in every interleaving the killer frees a task only when the core is off it
(SMP-L3). `Tests/Handshake.lean` reverses each of four choices in the code and each frees a task under a core: the
order of `core_release_current`'s two stores, the re-read after the publish, D7's abort, and one nothing had said.
**The order of `core_still_using`'s two loads matters as much as the order of the stores.** Loading CORE_LEAVING
first lets the killer read it before the core stores it and CORE_CURRENT after the core moves it, and free the task
the core is standing on (`load_order`). The code loads CORE_CURRENT first, through Rust's left-to-right `||`, so it
is right; but its comments argue only the store order, and swapping the two operands would pass every test feature.
A comment in `core_still_using` saying so is recommended. It is a comment, not a defect, and is left for a kernel
branch rather than made while the board card for `97591052` is outstanding.
