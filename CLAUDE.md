# CLAUDE.md
## Capability-Based Microkernel OS

**Status:** v4.0 - current law. Each section states the rule as it stands today; how it got here is in
`docs/constitution-history.md`, which holds every amendment word for word.
**Scope:** the whole system - the kernel, the SDK, `gs`, the services, and the gates that enforce this document
**Audience:** Contributors, reviewers, future maintainers

---

## Table of Contents

1. [Purpose of This Document](#1-purpose-of-this-document)
2. [Project Identity](#2-project-identity)
3. [Constitution: Non-Negotiable Invariants](#3-constitution-non-negotiable-invariants)
4. [Architecture Overview](#4-architecture-overview)
5. [Repository Structure](#5-repository-structure)
6. [Trusted Computing Base](#6-trusted-computing-base)
7. [Capability System](#7-capability-system)
8. [IPC](#8-ipc)
9. [Scheduler and SMP](#9-scheduler-and-smp)
10. [Memory Model](#10-memory-model)
11. [Bootstrap Sequence](#11-bootstrap-sequence)
12. [Drivers and Interrupts](#12-drivers-and-interrupts)
13. [Service Contracts](#13-service-contracts)
14. [Service Lifecycle](#14-service-lifecycle)
15. [State and Persistence](#15-state-and-persistence)
16. [Update Model](#16-update-model)
17. [Developer Workflow](#17-developer-workflow)
18. [Unsafe Policy](#18-unsafe-policy)
19. [Debugging Model](#19-debugging-model)
20. [Performance Philosophy](#20-performance-philosophy)
21. [Contribution Rules](#21-contribution-rules)
22. [Identity Test Suite](#22-identity-test-suite)
23. [First Milestone](#23-first-milestone)
24. [Glossary](#24-glossary)
25. [Final Principles](#25-final-principles)
26. [Architectural Discipline](#26-architectural-discipline)

**Appendices (forward-looking, mostly non-normative):**

- [Appendix A: Bootloader Choice (Limine)](#appendix-a-bootloader-choice-limine)
- [Appendix B: Userspace Posture](#appendix-b-userspace-posture)
- [Appendix C: Forward-Looking Vision (Non-Normative)](#appendix-c-forward-looking-vision-non-normative)
- [Appendix D: Shell, Scripting, and Utility Ecosystem (Non-Normative, Far Future)](#appendix-d-shell-scripting-and-utility-ecosystem-non-normative-far-future)

---

## 1. Purpose of This Document

This document is the constitution of the project. It defines the enforceable laws and concrete decisions of the OS.

It is **not aspirational**. It is a commitment to specific trade-offs.

It exists to:

- Ensure the system remains small, correct, and enforceable.
- Prevent contributors from introducing hidden complexity.
- Make every architectural decision traceable to a stated rationale.
- Resolve future arguments by appeal to written law rather than memory.

When this document and the code disagree, the document wins and the code is wrong. When this document and reality disagree, the document is amended and the change is recorded.

**How to read this document.** Every section states current law, in the present tense. It does not carry the history of how a rule reached its form: each amendment is recorded, dated and verbatim, in `docs/constitution-history.md`, and a section built partly from amendments ends with one "History:" line naming the dates folded into it. You never need the history, or the git log, to know the law; you need it only to know why the law changed. An amendment is still made with a written rationale (21): its settled outcome is written into the section, and its text is added to the history file.

The appendices at the end of this document collect forward-looking design notes. Appendix A documents a v1 commitment (the bootloader choice). Appendices B, C, and D are explicitly non-normative - they record design intent and discussion, not commitments. Their content does not amend the constitution.

This constitution has a human-readable distillation: `COMMANDMENTS.md`, the **Ten Commandments of Godspeed**. Each commandment is grounded in the invariants and sections it enforces here. Where a commandment and this document disagree, this document is the law and the commandment is amended to match (it is the distillation, not the source).

---

## 2. Project Identity

### 2.1 What This Project Is

A deliberately small, fully-understood capability microkernel, built to internalize the design discipline of capability-based systems by writing one.

### 2.2 What This Project Is Not

- A novel research system.
- A POSIX-compatible OS.
- A production-grade kernel.
- A general-purpose application platform.
- A competitor to seL4, Fuchsia, Hubris, Redox, or Genode.

### 2.3 Goals, Ranked

1. **Clarity over novelty.** Every part of the system should be explainable in a paragraph.
2. **Correctness over cleverness.** A boring, verifiable design beats a clever, fragile one.
3. **Execution over theory.** Shipping a working ping/pong beats refining a perfect spec.

### 2.4 v1 Architectural Principles

- Isolation over performance.
- Explicit transitions over implicit mutation.
- Identity over location.
- Simplicity over cleverness.
- **Loud failures over silent fallbacks.**

### 2.5 v1 Permanent Decisions

| Capability         | Status                  | Rationale                                       |
|--------------------|-------------------------|-------------------------------------------------|
| SMP                | **Supported (static)**  | Cross-core parallelism; no migration            |
| Zero-copy IPC      | **Rejected, permanent** | Violates "no shared mutable memory"             |
| Live code updates  | **Rejected, permanent** | Restart-with-reacquisition is sufficient        |
| Live handover      | **Supported (opt-in)**  | Replaces a running service with a second program; no code changes inside a running one |

**Live code update** means loading new code into a running address space. It never happens: W^X holds, and the bytes that run are always the bytes the supervisor checked (14.1).

**Live handover** is what is allowed instead. A new version is a separate, isolated program started BESIDE the running one under the same name; the running one hands it its state over IPC and ends itself (`gs::handover`, `docs/developer-services-design.md` 14). Any conversion of the old state is the successor's code, written by the package.

- **Kernel part:** one spawn flag, `SPAWN_FLAG_HANDOVER`. `SpawnImage` (supervisor only, 14.1) may start a task beside the ONE task already running under its name; the name directory re-points to the new endpoint, and the old task's death leaves the name alone. A name never has more than two instances. No new syscall, no shared memory, and no capability passes between the two except the successor's endpoint, which the supervisor sends with the offer. It is spawning (4.3) with one refusal relaxed for one caller, not a seventh responsibility.
- **Opt-in:** a package declares `handover = true`; without it an upgrade stops the old version and starts the new.
- **Not promised:** capabilities do not travel (the successor holds those of its own spawn request); a request sent to the old version after it drained its queue is lost with it, and its caller's `gs::call` reports `OutcomeUnknown`, as for a death; the state is one message. Services only: a driver, app or utility package that declares `handover` is refused by the package check every start runs, and is never started (two drivers would program one device), so an app's handover (its screen moving with its state) is not built.

History: docs/constitution-history.md (2.5: 2026-10-17).

### 2.6 Reference Systems

| System  | What we borrow                                          |
|---------|---------------------------------------------------------|
| seL4    | Capability model, synchronous IPC discipline             |
| Hubris  | Declarative task contracts, supervisor-driven restart    |
| Fuchsia | Userspace drivers, capability handles in IPC messages    |
| Genode  | Composition through capability delegation                |
| Redox   | Rust microkernel patterns                                |

---

## 3. Constitution: Non-Negotiable Invariants

These are the laws that bound every design choice. Any change that violates an invariant must first amend the invariant - and amendments require a written rationale.

1. **No ambient authority.** Every privileged action requires an explicit capability. A DMA-capable driver is the one place hardware can reach past this: unconfined, it can point its device at any physical address. An IOMMU closes that by confining the device to its granted arena; where no IOMMU confines it, the driver is trust-critical (6.4).
2. **No shared mutable memory by default.** Services have isolated address spaces.
3. **All authority is explicit.** Capabilities, not identity.
4. **Kernel remains tiny.** Memory, scheduling, IPC, capabilities, interrupts, cross-core routing (4.3). Nothing else.
5. **Unsafe is isolated and audited.** Permitted only in `arch/`, `memory/`, `capability/`, `smp/`, and the SDK modules 18.1 names; anywhere else only as the frozen grandfathered floors of 18.5.
6. **Services must be restartable.** The only non-restartable component is the kernel (6).
7. **Contracts are enforced, not interpreted.**
8. **State must be explicit and owned.** No anonymous singletons.
9. **No unowned global mutable state.** Immutable globals are fine.
10. **System must remain understandable.** 30-minute whiteboard rule.
11. **Identity is stable; location is not.** Services have stable names; their core assignment may change across restarts.
12. **Failures are loud, never silent.** No silent fallbacks at the kernel boundary.

History: docs/constitution-history.md (3: 2026-06-12).

---

## 4. Architecture Overview

### 4.1 Layered View

```text
  ┌──────────────────────────────────────────────────┐
  │  Application Services  (replaceable)             │
  ├──────────────────────────────────────────────────┤
  │  System Services                                 │
  │  events  ·  block-driver  ·  fs                  │
  ├──────────────────────────────────────────────────┤
  │  Trusted Root  (trusted, restartable)            │
  │  supervisor   (restart + name authority)         │
  ├──────────────────────────────────────────────────┤
  │  Kernel  (mechanism, not policy)                 │
  │  memory · scheduler · ipc · capability           │
  │  syscall · interrupts · smp/routing              │
  ├──────────────────────────────────────────────────┤
  │  Architecture Layer  (unsafe boundary)           │
  │  arch/<isa>  - one directory per ISA, and the    │
  │  ONLY place that knows which machine this is     │
  ├──────────────────────────────────────────────────┤
  │  Hardware  (multi-core)                          │
  └──────────────────────────────────────────────────┘
```

**Ports.** There are four complete ports, each verified on real hardware: x86-64 (HP T630, Dell Wyse),
ARMv7 (Raspberry Pi 2), AArch64 (Raspberry Pi 4) and RISC-V 64 (StarFive VisionFive 2 Lite). Three more
(`riscv32`, `loongarch64`, `s390x`) are stubs that boot and print. Only the `arch/<isa>` directory built
for the machine in front of you is compiled in, so more ports do not grow the TCB (invariant 5, §18.1).

**A port is bounded to `arch/<isa>/`.** Architecture-neutral code reaches hardware only through the
`arch::imp` seam and never names an ISA. `scripts/arch_boundary_check.py` enforces the first half (neutral
layers reach hardware only through the seam) and `scripts/arch_seam_check.py` the second (every arch
answers every member of the seam, discovered from usage). **An ISA port is not complete when it boots; it
is complete when architecture-neutral code no longer knows that the ISA was added.**

**Arch-conditional code outside `arch/` is a ratchet, not a hand count.** `scripts/shared_surface_check.py`
holds it against `SHARED-SURFACE.baseline.txt`: the figure may fall freely and may rise only with a
recorded reason. It stands at **39 arch-conditional sites outside `arch/`: 2 in the neutral kernel, 37
above it**. The neutral kernel's two are `target_pointer_width` on one constant in `task/scheduler.rs`
(a 32-bit address space cannot hold a 4 GiB virtual address, so the width is the real question, not an
ISA standing in for one). Above the kernel, where the ISA still answers a board question it is asked once
per fact, mostly in a build script (`services/supervisor/build.rs` and its siblings), not at each use; the
SDK's syscall seam and its test-only `adversarial` module, which §18.1 designates, are where the ISA is
genuinely the question. Known debt: `hw-enumerator` packs a host-bridge config selector that belongs in
`arch/` (`backlog/25`). The baseline lists every remaining site, and `docs/porting.md` has the per-file
tree. A device is named by its CLASS (the SDK's `hwclass`: `NIC`,
`XHCI`, `EHCI`, `DWC2`, `FRAMEBUFFER`, PCI class codes) and the kernel resolves it, so a new board needs no
new ISA test above the kernel.

History: docs/constitution-history.md (4.1: 2026-09-12, 2026-09-13, 2026-12-17).

### 4.2 SMP View (Per-Core)

```text
  Kernel (shared, concurrent)
  ┌────────────────────────────────────────────────┐
  │  Routing Table: EndpointId → CoreId            │
  │  Capability Table                              │
  └─────────────┬──────────────┬───────────────┬───┘
            IPI │          IPI │           IPI │
  ┌─────────────▼──┐  ┌────────▼───┐  ┌────────▼───┐
  │    Core 0      │  │   Core 1   │  │   Core 2   │
  │   Run Queue    │  │  Run Queue │  │  Run Queue │
  │   Services     │  │  Services  │  │  Services  │
  └────────────────┘  └────────────┘  └────────────┘
    ▲ syscall             ▲ syscall       ▲ syscall
```

### 4.3 Kernel Scope (Strict) - **MISCIS**

The six, and the mnemonic for them - **MISCIS**, said like "misses": **M**emory isolation, **I**PC,
**S**cheduling, **C**apabilities, **I**nterrupts, **S**MP routing.

- Memory isolation (per-service address spaces, page tables)
- IPC (synchronous message passing, bounded queues, cross-core routing)
- Scheduling (per-core run queues, round-robin with timer preemption)
- Capability enforcement (validation on every privileged syscall, generation check)
- Interrupt routing (delivery to userspace driver services)
- SMP routing (EndpointId → CoreId map, IPI wakeup)

> **Leave these six bullets as plain text, in this order.** `scripts/commandments.py`
> (`I-responsibilities`) and `scripts/facts_check.py` read this list as the source of the six: each line
> up to the `(` is a responsibility's name, so formatting inside a name breaks both gates. The order spells
> the mnemonic and carries no other meaning.

"Do not expand MISCIS" is the short form of §4.4: a seventh responsibility is a change to what this kernel
IS, not a feature, and `I-responsibilities` fails on any kernel module that serves something outside the
six.

### 4.4 Kernel Anti-Scope

The kernel does **not** contain filesystem logic, network stack, drivers (beyond minimal arch boot), logging infrastructure, application logic, developer tooling, work-stealing scheduler, service migration, or load balancing.

**Delegated resource capabilities add no file logic.** The kernel mints, routes and revokes capabilities
for resources whose meaning a service defines (§7.10), tracking only an opaque `ResourceId` and its owning
endpoint; `fs` alone maps `ResourceId → file`. A file is a capability, and the kernel never learns what a
file is.

**Mechanisms beside MISCIS, none of them a seventh responsibility.** Each is a bounded mechanism on a
channel the kernel already owns, or a read of a fact it already holds, and is recorded in the section that
owns it:

| Mechanism | What it is | Owning section |
|-----------|------------|----------------|
| `CallDeadline` (50) | `Call` with a bound | §8.2 |
| `ONCE` (a `DeriveCap` flag) | a reply cap that carries one message | §8.2 |
| `CallAttached` (60), `Attachment` (61) | `CallDeadline` with up to 64 KiB copied beside each message | §8.5 |
| `SpawnImage` (52), `IMAGE_SPAWN` | start an image the supervisor supplies | §14.1 |
| `DevicePower` (54) | cut or restore power to the caller's granted device | §12.3 |
| `CpuClock` (55) | set the processor's clock to the platform's own minimum or maximum | §12.3 |
| `PowerOff` (56) | power off or reboot, now or at the one pending deadline | §12.3 |
| `Exit` (57) | a task ends itself with a status | §14.5 |
| `ResourceHeld` (58) | tell a resource's owner whether any capability to it still exists | §7.10 |
| `DevicePort` (59) | use the caller's granted device where it answers at I/O ports, but for a command that reaches past it | §12.3 |
| `InspectKernel` queries 27-33 | the boot record, the pending deadline, `soc_nic`, `soc`, the k-th ready core, the PCI device the serial console is on, the files the machine was started from | §11.4, §12.3, §18.5, §9.2 |
| The name directory (`ipc::names`) | the recovery anchor for names | §6.1, §6.2 |

**Why these stay in the kernel.** Each was checked against one test: can a service do it without being
given more than the kernel now does?

1. **The name directory** stays: the supervisor is restartable, and a directory it held would die with it,
   leaving no client (its successor included) able to find anything. The recovery anchor must be the one
   thing that cannot die (§6.2).
2. **The boot record** stays: its bytes exist before any service does and are already in the §11.4 ring.
3. **Turning the machine off** stays: on RISC-V it is a firmware call legal only at the kernel's privilege
   level; on the Pi 4 it is the power-management block that also holds the SD and USB power domains, so a
   service given it would be given those.
4. **`DevicePower` and `CpuClock`** stay. On the Pi 4 both go through the firmware mailbox, whose owner
   can ask the firmware to allocate and lock memory and to run code at any bus address ("Execute Code",
   tag `0x00030010`) on a processor that reaches all of RAM, with no IOMMU on that board. The syscalls
   exist to NARROW that channel: one moves one pin for the caller's granted device, the other picks only
   the firmware's minimum or maximum clock. The VisionFive's radio pin is the same shape: it lives in the
   shared GPIO block, so a service would need every pin to be given one. **`DevicePort`** is the same
   shape again: a PC's keyboard controller takes harmless commands and the machine's reset on one port, and
   the processor can open a port to a program but cannot withhold one command written to it. A laptop's
   embedded controller tells the battery's level and stops the fan on one port, so its driver may only read.
5. **The pending shutdown/reboot deadline** is the one item a service could hold without new authority. It
   stays because a shutdown must not be lost with the service that counts it down (§12.3).

The rule: **a kernel mechanism that narrows an all-powerful channel is smaller than the service that would
own the channel instead.** Count authority, not lines. And what a new device adds to such a mechanism is
FACTS (which port, which commands stay within it), never behaviour: one that needs the kernel to wait, retry
or choose on its behalf does not belong there.

History: docs/constitution-history.md (4.4: 2026-06-18, 2026-12-09, 2026-12-14, 2026-12-23, 2026-12-29, 2027-01-01, 2027-01-02).

---

## 5. Repository Structure

```
os/
  CLAUDE.md
  README.md
  Cargo.toml

  kernel/
    src/
      main.rs
      loader.rs            # ELF service loader (14.1)
      arch/                # ONE DIRECTORY PER ISA; `arch::imp` aliases the one being built
        x86_64/            #   complete - boot.rs, interrupts.rs, context_switch.rs, page_tables.rs, ap_boot.rs
        arm/               #   complete - ARMv7-A, Raspberry Pi 2 (hardware-verified)
        aarch64/           #   complete - Raspberry Pi 4 (hardware-verified)
        riscv64/           #   complete - QEMU virt + StarFive VisionFive 2 Lite (hardware-verified)
        riscv32/  loongarch64/  s390x/    #   stubs: boot + UART only
      memory/              # frame.rs, page.rs, allocator.rs, bitmap.rs
      task/                # mod.rs, state.rs, scheduler.rs (per-core)
      ipc/                 # message.rs, endpoint.rs, queue.rs, routing.rs, names.rs
      capability/          # cap.rs, table.rs, rights.rs, generation.rs, delegated.rs
      smp/                 # core.rs, ipi.rs, percpu.rs, spinlock.rs, names.rs
      syscall/dispatch.rs
      interrupt/route.rs
      invariants/assertions.rs
      log.rs               # kernel ring buffer and boot record (11.4)
      bootcon/             # boot + panic framebuffer blit (11.4) - NOT a terminal; see console/

  services/                # every service; services/README.md lists them
    supervisor/            # restart authority + name authority (TCB); the kernel's one direct spawn
    events/
    console/               # the terminal: ANSI/CSI, grid, cursor, scroll (docs/console-service.md 9)
    block-driver/          # restartable
    fs/                    # restartable; depends on block-driver

  sdk/rust/                # THE SDK, and nothing else under sdk/: the raw syscalls and the audited unsafe
                           #   (18.1). Only the supervisor, probe and fault-test depend on it directly
  stdlib/rust/             # `gs`, the one way to write a program: no unsafe, built on the SDK, its public
                           #   items promised (scripts/surface_check.py)
  lib/                     # the libraries beside them, none of them the SDK or under gs's promise:
                           #   usb, wifi, audio (built on gs); tls, churn, supcmd, remotecmd, bootvol (depend on nothing)

  osdev/
    src/main.rs
    src/validator.rs       # JSON Schema validation

  contracts/
    schema/service.schema.json   # the JSON Schema a service contract is validated against

  docs/                  # narrative design notes; `docs/README.md` is the index
    observability.md     #   the events sink: logs, traces, metrics, persistence
    service-ownership.md #   who owns a service: images, authority, discovery
    naming-design.md     #   name resolution out of the kernel (Path C)
    persistence.md       #   block driver + filesystem, file-as-capability
    console-service.md   #   the terminal, and the kernel's boot/panic floor
    ...                  #   the index lists them all

  audits/                # append-only EVIDENCE, not documentation
    unsafe-audit.md      #   every unsafe block; CI checks it matches source
    kernel-audit.md  security-audit.md  userspace-audit.md  documentation-audit.md
    2026-07-15-full-trilogy-report.md  #   a dated run of all of them at once

  tests/
    qemu/
      identity/            # identity test suite (§22)
      harness/             # shared test infrastructure
      perf/                # performance benchmarks (§22 B1-B10)
    host-ipc/              # the real `routing.rs`, `queue.rs` and `names.rs` on the host (backlog/90 E4)
    kani/                  # bounded model checking of the real capability files (backlog/90 layer C)
    creusot/               # deductive proofs of contracts on twelve production kernel functions

  verification/          # how the kernel is checked: the invariant registry, the layers, and the
                         #   Containerfile a contributor reruns the proofs in (backlog/90)

  scripts/               # THE ENFORCEMENT LAYER, and the non-x86 build paths
    commandments.py      #   the Ten Commandments, mechanised where they can be
    commandments_redteam.py #  probes that BREAK each check, so a dead check is caught
    contract_check.py    #   every contract matches the spawn row that really grants it
    unsafe_check.py      #   the unsafe audit matches the source
    doc_refs.py          #   no doc points at a file that does not exist
    facts_check.py       #   a number a doc restates matches the code that owns it
    site_check.py        #   the 5 hand-written site pages still match the repository
    arch_boundary_check.py #  neutral layers reach hardware ONLY through the `arch::imp` seam
    arch_seam_check.py   #   ...and every arch ANSWERS every member of it
    scaffold_check.py    #   the bounded-port test: how far a fresh ISA gets with only `arch/<isa>/`
                         #   written. A build exercises the claim the two rule checks above only state
    port_scope_check.py  #   did a port EDIT anything outside `arch/<isa>/` and the files
                         #   `docs/porting.md` marks `+`, which no rule check above can see
    shared_surface_check.py #  ratchets arch-conditional code outside `arch/` (4.1)
    one_way_check.py     #   ONE way to write a program: `gs`. Ratchets, per crate, raw SDK calls that
                         #   `gs` already covers; may fall, may not rise, a NEW crate starts at zero
    sdk_dependency_check.py # whether a crate may depend on the SDK at all: only the named exceptions in
                         #   SDK-DEPENDENCY.baseline.txt, each with its reason; the list only shrinks
    surface_check.py     #   the covered surface holds (docs/compatibility.md): public `gs` items,
                         #   utility names, subcommands, record columns and the contract schema, against
                         #   SURFACE.baseline.txt. Growth is blessed; a removal or change fails until
                         #   `--accept-break "<reason>"` records it. Runs its own mutants every time
    syscall_gate_check.py #  every dispatch arm is gated by a recognised capability check, or ungated by
                         #   record with its reason; runs its own mutants every time (backlog/90 C4)
    source_order_check.py #  the orders MISCIS-Lean's proofs assume still hold in scheduler.rs (the
                         #   handshake, kill, reuse) and dispatch.rs (charge, deliver, a mint, a call's
                         #   one-shot copy and its end, a sent cap's move), allocator.rs (zero before
                         #   map), task/mod.rs (a privilege is minted as the resource it was checked
                         #   against) and interrupt/route.rs (a released route's line is masked) and
                         #   arch/x86_64/device_port.rs (a dying task cannot take back the memory sticks' bus); runs its
                         #   own mutants every time
    grant_table_check.py #   MISCIS-Lean's `GrantTable.lean` is the privileges and send peers Commandment VII
                         #   pins per spawn row, and the supervisor sets a spawn's privileges and peers from
                         #   nowhere else; the proofs in `Proofs/Grants.lean` (only the shell powers off, ...)
                         #   and `Proofs/Peers.lean` (who can send to the supervisor, ...) read that table.
                         #   Runs its own mutants every time
    test_map_check.py    #   every section 22 test has one row in `verification/miscis-lean/docs/test-map.md`:
                         #   proved, partly or outside the model, naming only audited theorems. Runs its own
                         #   mutants every time
    host_test_check.py   #   the host-side tests (drivers' wire formats, `cargo test -p kernel --lib`,
                         #   `tests/host-ipc`) on every build (backlog/90 E3, E4)
    mutants_check.py     #   the kernel's mutation survivors are a ratchet (`kernel/mutants-survivors.txt`);
                         #   ~50 min, so it runs in `mutation.yml`, not the build
    quit_wait_check.py   #   no silent wait in the shell: each wait reads the command's watch or says
                         #   why it cannot trap anyone (`// quit-ok:`); exceptions may fall, not rise
    dash_check.py        #   no em/en dashes anywhere (§21)
    foreign_word_check.py #  no doc shows a POSIX/DOS word used as a command; derived from the shell's
                         #   own `FOREIGN_HINTS`
    line_ref_check.py    #   a `path.rs:NNN` citation still points at what it claims (`audits/` exempt)
    doc_command_check.py #   a documented shell invocation actually runs; reads `SUBCMD_FIRST` and
                         #   osdev's own `match suite`, so it cannot drift from either
    comment_symbol_check.py # a name a CODE COMMENT cites exists in code (not merely in another
                         #   comment). Its baseline is mostly deliberate: registers, SBI calls and
                         #   Linux functions a driver cites on purpose (§26.14)

    # WHERE THESE RUN: `osdev`'s build runs these checkers (most through its `EXTRA_CHECKS`), the
    # documentation checkers included; `mutants_check.py` runs in `mutation.yml`, and `scaffold_check.py`
    # and `arm_sleep_check.py` are run by hand. A checker on one build path is a checker on none.
    service_embed_check.py #  every managed service is really embedded in the image
    embed_order_check.py #   the supervisor is newer than the services it embeds
    stack_fit_check.py   #   a service's frames fit the stack it is given (§26.6.1)
    test_report.py       #   collate a suite run into a report
    board.py             #   ONE way to build a bootable image for any port:
                         #   `py scripts/board.py pi2|pi4|visionfive|x86 [--crash-window]`. A board
                         #   image is always release, every port takes the same flags, and every build
                         #   ends by naming the artifact and what to copy where. The per-port scripts
                         #   below do the work and stay callable
    arm_build.py  pi4_build.py  riscv_build.py  arm_run.py  pi4_run.py  riscv_run.py
    arm_sleep_check.py   #   boots ARMv7 in QEMU and fails if a short sleep ends before its time (D40)

  utilities/             # the SPEC for every shell utility, one file each, plus 0_conventions
    0_conventions.md     #   the 14 rules every utility obeys
  website/               # the published book (mdBook); pages `{{#include}}` the
                         #   sources above, so a doc and its page cannot drift
  backlog/               # open items - recorded rather than closed (§26.7); `fixed/` holds the closed ones
  boot/                  # per-board boot config (pi2/, pi4/, visionfive/)
  examples/              # 15 worked services
  milestones/            # what was achieved and when; ALMANAC.md is the chronicle
  editors/               # syntax files for the gsh shell language
```

**Directory notes.** This file is the only constitution. A directory that needs explaining has a short
`README.md` saying what lives there and how it fits; it points here rather than restating the law. Five
directories also keep a `CLAUDE.md` of at most fifteen lines, holding only the edit-time traps there, each
named with the gate or section that enforces it: `kernel/src/arch/`, `kernel/src/syscall/`, `sdk/rust/`,
`services/supervisor/` and `contracts/`. A new one is added only for a trap a gate enforces.

---

## 6. Trusted Computing Base

The non-restartable set is **`{kernel}` alone**. Every userspace component, including the trusted
`supervisor`, recovers from death rather than forcing a reboot. `init` does not exist (the kernel spawns
the supervisor directly), and there is no `registry` service (naming is the kernel's minimal name
directory, `ipc::names`). Trust and restartability are separate questions: a component can be trusted
(a compromise is systemic) and still restartable.

### 6.1 TCB Members

| Component         | Trusted because                                     |
|-------------------|-----------------------------------------------------|
| Kernel            | Enforces all isolation                              |
| `arch/<isa>`      | Direct hardware access. The trust is per-ISA: the directory built for this machine is in the TCB, the others are not compiled |
| `kernel/smp`      | Concurrent-correctness primitives                   |
| `supervisor`      | Holds restart + name authority, and supplies the image of every service it starts, so a compromised supervisor can run any code under any name (14.1); spawned directly by the kernel; trusted but **restartable** - the kernel respawns it on death (6.2) |
| Any service granted a DMA arena | **Machine-dependent (6.4):** in the TCB wherever an IOMMU does not confine its device, because unconfined DMA is kernel-equivalent reach; least-privilege and out of the TCB where an IOMMU confines it. Today this covers `xhci`, `ehci`, `dwc2`, `block-driver`, `nic-driver`, `audio-driver`, `pwm-audio`, and any installed driver package given an arena (14.1). |

**Not in the TCB, and why:**

- **`block-driver` and `fs`** are restartable storage services. `fs` commits every metadata mutation
  through a crash-consistent redo journal and recovers to a consistent state on mount
  (`docs/persistence.md` 6.8), so their runtime death is a supervisor restart: `fs` re-mounts and
  re-registers, `block-driver` re-initialises its controller, and clients reacquire by name and retry
  (14.3). Their boot-time spawn must still succeed (11.3). Pinned by 22 Test 13.
- **Naming** is a thin `name -> endpoint` directory inside the kernel (`ipc::names` plus the gated
  `AcquireSendCap`): the bounded recovery anchor, which must be unkillable, while name policy lives in
  the supervisor (`docs/naming-design.md` 3.7). The supervisor wires services from a `name -> cap` map
  at boot and on restart; clients reacquire through the directory. Pinned by 22 Test 11.

**Crash recovery is backend-conditional.** A redo journal is pure ordering: staged blocks durable before
the commit record that authorises replaying them, and that record durable before any home block moves.
Ordering can only be enforced by a device that attests durability, so the honest form of the claim is:
**`fs` is restartable everywhere; it is crash-recoverable on a backend that can be ordered.**

- **A backend that attests durability** keeps the guarantee. `ahci` issues `FLUSH CACHE EXT` when `fs`
  asks for it, at the journal barriers; USB mass storage answers `SYNCHRONIZE CACHE`; SD/EMMC completes
  a write only after the card releases its busy line. Unflushed file DATA can be lost on a power cut;
  METADATA stays crash-consistent. That is the whole claim.
- **A backend that refuses or lies about a flush** cannot carry the guarantee. `fs` tells the outcomes of
  a flush apart (durable; refused by the drive; the drive unreachable from its driver; no answer from the
  driver) and warns once per mount on the first that is not durable, saying which, rather than implying a
  guarantee it cannot deliver. Only a refusal is evidence about the drive. Metadata is still CRC-verified,
  so a torn write is DETECTED loudly on read; what is lost is automatic recovery, and a power loss may
  require a reformat. `fs` remains restartable either way. `osdev test fs-lyingflush` models this case
  in QEMU.

No board in this project is currently known to refuse the barrier: power cuts on all five boards (Wyse,
T630, Pi 2, Pi 4, VisionFive 2) landed in the commit window unassisted and recovered
(`docs/gsfs-carnage.md` 4). A board found to refuse it is recorded here with its evidence. Writing data
through FUA instead of a flush is not used: on the USB stick tested it costs more per write than the
driver's command budget allows. Making it usable needs a block path that can wait out a busy device
without holding the core, which is real work and not a constant.

History: docs/constitution-history.md (6.1: 2026-06-09, 2026-06-12, 2026-06-17, 2026-06-21, 2026-07-25, 2026-08-22, 2026-09-12, 2026-09-23).

### 6.2 Failure Semantics

**The only unkillable component is the kernel itself.** Every userspace service is restartable; its
death is recovered, never a reboot.

**The supervisor.** When it dies (a fault, or a deliberate kill such as `chaos kill-storm supervisor`),
the kernel respawns it. The respawned supervisor re-registers its death-notification endpoint in the
kernel directory and **reconciles**: it adopts the still-running services, reacquiring each by name,
rather than duplicating them, and respawns any that died. Pinned by 22 Test 15.

**The respawn is unbounded, deliberately.** The kernel respawns the supervisor unconditionally, forever.
A bound would reintroduce the reboot (deferred from one death to N) and hand an attacker a trivial
denial of service. It is not unbounded resource use (26.6): each respawn first reclaims the dead
instance's frames, kernel stack and caps, so the footprint is constant and only a count grows. Each
respawn is logged with a running count (26.7), so a loop is visible.

**Every other service**, including `block-driver`, `fs` and `shell`, is restarted by the supervisor's
death-notification loop. Clients see a temporary `EndpointDead` or lookup miss, reacquire by name
through the kernel directory, and retry (14.3). A killed or crashed `shell` comes back as a fresh
prompt: the in-flight command is lost (a re-init, not a resume), the session recovers. An installed
package is restarted at most five times in one supervisor's lifetime, and not at all once it has ended
itself with `Exit` (14.1, 14.5). The count is the supervisor's and starts again when the supervisor is
respawned; each respawn is logged with its running count, so a package that keeps killing the supervisor
is visible. Only a boot-time spawn failure is fatal (11.3).

**The death notice says how the task ended.** A task ends by the `kill` syscall, by a user-mode CPU
fault (a service that panics ends as a fault), or by `Exit` (14.5). The notice the kernel sends the
supervisor carries the name, a NUL, then `K` and the name of the task that called `kill`; `F`, a fault
kind (memory, instruction fetch, illegal instruction, protection, alignment, or unclassified) and the
address; or `E` and the exit status (`task::death`). Each port's user-fault path names the kind;
x86's shared exception stub does not know its vector, so the faults it handles are reported as
unclassified rather than guessed. The supervisor keeps the newest
cause per name (bounded, lost across a supervisor restart), answers the `DEATH` query (`lib/supcmd`),
and ends its "died, restarting" line with the cause. No syscall, capability or kernel record is added:
the cause rides the notice the kernel already sends. Whether a kill was justified is the killer's to
say (26.10).

**Failure on any core that corrupts shared kernel state (capability table, routing table) results in
kernel panic on all cores.** Silent recovery of TCB state risks undefined system state. Loud failure
plus clean restart is the only safe v1 option.

History: docs/constitution-history.md (6.2: 2026-06-21, 2026-10-11, 2026-12-13).

### 6.3 Reducing TCB Over Time - **goal reached, at the floor**

The goal was to leave only `init`, `supervisor` and the kernel non-restartable. It is met and exceeded:
the non-restartable set is **`{kernel}` alone**. `registry` became restartable and was then retired in
favour of the kernel directory; `block-driver` and `fs` became restartable once `fs` gained
crash-consistent recovery; `init` was removed; and the supervisor is respawned by the kernel. The
kernel is the only unkillable thing (`docs/naming-design.md` 3.7). Trust is a separate floor: DMA-capable
services stay trust-critical wherever no IOMMU confines them (6.4): today every DMA-capable driver on a
non-x86 board, and `ehci` and `block-driver` on x86.
There is nothing left to shrink on restartability.

### 6.4 DMA-Capable Drivers and the IOMMU (H1)

**The rule is a property, not a list: any service granted a DMA arena is trust-critical on a machine
that cannot confine its device.** Without an IOMMU, a driver programs its controller's DMA engine with
physical addresses and can read or write anywhere in RAM regardless of the capabilities it holds:
kernel-equivalent power the capability model never granted (invariant 1). With an IOMMU confining it,
the device reaches only the driver's granted arena, a DMA outside it faults rather than corrupting
memory, and the driver is least-privilege and restartable like any other service. The same binary has
different postures on different machines, and which case holds is reported loudly at boot
(invariant 12): x86 prints `iommu: no IVRS table ... drivers stay in TCB` or `iommu: ... confined BDF
...`, and the ARM, AArch64 and RISC-V ports each print that there is no IOMMU and drivers stay in the
TCB. Out-of-arena DMA is pinned by 22 Test 12.

**Who asks and who decides.** A driver's contract asks for confinement (`hw_confine`, on by default;
only a system driver may say false, with its reason recorded, and an installed package that says false
is refused), for a PCI class and a device kind alike, and the kernel reads the request's bit rather than deciding
for a kind; whether a device CAN be confined is the kernel's to say, per device. On a driver's death the kernel stops
its device's bus mastering and releases its confinement, keyed on the device the task holds, never on
its name. Each confined device has its own IOMMU domain ID, because AMD-Vi caches translations by domain
(`kernel/src/arch/x86_64/iommu.rs`, `domain_of`). See `docs/iommu.md`.

**What confinement covers today, stated as fact:**

- **Confined, on the T630 and in QEMU:** `xhci`, `audio-driver` and `nic-driver`. Every DMA each
  controller makes legitimately is inside its arena, and `audio-driver`'s interrupt is plain MSI in
  configuration space, out of the driver's reach.
- **In passthrough:** `block-driver`, whose AHCI controller keeps a stale firmware DMA pointer that
  confinement would fault; and `ehci`, which legitimately reaches firmware and hub regions outside any arena
  that could be granted (`docs/iommu.md` 4a). Each contract says `hw_confine = false`, and each is an entry in
  the supervisor's `UNCONFINED` with that reason.
- **Unexplained, and a package's:** an installed driver package given the T630's RTL8168 confined made
  one DMA read the IOMMU refused, outside any arena; `nic-driver` on the same card does not
  (`docs/developer-services-design.md`).
- **AMD-Vi is x86-only.** Every `iommu::` entry point on `arm`, `aarch64` and `riscv64` is a stub and
  `confine_device` returns `false`, so on the Pi 2, the Pi 4 and the VisionFive 2 no driver is confined
  and every DMA-capable driver is trust-critical. This is blocked on hardware (no SMMU is wired up on any
  non-x86 board), not on effort.

So the mechanism is real and works, and it bounds three devices on one architecture. Everything else
that can DMA is trust-critical.

**USB drivers are userspace on every port.** On x86, the Pi 4, the Pi 2 and the VisionFive 2 the USB
host drivers (`xhci`, `ehci`, `dwc2`) are services holding an MMIO capability, a DMA arena and an interrupt, and the
kernel's involvement with USB is to establish that the controller is present and reachable. There is
no build in which the kernel drives USB. A buggy USB driver is therefore bounded and restartable
everywhere; on a board with no IOMMU a COMPROMISED one is still kernel-equivalent, by the rule above.
The display likewise is the `console` service; the kernel keeps only the 11.4 boot/panic blit.

**A keyboard driver is inside the shell's trust perimeter (SEC-2).** A USB keyboard driver delivers
keystrokes to the shell via `CONSOLE_PUSH`, and keystrokes are commands. The kernel cannot tell a
faithfully decoded key-press from a synthesized one, so IOMMU confinement bounds the driver's DMA, not
its ability to type. What the code does is deny the driver authority it does not need: the USB drivers
do not hold `REBOOT`, so a compromised driver cannot reset the machine in any context. Ctrl+Alt+Del
still works because the driver only **signals** the chord on the console stream (`CTRL_ALT_DEL_SIGNAL`,
a byte no typed key produces) and the shell, which holds `REBOOT`, decides; this grants the driver
nothing it lacked, since it could already type `reboot`. The chord is handled at the shell prompt;
while a full-screen app owns the console, quit it first. The residual - a keyboard can type - is
inherent to being a keyboard (`audits/security-audit.md` SEC-2).

The driver of a PC's built-in keyboard may be an installed package, and is then the one package that holds
`CONSOLE_PUSH`, by an install question of its own (14.1). It has no DMA, so no board makes it kernel-equivalent,
and the controller's reset command is refused to it (12.3).

History: docs/constitution-history.md (6.4: 2026-06-12, 2026-07-16, 2026-07-19, 2026-07-23, 2026-08-09, 2026-08-17, 2026-09-12, 2026-10-03, 2026-10-08, 2026-12-06, 2026-12-08, 2026-12-14, 2026-12-29).

---

## 7. Capability System

### 7.1 Concept

A capability is an unforgeable token granting specific rights to a specific resource at a specific generation. Holding a cap is necessary and sufficient authority for the actions it permits - provided its generation still matches the kernel's record.

### 7.2 Capability Structure

```
Capability = ResourceId + Rights + Generation
```

- **ResourceId** - identifies the target resource (endpoint, memory region, MMIO range, delegated resource).
- **Rights** - bitfield of permitted actions (READ, WRITE, SEND, RECV, GRANT, REVOKE), plus the `ONCE` limit.
- **Generation** - monotonic counter assigned by the kernel when the resource is created or replaced.

A reply cap made by `Call` also carries the call's number (`Capability::call`, 0 on every other cap; 8.2). It is kernel-internal and not part of the ABI.

### 7.3 Properties

- **Unforgeable.** Only the kernel constructs valid capabilities.
- **Explicit.** Authority comes from holding a cap, not from identity.
- **Non-escalating.** Rights cannot be widened.
- **Scoped.** Targets a specific resource, not a class.
- **Revocable.** Kernel can invalidate at any time.
- **Transferable** (with `GRANT` right).
- **Generationed.** Stale caps fail their generation check on use.

### 7.4 Rights Model

| Right      | Meaning                                              |
|------------|------------------------------------------------------|
| `READ`     | Read from a resource                                 |
| `WRITE`    | Write to a resource                                  |
| `SEND`     | Send messages to an IPC endpoint                     |
| `RECV`     | Receive messages from an IPC endpoint                |
| `GRANT`    | Transfer this capability via IPC                     |
| `REVOKE`   | Revoke this capability (held by supervisor only)     |
| `ONCE`     | Not a right but a limit on the others: this cap carries one message, then is spent (8.2) |

### 7.5 Generations

Every capability carries a generation number. Every resource in the kernel tracks its current generation.

**Bumping rules:**

- **Restartable / destroyable resources** bump their generation when they are destroyed or replaced. This invalidates all outstanding caps targeting them.
- **Stable resources** (kernel-owned, never reclaimed) keep generation 0 forever.

**Validation on use:**

```
syscall(cap, action, args):
    if cap.resource_id not in kernel_table:
        return CapNotHeld
    if cap.generation != kernel_table[cap.resource_id].generation:
        return CapRevoked or EndpointDead   # depending on cause
    if action not in cap.rights:
        return CapInsufficientRights
    perform action
```

```text
  syscall(cap, action, args)
    │
    ├─ cap.resource_id in kernel table?
    │       No  ──▶  CapNotHeld
    │       Yes ↓
    ├─ cap.generation == table generation?
    │       No (destroyed)  ──▶  EndpointDead
    │       No (revoked)    ──▶  CapRevoked
    │       Yes ↓
    └─ action in cap.rights?
            No  ──▶  CapInsufficientRights
            Yes ──▶  perform action  ──▶  Ok
```

The generation check is one atomic comparison. It is the v1 mechanism for cross-core revocation: bumping the generation on one core makes every cap on every other core stale, with no synchronous notification required.

### 7.6 Lifecycle

```text
  [kernel mints cap with current generation]
           │
        Created
           │  inserted into cap table
         Held ◀────── action complete ──────┐
           │  syscall + rights + gen check   │
          Used ────────────────────────────▶─┘
           │
           ├── send with GRANT ──▶  Transferred ──▶  Held (receiver's table)
           │
           └── kernel bumps resource gen ──▶  Stale
                                                 │
                                    next use: CapRevoked / EndpointDead
```

### 7.7 Error Codes

| Error                    | Meaning                                              |
|--------------------------|------------------------------------------------------|
| `CapNotHeld`             | Cap not in calling task's table                      |
| `CapInsufficientRights`  | Cap held but lacks required right                    |
| `CapNotGrantable`        | Send embedded a cap without GRANT                    |
| `CapWrongScope`          | Cap targets a different resource than the action     |
| `CapRevoked`             | Authority explicitly invalidated                     |
| `EndpointDead`           | Endpoint/service lifecycle terminated                |
| `ReplyDead`              | The call a reply belongs to is over: the called endpoint died while the caller waited, or a reply came after the call ended (8.2, 8.6) |

`CapRevoked` and `EndpointDead` share the generation-mismatch mechanism and are kept apart because they mean different things: the kernel returns the more specific one according to whether the resource was destroyed or its cap revoked. `ReplyDead` is the reply-side twin of `EndpointDead`. A spent `ONCE` cap also answers `CapRevoked`, with no generation change: its rights are gone.

### 7.8 Capability Table Concurrency

Multiple cores may execute syscalls touching the same capability table simultaneously. The locking discipline guarantees:

- Reads (cap lookup, generation check) and writes take the SAME exclusive lock; nothing here is wait-free or reader-parallel.
- Writes (cap insertion on spawn, removal on death) are serialized.
- A revocation in flight on one core is visible to a syscall in flight on another core within bounded time (next memory barrier).

The primitive today is a single global `SpinLock` (`GLOBAL_RESOURCES` in `kernel/src/capability/table.rs`). The exact primitive is an implementation choice, not a spec choice. A single global lock is acceptable for v1; its syscall-path serialization is a known cost, which B7 measures. Sharded or RCU-based designs are v2 work and require benchmarks before adoption.

History: docs/constitution-history.md (7.8: 2026-09-12).

### 7.9 Example

```rust
fn main(ctx: ServiceContext) -> Result<()> {
    let log       = ctx.capability("log_write")?;
    let pong_send = ctx.capability("ipc_send.pong")?;

    log.info("ping starting")?;
    pong_send.send(Message::text("hello"))?;
    Ok(())
}
```

### 7.10 Delegated Resource Capabilities (P2 - file-as-capability)

A delegated resource capability lets a service own a resource's *meaning* while the kernel still mints, validates, routes and revokes its caps. It is the mechanism that makes "a file is a capability" literally true (`docs/persistence.md` §7.2), with no file logic in the kernel (§4.4): a service **owns a band of `ResourceId`s** whose meaning only it knows, and the kernel treats each as an **opaque** resource, by the same machinery as an endpoint cap.

- **Mint.** A service asks the kernel (`resource_mint`) to allocate a fresh `ResourceId` in its band, register it (generation 0, Alive), record the service's endpoint as its **owner**, and mint a cap with chosen `Rights` (READ/WRITE/GRANT). The service hands a narrowed copy to a client by ordinary embedded-cap transfer (§8.5). `fs` does this on `Open`, recording `ResourceId → file`.
- **Use = send.** A holder uses the cap by invoking it. The kernel validates it (generation + required right) and routes the message to the **owning service's endpoint, badged with the `ResourceId`**, so the owner knows which resource without the kernel knowing what it means. A file read or write is thereby validated, denied or revoked by the same code path as any cap. A right byte that names nothing, or names `ONCE`, is refused; an invocation spends a `ONCE` cap like any send.
- **Revoke = generation bump (§7.5).** The owner revokes a resource it owns (`resource_revoke`); every outstanding cap to it goes stale and the next use returns `CapRevoked`. `fs` revokes on delete/close.
- **Held = look.** The owner may ask whether any capability to a resource it owns still exists (`ResourceHeld`, syscall 58, gated by ownership exactly as `resource_revoke` is). The kernel looks, in messages in flight and then in the live tasks' tables, and answers yes or no, never who. It keeps no count, so there is nothing to drift, and it wakes nobody. "No" is final: a holder can neither copy nor pass on a delegated capability, so only the owner can make another. "Yes" may be a moment old. The owner's own copy counts. What to do with the answer is the owner's (§26.10): `net-stack` frees a dead client's connection, `fs` its open files.
- **Minting is gated (§3.1).** `resource_mint` requires the `RESOURCE_MINT` authority, granted only to services that legitimately issue resources (e.g. `fs`). Delegated minting is explicit authority, never ambient.

Every §7.3 property holds for a delegated resource cap exactly as for an endpoint cap. The kernel learns nothing about files; it routes opaque resources. Pinned by §22 Test 14.

History: docs/constitution-history.md (7.10: 2026-06-18, 2026-11-01, 2026-12-23).

---

## 8. IPC

### 8.1 Model

Synchronous message passing with bounded per-endpoint queues. Endpoints are owned by services; services are pinned to cores; sending across cores goes through the kernel routing table.

### 8.2 Syscalls

```rust
send(endpoint_cap, message)     -> Result<(), IpcError>   // blocks if full
recv(endpoint_cap)              -> Result<Message, IpcError>  // blocks until msg
try_send(endpoint_cap, message) -> Result<(), IpcError>   // non-blocking
call(target_cap, reply_cap, recv_cap, message)
                                -> Result<Message, IpcError>  // send request + block for reply
call_deadline(target_cap, reply_cap, recv_cap, message, secs)
                                -> Result<Option<Message>, IpcError>  // `call`, bounded
call_attached(target_cap, right, reply_cap, recv_cap, message, give, take, secs)
                                // the bounded call, with an attachment (8.5)
attachment(reply_cap, half, offset, bytes)       // the asked side's copies of it
```

**`call` (syscall 41)** is the synchronous request/reply primitive. It sends the request to `target` carrying a one-shot **reply cap** to the caller's own endpoint, then blocks for the reply. It wakes with the reply, or with `ReplyDead` if the called endpoint dies first (§8.6), so it never hangs. It is the primitive behind the SDK's `request_with_reply`. Mechanism, not policy (§26.10): the kernel learns a reply cap and its death semantics, never "request/reply" or "RPC".

**`CallDeadline` (syscall 50)** is `call` with a bound, as §26.6 asks of every wait. The deadline covers the whole call, including a send blocked on a full queue. `Ok(None)` means it passed. Once the request is delivered, or withdrawn at the deadline, the reply cap has gone with it; only a send that failed leaves the reply cap with the caller, which must reclaim it (§8.5). It exists because a bounded wait built from `send` plus a plain `recv` takes whatever arrives next, and a service that serves clients on the endpoint it awaits replies on would swallow and drop a client's request.

**A reply finds its call by number, not by sender.** `call` requires `reply_cap` to name the endpoint the call waits on (otherwise `CapWrongScope`, logged). The kernel stamps the copy it sends with a number from that endpoint's own counter and records it as the call awaited. A send on that cap carries the number whoever sends it, so a server may move the cap to a worker. The caller takes as its reply only a message carrying the number it awaits, and that reply waits in the endpoint's reply place, never its queue (§8.5). Every exit from `call` ends the call; a reply to a call that is over (answered, given up, or its caller gone) is refused and its sender told `ReplyDead`.

**Reply caps are one-shot, enforced by the kernel.** `DeriveCap` takes a flag that sets `ONCE` on the copy, and `call` sets it on the copy it sends. Setting `ONCE` only removes authority, so it is the one bit a derive may add and non-escalation (§7.3) holds.

- A `ONCE` cap cannot be copied: `DeriveCap` refuses it and `SpawnImage` refuses to install it. `narrow` keeps the bit. It may still be MOVED.
- The first send the kernel accepts spends it, on every send path including `ResourceInvoke`. A failed send (a full queue under `try_send` among them) leaves it usable, so a retry works.
- A later send is refused with `CapRevoked` and logged with the task that tried, since nothing correct does it. The log is rate-limited on one count across all tasks (at each power of two), so the first refusal is always named and a later one may not be.
- Spent is not removed: the cap keeps its slot until its holder removes it, so the next received cap cannot land in a slot its holder is about to clear.

The promise covers reply caps made through the SDK's request paths, `gs::resource` and `gs::cap::duplicate_once`. A cap a service passes on without `ONCE` (for instance one made by `gs::cap::duplicate`) is an ordinary cap. A package built before reply caps were one-shot passes an ordinary reply cap to `call`; that is not refused, and the copy sent is made one-shot anyway.

**Limitation.** `ReplyDead` wakes the caller when the CALLED endpoint dies, not when the reply cap's last holder dies. A server that moved the cap to a worker and then died ends the call with `ReplyDead` though the worker might still answer, and that answer is refused: loud, never a hang. Following the cap through queues and tables to do better is work the kernel does not do.

`CallDeadline`, the reply number and the `ONCE` bit are mechanism on IPC, not a seventh kernel responsibility (§4.3, §4.4): the reply number and `ONCE` add no syscall and no right.

Pinned by A17, `tests/host-ipc/tests/t12_reply_finds_its_call.rs`, and `osdev test reply-dead`. Design and benchmark: `docs/reply-design.md`.

History: docs/constitution-history.md (8.2: 2026-08-21, 2026-11-01, 2026-11-02, 2026-12-08).

### 8.3 Routing

The kernel maintains a routing table:

```
EndpointId → (CoreId, Generation, Liveness)
```

On every send, the kernel:

1. Validates the cap (rights + generation).
2. Looks up the target endpoint in the routing table.
3. Enqueues into the target endpoint's queue (which lives on the target's core), or for a reply, into its reply place (§8.5).
4. If the receiver is blocked on `recv`, sends an IPI to its core to wake it.

### 8.4 Send Flow

```text
  Service A (Core 0)           Kernel                  Service B (Core 1)
       │                          │                            │
       │── send(endpoint_cap, ───▶│                            │
       │        message)          │ validate cap               │
       │                          │ (rights + generation)      │
       │◀── CapNotHeld ───────────│  cap not in table          │
       │◀── CapRevoked ───────────│  gen mismatch (revoked)    │
       │◀── EndpointDead ─────────│  gen mismatch (dead)       │
       │                          │                            │
       │   [queue full]           │                            │
       │   A blocked ─────────────│────────────────────────────│
       │   in routing table       │  (waiting for queue space) │
       │                          │                            │
       │   [queue has space]      │                            │
       │                          │── copy msg into B's queue ─│
       │◀── Ok ───────────────────│                            │
       │                          │── IPI Core 1 ─────────────▶│
       │                          │   wake B if blocked        │
```

### 8.5 Message and Queue Format

- **Maximum message size:** 4 KiB (one page).
- **Queue depth:** **16 messages per endpoint, fixed in v1**, plus one **reply place** that holds only the reply its owner's `call` awaits (§8.2). A task has one call in flight, so one place is enough. So the worst case is a full queue plus one reply.
- **A reply never queues and never blocks its sender**, so a full queue cannot lose it.
- **Copy semantics:** kernel copies sender → receiver. Zero-copy is permanently rejected (§2.5).
- **Embedded capabilities:** caps inside a message are transferred (with `GRANT`) and removed from sender's table. A sender may ask not to wait for room, as with `try_send`: refused, the capability stays with it. A service that gives one to a program it does not trust must ask that, or a program that never receives holds it for ever.

Queue depth is not configurable per endpoint in v1; per-endpoint depth is a v2 concern. The reply place costs about 400 KiB of kernel memory on every port (`docs/reply-design.md`).

**An attachment: up to 64 KiB beside a call's message, each way, copied.** `CallAttached` (syscall 60) is
`CallDeadline` with two pieces of the caller's memory: one to send, one to be answered into. The kernel copies
what is sent into a **place** of its own; the holder of the call's reply capability copies out of it and into
the answer with `Attachment` (syscall 61), until it replies; the kernel then copies the answer out to the
caller. Nothing is shared: each side only ever touches its own memory (invariant 2, §2.5).

- **The authority is the reply capability.** It carries one call's number (§8.2), so it opens that call's place
  and no other, and nothing once the call is over. No right is added. `CallAttached` may name a delegated
  resource and a right in place of an endpoint; it is then checked and badged as `ResourceInvoke` is (§7.10).
- **A place belongs to one call** and is free when the call ends, however it ends. One task copies at a time,
  and a call that ends during a copy leaves the place taken until that copy, or its maker, is over.
- **Nobody reads what was not written for it.** A read stops at the end of what was sent; an answer is written
  from its start without gaps, and the caller is given only that. Places are therefore not cleared.
- **There are eight places, fixed in v1** (512 KiB of kernel memory on every port), and a task holds at most one.
  With all taken the call is refused with `QueueFull` before anything is sent, and the work is done in 4 KiB
  messages. A server that never answers can hold one until its caller's deadline: slower for others, not wrong.
- **The queue is untouched.** An attachment is never queued and never blocks a sender.

It is IPC (§4.3): the kernel does not know what the bytes are. Pinned by A20 and
`tests/host-ipc/tests/t19_attachment.rs`. Design: `docs/attachment-design.md`.

> **Transferring a capability - the three checks.** Embedding a cap in a message *moves* authority.
> The kernel enforces the rules below but cannot warn you at compile time, so an author (and a
> reviewer) must verify all three every time a cap is sent:
> 1. **Grantable?** The cap being sent must hold the `GRANT` right, or the transfer is rejected with
>    `CapNotGrantable` (§7.7). A copy made by `derive_cap` carries only the rights of its source, so a
>    send-only cap yields a send-only copy that *cannot* be transferred. Do not assume a transfer
>    succeeded; a send that embeds an un-grantable cap fails, and the receiver gets nothing (§7.4, §7.6).
> 2. **Moved, not kept.** A successful transfer *removes* the cap from the sender's table (§7.6):
>    authority moves, it does not duplicate. Reusing that handle afterward is a use of a cap you no
>    longer hold. And if the transfer *failed*, the cap stayed - reclaim it (so a table slot does not
>    leak, §26.6). Either way, the outcome of the send decides what you may do next: never ignore it.
> 3. **Narrowed to need.** Grant the *least* rights the receiver needs (§7.3). In particular, do not
>    pass `GRANT` onward unless the receiver is meant to re-delegate - a cap handed out *with* `GRANT`
>    lets its holder transfer it again. Rights only narrow on transfer; widening is impossible, so the
>    floor you set is the floor forever.

History: docs/constitution-history.md (8.5: 2026-12-08, 2026-12-30, 2026-12-31).

### 8.6 Failure Semantics

| Event                                       | Effect                       |
|---------------------------------------------|------------------------------|
| Service dies                                | Endpoint generation bumped; queue drained |
| `send` to closed endpoint                   | Returns `EndpointDead`       |
| `recv` on closed endpoint                   | Returns `EndpointDead`       |
| Sender already blocked when endpoint closes | Wakes with `EndpointDead` (cross-core IPI) |
| Send-during-restart race                    | Generation check catches it; returns `EndpointDead` |
| The called endpoint dies while the caller is blocked awaiting its reply | Caller wakes with `ReplyDead` (cross-core IPI) |
| A reply sent after its call is over (answered, given up, or its caller gone) | Refused; its sender gets `ReplyDead` (§8.2) |

The reply-side wake mirrors the blocked-sender wake: the kernel records, for a caller blocked in `call`, the endpoint it called, and the endpoint-death path wakes any such caller with `ReplyDead` through the same generation/liveness mechanism and cross-core IPI. It is bounded: a blocked task has at most one call in flight, so one tracking slot per task. A dependency that dies wakes its dependent loudly rather than hanging it. Pinned by `osdev test reply-dead` (the reply-side twin of §22 Test 4).

> **No delivery guarantee.** A successful `send` means the message was queued, not processed. Protocols requiring acknowledgment must build it explicitly.

History: docs/constitution-history.md (8.6: 2026-06-30, 2026-12-08).

### 8.7 Send-During-Restart Race

Without explicit handling, this race is real:

- Core 0: A reads cap to B (generation 4, alive).
- Core 1: B is killed, generation bumped to 5.
- Core 0: A's send syscall executes.

Resolution: the kernel checks A's cap generation against the routing table's current generation atomically inside the send syscall. The generation has been bumped to 5; A's cap is generation 4; send returns `EndpointDead`. The race is invisible to the developer.

### 8.8 Cross-Core IPC Cost

Cross-core sends pay one IPI to wake a blocked receiver, one memory barrier on enqueue, and cache-line bouncing on the queue's head/tail indices. These are real costs but they are bounded and predictable. v1 does not optimize cross-core IPC beyond getting it correct.

### 8.9 Deadlock and Mutual-Blocking Avoidance

The kernel does not detect or break deadlocks.

> **Design rule:** In any protocol where A and B both send to each other, at least one direction MUST use `try_send`. Mutual blocking sends are an anti-pattern the kernel will not detect and will not recover from.

The classic deadlock - A and B both call `send` to a full queue - is the developer's responsibility to prevent at the protocol level. Use `try_send`, structure as request/response, or apply explicit timeouts (`CallDeadline`, §8.2). A server answers on a reply cap with `try_send` (`gs::ipc::reply` does), so a client that stopped waiting never stalls it.

---

## 9. Scheduler and SMP

### 9.1 Model

- **Multi-core in v1.** Number of cores discovered at boot.
- **Per-core run queues.** Each core runs round-robin over its own queue.
- **Static placement.** Services are pinned at spawn; they never migrate.
- **10 ms preemption quantum**, per core, enforced by each core's local timer.

```text
  spawn ──▶  Ready
               │  scheduler selects
               ▼
            Running ◀──────────────────────────────────────────┐
               │                                                │
               ├── timer preemption (10 ms) / yield() ─────────┘
               │
               ├── recv() on empty queue ──▶  BlockedOnRecv
               │                                   │
               │                   message arrives │
               │                   (IPI wake) ─────┘
               │
               ├── send() on full queue ──▶  BlockedOnSend
               │                                   │
               │               queue drains (IPI) ─┤
               │               or EndpointDead ─────┘
               │
               └── page fault / supervisor kill ──▶  Dead
                                                        │
                                            frames reclaimed, generation bumped
```

### 9.2 Placement (Strict)

When the supervisor spawns a service:

```
1. If the contract REQUIRES a core ([placement] core = N):
   - If core N exists and is ready, spawn on N.
   - Otherwise, spawn rejected with PlacementInvalid.
     The supervisor logs the rejection and skips the service.
     The system continues with the services that did start.
2. If the contract PREFERS a core ([placement] prefer_core = N):
   - If core N exists and is ready, spawn on N.
   - Otherwise, round-robin across ready cores, and the supervisor says where it went.
3. If no placement specified:
   - Round-robin across ready cores.
4. Once placed, the service stays on that core for its lifetime.
```

**The supervisor chooses; the kernel places.** Every rule above is the supervisor's. A spawn request always names
one core, and the kernel places the task there or refuses it with `PlacementInvalid`: it keeps no round-robin of
its own and never moves a spawn. Choosing a core for a service that did not name one is a choice, and the kernel
has no basis to make it (§26.10).

> **Rationale (strict):** Contracts are enforced, not interpreted (§3.7). A contract says which it means, by its key: `core` is deployment intent, and rerouting it would be exactly the reinterpretation a capability-based system forbids; `prefer_core` asks for a core where one is up, and falling back is what it asked for. The two are never guessed from one another. A contract that names neither cannot be placed wrongly.

**On restart:** the placement decision is re-evaluated from scratch using the rules above. The supervisor does not remember the previous core.

- If the contract requires a core, that core is required again. If it is unavailable, the restart fails with `PlacementInvalid` - the same strict rule as initial spawn.
- If the contract prefers a core, it is preferred again, and the fallback may differ from the previous core.
- If the contract did not specify a core, round-robin selects a fresh core, which may differ from the previous one.

This is consistent with invariant 11 (identity is stable; location is not). Sticky placement would make location stable across restart, contradicting the principle. Mid-execution migration remains forbidden.

**How the code holds it.** The supervisor's `place` names the core: a contract's `core`, an operator's `--core N` and a restart's `placement_override` (§14.4) as given, a `prefer_core` while that core is ready, and otherwise the next ready core in turn, read from the kernel by position (InspectKernel query 31), since ready ids need not be `0..count`. The kernel honours the core named or rejects the spawn with `PlacementInvalid` (`resolve_spawn_core`). A spawn row marks a required core with `SPAWN_FLAG_CORE_STRICT`, which the supervisor reads and the kernel does not, and `scripts/contract_check.py` fails a row whose mark disagrees with its contract's key. Pinned by §22 Test 10C.

**One core or many, the same system.** A contract in this tree may REQUIRE only core 0, which every machine has, so
the system starts whole on one core (§11.3); a service that wants another core prefers it. `scripts/contract_check.py`
fails any other, and `osdev test cores` boots 1, 4 and 16 cores and fails unless each runs the same services, none
refused for its core. An installed package may require a core: refusing it where that core is absent is its own
stated choice.

History: docs/constitution-history.md (9.2: 2026-12-14, three times).

### 9.3 Yield

```rust
yield() -> ()
```

Yield is **advisory**. Preemption remains enforced regardless. The scheduler does not rely on cooperative behavior for correctness or fairness.

### 9.4 Cross-Core Wakeups

When a syscall on core 0 needs to wake a task on core 1 (e.g., `send` woke a blocked `recv`), the kernel sends an IPI to core 1. The receiving core's IPI handler re-enters the scheduler.

### 9.5 What v1 Does Not Have

- Work stealing
- Load balancing
- Priority scheduling
- Service migration
- Core hotplug (cores discovered at boot are fixed for system lifetime)

---

## 10. Memory Model

### 10.1 Isolation

Each service has a separate virtual address space established at spawn time via per-task page tables.

### 10.2 Limits

```toml
[resources.memory]
request = "32MiB"   # minimum needed to start
limit   = "64MiB"   # maximum permitted
```

### 10.3 Enforcement

```text
  Service memory action
    │
    ├── alloc within limit ─────────────▶  Memory returned  ──▶  Continue
    │
    ├── alloc beyond limit ─────────────▶  AllocDenied  ──▶  Service continues (may degrade)
    │
    └── access outside mapped region ──▶  Page fault  ──▶  Service killed
                                                                  │
                                                    Supervisor decides restart
```

### 10.4 Two Failure Modes

`AllocDenied` is **recoverable**. The service knows it asked for too much and can degrade.

A protection violation is **unrecoverable**. The service is in undefined state and the only safe response is termination.

### 10.5 TLB Coherence

The guarantee is: **no core can use a translation into a frame after that frame has been freed.** Translation coherence is a kernel responsibility under memory isolation and SMP routing (§4.3). The kernel reclaims memory only at service death, and holds the guarantee without a cross-core shootdown broadcast:

1. **Reclamation waits for quiescence.** A dead task's stack and page tables are not freed until no core is running it or still leaving it (`core_still_using`, `CORE_LEAVING` in `task/scheduler.rs`). Nothing is freed while a task can still execute.
2. **Every switch invalidates on the core that switches.** x86 writes CR3 (no PCID), ARMv7 issues `TLBIALL` when TTBR0 changes, RISC-V issues `sfence.vma` after writing `satp`, AArch64 flushes on every switch. A core that ran the dead task has dropped its entries before it stops counting as leaving it.
3. **Where an idle core keeps a dead root installed, the free invalidates everywhere.** On AArch64 an idle core keeps the last task's root in TTBR0, so `free_page_table_root` issues `tlbi vmalle1is` before the root returns to the allocator. The other ports switch an idle core to the kernel's own root.
4. **Nothing changes a mapping under a running task.** User mappings are only added while a task lives; kernel-stack guard pages are unmapped on the boot core before any other core starts; the Pi 4 framebuffer remap is boot-only.
5. **No address-space identifier is in use on any port** (no PCID, ASID 0). A port that adopts one must not reuse it before the invalidation that makes reuse safe.

A future feature that changes a live mapping (a remap, a permission downgrade, an unmap a running task can observe) must bring the cross-core invalidation it needs, and be recorded here.

**Residuals (recorded, §26.7), speculation only; the kernel makes no access through either window.** (a) On every port a task that kills itself still has its root installed while its lower tables are freed (the root is deferred, `CORE_PENDING_PML4`). (b) An AArch64 idle core may walk a root whose lower tables were freed, until `free_page_table_root`'s invalidate. Whether wrong-path speculation through a recycled table frame can have a visible effect is not checked; the smallest hardening, if ever needed, is to switch the core to the kernel root before reclaim.

Pinned by P7 (`no_stale_translation_after_death`): a task stamps a pattern into fresh pages and is killed (from another core, or by its own fault), and a checker given the same addresses, on the same core and on another, must read only the zeroes the kernel hands out. Its limit: a kill path that skips only the quiescence wait still passes, because the wake stops the victim before its frames are reused. The per-port proof is in `backlog/fixed/80-code-defects-found-by-the-2026-10-09-audits.md` (K20).

History: docs/constitution-history.md (10.5: 2026-10-10).

---

## 11. Bootstrap Sequence

### 11.1 Sequence

```text
  Limine (Bootloader)
    ── loads kernel image, hands off to BSP
    ── supplies: physical memory map, framebuffer, SMP topology, HHDM

  Kernel BSP
    ── paging, IDT, GDT
    ── frame allocator, capability subsystem
    ── start APs (real-mode trampoline → long mode)
         APs: enter idle scheduler loop
    ── mark all available cores ready
    ── spawn supervisor on Core 0   (the kernel's ONE direct spawn - no init)

  supervisor (Core 0)
    ── spawn events, then console
    ── spawn the service set per placement policy (§9.2), in dependency order,
       wiring each from its name→cap map (no kernel name resolution)

  ── System reaches multi-core steady state ──
```

The kernel's one direct spawn is the supervisor (`task::spawn_supervisor`, from the gated `SUPERVISOR_ELF`). There is no `init` and no registry service: name→endpoint recovery is the kernel's minimal directory (`ipc::names` plus the gated `AcquireSendCap`), and the supervisor wires every service from its `name → cap` map (§6, `docs/naming-design.md`).

**This is the x86-64 route; there is more than one entry path.** `kernel_main` is called only by x86-64's `_start`. The ARM, AArch64 and RISC-V ports bring the machine up themselves (`arm_boot_main`, `aarch64_boot_main`, and the RISC-V S-mode entry), discover memory and harts from a device tree, start secondary cores through their own mechanism (PSCI on ARM, SBI HSM on RISC-V), and then join the same neutral kernel. Limine, the HHDM and APIC-supplied topology are x86-64 facts. **Anything added to the neutral boot path runs on x86 alone, silently.** What §11 says must be true at the end of boot holds on every port; only the route differs.

On x86-64 the bootloader is **Limine**, via the Limine Boot Protocol: it loads the kernel image and supplies the physical memory map, the framebuffer descriptor, kernel relocation info and the SMP topology (APIC IDs of all available cores). See Appendix A.

History: docs/constitution-history.md (11.1: 2026-06-21, 2026-09-12).

### 11.2 BSP and APs

- **BSP (Bootstrap Processor)** - the first core to execute kernel code. Responsible for kernel init and bringing APs online.
- **APs (Application Processors)** - secondary cores. On x86-64, brought up via real-mode trampoline (`arch/x86_64/ap_boot.rs`), then jump to long-mode kernel code, then enter idle.

Because Limine supplies APIC IDs directly, the x86-64 kernel does not need to probe ACPI/MADT for SMP topology.

### 11.3 Failure During Bootstrap

| Failing component | Effect                                |
|-------------------|---------------------------------------|
| Bootloader        | Hardware reset                         |
| Kernel BSP init   | Kernel panic, halt                     |
| AP startup        | Kernel logs warning, continues with available cores; if zero APs come up, system runs as single-core |
| supervisor spawn (by the kernel - the one direct spawn, no init) | Kernel panic, halt (TCB) - `"supervisor spawn failed"` |
| events spawn (by the supervisor) | Supervisor logs to kernel ring buffer, retry once |
| Application svc   | Supervisor logs, may retry per policy  |
| Service contracted to unavailable core | Spawn rejected with `PlacementInvalid`; supervisor logs and skips; system runs without that service (see the known gap in §9.2) |

### 11.4 Logging Before Any Service Exists

The kernel keeps a single 16 KiB ring buffer (`kernel/src/log.rs`). `ctx.log()` is syscall 5, gated by the `log_write` capability, and writes the ring and the serial console **directly - always, for every service, for the life of the machine**, not only before a service is up. **Nothing drains the ring**, by design (`drain_to_events` has no callers).

**Logging does not depend on any service being up.** The `events` service holds traces and metrics, which ride IPC to it; it has never received a log line. Logs must not be re-pointed at `events`: observing a failure must not depend on a service that can fail (the argument §15 makes about storage). A storm that kills `events` loses no log output, and `ctx.log()` never blocks on it or returns `EndpointDead` from it.

**The boot record.** Beside the ring, `log.rs` keeps the first 32 KiB ever logged, which fills once and never changes, so the boot survives a ring that wraps within seconds. InspectKernel query 27 copies a range of it out, INTROSPECT-gated (it names every service and device on the machine); the shell shows it as `events log boot`. A full record says so, and that later lines are on serial. It is read by copy, never drained, and the query is pinned in `COMMANDMENTS.baseline.toml`. The kernel does not parse lines or know which matter. Cost: 32 KiB of kernel memory on every port.

**The framebuffer floor.** Where the machine's only output device is a display, the floor also includes a **minimal framebuffer blit** (`kernel/src/bootcon`): plain ASCII, escape sequences discarded, no character grid, no cursor, no scrollback; reaching the bottom clears the screen and starts at the top. It is in ring 0 by impossibility: a panic halts every core, including the `console` service, and boot output precedes every service, so neither can be handed to one. It is not a terminal - the terminal is the `console` service (`docs/console-service.md` §9). The framebuffer passes to the task granted the `FRAMEBUFFER` device kind at spawn, and returns to the kernel if that task dies, or on a panic. Rendering a shell prompt is policy (§26.10) and a display driver is §4.4 anti-scope, so the terminal stays out; `scripts/commandments.py` pins it by counting the kernel's modules against §4.3.

History: docs/constitution-history.md (11.4: 2026-08-17, 2026-09-04, 2026-10-08).

---

## 12. Drivers and Interrupts

### 12.1 Model

Kernel routes interrupts. Drivers are user-space services. `block-driver` is **restartable like any other service** (§6.1).

### 12.2 Routing

```text
  Hardware IRQ N (arrives on some core)
    │
    ▼
  Kernel IDT handles interrupt
    │
    ▼
  Interrupt Router dispatches by IRQ number
    │
    ▼  IPC message to driver's interrupt endpoint
  Driver Service
    ── recv() returns interrupt event
    ── handles device via MMIO capability
```

If the driver runs on a different core than the one receiving the IRQ, routing crosses cores via the same IPC mechanism as any other cross-core send. A driver's routes are registered at spawn (`kernel/src/interrupt/route.rs`); a level-triggered line is masked on delivery and reopened by the driver (`IrqUnmask`), and a driver's death masks it. An edge (an MSI, or an ISA line such as the keyboard controller's) is never masked: one that came while masked would be lost, and it cannot storm, because the device raises no other until it is served.

### 12.3 Driver Capabilities

A driver names a **device class**, never an address or a vector. For a PCI device the supervisor names WHICH device, the BDF `hw-enumerator` reports for the class, and the kernel checks that device is on its bus and of that class and resolves its register window, DMA arena and interrupt vector from it; a PCI grant with no device named is refused, so the kernel never picks one (§26.10). A fixed device is resolved from the board's fixed-device table. A spawn request with a raw MMIO address or a raw interrupt vector is refused (§14.1).

```toml
[capabilities]
hw_pci_class = "0c0330"   # any PCI device, by (class, subclass, prog-if): here xHCI
hw_pci_bar   = 0          # which BAR holds the registers - an index, never an address
hw_pci_irq   = true       # the kernel allocates a vector and programs MSI/MSI-X
```

A non-PCI device (an SoC block) is named by kind instead, `hw_device = "wifi_sdio"`. The `ehci` kind is on PCI and
names its device as a class does: the supervisor names the BDF, the kernel refuses one that is not an EHCI, and
boot sets up every EHCI alike rather than the first. The `nic` and `xhci` kinds name their device the same way; a
BDF of 0 names the controller soldered to the SoC, on a board that has one (the VisionFive's DWMAC, the Pi 4's
GENET and its xHCI), and the kernel never takes the first of a class for a kind. The `security_chip` kind is a PC's TPM, on no bus: its registers are at the address its
specification fixes, it exists where the firmware's ACPI tables say so, and its driver is given one page, with no arena and no interrupt (`docs/random-numbers.md`). `hw_mmio` and `hw_interrupt` remain in the schema as statements for review only; nothing grants from them. The kernel grants exactly what the spawn request names (§13.6).

**What a device grant includes, and what the kernel learns.** Every grant is keyed on the device KIND the request names (`map_fixed_device`, `fixed_device_present` for the Pis' SoC blocks; the PCI class otherwise), never on a service's name. The one service name the kernel knows is `supervisor`, because it spawns and respawns it (§6.2). Death notification and the restart count follow `SPAWN_FLAG_WATCHED`, set by the supervisor from its `MANAGED` roster (checked by `V-managed-watched` in `scripts/commandments.py`). The display is reclaimed from, and console output delivered to, the task granted the `FRAMEBUFFER` kind. A grant is made usable at spawn where the device needs it: the kernel powers the Pi 4's SD domain before granting the radio's window, and for the Pis' audio jack (`HwClass::AudioPwm`) routes the two pins to the PWM and starts the PWM clock at the rate the contract names (`hw_clock_hz`, the one
setting a grant carries), refusing the grant when no integer divider of the board's PLLD makes it exactly. Rates, volume, timing and all other policy are the driver's (§26.10).

**Recorded cost (§26.7).** The Pis' audio driver is granted the DMA engine's whole page, which holds all fifteen channels. That is more than the grant names but no more reach than it already has: no IOMMU confines DMA on those boards (§6.4).

**Kernel mechanisms beside the grant.** None is a seventh responsibility (§4.3, §4.4): each is mechanism on a channel the kernel already owns, and each widened the surface Commandment I pins.

1. **`DevicePower` (syscall 54).** Cuts and restores the power of the caller's granted device. `DEVICE_POWER` is minted at spawn only to the one holder of a fixed peripheral window whose device the arch layer can power (`device_power_control`), never by privilege bit. The pin is the one the arch layer names for the granted kind (`device_power`); success means the pin read back at the level asked for. Answered on the Pi 4 (`WL_ON`, through the firmware's GPIO expander) and the VisionFive 2 Lite (the AIC8800's power pin, kind `WIFI_SDIO`); every other port answers `false`, and the syscall says so. The kernel does not know what the device is or when to cut it; hold-off and settle times live in the driver. It is shown to recover a stopped radio firmware, not shown to be the only thing that would.
2. **`CpuClock` (syscall 55).** Sets the processor's clock to the platform's own minimum or maximum (the caller cannot name a rate) and returns what it reads back. On the Pi 4 the two ends are the firmware's; on a PC they are the processor's own lists of speeds, which the kernel reads and never writes, and the register that chooses is one only ring 0 can write. Gated by `CPU_CLOCK` (resource 18), delegated by the supervisor to `power` alone, because the clock is one machine-wide setting. The policy is `power`'s: the clock is at its maximum while any lease is open and its minimum otherwise, and a lease (at most 30 s) nobody releases expires on its own, so a holder that dies cannot pin the machine fast (`docs/power.md`). The Pi 4 answers, and the PCs whose processor `arch/x86_64/speed.rs` names (the X201's, the Wyse's, the T630's); everything else returns `None`.
3. **`PowerOff` (syscall 56).** Op 0 turns the machine off now; ops 1 and 3 set the machine's ONE pending action, a power-off or a reboot, 1 s to 24 h ahead; ops 2 and 4 cancel it. Power-off ops are gated by `POWER_OFF` (resource 19), reboot ops by `REBOOT`; both are held by the shell's program alone, since ending the session is the operator's: as `shell`, and as `remote-shell`, the same program serving somebody logged in from another machine (test builds only so far). Another holder is a recorded decision in the Commandments baseline. The kernel holds the deadline on the scheduler's existing tick and fires it whether or not any service is alive, so a shutdown cannot be lost with a service. It is monotonic time, not the wall clock; one is pending at a time, and a second is refused while it is, so moving one is a cancel and a set (the kernel does not choose between two requests); any holder may cancel; while one kind is pending the other is refused; every change is logged with the caller; a reboot clears it. InspectKernel query 28 answers `secs * 2 + kind` (1 for a reboot), or -1, **ungated**, so a deadline planted by a compromised holder can never be hidden; it discloses no task's state and confers no authority. A due reboot resets through `hardware_reset`, as `Reboot` (18) does; `reboot now` and Ctrl+Alt+Del use `Reboot`. Each port answers the seam member `power_off` (ACPI S5 on x86 from the FADT and `\_S5`, the Pis' power-management watchdog, RISC-V SRST), which returns only with the reason the hardware did not turn off; then `halt_all_cores`, and the last line says it is safe to switch off. A halt asked for is not a crash and is not printed as one. `power` holds no shutdown authority; it reads the deadline, warns, and does a bounded tidy-up three seconds before it. A holder never offers shutdown-on-request to other services. SEC-2's keyboard residual applies: anything that can type can type `shutdown` (§6.4).

4. **`DevicePort` (syscall 59).** One access to the caller's granted device where that device answers at I/O PORTS and so has no window to map: read its status or its data, write its data or a command. The caller names no port. `DEVICE_PORT` is minted at spawn with the device grant, never by privilege bit. A command that could reach beyond the device is refused and logged, by a list of what is allowed, since an unknown command must count as unsafe: a PC's keyboard controller resets the machine at 0xFE, and its driver does not hold `REBOOT`. The list bounds authority and is not a judgement of the driver: a command that is unwise but stays within the device is allowed. The first such device is the keyboard controller (kind `keyboard_controller`), which exists where the firmware's ACPI flag and the hardware both say so (a table older than ACPI 2.0 has no such flag, and there the hardware alone answers); its two lines are routed as one vector. A further device adds a kind and its facts to `arch/x86_64/device_port.rs`, not a syscall. The second is a laptop's embedded controller (kind `embedded_controller`), whose one allowed command reads a register: a write could stop the fan. It has no interrupt, and exists where its status port says so. The third is no chip: five bytes of the clock's battery-backed memory where a ThinkPad's firmware marks some of its keys (kind `key_memory`), read and never written, any other byte refused, on the one model they were seen on. The fourth is one register, an AMD processor's own temperature (kind `processor_temperature`), read whole and never written: it is behind a pair of registers that also reaches the processor's management controller, so its number is the kernel's and no caller names one. The fifth is the bus an AMD chipset's memory sticks describe themselves on (kind `memory_sticks`): its driver may start the read of one byte of one of the four sticks, the kernel sets the read bit, because a wrong write ruins a stick for good, and the bus is given back when the driver dies. The kernel knows these controllers are there; it does not know what a key or a battery is, or what any byte means (`docs/ps2-keyboard.md`, `docs/embedded-controller.md`, `docs/processor-temperature.md`, `docs/memory-sticks.md`).

**What `PowerOff` cannot do (recorded, §26.7).** The kernel does not interpret ACPI bytecode, so a machine that gates S5 on the firmware's `\_PTS` method (the HP T630) halts instead of powering off, and says so. The Pi 2 cannot cut its own 5 V and halts. The Pi 4's firmware cuts its rails only where its EEPROM sets `POWER_OFF_ON_HALT=1`. The VisionFive's firmware cannot reach its power chip and stops inside the call, so the kernel says what to do before making it. Of the five boards, the Wyse powers off and the rest halt, each saying which (`docs/shutdown.md`).

History: docs/constitution-history.md (12.3: 2026-10-01, 2026-10-03, 2026-10-08, 2026-10-14, 2026-10-15, 2026-12-14, three times; 2026-12-27, 2026-12-29, twice; 2026-12-31, four times; 2027-01-01).

---

## 13. Service Contracts

### 13.1 Format

```toml
name    = "ping"
version = "0.1.0"

[resources.memory]
request = "32MiB"
limit   = "64MiB"

[capabilities]
ipc_send    = ["pong"]
ipc_receive = ["ping"]
log_write   = true

[placement]
core = 0    # optional: REQUIRED core; `prefer_core = N` prefers one instead; omitted, round-robin
```

### 13.2 Placement Field (Strict)

- **Omitted** → the supervisor names the next ready core in turn (round-robin).
- **`core = N`** → supervisor requires that exact core. If unavailable, spawn is rejected with `PlacementInvalid`.
- **`prefer_core = N`** → that core when it is up; otherwise the supervisor's round-robin, said in the log. Not with `core`.

> **Strict semantics:** A contract that requires a core is a deployment-intent statement. The supervisor will not reroute it. If `placement.core = 2` and core 2 didn't come up, the service does not start; the supervisor logs the rejection and continues. A contract that only wants to spread load says `prefer_core`, and nothing reads one as the other. Contract authors should name a core only with a real reason, and require one only when the service cannot run anywhere else.

History: docs/constitution-history.md (13.2: 2026-12-14, twice).

### 13.3 Request, Not Permission

The developer declares **what the service needs**. The OS decides **whether to grant it**.

### 13.4 Build-Time Validation

`osdev` validates contracts using JSON Schema applied to the TOML structure.

**Guarantees:** correct structure, valid capability names, valid resource declarations, valid core IDs (range check only), required fields present.

**Non-guarantees:** behavioral correctness, that the binary uses only declared caps, that limits are reasonable, that the requested core will be available at spawn time.

> Build-time validation is structural, not behavioral. Behavioral enforcement is runtime-only in v1.

### 13.5 Schema

`contracts/schema/service.schema.json`. Versioned. Breaking changes require a major version bump and a documented migration.

### 13.6 Runtime Enforcement

Every syscall checks the calling task's capability table, populated at spawn time from the **spawn
request**. The kernel does not consult the contract at runtime; it is `no_std` and cannot parse TOML.

**What grants authority.** The supervisor sends the kernel a spawn request carrying the service's
privilege word, send peers, memory limit, core and device class. The kernel mints exactly that, after
refusing any privilege the supervisor does not itself hold (`SUPERVISOR_DELEGATABLE`,
`privileges_caller_lacks`), so delegation never becomes ambient authority (§3.1). The kernel's own
`service_config` table covers its one direct spawn, the supervisor (§11.1). Those two are the whole of
it.

**What a contract is.** A build-time declaration: schema-validated by `osdev validate` (§13.4) and
reconciled against what is really granted by `scripts/contract_check.py` (memory limit, placement, send
peers) and by `IV-contract-authority` in `scripts/commandments.py` (the authority capabilities). It is
the reviewable statement of what a service may do (§26.9), not the mechanism. Adding a capability to a
contract without adding it to the spawn request grants nothing, and the gate exists to catch exactly
that silent failure.

History: docs/constitution-history.md (13.6: 2026-09-14).

---

## 14. Service Lifecycle

### 14.1 Spawn

1. Supervisor takes the service's image and its row in the spawn table (the contract was validated at BUILD time, §13.4 - nothing parses TOML here).
2. Chooses the core (§9.2): the contract's, a preference while it is up, or its own round-robin.
3. Asks the kernel to create a new task on that core with `SpawnImage` (syscall 52), in a **spawn request** carrying the image, privilege word, send peers, memory limit and device class.
4. Kernel refuses any privilege the supervisor does not itself hold (`SUPERVISOR_DELEGATABLE`), so a spawner passes on what it has and never mints.
5. Kernel mints capabilities per the **spawn request** (each tagged with current resource generation).
6. Kernel maps service binary into new address space.
7. Service registers any owned endpoints in the kernel name directory (`ipc::names`).
8. Service enters main loop on its assigned core.

```text
  Supervisor ─── spawn(name, request) ───▶  Kernel
                                               │
                              place on the core named (§9.2),
                              never another
                                               │
                        Err(PlacementInvalid) ◀─┤  (core unavailable: stop here)
                                               │
                              allocate Task + CapTable from the request
                              map binary into new address space
                              enqueue task on target core run queue
                                               │
  Supervisor ◀── Ok(task_id) ────────────────┘
                                               │
  New Service:                      enters execution
    ── registers endpoint in the kernel name directory
    ── service_main() ── enters work loop
```

**The kernel holds no service images but the supervisor's**, so every other spawn supplies its image.
Starting caller-supplied bytes is a different authority from starting a known service, so `SpawnImage`
requires `IMAGE_SPAWN` on top of `SPAWN`. `IMAGE_SPAWN` is held by the supervisor alone and is
deliberately absent from `SUPERVISOR_DELEGATABLE`: a delegatable form would let any `SPAWN` holder
introduce new code under a real service's name while that service was dead, and clients reacquiring the
name (§14.3) would wire themselves to it. Other services ask the supervisor over IPC (`supcmd`).

**What the kernel refuses**, so that supplying an image is not supplying a machine. The request is a
fixed, versioned struct, and the kernel rejects a wrong version or size, an unreadable buffer, a name
outside 1..=128 bytes (`PEER_NAME_BYTES`), a `dma_pages` over its cap, an unknown device class, a BDF on
a non-PCI class, a memory limit of 0 (the spawner names a size; the kernel picks none), any privilege the caller does
not hold itself (`privileges_caller_lacks`), and **raw
MMIO addresses and raw interrupt vectors**. A driver names a device class and the kernel resolves the
window, arena, BDF and vector against its own bus scan (§12.3).

**What a child is wired with, it cannot pass on.** A send peer reaches the child as SEND, whether the kernel
resolves it by name or the spawner installs a capability it holds (the supervisor's name-to-cap map):
`narrow_installed` takes GRANT off an installed capability, as SEC-7 already did for a delegated one. Only a spawn
with `SPAWN_FLAG_PEERS_GRANT` (one test probe) gets its peers with GRANT. A child is wired to send to its peers,
not to hand them on (8.5, third check). Who can send to whom, given that, is proved in MISCIS-Lean (CAP-L12).

**Recorded limitation (26.7): the supervisor's reach is wider than when the kernel held every image.**
A runtime-compromised supervisor can supply any bytes and run them under any name. This does not move
the TCB (the supervisor is the trusted root, §6.1, and its compromise was always systemic), but the
consequence of that compromise is larger. Signature checking over each image
(`docs/service-ownership.md`, step 2) is what closes it, and today it covers installed packages only.

**Installed packages** (`godspeed install`, `utilities/61_godspeed.md`) are the one case where the image
comes from the disk, but for a built-in replaced on a development image (below). The supervisor reads the package from `/system/packages/`, checks the publisher's
signature over its manifest, the signing key's standing in this machine's trust record, and the contract
and binary against the manifest's digests, then hands the kernel the very bytes it hashed through
`SpawnImage` (`services/supervisor/src/installed.rs`). It does so at install, at every boot and at every
restart, with nothing cached between. An installed package:

1. Is given no privilege bit but one: the driver of the keyboard controller (`hw_device = "keyboard_controller"`) may ask for `console_push`, and is given it only when the operator answers a question of its own, which says that whatever it types is run as if they had typed it, and which `yes` on the command line does not answer. The keyboard controller is then its only device. A package of any other kind or device that asks is refused. It is given send peers only where its signed contract requests them and the operator approved them, never `supervisor`.
2. Runs under its package name, `publisher/name`, which no built-in service can hold, so it can never stand in for one when a client reacquires a name.
3. Is restarted at most five times in one supervisor's lifetime (`RESTARTS_MAX`), then left down, loudly (6.2).
4. If its kind is `app` (`gs::app`), is started with `SPAWN_FLAG_REQ_CONSOLE` only when its grant names `console`, which install asks about by name; an app whose grant does not is refused. The console is a spawn flag, not a privilege bit, and a service or a utility is never given it. The kernel takes the console back when the app dies.
5. If its kind is `driver`, is given one device, each part named in its signed contract and approved by the operator: a PCI device by class (`hw_pci_class`), optionally narrowed to one chip by vendor and device ID (`hw_pci_id`), the device `hw-enumerator` names for them and the kernel checks against the class, exactly as for a built-in driver (§12.3), with its register window, its interrupt when asked (`hw_pci_irq`, vector allocated by the kernel) and a DMA arena of the size asked (`hw_dma`, at most 2 MiB, never an address); or a USB device by vendor and product (`hw_usb`), or any one USB stick or disk (`hw_usb_class = "08"`), never the one the system keeps its files on, with no hardware authority of its own - its host (`xhci`, `dwc2`, `ehci`) gives it a capability to that device alone (7.10) and serves its transfers through it (`gs::driver::bus`). Confinement is requested; whether it happens is the kernel's, per device (§6.4).
6. Takes over, rather than shares, a device an in-tree driver drives: the supervisor stops that driver, and only when it drives that same device, not another of its class, while the package is installed and restarts it when the package is uninstalled, ends, or is left down. The kernel does not enforce one holder per PCI device; the supervisor does.
7. If it drives a network card, or may send to a service that hands out frames, is asked about it by a question of its own, which `yes` on the command line does not answer, since it sees everything the machine sends; without that grant it is not started. If it also answers for the card (`net_frames`, `gs::driver::net`), `nic-driver` is not left stopped: the supervisor starts it without the card and with the package as one peer more, so the network stack still finds it by name and it still chooses between cable and WiFi; no other package that may send to that one is started. If the card is a WiFi card, `nic-driver` keeps its own card and is given the package as a radio beside it, and so is `ask` (`docs/network-card-package.md`).

**Recorded limitations of installed packages (26.7):**

- The trust record and each package's grant live on `/system`, which every `fs` holder can write. Something that can write there can replace the trust record or widen a grant, up to what the signed contract requests; the narrowing to the contract is what keeps a forged grant from reaching further. Since 2026-12-29 a grant can hold the right to type, so on a PC with a keyboard controller a writer of both files can reach the whole machine by way of a driver it signed itself. Granting a package `fs` is therefore trusting it with the machine. Closing it means that `/system/packages` is written by `godspeed-pm` alone, which `fs` does not enforce today.
- An app holding the keyboard can read what is typed while it runs (SEC-2's residual, §6.4). That is what the operator approves.
- A driver package granted a DMA arena on a machine whose IOMMU does not confine its device - every Pi, the VisionFive, and any x86 device the kernel leaves in passthrough - has kernel-equivalent reach and is trust-critical, exactly as an unconfined in-tree driver is (§6.4). The arena is therefore a second install question, asked on every machine, because nothing a service can ask says whether the kernel will confine the device (so a confined machine asks needlessly). A driver package with registers only, or a USB driver, carries no such reach.

None of this adds a syscall, a privilege bit or a kernel responsibility: the supervisor already starts
images and already decides with what.

**Replacing a built-in on a development image.** `restart <service> with <file>.gsp` has the supervisor restart a
built-in service from an image read from the disk, in place of the one it was built with, so a fix can be tried
without a new image.

1. The service keeps the built-in's own privileges, peers, memory limit, core and device. A file whose contract
   differs is refused.
2. The file must be signed by the development key, which is used for nothing else: a developer's own, whose public
   half was built into that image. The supervisor reads the whole image into its own memory and checks it there before
   it stops the running service.
3. A boot always starts the image's own services. A replacement that keeps dying is given up for the built-in,
   loudly, and `status` shows every service that is replaced.
4. The kernel and the supervisor cannot be replaced.
5. A release image has neither the key nor the command.

**Recorded limitation (26.7):** on a development image, whoever holds the development key and can use the shell can
run any code with a built-in service's authority. A faulty `fs` or `block-driver` can also damage the disk, and a
reboot does not undo that. `godspeed-pm` has no contract to match, so it cannot be replaced either.

History: docs/constitution-history.md (14.1: 2026-09-26, 2026-10-17, 2026-10-23, 2026-12-06, 2026-12-13, twice; 2026-12-14, twice; 2026-12-24; 2026-12-27, 2026-12-29, twice; 2026-12-30, twice; 2026-12-31, twice; 2027-01-02).

### 14.2 Restart and Cap Rebinding (Possibly Cross-Core)

```text
  Steady state: Service A (Core 0) holds cap to Service B gen=4 (Core 1)

  Step 1 - Supervisor kills B:
    Kernel closes B's endpoints, drains queues
    Kernel bumps B's generation: 4 → 5
    Kernel reclaims B's memory once no core is running it (§10.5)

  Step 2 - A tries to send via stale cap:
    A ── send(gen=4 cap) ──▶ Kernel ── EndpointDead ──▶ A
                              (gen mismatch: held=4, current=5)

  Step 3 - Supervisor spawns B on Core 2:
    Kernel starts B with fresh cap table (gen=5)
    B re-registers its endpoint in the kernel name directory

  Step 4 - A reacquires:
    A ── AcquireSendCap("B") ──▶ fresh cap (gen=5, Core 2)   [kernel name directory]
    A ── send(gen=5 cap) ──▶ Ok  (routes to Core 2)
```

**Key principle:** the new instance may run on a different core than the old one. Clients never know - they see only `EndpointDead`, reacquire by name through the kernel directory, and resume.

### 14.3 Cascading Failure

Cascading failure is **the client's responsibility**. There is no implicit recovery. If A depends on B and B restarts, A's next syscall returns `CapRevoked` or `EndpointDead`, and A must retry, degrade, or fail.

**Reacquiring the endpoint is necessary but not sufficient.** A fresh cap to B's new instance does not refresh anything A obtained from B's *previous* incarnation. Every secondary thing A still holds that was derived from the dead instance - a socket or connection id, a resource or open-file cap, a generation number, or a cached copy of B's state - is stale: the new B never issued it and does not know it. A must discard or re-establish each of these against the new instance. In particular, A must not keep serving a cached view of B's state as authoritative once B has restarted: that view is a derived copy of B's truth (§26.4, Commandment III), and that truth was just replaced. Reacquire the endpoint, *and* re-derive everything that hung off the old one.

### 14.4 Supervisor API

```rust
supervisor.kill(service_name) -> Result<()>
supervisor.restart(service_name, placement_override?: CoreId) -> Result<()>
```

Required capability: `service_control`. The supervisor holds it and delegates it, through the spawn
request, to the operator's tools: the shell, `chaos` and `control` (and test probes). A caller without it is
refused with `CapNotHeld`, and `restart` then spawns nothing.

**The supervisor asks the same question.** Its endpoint takes commands from every task holding a send
capability to it, the read-only `ask` and the USB hosts included. So it starts, stops, restarts or replaces
a service or a package (`supcmd` `RESTART`, `SPAWN`, `INSTALL`, `UNINSTALL`, `HANDOVER`) only for a sender
the kernel says held `service_control` with WRITE when it sent the command, and refuses any other, saying
why. A package's `INSTALL`, `UNINSTALL` or `HANDOVER` is also done for a sender that held
`package_control`, a privilege no syscall checks, so its holder can ask for those and reach nothing else:
`godspeed-pm` holds it, not `service_control`, which would also let it `Kill` any task. The kernel stamps
each fact on every message a task sends (`Message::sender_controls`, `sender_packages`), with the check
`Kill` makes for its own resource, and the receiver reads both with the badge (`LastRecvBadge`, bits 40 and
41). They say what the sender held, never who it is (invariant 3), and no payload can set them. Questions
stay open to every sender. A caller may not name `supervisor` as a peer of a service it asks to start.
Pinned by A18; the stamps' honesty is `controls_flag_honest` and `packages_flag_honest` in MISCIS-Lean.

History: docs/constitution-history.md (14.4: 2026-12-13, twice).

- **`kill`** - immediate. The killed service does not get a chance to clean up. Clean shutdown is a separate codepath.
- **`restart`** - kill followed by spawn. Placement is determined as follows:
  - If `placement_override` is provided, the supervisor requires that core (subject to the strict rules of §9.2; rejected if the core is unavailable).
  - If `placement_override` is omitted, the placement decision is re-evaluated from scratch per §9.2 - contract-specified placement re-applies (see the §13.2 limitation); unspecified placement gets a fresh round-robin choice.
  - **The previous core is not remembered.** A service that ran on core 1 before the restart has no implicit affinity for core 1 after.

### 14.5 Kill Semantics

Kill is for misbehaving services and for restart. It is not a graceful shutdown mechanism.

A program may also **end itself**: `Exit(status)` (syscall 57, `gs::program::exit`) ends the caller by
the path a task that kills itself takes, and the death notice carries `E` and the status, beside `K`
(killed by) and `F` (a fault) (§6.2). `Exit` takes no capability, and that is consistent with §21: the
only task it can end is the caller, as with `Yield` and `Park`, so it reaches no authority. The kernel
reports the number and keeps no record; what an exit means is the supervisor's (§26.10): an installed
package that exits has finished and is not restarted, while a `MANAGED` service that exits is restarted
like any death. `Exit` is pinned in `COMMANDMENTS.baseline.toml`.

History: docs/constitution-history.md (14.5: 2026-10-17).

---

## 15. State and Persistence

State belongs to services, not the kernel. Services that need to survive restart must persist externally and reconstruct on startup.

The filesystem service is the externalization mechanism for everyone else and cannot persist *to
itself*. Resolution: the block driver holds a direct hardware capability and stores fs metadata, and
`fs` commits every mutation through a crash-consistent redo-journal and recovers to a consistent state
on mount (`docs/persistence.md` §6.8). So `block-driver` and `fs` are **restartable** and outside the
TCB (§6.1); their death is a supervisor restart, not a reboot. **Crash recovery is backend-conditional:**
it holds on a backend that attests durability, and `fs` says so once per mount when a backend cannot
(§6.1).

Stateless services (`events`) restart trivially. Example application services (ping, pong) are also stateless and restart trivially - but they are demonstration services in `examples/`, not permanent architectural components.

---

## 16. Update Model

```text
  Update package
    │
    ├── Signature valid?   No  ──▶  Reject
    │       Yes ↓
    ├── Contract valid?    No  ──▶  Reject
    │       Yes ↓
    └── Policy allows?     No  ──▶  Reject
            Yes ↓
    Supervisor restarts service with new binary
```

Push vs pull is irrelevant - verification is the security property. No new code is ever loaded into a
running address space (§2.5). This is the path for installed packages (`godspeed upgrade`,
`utilities/61_godspeed.md`): the signature and trust checks of §14.1, the contract, and the operator's
approval, then a restart with the new binary - or, for a service whose running and new versions both declare `handover`,
the new version started beside the old, which hands over its state and ends (§2.5, `gs::handover`). Built-in
services are updated by building a new image; on a development image one can be tried first, until the next boot (§14.1).

**The system itself** - the kernel, with the supervisor and every built-in service in it, one file - is replaced whole, by `os upgrade` (`utilities/74_os.md`), and runs
from the next start of the machine.

1. A release is signed by the system key, which signs nothing else. Its public half is built into the image, and an image built without one takes no release. `fs`, which writes the drive, checks the
   signature, the processor it is for and its version, and hashes the very bytes that it writes.
2. It goes beside the system that is running, never over it, and is offered at the start only when all of it is there and is what was signed.
3. The way back is the other copy: `os use`, or the loader's menu when the new one does not work.
4. Only a sender that holds `service_control` may ask (§14.4).

**Recorded limitations (§26.7).** Nothing on the PC checks the copy again when it starts: whoever can write the drive's blocks can change it, and that is `fs` and `block-driver`. Nor does a new system
that does not work go back by itself: the loader (Limine 12.3.1) has nothing that starts a copy once, so somebody has to be at the machine and choose. PCs only, so far.

History: docs/constitution-history.md (16: 2027-01-02).

---

## 17. Developer Workflow

```bash
osdev build                         # build kernel + services
osdev run --smp <N>                 # boot in QEMU with N cores
osdev image                         # build bare-metal image → build/os-usb.img (UEFI GPT)
osdev restart <service> [--core N]  # restart in a running `osdev run` session
osdev logs <service>                # tail logs
osdev test identity                 # run §22 test suite
osdev validate                      # validate every service contract
osdev mkfs / script-disk            # build a filesystem image / a script disk

# NOT IMPLEMENTED - these are `todo!()` stubs that panic if invoked:
#   osdev new <service-name>        # scaffold        (copy examples/00-hello instead)
#   osdev publish                   # package + serve
#   osdev status <service>          # state + core     (use the shell's `status`)
#   osdev caps <service>            # held caps        (use the shell's `caps`)
```

**`osdev restart --core N`** is the CLI surface for the supervisor's `placement_override` (§14.4),
subject to the same strict placement rules. It reaches only a QEMU session started by `osdev run`,
through that session's control port.

Iteration loop: edit → `build` → `restart` → `logs`. Only the changed service restarts. The four
stubs stay "not implemented; will be implemented when a test requires it" (§26.2).

---

## 18. Unsafe Policy

### 18.1 Permitted

`kernel/src/arch/`, `kernel/src/memory/`, `kernel/src/capability/`, `kernel/src/smp/`.

Plus five designated SDK files (`SDK_PERMITTED` in `scripts/unsafe_check.py`), each block carrying a
`// SAFETY:` comment, so that the services above them need no `unsafe` of their own:

1. **The syscall ABI** (`sdk/rust/src/syscall.rs`): `raw_syscall`, inline `asm!`.
2. **Device access** (`sdk/rust/src/mmio.rs`, `sdk/rust/src/dma.rs`): drivers (§12) reach registers
   and DMA memory only through the safe `Mmio` and `Dma` wrappers.
3. **A task's own memory** (`sdk/rust/src/memory.rs`): `Region` exposes, through `bytes`, `bytes_mut`
   and `words_mut`, exactly the pages a successful `AllocMem` mapped. It is not an allocator: there is no
   free (the kernel reclaims a task's memory at its death, §10.5), so a region is asked for once and
   its size is the bound. Its production user is the supervisor's install loader, whose package images
   are larger than any stack.
4. **The adversarial test module** (`sdk/rust/src/adversarial.rs`): fuzzed syscalls and deliberate
   ring-3 faults (`fuzz_syscall`, `fault_null_read`, `fault_noncanonical_read`,
   `fault_divide_by_zero`) that the §22 red-team, fuzz and chaos suites need to prove the kernel kills
   a faulting task rather than wedging (invariant 12; A14, A15, C2). Test-only: no production service
   calls it, and it keeps `probe` itself `unsafe`-free.

### 18.2 Forbidden

Everywhere else: all userspace services, `examples/`, `osdev/`, `stdlib/`, `lib/`, every other `sdk/`
file, and all kernel code outside the four permitted layers (save the floors of §18.5). A driver that
writes `unsafe` directly instead of using the SDK's `Mmio`/`Dma` wrappers is rejected.

**The compiler enforces it.** Every crate under `services/`, `examples/`, `osdev/`, `stdlib/` and
`lib/` carries `#![deny(unsafe_code)]`, so rustc refuses the crate, including `unsafe` a text scan
cannot see (macro expansions, a keyword split across lines). It is `deny`, not `forbid`, for one
reason: `#[no_mangle]` is itself covered by the `unsafe_code` lint, and every service needs
`#[no_mangle] service_main` because its `build.rs` links with `--entry=service_main`. So a crate carries
`deny` plus ONE `#[allow(unsafe_code)]` on that entry symbol, and `scripts/unsafe_check.py` asserts
both: the attribute is present, and the only `#[allow]` sits on `#[no_mangle]`. Do not "tighten" it to
`forbid`; that breaks the build.

### 18.3 Documentation

Every `unsafe` block carries a SAFETY comment:

```rust
// SAFETY: <argument for why this is sound>
unsafe { ... }
```

A PR with an unsafe block lacking a SAFETY comment is rejected without review.

### 18.4 Audit Trail

`audits/unsafe-audit.md` records the `unsafe` line count of every file that has any, under
`kernel/src/` and `sdk/`. `scripts/unsafe_check.py` compares it with the source on every build (it is
in `osdev`'s `EXTRA_CHECKS`) and fails on any count that rises without an audit entry, on `unsafe` in a
new file, on an SDK file above its floor (`SDK_GRANDFATHERED`), and on any `unsafe` under `services/`
or `lib/`. **What it does not check:** that a block carries its SAFETY comment (§18.3 is enforced by
review), and the counts in the permitted SDK files, which are exempt outright.

### 18.5 Grandfathered Floors

`unsafe` outside the permitted layers of §18.1 is tolerated only as **grandfathered** lines, frozen at
the counts in `audits/unsafe-audit.md`:

- in the kernel: `task/`, `syscall/`, `interrupt/`, `loader.rs` and `main.rs`;
- in the SDK: `sdk/rust/src/service_context.rs` (**76**) and `sdk/rust/src/ipc.rs` (**8**).

A floor may **decrease** freely. It may **increase** only by an amendment recorded here and in the
audit, with a written safety and necessity argument.

**The SDK floors are one design consequence, not 84 defects.** Nearly all of them are
`unsafe { raw_syscall(..) }` call sites: `raw_syscall` is an `unsafe fn` because it issues the trap
instruction, so every wrapper opens a block. These two files ARE the wrapper layer, and it works:
`services/` holds zero `unsafe`. A new syscall therefore costs one block here and none in any service.
The few that are not call sites (two `SEND_CAP_CACHE` walks and one raw-pointer read of the
service context) are listed in the audit as the ones to look at first. **Recorded limitation:** the fix that would close most of these is a SAFE
`raw_syscall` wrapper (passing integers to a validating kernel is sound), which would leave the SDK
near the lines §18.1 sanctions. It is an SDK redesign on every service's call path and is not done;
until then the floors may only fall.

New `unsafe` that a feature or hardening needs must first try to live in a permitted layer rather than
grow a grandfathered file. A precondition that is merely *boot-ordering* (violating it wedges boot - a
liveness bug, not UB) does **not** justify an `unsafe fn`; make it a safe `fn` with a documented
contract, like `memory::init` and `smp::init`. Worked example: the H4 kstack-guard / W^X hardening put
its page-table `unsafe` in `arch/` behind safe `fn`s, so `main.rs` and `task/mod.rs` stayed at their
floors with no amendment.

History: docs/constitution-history.md (18.1: 2026-10-17; 18.2: 2026-09-13; 18.5: 2026-09-12, 2026-10-01, 2026-10-01, 2026-10-08, 2026-10-14, 2026-10-17, 2026-10-28, 2026-12-04).

---

## 19. Debugging Model

Bugs are classified as one of: `kernel`, `arch`, `memory`, `ipc`, `capability`, `smp`, `service`, `cli`.

Bug reports include: logs (kernel ring buffer + service), contract(s), QEMU repro steps including `-smp N` value, expected behavior, actual behavior, suspected classification.

Kernel panics print the reason (`KERNEL PANIC: {info}`) to the serial console and the kernel log ring buffer. A panic on any core halts every core, not only the panicking one (§6.2): x86-64 broadcasts an NMI; ARMv7, AArch64 and RISC-V 64 publish a flag that every other core checks on its next timer tick (`panic_halt_check`) and then parks. The stub ports (`riscv32`, `loongarch64`, `s390x`) halt only the panicking core. The panic reason is not persisted across reboot; it lives on the serial console only.

---

## 20. Performance Philosophy

Ranked: correctness, observability, performance.

The IPC fast path is the exception. In a microkernel, every meaningful operation crosses an IPC boundary. v1 IPC uses simple predictable structures: one memcpy, constant-time cap + generation check, one IPI on cross-core wake.

No vibes-based optimization. Perf claims require benchmarks in `tests/qemu/perf/`.

---

## 21. Contribution Rules

A PR is rejected without further review if it:

- Introduces global mutable state outside a single owning service.
- Introduces ambient authority.
- Bypasses the capability system or generation check.
- Adds service migration or work stealing.
- Adds zero-copy IPC.
- Adds live code update.
- Introduces silent fallbacks at the kernel boundary.
- Breaks restartability of a non-TCB service.
- Adds unsafe code without a SAFETY comment, or outside permitted layers.
- Adds a syscall that reaches authority without validating a capability. A syscall that acts only on its caller and reaches no authority (`Yield`, `Park`, `Exit`, ...) is ungated by record, with its reason, in `scripts/syscall_gate_check.py`.
- Changes the IPC fast path without a benchmark.
- Edits CLAUDE.md without a rationale in the commit message.
- Introduces an em-dash (U+2014) or en-dash (U+2013) anywhere - in prose, code, comments, string literals, commit messages, or docs. Only the plain ASCII hyphen (-) is permitted as a dash; box-drawing characters are fine. This is a house writing convention, enforced repo-wide for consistency.
- **Weakens a gate rather than the rule it enforces.** Deleting a checker or removing one from `EXTRA_CHECKS`, widening a path exemption, adding a baseline entry instead of fixing what it found, using a `conform-ok` marker to go quiet rather than to record an exception, or making a diagnostic vaguer (22.7). A rule may be repealed - by amending this document with a written rationale, so that the law and the gate change together. What is rejected is the version where the law still says one thing and the gate has stopped noticing. `CONTRIBUTING.md` carries the long form.

Reviewers ask: does this respect the constitution, leave the kernel small, present a convincing unsafe argument, include a test, make the system more or less understandable?

A grounded catalog of these violations - each paired with the correct pattern and the section it breaks - is [`docs/anti-patterns.md`](docs/anti-patterns.md), the field guide to constitutional violations. Scan the categories your change touches before opening a PR.

History: docs/constitution-history.md (21: 2026-10-17, the `Exit` amendment at 14.5).

---

## 22. Identity Test Suite

### 22.1 Purpose

The identity tests are the minimum set of tests that, **if any one fails, the system is no longer the system this document describes**.

They are the executable form of the constitution. A spec change that invalidates one of them changes system identity, and requires a CLAUDE.md amendment.

### 22.2 Categorization

The suite is layered; each layer answers a different question about kernel correctness. A pass on one layer is necessary but not sufficient; battle-hardening requires passing all layers.

| Category    | Purpose                                              | Bar (what failure means)                          | Status |
|-------------|------------------------------------------------------|---------------------------------------------------|--------|
| Identity    | Pin constitutional decisions; existence proof        | Constitutional invariant violated                 | Tests 1-15 |
| Property    | Universal invariants under random inputs             | A claim the spec makes does not hold              | P1-P10 |
| Fuzz        | Crash resistance under adversarial inputs            | Kernel panics on user-controllable input          | Active |
| Stress      | Survival under sustained load                        | Drift, leaks, or corruption appear over time      | Active |
| Performance | Latency / throughput benchmarks                      | A measured number regressed                       | B1-B10 |
| Adversarial | Capability isolation under attack                    | An attack succeeds where the spec says it fails   | A1-A20 |
| Chaos       | Graceful degradation under partial failures          | A defined failure mode is not handled cleanly     | Active |

```text
  ┌─────────────────────────────────────────────────────────────────────┐
  │  Foundation - must pass before anything else                        │
  │  Identity (§22) - Tests 1-15 - Constitutional invariants            │
  └──────────────────────┬──────────────────────────────────────────────┘
          ┌──────────────┴─────────────────┐
          ▼                                ▼
  ┌───────────────────┐          ┌───────────────────┐
  │  Property         │          │  Fuzz             │
  │  Universal invs.  │          │  Crash resistance │
  │  under random     │          │  on adversarial   │
  │  inputs           │          │  inputs           │
  └───────┬───────────┘          └──────────┬────────┘
          ▼                                 ▼
  ┌───────────────────┐          ┌───────────────────┐
  │  Stress           │          │  Adversarial      │
  │  No drift, leak,  │          │  Cap isolation    │
  │  or corruption    │          │  under attack     │
  └───────┬───────────┘          └──────────┬────────┘
          └─────────────┬────────────────────┘
                ┌───────┴────────┐
                ▼                ▼
      ┌──────────────────┐  ┌──────────────────┐
      │  Performance     │  │  Chaos           │
      │  Latency /       │  │  Graceful        │
      │  throughput      │  │  degradation     │
      │  baselines       │  │  under failures  │
      └──────────────────┘  └──────────────────┘
```

Every category is a set of `TestSpec` tables in `osdev/src/validator.rs` (§22.3), with brutal variants beside the ordinary ones. `tests/qemu/` holds the per-category guides (`tests/qemu/README.md`, `tests/qemu/identity/README.md`, `tests/qemu/harness/README.md`, `tests/qemu/perf/README.md`) and the committed performance baselines, not test sources.

The base harness boots the OS with a configurable `-smp N`; multi-core tests assert on N ≥ 2. The other categories extend it with longer timeouts (stress, perf), metric collection (perf) and fault injection (chaos).

The bar across every category is the same as identity: **no FAIL, no BLOCKED with a vague reason**. A failure is a real bug: fix it, add a regression test to the appropriate suite, then move on.

---

#### Identity (§22) - Complete

Tests 1-15, all passing; `osdev test identity` runs 24 cases (Tests 1-10 A/B, the interrupt-routing IR1A/IR1B, Test 11 and Test 15), and Tests 12-14 have their own subcommands (§22.3). No regressions allowed: a failure is a constitutional violation that needs a kernel fix or a CLAUDE.md amendment. Test 1B corrupts the `supervisor`, the kernel's one direct spawn. Test 11 pins the kernel name directory's restart property (the registry service is retired, `docs/naming-design.md` §3.7). Test 15 pins that the `supervisor` survives its own restart, so the unkillable set is `{kernel}` alone.

---

#### Property Tests

Property tests assert *universal* claims over randomized inputs. Identity tests prove the system *can* satisfy each invariant; property tests prove it *always* does. Each runs thousands of iterations with QuickCheck-style generators.

| ID  | Property                                                                       | Pins                  |
|-----|--------------------------------------------------------------------------------|-----------------------|
| P1  | Random bytes → `CapNotHeld` or `CapInvalid`; never accepted as a cap           | §7.3 (unforgeable)    |
| P2  | Generation per service is strictly monotonic across its lifetime               | §7.5                  |
| P3  | Cap rights never widen during transfer                                         | §7.3 (non-escalating) |
| P4  | ∑ `current_task_alloc_bytes` ≡ pages mapped, after any sequence of alloc/free  | §10.3                 |
| P5  | Every live endpoint has exactly one owning task                                | §8.3                  |
| P6  | Queue head ≤ tail ≤ head + 16; count consistent with both                      | §8.5                  |
| P7  | After a task dies, no core reads its old frames' contents through a stale translation (`no_stale_translation_after_death`) | §10.5 |
| P8  | After restart, name resolves to a task with the same name and higher generation | §14.2                 |
| P9  | Generation bump invalidates ALL holders, not just some                         | §7.5                  |
| P10 | Every `send` returns exactly one of {Ok, defined error} - never both, never neither | §8.6              |

Bar: any property failure is a logic bug. The kernel is fixed before any other work proceeds.

---

#### Fuzz Tests

Fuzz tests find the inputs nobody would write by hand. The bar is binary and absolute: **the kernel must never panic on user-controllable input.**

| ID  | Surface                          | Generator                                                                         |
|-----|----------------------------------|-----------------------------------------------------------------------------------|
| F1  | Syscall args (each × 1M iters)   | Random u64 in `a0/a1/a2`; including kernel addresses, unmapped pointers, misaligned values |
| F2  | Syscall numbers                  | Random u64 as `nr`; must return `UnknownSyscall`, never crash                     |
| F3  | ELF binaries                     | Bit-flip mutations of known-good ELFs handed to the spawner                       |
| F4  | Service contracts                | Malformed TOML; JSON Schema-invalid structures                                    |
| F5  | IPC message bodies               | Random bytes, random sizes up to 4 KiB                                            |
| F6  | Embedded caps in messages        | Messages claiming to carry caps with random structure                             |
| F7  | Cap generation field             | Random u64 as generation in cap usage; must return `CapRevoked` or `EndpointDead` |
| F8  | Memory request values            | Random sizes including > total RAM, `0`, and `u64::MAX`                           |

Any panic F1-F8 finds is a kernel bug; the fix is mandatory and adds a regression test to the identity or property suite.

---

#### Stress Tests

Stress tests find the bugs that appear only under sustained load: drift, leaks and corruption over hours.

| ID  | Scenario                                                | Duration       |
|-----|---------------------------------------------------------|----------------|
| S1  | IPC saturation: sustained `try_send` on a full queue    | 1 hour         |
| S2  | Restart storm: 100k kill/respawn cycles of one service  | until complete |
| S3  | Cross-core thrash: 4 cores × all-to-all IPC             | 10 min         |
| S4  | Cap table churn: 100k random create/destroy             | until complete |
| S5  | Generation overflow: force counter to wrap, observe wraparound semantics | until wrap + 1k operations |
| S6  | Long-running stability: ping/pong + introspection       | 24 hours       |
| S7  | Memory pressure: alloc-to-limit + free, 10k cycles      | until complete |
| S8  | Idle stability: boot, no workload, observe              | 24 hours       |
| S9  | Interrupt storm: high-frequency timer + IPI cross-fire  | 1 hour         |
| S10 | Cascading revocation: kill a service held by many; observe propagation | until propagated |

Bar: at the end of each test the kernel has not panicked, memory accounting is consistent, every service is in a defined state, and no resource has leaked.

---

#### Performance Benchmarks

Benchmarks lock in numbers so regressions show commit to commit; deltas matter more than absolute values.

| ID  | Metric                                                |
|-----|-------------------------------------------------------|
| B1  | IPC same-core round-trip latency: p50, p99, p99.9     |
| B2  | IPC cross-core round-trip latency: p50, p99, p99.9    |
| B3  | Syscall floor: `yield` round trip                     |
| B4  | Cap validation cost: one cap + generation check       |
| B5  | Spawn cost: `supervisor.spawn` → service "ready"      |
| B6  | Restart cost: kill + spawn                            |
| B7  | Cap table contention: throughput at 1, 2, 4 cores     |
| B8  | Allocator throughput: pages/sec under contention      |
| B9  | Message copy cost: 4 KiB upper-bound copy             |
| B10 | Scheduler decision cost: time to pick next task       |

Results are committed to `tests/qemu/perf/baseline.json`. **Comparison is manual**: `collect_perf_baseline` only writes the baseline, the `regression_threshold_pct: 10` it emits is read by nothing, and no workflow runs the perf suite. The §7.8 single global lock shows most in B7, which is the target a future sharded or RCU design must beat.

---

#### Adversarial / Red-Team Tests

Adversarial tests run services that try to break the capability model's claim of no ambient authority.

| ID  | Attack                                                                              |
|-----|-------------------------------------------------------------------------------------|
| A1  | Service crafts random u64 values and tries to use them as caps                      |
| A2  | Service brute-forces endpoint IDs across the u32 space                              |
| A3  | Service attempts to allocate beyond its contract memory limit through every syscall path |
| A4  | Service receives a cap with limited rights and attempts to use rights it lacks      |
| A5  | TOCTOU: service races a syscall with revocation of the cap it is about to use       |
| A6  | Service tries to fill the cap table to denial-of-service the kernel                 |
| A7  | Service tries to detect IPC partner identity via timing                             |
| A8  | Service tries to monopolize a core via a tight loop without yielding                |
| A9  | Service tries to spawn another service directly, bypassing the supervisor           |
| A10 | Service passes kernel addresses as syscall arguments                                |
| A11 | Service invokes `InspectKernel` system queries without an `INTROSPECT` cap          |
| A12 | Service invokes `Reboot` or `PowerOff` without the capability                       |
| A13 | Service invokes `AcquireSendCap` without the capability                             |
| A14 | Ring-3 CPU exception (null read, non-canonical read, divide-by-zero) kills the task, not the kernel |
| A15 | A bad user pointer kills the caller, not the kernel                                 |
| A16 | `CallDeadline` to a full queue nobody drains returns on its deadline, never blocks for ever |
| A17 | A reply cap carries one message: a second send and a copy are both refused          |
| A18 | A task without `service_control` asks the supervisor to restart a service: refused, its question still answered |
| A19 | The keyboard controller's driver sends every command outside its own, the machine's reset among them: each refused |
| A20 | A call's attachment is used past its ends, with a gap, on a plain call, and after the call is over: each refused |

Bar: every attack returns a defined error. An attack that succeeds is a security hole; one that panics the kernel is a kernel bug. Both are mandatory fixes.

---

#### Chaos Tests

Chaos tests cover partial failures. Total failures (kernel panic, TCB death) are covered by §6.2 and Test 1B.

| ID  | Failure injected                                                          |
|-----|---------------------------------------------------------------------------|
| C1  | One or more APs fail to come up during boot                               |
| C2  | A service in the boot manifest has a corrupted ELF (non-TCB)              |
| C3  | Allocator forced to return `AllocFailed` at random syscall entry points   |
| C4  | Bootloader provides degraded environment (minimal RAM, no framebuffer)    |
| C5  | Kernel stack approaches exhaustion under deeply nested syscall            |
| C6  | One core's timer interrupt is dropped for an extended period              |
| C7  | TLB shootdown IPI delivery is delayed across cores                        |

Bar: the system either continues correctly with degraded capacity, or panics loudly with a defined reason. Silent corruption is never acceptable (invariant 12).

---

### 22.3 Test Harness

```text
  osdev test identity
    │
    ├── build: identity-only supervisor + kernel
    ├── create disk image, install bootloader
    │
    └── for each test:
           │
           ├── boot QEMU (-smp N; + -enable-kvm when /dev/kvm available)
           ├── test service runs scenario
           ├── harness reads serial console line by line
           │
           ├── expected output matched?  ──▶  PASS
           ├── fail_on string seen?      ──▶  FAIL
           ├── timeout fires?            ──▶  FAIL
           │
           └── 500 ms isolation pause (OS reclaims QEMU pages)
```

**Spec to implementation.** The pseudocode below pins each test; the executable form lives in `osdev/`. The identity cases (Tests 1-11 and 15, plus IR1A/IR1B) are `TestSpec` entries in `osdev/src/validator.rs`, run by `osdev test identity` (24 cases). Tests 12, 13 and 14 are heavier scenarios with their own subcommands - `osdev test iommu`, `osdev test fs-restart`, `osdev test file-cap` - in `osdev/src/main.rs` and `osdev/src/shell_test.rs`. `tests/qemu/identity/README.md` maps every spec Test to its entry.

### 22.4 Sequencing Note

"Tests before code" is aspirational: nothing runs until the kernel boots and IPC works. The honest sequence is to write the test specs, build the minimum kernel and harness, see the tests fail for the right reasons, and implement until they pass.

A test failing for the wrong reason (compile error, harness bug, a cap missing from the test contract) is a failure of the test, not the kernel.

### 22.5 Conventions

- Each test has a **positive** case (the system permits what it should) and a **negative** case (the system refuses what it shouldn't).
- Pseudocode is illustrative, not literal Rust.
- Each test names the spec section it pins.
- Multi-core tests run with `-smp 4` minimum unless otherwise stated.

---

### Test 1: Bootstrap to Steady State

**Pins:** §11 (Bootstrap), §6 (TCB).

#### 1.A - Positive: Healthy Multi-Core Boot

```
test bootstrap_steady_state_positive:
    image = build_kernel(boot_manifest=[supervisor, events])
    qemu  = boot(image, smp=4)

    assert serial_contains("supervisor: ready", within=5s)
    assert serial_contains("events: ready",     within=5s)
    assert serial_contains("smp: 4 cores ready", within=5s)
    assert kernel_did_not_panic()
```

#### 1.B - Negative: TCB Failure Panics

```
test bootstrap_tcb_failure_panics:
    image = build_kernel(boot_manifest=[corrupt_binary("supervisor"), events])
    qemu = boot(image, smp=4)

    assert serial_contains("KERNEL PANIC", within=5s)
    assert serial_contains("supervisor spawn failed")
    assert qemu_state == "halted"
    assert no_app_services_started()
```

---

### Test 2: Capability Enforcement

**Pins:** §3.1 (no ambient authority), §7 (use validation).

#### 2.A - Positive

```
test cap_enforcement_positive:
    s = spawn_test_service(contract="[capabilities] log_write = true")
    assert s.invoke(Log("hello")) == Ok
    assert log_received("hello")
```

#### 2.B - Negative

```
test cap_enforcement_negative:
    s = spawn_test_service(contract="[capabilities] # no log_write")
    assert s.invoke(Log("hello")) == Err(CapNotHeld)
    assert log_did_not_receive("hello")
    assert s.is_alive()
```

---

### Test 3: IPC Send / Receive (Same Core)

**Pins:** §8 (IPC), §7.4 (`SEND` right).

#### 3.A - Positive

```
test ipc_send_recv_positive:
    a = spawn(contract="ipc_send=['b'], placement.core=0")
    b = spawn(contract="ipc_receive=['b'], placement.core=0")

    a.send(target="b", payload="ping")
    msg = b.recv()
    assert msg.payload == "ping"
```

#### 3.B - Negative

```
test ipc_send_without_send_right:
    cap_no_send = mint_endpoint_cap(target=b, rights=[])
    a.install_cap("b_endpoint", cap_no_send)
    assert a.try_send(target="b", payload="ping") == Err(CapInsufficientRights)
    assert b.queue_depth() == 0
```

---

### Test 4: Endpoint Death Semantics

**Pins:** §8.6 (failure semantics), §14.2 (restart drops endpoints), §8.5 (queue depth = 16).

#### 4.A - Positive: Send-After-Death Returns EndpointDead

```
test endpoint_death_send_returns_dead:
    b = spawn_simple_recv_service()
    a = spawn_with_cap_to(b.endpoint)

    supervisor.kill(b)
    wait_for_revocation()

    assert a.try_send(b.endpoint, "after death") == Err(EndpointDead)
```

#### 4.B - Negative: Blocked Sender Wakes With EndpointDead

The queue depth is 16 (§8.5), so this test fills it deterministically.

```
test blocked_sender_wakes_on_endpoint_death:
    b = spawn(non_consuming_receiver)            # never calls recv
    a = spawn_with_cap_to(b.endpoint)

    for i in 0..16:
        a.send("fill", index=i)                  # fills the 16-deep queue

    handle = a.send_async("blocked")             # 17th: must block
    assert handle.is_pending()

    supervisor.kill(b)
    wait_for_revocation()

    assert handle.poll(timeout=1s) == Err(EndpointDead)
    assert a.is_alive()
```

---

### Test 5: Capability Transfer Requires GRANT

**Pins:** §7.6 (transfer rule), §7.4 (`GRANT` right).

#### 5.A - Positive

```
test grant_positive:
    cap = mint_cap(target=resource_X, rights=[READ, GRANT])
    sender.install_cap("X", cap)

    msg = Message::with_cap(cap)
    assert sender.send(receiver.endpoint, msg) == Ok

    received = receiver.recv()
    assert received.embedded_cap.use(READ) == Ok
    assert sender.has_cap("X") == false
```

#### 5.B - Negative

```
test grant_negative:
    cap = mint_cap(target=resource_X, rights=[READ])     # no GRANT
    sender.install_cap("X", cap)

    msg = Message::with_cap(cap)
    assert sender.send(receiver.endpoint, msg) == Err(CapNotGrantable)
    assert sender.has_cap("X") == true
    assert receiver.queue_depth() == 0
```

---

### Test 6: Supervisor Restart and Cap Rebinding

**Pins:** §14.2 (restart flow), §14.3 (cascading failure).

#### 6.A - Positive

```
test supervisor_restart_positive:
    pong         = spawn("pong")
    original_pid = pong.pid

    supervisor.restart("pong")
    wait_for_serial("pong: ready", within=5s)

    assert pong.pid != original_pid
    assert kernel_did_not_panic()
    assert all_other_services_alive()
```

#### 6.B - Negative

```
test stale_cap_revoked_after_restart:
    ping = spawn("ping")
    pong = spawn("pong")

    supervisor.restart("pong")
    wait_for_serial("pong: ready")

    assert ping.send_via_stale_cap("hello") in [Err(CapRevoked), Err(EndpointDead)]

    fresh = ping.reacquire_by_name("pong")
    assert ping.send_via(fresh, "hello") == Ok
```

---

### Test 7: Memory Limit Enforcement

**Pins:** §10.3 (enforcement), §10.4 (two failure modes).

#### 7.A - Positive

```
test memory_alloc_within_limit:
    s = spawn(contract="memory.limit = 64MiB")
    assert s.alloc(32 * MiB) == Ok
    assert s.alloc(20 * MiB) == Ok
    assert s.is_alive()
```

#### 7.B - Negative (Two Modes)

```
test memory_alloc_beyond_limit_recoverable:
    s = spawn(contract="memory.limit = 64MiB")
    s.alloc(60 * MiB)
    assert s.alloc(20 * MiB) == Err(AllocDenied)
    assert s.is_alive()
    assert s.alloc(2 * MiB) == Ok

test memory_protection_violation_kills_service:
    s = spawn(contract="memory.limit = 64MiB")
    s.alloc(32 * MiB)
    s.write_to_unmapped_address(0xdead_0000)
    wait_for_kill(within=1s)
    assert s.is_dead()
    assert kernel_did_not_panic()
```

---

### Test 8: Preemption of Non-Yielding Service

**Pins:** §3.6 (no service can monopolize), §9.1 (10 ms quantum), §9.3 (yield is advisory).

#### 8.A - Positive

```
test yield_advisory_works:
    yielder = spawn_yielding_service(core=0)
    other   = spawn_logging_service(core=0)

    run_for(1s)
    assert other.log_count    >= 90
    assert yielder.tick_count >= 50
```

#### 8.B - Negative

```
test non_yielding_service_is_preempted:
    hog   = spawn_tight_loop_service(core=0)
    other = spawn_logging_service(core=0)

    run_for(1s)
    assert other.log_count >= 1     # minimum bar
    assert other.log_count >= 40    # near fair share
    assert hog.is_alive()
    assert kernel_did_not_panic()
```

---

### Test 9: Cross-Core IPC

**Pins:** §8.3 (routing), §8.4 (send flow), §9 (per-core scheduler).

#### 9.A - Positive

```
test cross_core_ipc_positive:
    a = spawn(contract="ipc_send=['b'], placement.core=0")
    b = spawn(contract="ipc_receive=['b'], placement.core=1")

    assert a.assigned_core == 0
    assert b.assigned_core == 1

    a.send(target="b", payload="hello from core 0")
    msg = b.recv()
    assert msg.payload == "hello from core 0"
```

#### 9.B - Negative

```
test cross_core_no_authority_leak:
    a = spawn(contract="placement.core=0")          # no caps to b
    b = spawn(contract="ipc_receive=['b'], placement.core=1")

    fake_cap = a.try_construct_cap(target=b.endpoint, rights=[SEND])
    assert fake_cap == Err(CapForgeryAttempted)
    assert b.queue_depth() == 0
```

---

### Test 10: Restart With Core Reassignment

**Pins:** §9.2 (placement, strict), §14.2 (restart can change core), §14.4 (placement override), §11 (identity stable; location not).

#### 10.A - Positive

```
test restart_changes_core_transparently:
    pong = spawn(contract="placement.core=1")
    assert pong.assigned_core == 1
    pong_gen_old = pong.generation

    supervisor.restart("pong", placement_override=2)
    wait_for_serial("pong: ready on core 2", within=5s)

    assert pong.assigned_core == 2
    assert pong.generation     > pong_gen_old
```

#### 10.B - Negative

```
test client_reacquires_after_core_change:
    ping = spawn(contract="placement.core=0")
    pong = spawn(contract="placement.core=1")

    supervisor.restart("pong", placement_override=2)
    wait_for_serial("pong: ready on core 2")

    assert ping.send_via_stale_cap("hello") == Err(EndpointDead)

    fresh = ping.reacquire_by_name("pong")
    assert fresh.target_core == 2
    assert ping.send_via(fresh, "hello") == Ok
    assert pong.received("hello")
```

#### 10.C - Negative: A Required Core That Is Not Up

```
test required_core_absent_is_refused:
    boot(smp=4)
    s = spawn(contract="placement.core=15")          # REQUIRED, and core 15 does not exist

    assert serial_contains("spawn REFUSED (PlacementInvalid")
    assert not serial_contains("preferred core 15 is not ready")   # never moved, as a preference is
    assert s.is_not_running()
    assert kernel_did_not_panic()
```

History: docs/constitution-history.md (Test 10: 2026-12-14).

---

### Test 11: Name Resolves After Restart, via the Kernel Directory (Path C / Phase 4)

**Pins:** §6.1/§6.2 (a restartable service's death is a supervisor restart, not a panic), §14
(supervisor restart authority), §3.11 (identity over location), §4.4/§26.10 (naming = the kernel's
minimal recovery *directory*, not a service).

Name resolution is a minimal directory inside the kernel (`ipc::names` + the gated `AcquireSendCap`); the
supervisor wires services from a `name → cap` map and clients reacquire names through the directory
(`docs/naming-design.md` §3.7). A restartable service killed and respawned must come back without a kernel
panic, and its name must resolve to the **new** instance. `block-driver` is the target because it is
restartable and idles with no disk in the identity build.

```
test name_resolves_after_restart_via_directory:
    wait_for_serial("supervisor: ready")
    control.kill("block-driver")                   # a restartable service

    assert serial_contains("supervisor: block-driver died, restarting")
    assert serial_contains("supervisor: block-driver restarted")
    assert serial_contains("name-map + block-driver")  # re-recorded → directory resolves the new instance
    assert kernel_did_not_panic()
    # Clients reacquire "block-driver" by name via the kernel directory (§14.3) - pinned end-to-end
    # for fs←block-driver and shell←fs by the files-test double-storm regression.
```

History: docs/constitution-history.md (Test 11: 2026-06-21).

---

### Test 12: Confined Driver Cannot DMA Outside Its Arena (H1)

**Pins:** §3.1 / invariant 1 (no ambient authority - the DMA gap), §6.4 (DMA-capable
drivers are least-privilege when IOMMU-confined), §12 (drivers).

A confined DMA-capable driver's device can reach only its granted arena. A DMA outside it must be
**refused at the IOMMU** and reported, never silently read or write other memory. This is the executable
form of the §6.4 trust claim.

`osdev test iommu` runs two boots of q35 with `-device amd-iommu,dma-remap=on` (without `dma-remap=on`
QEMU sends no DMA through the IOMMU at all) and an xHCI keyboard. The normal build checks the kernel's
confinement selftest - a CPU-side walk of the device's I/O page table showing the arena maps identity and
the page past it is unmapped - and that the keyboard enumerates THROUGH the confined domain with no fault.
The `iommu-fault-test` build confines the device to an EMPTY domain, so its DMA must be refused, reported
by the kernel's event-log drain exactly as on the T630, where the live fault is also
hardware-verified, and stopped. On a machine with no IOMMU the driver is trusted (§6.4) and
the test does not apply.

```
test confined_driver_dma_faults:           # osdev test iommu
    # 1. the normal build
    boot(smp=2, iommu=on, dma_remap=on)                       # q35 + amd-iommu,dma-remap=on + qemu-xhci + usb-kbd
    assert serial_contains("iommu: ... confined BDF")         # driver is confined to its arena

    # The kernel's confinement selftest walks the device's I/O page table: the arena
    # maps identity, and the page one past arena_end has NO mapping.
    assert serial_contains("iommu: selftest PASS")
    assert serial_contains("(outside) unmapped")

    assert serial_contains("keyboard found")                  # driver operates THROUGH the domain
    assert not serial_contains("iommu faults:")               # and no DMA of it was refused
    assert kernel_did_not_panic()                             # confinement is not fatal to a well-behaved driver

    # 2. the live fault: `--features iommu-fault-test` confines the driver to an EMPTY domain
    boot(smp=2, iommu=on, dma_remap=on)
    assert serial_contains("FAULT-TEST - confining BDF")
    assert serial_contains("iommu faults: xhci=") and xhci_faults > 0   # refused, and the kernel says so
    assert not serial_contains("keyboard found")              # STOPPED, not merely logged
    assert kernel_did_not_panic()
```

History: docs/constitution-history.md (Test 12: 2026-12-04).

---

### Test 13: Filesystem Survives Its Own Restart (Phase D)

**Pins:** §6.1/§6.2 (`fs` + `block-driver` are restartable, not trusted root), §6.3 (TCB-shrink
goal reached), §15 (transactional recovery), §14 (supervisor restart authority), §3.11.

Killing `fs` must not panic the kernel. The supervisor observes the death and respawns it; `fs`
re-mounts to a consistent state through its journal (persisted data intact) and re-registers; and a
client reacquires it by name and keeps working.

```
test fs_survives_own_restart:                     # osdev test fs-restart
    boot(bare-metal + AHCI disk; shell on COM1, control on COM2)
    shell("drives flash drive as data" → y)       # format
    shell("write /t.txt survives-restart")
    assert shell("read /t.txt") contains "survives-restart"

    control.kill("fs")

    assert serial_contains("supervisor: fs died, restarting")
    assert serial_contains("supervisor: fs restarted")
    assert serial_contains("fs: serving file API")   # re-mounted + re-registered

    # The shell reacquires a fresh fs cap by name via the kernel directory (§14.3); the file persisted.
    assert shell("read /t.txt") contains "survives-restart"
    assert kernel_did_not_panic()
```

History: docs/constitution-history.md (Test 13: 2027-01-01).

---

### Test 14: File Is a Capability (P2)

**Pins:** §7.3 (cap properties), §7.10 (delegated resource capabilities), §3.1 (no ambient
authority), §3.3 (authority by capability, not identity).

A file is a real, kernel-minted capability (a delegated resource cap, §7.10), not a service-level
token. This test exercises the three properties that distinguish one: unforgeable, revocable,
non-escalating.

```
test file_is_a_capability:
    # fs hands out a real cap on open (delegated resource cap, §7.10)
    rw = fs.open("/doc.txt", rights=[READ, WRITE])     # returns a file capability
    assert rw.write("hello") == Ok
    assert rw.read()         == "hello"

    # Unforgeable (§7.3): a fabricated handle is not a cap
    assert use_random_handle_as_file_cap() in [Err(CapNotHeld), Err(CapInvalid)]

    # Non-escalating (§7.3): a READ-only file cap cannot write
    ro = fs.open("/doc.txt", rights=[READ])
    assert ro.read()          == "hello"
    assert ro.write("nope")   == Err(CapInsufficientRights)

    # Revocable (§7.5/§7.10): deleting the file revokes every cap to it
    fs.delete("/doc.txt")                               # fs revokes the resource (gen bump)
    assert rw.read()  == Err(CapRevoked)
    assert ro.read()  == Err(CapRevoked)
    assert kernel_did_not_panic()
```

Implemented as `osdev test file-cap`, through the shell's `fcap <file>`: read and write *through* the
cap; non-escalation at **both** layers (the kernel rejects a READ-only cap's WRITE invocation with
`CapInsufficientRights`, and `fs` refuses a write op carried under a read-validated badge - `op ≤ right`);
a fabricated handle rejected; the cap `CapRevoked` after close or delete. The badge carrying the validated
`(resource_id, right)` to `fs` is an unforgeable kernel-set `Message` field (`LastRecvBadge` syscall), so
a client cannot fake a file-cap invocation over its ordinary `fs` send cap.

---

### Test 15: Supervisor Survives Its Own Restart (Path C / Phase 6)

**Pins:** §6.2 (the supervisor is restartable - its death is a kernel respawn, not a reboot), §6.3
(TCB-shrink reached its floor: unkillable = `{kernel}`), §3.7/§4.4 (the kernel is the recovery
anchor), §14 (restart authority), §3.11 (identity over location).

Killing the supervisor (a fault, `chaos kill-storm supervisor`, or the control channel) must not panic
the kernel. The kernel respawns it, unconditionally and with no bound (§6.2), and the respawned
supervisor **reconciles**: it adopts the still-running services, reacquiring each by name from the
kernel directory, instead of duplicating them. Running services, the shell included, keep going
throughout.

```
test supervisor_survives_own_restart:           # osdev test identity (also: chaos kill-storm supervisor)
    wait_for_serial("supervisor: ready")
    control.kill("supervisor")

    assert serial_contains("kernel: supervisor died - respawning")   # the kernel is the recovery anchor
    assert serial_contains("supervisor: adopted running block-driver") # reconciled, not duplicated
    assert kernel_did_not_panic()
    # The shell-test storms it 4× (chaos kill-storm supervisor 4 → recovered 4/4, kernel alive, no
    # bound) and the prompt still answers afterward.
```

History: docs/constitution-history.md (Test 15: 2026-06-21).

---

### 22.6 Test Coverage Matrix

| Test                              | Spec sections pinned       | Constitutional invariant      |
|-----------------------------------|----------------------------|-------------------------------|
| 1. Bootstrap                      | §11, §6                    | TCB integrity                 |
| 2. Capability enforcement         | §3.1, §7                   | No ambient authority          |
| 3. IPC send/receive (same core)   | §8, §7.4                   | Authority is explicit         |
| 4. Endpoint death                 | §8.5, §8.6, §14.2          | Restartability                |
| 5. Capability transfer            | §7.6, §7.4                 | Authority is explicit         |
| 6. Supervisor restart             | §14.2, §14.3               | Restartability                |
| 7. Memory limits                  | §10.3, §10.4               | Isolation                     |
| 8. Preemption                     | §3.6, §9.1, §9.3           | No service monopoly           |
| 9. Cross-core IPC                 | §8.3, §8.4, §9             | Identity over location        |
| 10. Restart with core change      | §9.2, §14.2, §14.4, §11    | Identity over location        |
| 11. Name resolves after restart (directory) | §6.1, §6.2, §14, §3.11, §4.4 | Restartability / naming-out-of-kernel |
| 12. Confined driver DMA faults    | §3.1, §6.4, §12            | No ambient authority (DMA)    |
| 13. fs survives own restart       | §6.1, §6.2, §6.3, §15, §14 | Restartability / TCB shrink   |
| 14. File is a capability          | §7.3, §7.10, §3.1, §3.3    | Authority is explicit (files) |
| 15. Supervisor survives own restart | §6.2, §6.3, §3.7, §14, §3.11 | Restartability / unkillable = {kernel} |

If any cell becomes obsolete, the corresponding spec section is being changed and the change requires a CLAUDE.md amendment.

---

### 22.7 The Stranger Test - is the PUBLIC interface doing the teaching?

Every test above asks whether the kernel is correct. This one asks whether the system can be USED; its
subject is the developer, not the machine.

**The bar:** give the least capable model available a fresh context, the PUBLIC developer documentation
only, and one ordinary application requirement, with no architectural coaching. If it produces a correct
Godspeed program, the public interface is doing a substantial share of the teaching. If it succeeds only
after someone explains MISCIS, the interface is not finished, whatever the kernel does.

**Why the weakest model.** A strong model infers the architecture from the source and passes by being
clever, which measures the model. A weak one cannot, so its result measures the documentation and the API:
whether Godspeed has to be understood before it can be used.

**Let the repository teach; do not grade on a curve.** The rules are mechanised, so the test is whether
the gates catch a stranger's mistakes and whether the error says enough to recover: `#![deny(unsafe_code)]`
refuses unsafe at the compiler, `arch_boundary_check` refuses an ISA-conditional workaround,
`commandments.py` refuses ambient authority and an unrecoverable peer, and `Error::retry_is_safe` answers
the question a stranger is most likely to get wrong. A gate that fires with an unhelpful message is a
finding, not a pass.

It is the inversion of the grokability probe in `audits/documentation-audit.md`, which asks whether a weak
model can REGENERATE a document; neither substitutes for the other.

**This is not an identity test.** It has no pass/fail assertion and cannot run in CI; failing it does not
mean the system stopped being the system §22.1 describes. It means v1's stated intent - *"Godspeed is
simple to program for because its own architecture has a small, coherent and honest developer
interface"* - is not yet met. It lives here because that intent is a commitment, and a commitment nobody
measures is a preference.

**The correct path must be easier than cheating.** A stranger should fall into the supported model because
it is the path of least resistance, not because they were told to.

`docs/stranger-test.md` has the protocol, what to measure, and the difficulty ladder.

---

## 23. First Milestone ✅ Complete

### 23.1 Goal

```
Boot the OS multi-core.
Start two services (ping on core 0, pong on core 1).
Send a message between them via cross-core IPC.
Kill pong.
The supervisor restarts it (possibly on a different core).
The system continues running.
```

### 23.2 Acceptance Criteria ✅

1. `osdev run --smp 4` boots the OS with 4 cores; supervisor, events, ping, and pong reach steady state. ✅
2. ping placed on core 0; pong placed on core 1. ✅
3. `osdev logs ping` shows ping sending a message every second. ✅
4. `osdev logs pong` shows pong receiving each message (cross-core IPC). ✅
5. `osdev restart pong --core 2` kills pong on core 1 and respawns it on core 2. ✅
6. ping observes `EndpointDead` and reacquires by name; the new cap routes to core 2. ✅
7. After reacquisition, ping and pong continue communicating across the new core boundary. ✅
8. The kernel does not panic on any core. ✅
9. **All identity tests in §22 pass.** ✅

The criteria are stated against today's service set; when the milestone was met, `init`, `registry` and
`logger` stood where `supervisor` and `events` now do (§6, §11.4), and §22 had ten tests.

### 23.3 Bare-Metal Achievement ✅

GodspeedOS boots on real x86-64 hardware (4-core CPU, 4 GB RAM) via UEFI USB boot.

- `osdev image` produces a UEFI GPT disk image at `build/os-usb.img` (`build/os.img` is the QEMU/BIOS image).
- The image boots via `BOOTX64.EFI` (Limine).
- All 4 cores come up; cross-core IPC (ping core 0 → pong core 1) runs continuously on hardware.
- Serial (115200 8N1, null modem) carries boot output.
- The `bare-metal` supervisor feature excludes the harness-driven probe services that need QEMU's control port.

Persistence and file-as-capability are hardware-proven on the HP T630 (AMD GX-420GI, AHCI SSD): the shell
`selfcheck` suite, including the persistence stack (format, journal, `drives check`, `drives scrub`) and
the `fcap` self-check (§22 Test 14), ran with no failure and no panic.

Hardware performance data, all cycle counts. J5005 (~3 GHz) is a perf-brutal (contended) run; T630
(~2 GHz) is single-probe isolation builds (`osdev image --mode iso-bp{3,5,7,9,10}`; bp5 covers BP5+BP6),
except † which are perf-brutal in-suite p50:

| Benchmark | T630 | J5005 |
|-----------|------|-------|
| BP1 IPC same-core p50 | ~102,600 † | 55,320 |
| BP2 IPC cross-core p50 | 1,433,087; p99/p999 16,409,799 | not measured (Goldmont+ stalled cross-core under load) |
| BP3 yield floor | 19,281 | 39,903 |
| BP4 cap validation | ~1,258 † | 495 |
| BP5 spawn cost | 45,406,292 | 8,121,378 |
| BP6 restart cost | 54,231,139 | 14,462,309 |
| BP7 cap table | 2,932 | 1,168 |
| BP8 allocator (per 4 KiB page) | ~1,472 † | 616 |
| BP9 message copy 4KiB | 21,796 | 20,073 |
| BP10 scheduler decision | 20,726 | 2,323 |

The columns compare fairly only where both runs were clean (BP1, BP4, BP8, at ~1.9-2.5×). Where the T630
is lower (BP3) the J5005 figure was contention-inflated. BP5/BP6 are memory-bandwidth-bound, where the
thin client lags most. The BP2 investigation is in
`backlog/fixed/96-a-cross-core-reply-to-the-bsp-never-reaches-its-receiver.md`.

### 23.4 Out of Scope for v1

The first milestone excluded: filesystem persistence beyond the trusted block driver, network stack,
work-stealing scheduler, service migration, zero-copy IPC, live code updates, restartable block driver /
fs, update model in production mode, core hotplug, per-endpoint queue depth in contract. Several have
since been built (restartable `block-driver` and `fs`, §6.1; a network stack, `net-stack`; signed install,
§14.1). Work stealing, migration, zero-copy IPC and live code update remain rejected (§2.5, §4.4).

---

## 24. Glossary

- **AP** - Application Processor. Any core other than the BSP.
- **BSP** - Bootstrap Processor. The first core to execute kernel code.
- **Call** - The synchronous request/reply IPC syscall (§8.2, syscall 41): send a request carrying a one-shot **reply cap**, then block awaiting the reply; wakes with the reply or with `ReplyDead` if the replier dies first, so it never hangs. `CallDeadline` (syscall 50) is the same with a bound. Mechanism, not policy - the kernel learns a reply cap, not "RPC". The primitive behind the SDK `request_with_reply`.
- **Capability** - Unforgeable token: ResourceId + Rights + Generation.
- **Contract** - a service's `contracts/<name>.toml` (e.g. `examples/ping/contracts/ping.toml`) declaring resource, capability, and placement requirements. A build-time declaration, checked against what the spawn request really grants (§13.6); the kernel never reads it.
- **Delegated resource capability** - A capability for a resource whose *meaning* is defined by a service (e.g. a file owned by `fs`), not the kernel. The owning service mints and revokes it (`resource_mint`/`resource_revoke`, gated by a `RESOURCE_MINT` cap); the kernel validates and routes it as for any cap, badging a send with the opaque `ResourceId` so the owner knows which resource. The mechanism behind file-as-capability (§7.10).
- **Endpoint** - IPC destination owned by a service. Bounded queue, depth 16 in v1.
- **Generation** - Monotonic counter on resources; mismatch on cap use indicates the resource was destroyed or replaced.
- **Grant** - The right to transfer a capability via IPC.
- **Identity test** - A test that pins a constitutional decision (§22).
- **IPI** - Inter-Processor Interrupt. Mechanism for a core to wake another core.
- **Limine** - The x86-64 port's bootloader. See Appendix A.
- **Name directory** - the kernel's minimal `name → EndpointId` map (`ipc::names`) plus a gated "mint a SEND cap by name" (`AcquireSendCap`). The bounded recovery anchor: the supervisor wires services from a `name → cap` map and clients reacquire names through the directory (`docs/naming-design.md` §3.7).
- **`ONCE`** - Not a right but a limit on the others: a cap carrying it delivers one message and is then spent; it can be moved but not copied (§8.2). The SDK's request paths and `gs::cap::duplicate_once` make reply caps with it; a cap duplicated plainly is an ordinary cap.
- **`osdev`** - Host-side CLI for building, testing, and controlling the OS in QEMU (§17).
- **Placement** - Assignment of a service to a core at spawn time: required (`core`), preferred (`prefer_core`) or round-robin. Re-evaluated from scratch on every spawn, including post-restart spawns; the previous core is not remembered.
- **PlacementInvalid** - Error returned when a required core is unavailable; spawn rejected, supervisor logs and skips.
- **Quantum** - The 10 ms time slice after which the per-core scheduler preempts.
- **Reply cap** - A one-shot (`ONCE`) capability to the caller's own endpoint, sent inside a `Call` request so the replier can reply to it. The kernel tracks, per blocked caller, the target endpoint it awaits; if that endpoint dies, the caller is woken with `ReplyDead` (§8.2, §8.6).
- **ReplyDead** - Error returned when the replier's endpoint dies while the caller is blocked in a `Call` awaiting its reply (value -12; §7.7, §8.6). The reply-side twin of `EndpointDead`, on the same generation/liveness mechanism.
- **Routing table** - Kernel structure mapping `EndpointId → (CoreId, Generation, Liveness)`.
- **Service** - Userspace component with a contract, capability table, and isolated address space.
- **Supervisor** - The userspace service holding restart and name authority; the kernel's one direct spawn.
- **TCB** - Trusted Computing Base: kernel, the `arch/<isa>` built for the machine, `kernel/smp`, and the supervisor. The supervisor is trusted but restartable (§6.2), so the only non-restartable component is the kernel. DMA drivers are in the TCB on a machine whose IOMMU does not confine them (§6.4).
- **Trusted root** - `supervisor` (sole). Trusted but **restartable**: the kernel respawns it on death, unconditionally and with no bound, so its failure is recovered, not a reboot.

---

## 25. Final Principles

> **Undefined behavior in spec becomes bugs in system.**

> **If it violates the model, it does not belong.**

> **If an identity test fails, the system is no longer this system.**

> **Identity is stable. Location is not. Movement is invisible. Death is visible.**

> **Failures are loud, never silent.**

> **A failing Godspeed that preserves its invariants is preferable to a working Godspeed that violates
> them.**

The last one ranks the others. Every principle above can be traded against a deadline, a benchmark or a
stubborn bug, and this says which way the trade goes: a system that fails while keeping its model intact
is still this system, and can be fixed. A system that works by breaking its model is a different system
that happens to run today, and it has lost the reason to trust any of the rest of this document.

This is not a preference for failure. It says what a fix is: making the system work WITHIN the model,
never widening the model to admit what is easier. Where the two genuinely cannot be reconciled, record the
gap loudly and leave it open (§26.7) rather than close it with a violation.

---
---

# Appendix A: Bootloader Choice (Limine)

> **Status:** v1 commitment for the **x86-64 port**. The ARM, AArch64 and RISC-V ports are started by their
> board firmware and bring the machine up themselves (§11.1); nothing here applies to them.

## A.1 Decision

The v1 bootloader is **Limine**, accessed by the kernel via the **Limine Boot Protocol**.

## A.2 What Limine Provides to the Kernel

At handoff, Limine supplies the kernel with:

- **Physical memory map** - usable, reserved, ACPI, framebuffer regions all classified.
- **Framebuffer descriptor** - base address, dimensions, pixel format. Avoids ever needing VGA text mode.
- **Kernel relocation info** - physical and virtual base addresses of where the kernel was loaded.
- **SMP topology** - APIC IDs of all available processors, used by `kernel/src/smp` and `arch/x86_64/ap_boot.rs`. This removes the need to probe ACPI/MADT in v1.
- **Higher-half direct map** - physical memory pre-mapped at a known high-half virtual address, available immediately.
- **Boot-time module list** - ability to load additional binaries (e.g., the initial service manifest) alongside the kernel.

## A.3 Why Limine for v1

| Reason | Detail |
|--------|--------|
| **Tight Rust integration** | The `limine` crate (crates.io) provides type-safe bindings to the boot protocol. Request structures are declared as Rust statics; responses are read back with strong typing. No hand-rolled parsing of bootloader-supplied tables. |
| **SMP topology supplied** | APIC IDs come pre-discovered. `arch/x86_64/ap_boot.rs` does not need an ACPI parser to enumerate cores. |
| **BIOS + UEFI from one bootloader** | Limine supports both firmware modes with the same protocol. The kernel does not need to care which firmware booted it. |
| **Good QEMU support** | Critical for `osdev run` (§17). The whole identity test suite runs under QEMU; the bootloader must work there reliably. |
| **Active maintenance** | Limine is currently maintained and the protocol is stable but evolving. Pin a specific protocol version in `Cargo.toml` and treat updates as deliberate. |

## A.4 Installation Story

GodspeedOS ships with Limine. Users do not install or pre-install Limine separately.

**UEFI systems:**

- The OS image places `BOOTX64.EFI` (the Limine UEFI loader) at `/EFI/BOOT/BOOTX64.EFI` on the EFI System Partition.
- The kernel binary is placed where `limine.conf` references it.
- Firmware → `BOOTX64.EFI` → Limine → kernel.

**BIOS systems:**

- The installer runs `limine bios-install` to write Limine's stage-1 to the MBR (or VBR).
- Stages 2 and 3 of Limine live on disk alongside the kernel; loaded by the stage-1.
- Firmware → MBR → Limine → kernel.

In both cases the Limine binaries are part of the OS image. The end user installs the OS; Limine arrives with it.

## A.5 Dual-Boot Support

Out of scope for v1. If pursued later, Limine supports chainloading other bootloaders, which is the cleanest path. v1 assumes a dedicated machine or VM.

## A.6 Alternatives Considered

| Option | Why Not |
|--------|---------|
| GRUB / Multiboot2 | Older protocol, clunkier Rust integration, no built-in SMP topology surface, much larger surface area to depend on. |
| Custom bootloader | A project unto itself. Distracts from the actual goal (a capability microkernel). |
| Bootboot, stivale (predecessor to Limine) | Stivale is deprecated in favor of Limine Boot Protocol. Bootboot is reasonable but has a smaller community and worse Rust tooling than Limine today. |

## A.7 Implementation Notes

- The integration code lives in `kernel/src/arch/x86_64/boot.rs`.
- The Limine crate version is pinned in `kernel/Cargo.toml`. Protocol version bumps are PR-reviewed.
- The boot handoff (Limine to kernel main) is described in §11; there is no separate bootstrap document.

---

# Appendix B: Userspace Posture

> **Status:** Non-normative. Records the v1 stance on userspace languages and the design intent for early services. Does not amend the constitution.

## B.1 Primary Language: Rust

All v1 userspace services are written in Rust against `sdk/rust/`.

Reasons:

- The kernel is Rust; sharing a toolchain dramatically simplifies the build and CI pipeline.
- Capability handles in `sdk/rust/src/capability.rs` are typed Rust structures. C or other-language equivalents would need parallel SDKs.
- Contract validation in `osdev` is Rust; reusing the same JSON Schema crate end-to-end avoids drift.
- Borrow-check discipline meshes naturally with the no-shared-mutable-state invariant.

## B.2 Other Languages

Each port has its own syscall ABI (all four are in `sdk/rust/src/syscall.rs`). Any language that can produce a freestanding ELF binary and call via that ABI can run as a service.

Plausible second-fits:

- **C** - would need a `sdk/c/` of thin syscall wrappers. Capability handles become opaque integers; the type-safety of the Rust SDK is lost.
- **Zig** - bare-metal-capable, no runtime, comparable ergonomics to C with better safety. A `sdk/zig/` is a future possibility.

Out of scope:

- **Languages with substantial runtimes** (Go, Python, JavaScript, Java) - would require porting their runtime as a GodspeedOS service. Each is a multi-month project on its own.

## B.3 Shell ≠ Unix Shell

The traditional Unix shell relies on fork, exec, file-descriptor inheritance, ambient stdin/stdout/stderr, environment-variable inheritance, and anonymous pipe sharing. None of those primitives exist in GodspeedOS.

A "shell" in this system is a capability-broker service. It:

- Holds capabilities to the console (keyboard input and display output).
- Holds the authority to ask the supervisor to start other services.
- Reads commands and constructs spawn requests, including the explicit caps each child should receive.

So there is no `stdin`, only an IPC endpoint to a console service. There is no `fork`, only an authenticated request to the supervisor. There is no inherited environment, only the caps the parent explicitly granted.

Input and output are split. The `console` service owns OUTPUT: the terminal model, the grid, the cursor and the rendering (`docs/console-service.md` §9). Keyboard INPUT is brokered by the shell through the kernel's single-reader console ring: there is one input ring and one reader slot, so a service that owned the keyboard would block in `ConsoleRead` and could not also field take/release messages (`docs/console-service.md` §5a). The split is deliberate.

The full mechanics of how Unix-style scripting maps onto this model - pipes as capability-mediated endpoints, redirection as cap minting, etc. - are explored in Appendix D.

## B.4 Open Question for Later

The question was how Unix-flavored the interface should feel: Genode-style superficial familiarity, or a fully fresh vocabulary. **It is answered, by a third option.** The vocabulary is fresh - `dir`, `read`, `delete`, `copy`, `match`, `count` - and the shell keeps a table of Unix and DOS words (`FOREIGN_HINTS` in `services/shell`) only so that typing the reflex tells you the Godspeed word. A foreign word is a HINT, never an alias: `ls` does not run, it answers `try \`dir\``. Familiarity is spent on discovery rather than compatibility, so nobody writes scripts against a second set of names that must be supported forever. `scripts/foreign_word_check.py` reads the same table and fails any document that shows one of those words used as a command.

Three Unix words are commands, each with its reason: `cd`, because it is universal (`utilities/17_cd.md`); `pwd`, its other half, because the prompt is a plain `gsh> ` and something must say where you are (`docs/filesystem-layout.md`); and `shutdown`, the word Linux, Windows and macOS share, which names the act rather than promising power-off - on the T630, the Pis and the VisionFive the machine halts without losing power (`docs/shutdown.md`). `halt` and `poweroff` remain hints that answer `shutdown`. A new exception needs a reason of its own written beside it.

History: docs/constitution-history.md (B.3: 2026-08-17; B.4: 2026-09-23, 2026-10-13, 2026-10-14).

---

# Appendix C: Forward-Looking Vision (Non-Normative)

> **Status:** Non-normative. Records design intent for post-v1 directions. Items may be deferred indefinitely, redesigned, or rejected when their time comes. This appendix does not amend the constitution.

## C.1 `observe` - Native Top/Htop Equivalent

**Status:** built: the `observe` service, used through the `observe` utility (`utilities/1_observe.md`). The design intent below is what it was built to.

A native introspection tool, distinct from any third-party utility, that surfaces what the system is doing.

The architecture makes this easier than the equivalent on Unix. Per-service state is already structured: caps held, assigned core, memory request/limit, current allocation, IPC queue depths, generation, liveness. The supervisor already knows about every service. The kernel already tracks per-task state.

`observe` would be a service holding capabilities to query the supervisor and a kernel-provided introspection endpoint, formatting the result for display. There is no need to parse a `/proc`-style text interface - the data is already structured.

## C.2 Native Metrics Emission

**Tentative timeline:** v2 / v3 candidate.

The system should emit metrics by default, without third-party agents, and without polluting kernel scope: the kernel publishes, a metrics service interprets and exports (Prometheus exposition, OpenTelemetry, statsd, custom).

The shape that fits is not a kernel-held endpoint. A kernel event queue needs a bound, a bound needs a drop policy, and deciding what to discard is a judgement (§26.10); a kernel-held endpoint to a restartable consumer goes stale with nobody above it to recover it (§14.3). The `trace` utility shows the alternative: its ring lives in the `events` service and its instrumentation in the SDK, with no kernel growth. Kernel STATE is published by pull (`InspectKernel`, whose queries are pinned as `introspect_queries` in `COMMANDMENTS.baseline.toml`, and `TaskStat`). Kernel EVENTS can ride the §11.4 shape: a bounded ring the kernel writes and a service drains - no endpoint, no consumer identity, no policy in the kernel. `docs/observability.md` has the full argument and the three-part test any new mechanism must pass first.

History: docs/constitution-history.md (C.2: 2026-08-31, 2026-09-04, 2026-10-29).

## C.3 Cluster Mode (Single-System-Image)

**Tentative timeline:** multi-year research direction. Not a milestone commitment for any specific version.

The ambition: multiple GodspeedOS instances, possibly identified by a shared token, joining together to act as a single system. Conceptually similar to what k8s does for containers, but at the OS layer: services on any node, IPC across nodes, single namespace.

**Why this is unusually feasible architecturally:**

- Invariant 11 ("identity is stable; location is not") is the design primitive distributed systems are built on. The routing table generalizes cleanly: `EndpointId → CoreId` becomes `EndpointId → (NodeId, CoreId)`. SMP already separated identity from execution location; cluster mode extends "location" from a core to a (node, core) pair without changing the philosophy.
- The generation-number mechanism for cross-core revocation extends to cross-node revocation.
- The absence of POSIX, fork, shared memory, and ambient authority means none of the impossible-to-distribute primitives are baked in. Linux clustering attempts (OpenSSI, MOSIX) all foundered on `mmap`, signals, and inherited file descriptors.

**Why it is still a multi-year project, not a v2 weekend:**

- Synchronous IPC does not survive network latency. Either remote IPC must be a different primitive (loses transparency), or "blocking send" must mean something different cross-node (semantic fork in the API).
- Cluster membership, leader election, and consensus are real distributed-systems problems (Raft / Paxos territory).
- Cryptographic capability transfer over a network - caps must remain unforgeable when crossing the wire.
- Cross-node TCB definition: does the supervisor on node A have authority over services on node B? If yes, a compromised supervisor compromises the cluster. If no, what coordinates restarts?
- Failure semantics expand: not just node crashes, but network partitions, split-brain, and partial failures.

**Reference points:**

- Plan 9 from Bell Labs achieved network-transparent files and processes 30+ years ago.
- Barrelfish (Microsoft Research) explored "the OS as a distributed system" via the multikernel model.
- MOSIX, OpenSSI, LOCUS - Linux/Unix attempts at SSI; useful for understanding what didn't work and why.

The architectural primitives in this constitution are unusually well-suited for revisiting these ideas. Whether and when to attempt it is open.

## C.4 Cluster Routing: Architecture and API

> Full design notes, failure semantics, flow control, ordering, registry scope, transport options, and TCB authority model live in `docs/cluster-design.md`. This section records the headline conclusions.

The routing table generalizes from `EndpointId → CoreId` to `EndpointId → (NodeId, CoreId)`. The invariant "identity is stable; location is not" already encodes this - cluster mode extends the definition of location without changing the philosophy. The generation mechanism handles cross-node service mobility identically to how it handles cross-core restarts today.

The remote IPC API uses a distinct call surface (`send_remote` with explicit timeout) rather than transparent routing. The existing constitution invariants settle this: a successful local `send` guarantees queue delivery on this machine; a successful remote `send` guarantees handoff to a transport. These are different contracts with different durability and failure obligations, and pretending otherwise is the architectural mistake transparent-clustering systems have historically made. The network boundary is visible at three layers: contract (`ipc_send_remote`), type system (`RemoteSendCap` vs `LocalSendCap`), and call site. Applications that never declare `ipc_send_remote` are entirely unaffected by cluster membership.

Three questions must be resolved before cluster mode can ship: the transport protocol (which shapes failure semantics and ordering guarantees), the registry consistency model (distributed name resolution is the largest single piece of work, comparable in scope to most of v1), and cross-node TCB authority (whether a supervisor on node A governs services on node B - the central security question for clustering).

---

# Appendix D: Shell, Scripting, and Utility Ecosystem (Non-Normative, Far Future)

> **Status:** Non-normative, far-future. Records the design intent for what shell scripting could look like on GodspeedOS, and what porting Unix-style utilities would actually require. This appendix does not amend the constitution.

## D.1 Why This Is Possible

The capability constraints in the constitution do not forbid shell scripting. They reshape what scripting *is* under the hood.

The fundamental abstraction of a shell script is "compose a sequence of commands and feed data between them." Nothing in the constitution forbids that. What changes is how composition happens.

## D.2 Walking Through Bash Primitives

| Bash primitive               | GodspeedOS mapping                                                  |
|------------------------------|---------------------------------------------------------------------|
| Sequential (`cmd1; cmd2`)    | Shell calls `supervisor.spawn(cmd1)`, waits, then spawns `cmd2`. Unchanged. |
| Variables, `if`, `while`     | Entirely shell-internal; never touch the OS. Unchanged.             |
| Pipes (`cmd1 \| cmd2`)        | Capability-mediated. See D.3.                                       |
| Redirection (`cmd > file`)   | Shell creates the file via FS, mints a `WRITE` cap, grants to `cmd`. Same UX, different mechanism. |
| Substitution (`x=$(cmd)`)    | Shell sets up `cmd` with a `SEND` cap to a shell-owned endpoint, captures the output, binds the variable. |
| Background (`cmd &`)         | Spawn without waiting. Trivial.                                     |

## D.3 The Pipe Pattern

The interesting case is the pipe, because Unix pipes rely on fork and inherited file descriptors - neither of which exists.

In GodspeedOS, `cmd1 | cmd2` becomes:

1. Shell creates a fresh IPC endpoint.
2. Shell grants `cmd1` a `SEND` cap to that endpoint, via its spawn contract.
3. Shell grants `cmd2` a `RECV` cap to the same endpoint, via its spawn contract.
4. `cmd1`'s "stdout" is "send to the cap I was granted."
5. `cmd2`'s "stdin" is "recv from the cap I was granted."

Pipes still exist. They are capability-mediated rather than fd-mediated.

The user-facing syntax can look exactly familiar:

```
ls /data | grep .txt > files.list
```

The shell does more capability brokerage than bash; the user sees the same thing.

## D.4 The Security Upside

Capability-mediated scripting is meaningfully safer than POSIX shell *by construction*.

`rm -rf /` cannot exist on GodspeedOS unless the user (via the shell) explicitly grants the `rm` service a `WRITE` cap to `/`. The shell becomes the deliberate place where authority is decided. It can refuse dangerous compositions, ask for confirmation, or apply policy.

There is no equivalent of "ambient authority leaked through fork-exec and now the wrong process deleted everything."

## D.5 Language Design - Open Question

The script language syntax does not fall out of the architecture. Three plausible directions:

| Direction              | Trade-offs                                                          |
|------------------------|---------------------------------------------------------------------|
| POSIX-flavored         | Familiar muscle memory; inherits 50 years of warts (word-splitting, quoting rules, `[` vs `[[`). |
| Modern shell           | (fish, nushell, oil-inspired) Structured data, better composition, fewer footguns. |
| Embedded language      | Shell hosts a real language (Lua, Rhai, custom DSL); scripts are programs in that language. |

Likely lean: modern-shell-inspired. POSIX-shell quirks exist for historical reasons that don't apply here.

## D.6 What "Porting" GNU Utilities Would Actually Mean

A common assumption is that supporting Unix-style utilities means "port GNU coreutils." This is misleading.

**It is not a port. It is a rewrite.** GNU coreutils is hundreds of thousands of lines of POSIX-specific C. You cannot recompile it against a new libc and expect it to work, because the underlying primitives don't exist:

- No `fork` / `exec`.
- No `errno`.
- No POSIX signals (no `SIGPIPE`, `SIGINT`, `SIGTERM` handlers).
- No inherited file descriptors.
- No environment-variable inheritance.
- No process groups, sessions, or terminal control as POSIX defines them.

Each utility has to be **rewritten** in Rust (or whatever) against the GodspeedOS SDK. Contract per utility. Capabilities for everything it touches. IPC for what it produces and consumes.

**The rewrite is genuinely simpler per-utility, however,** because the OS handles the plumbing that POSIX utilities have to handle themselves:

| GNU `cat` worries about              | GodspeedOS equivalent              |
|--------------------------------------|------------------------------------|
| `errno` translation                  | Typed `Result<>` from the SDK      |
| Signal handlers                      | None needed                        |
| Permission checks                    | Either you have the cap or you don't |
| Symlinks, special files              | FS service handles; utility doesn't see them |
| getopt edge cases                    | Rust argument-parsing crate       |
| Cross-platform abstraction layers    | Single platform                    |
| Memory safety                        | Free with Rust                     |

A `cat`-equivalent in GodspeedOS is on the order of 30 lines of Rust. GNU `cat` is hundreds of lines, mostly handling POSIX corner cases that GodspeedOS doesn't have.

## D.7 Realistic Expectations

The GNU community is heavily invested in POSIX. Existing GNU code is unlikely to be ported by its existing maintainers; the architectural mismatch is too large.

A more realistic scenario is a fresh community building a coreutils-equivalent for GodspeedOS from scratch in Rust, motivated by the architecture rather than by carrying forward existing code. The friendliness this appendix describes is friendliness *to the rewrite*, not friendliness to existing C source.

Bash compatibility is explicitly **not on offer**. A shell language that resembles bash superficially but is its own thing underneath is fine; pretending bash scripts will run unmodified would be a lie that bites users later.

## D.8 Why This Belongs in Far-Future Scope

None of this is v1, v2, or v3 work. It is what becomes possible once:

- The kernel and TCB are stable.
- A real userspace exists (`events`, fs, network).
- A supervisor API for service-initiated spawn with cap delegation exists. Today a service can ask the supervisor over IPC to start or restart a named service, but not to spawn a child with caps it chooses.
- The userspace community has formed enough to have opinions on what shell language to design.

This appendix exists so that, when that time comes, the design intent is on record and the architectural reasoning is preserved.

---

# 26. Architectural Discipline

> The architecture survives only if the discipline survives.

The greatest long-term risk to this system is not memory corruption, race conditions, or hardware failure. It is gradual architectural erosion:
- hidden complexity;
- convenience abstractions;
- implicit behavior;
- speculative extensibility;
- silent fallback paths;
- and features that weaken the model in exchange for short-term ergonomics.

This section exists to preserve the architectural mindset that produced the system.

---

## 26.1 The Model Is The Product

GodspeedOS is not merely a collection of kernel features. Its value is the coherence of the model: explicit authority, bounded behavior, visible failure, typed capabilities, restartability, and identity separated from execution location.

A feature that weakens the model weakens the system, even if the feature appears useful. The architecture itself is the product.

---

## 26.2 Features Must Be Pulled Into Existence

Features are added because:
- a constitutional invariant requires them;
- an identity test requires them;
- a real operational problem requires them;
- or a demonstrated implementation limitation requires them.

Features are not added because they may be useful later, other systems have them, they feel incomplete without them, or they might support hypothetical future flexibility.

Speculative abstraction is architectural debt. The preferred state of an unneeded feature is:

```text
not implemented; will be implemented when a test requires it
```

Deferral is a design decision, not a weakness.

---

## 26.3 Identity Tests Define System Identity

Identity tests are not implementation tests; they are executable constitutional invariants. A passing identity test means the implementation still matches the model, the guarantees in this document still hold, the invariants still compose correctly, and the system is still the system this document describes.

A failing identity test is evidence of architectural drift: either the implementation is wrong, or the constitution has changed. There is no third category.

---

## 26.4 No Silent Complexity

Complexity must remain visible.

Reject:
- hidden retries;
- invisible caching layers;
- implicit authority escalation;
- silent transport substitution;
- transparent distributed semantics;
- automatic fallback behavior;
- convenience APIs that weaken guarantees;
- or abstractions that obscure ownership or failure.

The system should always make it possible to answer: where authority came from; where state lives; who owns the state; what failed; what guarantees exist; what the timeout boundary is; and what recovery obligations now exist. If those questions become difficult to answer, the abstraction is too opaque.

**Visible caching is not silent complexity.** The rejection above is of *invisible* caches: ones that can drift and lie with no way to tell. A derived view (a cache, index, or precomputed count) is legitimate when it reduces to a single **irreducible** source, is **reconciled** when it drifts (a repair path rebuilds it from that source), and is **subordinate** (the source wins; the view is never authoritative). The free **bitmap** and free **count** of `fs` are exactly such views of the file tree: stored, but not a second truth. This is Commandment III (`COMMANDMENTS.md`); see also §3.8 and §3.9 / Invariant 9.

---

## 26.5 Explicitness Over Magic

The system intentionally prefers explicit operations over implicit convenience:
- explicit capability passing instead of ambient authority;
- explicit restart instead of live mutation;
- explicit remote IPC instead of transparent clustering;
- explicit reacquisition instead of silent rebinding;
- explicit queue limits instead of elastic growth;
- explicit contracts instead of inferred permissions.

This is not accidental minimalism. It is how the system preserves mechanical honesty.

---

## 26.6 Bounded Behavior Over Optimistic Behavior

Every subsystem should have bounded memory usage, bounded queue growth, bounded retry behavior, bounded authority, bounded execution scope, and bounded failure semantics. Unbounded behavior eventually becomes undefined behavior under load.

A subsystem that cannot explain its limits, its saturation behavior, its failure mode and its recovery strategy is incomplete.

### 26.6.1 Bounded memory means stack and arenas, not heap (settled direction)

The **default** mechanism for bounded memory is **no heap**. State lives in fixed stack arrays, in bounded reusable arenas (a fixed region + a bump pointer, reset between operations), or in immutable rodata - never behind a general allocator. The heap reflex is resisted by default.

This is how the bound stays *visible*. A fixed footprint can be read off the source. There is no allocator in the trusted base to fragment, to fail *in the middle* of an operation, or to turn memory use into a runtime mystery. And overflow fails the GodspeedOS way: loud, into a guard page, killing one service - never a silent slide into thrashing. A heap erases each of those properties, which is why it is the exception (declared, scoped) and not the default.

When a working set feels too big for the stack, **change the representation so the working set is small**:

- **stream in fixed chunks** instead of buffering the whole thing (the `edit` piece table holds one window of an arbitrarily large file, never the file; `read`/`write`/`copy` stream in `IO_CHUNK` pieces);
- **refer to data by `(offset, len)` spans** instead of copying it (piece spans; interned string ids in the records `Table`);
- **give a subsystem its own named, bounded arena** instead of a shared allocator (the records arena), reset between uses;
- **iterate with an explicit bounded stack** instead of call-stack recursion (`tree`'s walk).

**`format_args!` is already bounded - it does not allocate.** The no-heap rule forbids a *growable* buffer, not lazy formatting. Building output with `format_args!` - and logging it with the SDK's `log_fmt`, which renders through a fixed 256-byte stack buffer - IS the bounded discipline. Do **not** hand-roll digit-by-digit number formatting to "avoid the heap" that `format_args!` never touches; reach for `log_fmt` (or `write!` into a fixed-size array). Refusing the sanctioned bounded tool and reinventing it is itself the mistake.

A hard ceiling reached *loudly* is a **feature**, not a missing heap: it says "rethink the working set." (The `selfcheck | write` stack overflow was exactly this lesson - the fix was to forbid the unbounded nesting, not to add a heap.)

This is **simplicity** as much as fault tolerance (§2.3): the bounded representation is usually *also the clearer one*, because the constraint forces you to name the working set. Per §26.13 the bar is **simple-and-bounded, not clever-and-cramped**: a stack-only design that is *harder to read* than a heap one is a regression. The goal is the right data shape - a piece table, a ring buffer, an arena - over which boring code is small by construction.

---

## 26.7 Loud Failure Over Hidden Recovery

The system must prefer visible failure over ambiguous state:
- a loud crash is preferable to silent corruption;
- a rejected operation is preferable to undefined semantics;
- a restart is preferable to hidden mutation;
- a visible timeout is preferable to indefinite waiting;
- a reported failed recovery is preferable to a hidden one.

The developer must never be forced to guess whether an operation succeeded, a message was delivered, authority still exists, or the system silently degraded behavior. The kernel boundary must remain semantically honest.

**A recovery that itself fails is still a failure.** Retrying, reacquiring, or falling back is the right response to a failure - but when the recovery step *also* fails, that outcome must remain as visible as the original failure. Proceeding as though a failed recovery had succeeded - discarding its result and continuing - converts a loud failure into a silent one and hides exactly the state an operator needs to see. Every failure path, including a retry that ultimately fails, is reported, never swallowed. This holds in any language: an ignored error return is the same silent fallback as a suppressed exception.

**A limitation that cannot be closed is RECORDED, never papered over.** Some gaps cannot be closed today - the hardware has no such unit, the fix is real work and not a constant, the honest guarantee is narrower than the one claimed. Do not leave the broader claim standing because it is nearly true. State plainly what does NOT hold, where, and why, at the place a reader would otherwise rely on the claim.

A recorded limitation is a thing the next person can fix and plan around. An unrecorded one is discovered by whoever trusts the document, usually at the worst moment, and it costs them the right to trust the rest of it. This is why a narrowed guarantee is written into the text rather than quietly left; §6.1's backend-conditional crash-recovery claim and §6.4's DMA posture are both there for exactly this reason.

---

## 26.8 Identity Over Location

Services are identities, not placements. Core assignment is an execution detail; node assignment is an execution detail. The location of execution may change across restart boundaries without changing system identity.

The architecture must continue to separate who a service is from where it currently executes. Location is mutable. Identity is stable.

---

## 26.9 Authority Must Remain Visible

Authority should always be inspectable and traceable. A reviewer should be able to determine what a service can do, where the authority came from, which capability granted it, and whether it can be revoked.

No subsystem may gain authority through process ancestry, ambient inheritance, hidden globals, implicit trust, or side effects.

Authority is granted deliberately or not at all.

---

## 26.10 The Kernel Is Mechanism, Not Policy

The kernel exists to enforce invariants, not interpret intent.

The kernel provides isolation, scheduling, capability enforcement, IPC routing, memory protection, interrupt routing, and bounded primitives.

The kernel does not guess developer intent, silently reinterpret contracts, optimize correctness away, or make policy decisions on behalf of services.

Policy belongs in services. Mechanism belongs in the kernel.

---

## 26.11 Understandability Is A Hard Requirement

The system must remain understandable by a single engineer.

The "30-minute whiteboard rule" is mandatory: a contributor should be able to explain the architecture, the capability flow, the restart model, the IPC semantics, and the failure model on a whiteboard in roughly 30 minutes.

If understanding requires tribal knowledge, hidden runtime behavior, undocumented interactions, or layered abstractions across dozens of components, the system has exceeded its acceptable complexity budget.

---

## 26.12 Correctness Before Performance

Performance matters. Correctness matters more. Predictability matters more than peak throughput.

The system intentionally accepts extra copies, extra validation, explicit synchronization, and visible restart boundaries when they preserve architectural clarity and bounded correctness.

Optimization is permitted only when invariants remain visible, failure semantics remain unchanged, observability is preserved, and the resulting system is no harder to reason about.

---

## 26.13 Discipline Over Cleverness

Clever code is not an achievement if it weakens the model.

The preferred implementation is boring, explicit, inspectable, testable, restartable, and mechanically honest.

The system should resist abstraction for its own sake, framework-style indirection, meta-programming layers, hidden runtime behavior, and architecture driven by novelty.

A smaller coherent system is preferred over a larger impressive one.

---

## 26.14 Borrow The Mechanism, Never The Model

Reference implementations are how this project learns hardware. Linux, BSD and u-boot are read as executable datasheets: which register the silicon needs written, in what order, with what value, and what the device does when you get it wrong. That reading is encouraged.

What is borrowed is the SILICON'S requirement, never the other system's model. The two arrive in the same file. A register write sequence is a fact about the hardware and belongs here unchanged. An ambient global, an unbounded buffer, a heap allocation on a hot path, a driver living in the kernel because that is where the reference put it - those are that system's answers to that system's constraints. Importing them because "Linux does it" is how a model rots while every individual change looks justified.

The test is one question: **is this a property of the device, or a property of their design?** Ordering, timing, magic values, error semantics, what a bit means - the device. Where the state lives, who owns it, how it is allocated, what happens when it fails - ours to decide, under the constitution.

Divergence from a reference is normal and needs recording, not apology. When this system deliberately does something differently, say so at the point of difference and say why, so the next reader knows it was a decision and not an oversight. Silent divergence is how a port acquires bugs nobody can explain; unexplained convergence is how it acquires violations nobody noticed.

## 26.15 Preserve The Invariants

Every contributor is responsible for preserving:
- identity over location;
- explicit authority;
- bounded behavior;
- typed capabilities;
- failure visibility;
- restartability;
- and no silent fallback.

If a proposal weakens those principles, the burden of proof is on the proposal.

The default answer to architectural uncertainty is: simplify; reduce scope; make the behavior explicit; and preserve the invariants.

---

## 26.16 Final Reminder

The system is allowed to evolve. The model is not allowed to rot.

Every feature, abstraction, optimization, and subsystem must justify its existence against the constitution.

If the implementation becomes easier to extend but harder to reason about, the system has regressed.

Correctness is not enough. The architecture must remain coherent.
