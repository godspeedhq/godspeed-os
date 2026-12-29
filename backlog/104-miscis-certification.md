# 104. MISCIS and supervisor certification readiness: make the trusted base independently assessable

**Status: OPEN (2026-12-12; the supervisor and the two together added 2026-12-28).** A long-term programme, opened at the operator's request. Post-v1 in aim, and it
must never delay v1: Phase 0 is the only part that runs before v1, and only because it costs nothing and blocks
nothing. MISCIS is not certified or assessed against anything, and no item here may be cited as if it were.

The reasoning (the boundary, the pathways, the evidence that exists, the gap analysis, the roadmap, the cost
strategy and the register of external dependencies) is `docs/miscis-certification.md`. This entry holds the
work items and their status. The brief, as given, is recorded at the end.

## Scope

**Three cases, kept apart** (`docs/miscis-certification.md` section 2):

- **A. MISCIS**, the kernel, for ANY supervisor, a hostile one included.
- **B. The supervisor**, the policy the kernel cannot vouch for.
- **C. The two together**, on one named machine.

Case A is the first, and is described next; B and C are the items of Phase 1S. A finding against B never lowers what A
claims, and a claim that needs B is not written as one of A's.

**Case A.** The kernel only: `kernel/`, every port's `arch/<isa>`, its `unsafe` and assembly, MISCIS-Lean and the other
kernel verification artefacts, and the hardware and compiler assumptions they rest on. Not the supervisor's
implementation, drivers, `fs`, networking, the package manager, applications or any other service. Where one
of those matters to a kernel guarantee, the guarantee names it as an assumption or an interface obligation.
Certifying MISCIS would certify nothing built on it.

## How an item is written

Each item has an id (`MC-<phase>.<n>`), an objective, a priority (P1 highest), its dependencies, acceptance
criteria, the evidence it must leave, an effort estimate, a cost class, the assurance objective it serves, and
a status.

- **Effort:** S up to two days; M up to two weeks; L up to two months; XL longer or open-ended.
- **Cost:** **C0** none beyond what the project has (open tools, the five boards, local runs); **C1** a small
  purchase (a standard's text, a board); **C2** a paid external service. Nothing in C1 or C2 is started
  without the operator's explicit approval and the funding for it.
- **Objective:** FC formal correctness; SA security assurance; FS functional safety; RE reliability; PR
  process and configuration (shared by all).
- **Status:** OPEN, PARTIAL (existing work covers part, named), DONE, or DEFERRED (waits on funding or a
  decision).

**Reuse before adding.** Where the repository already does part of an item, the item says what and builds on
it. Items already tracked elsewhere are referenced, not duplicated: `backlog/24` (adversarial faults on one
port), `backlog/34` (no non-x86 storage in QEMU), `backlog/90` (adversarial verification and its programme),
`backlog/not_required/39` (a reset that is a spin loop).

---

## Phase 0: continuous evidence collection (now; zero cost; never delays v1)

**MC-0.1 Write down the certification boundary, and make it checkable.**
Objective: the in and out lists of `docs/miscis-certification.md` section 2 as a file a script reads, so any
change can be classified as inside or outside the boundary. Priority P1. Depends on nothing. Acceptance: a
script given a commit range says which changed files are inside the boundary, and is run by the build on its
own planted case. Evidence: the script and its self-test. Effort S. Cost C0. Objective PR. Status OPEN.

**MC-0.2 A convention for captured evidence.**
Objective: every evidence run (host tests, Kani, Creusot, Lean, mutation, the QEMU suites, a hardware card)
can be captured as one directory holding the command, the commit, the tool versions, the raw output and
digests, so that a local run is as reproducible as a CI run (CI minutes for the suites are paused). Priority
P1. Depends on nothing. Acceptance: one command captures a run; a checker verifies each capture's manifest
(commit exists, digests match). Evidence: the first captures of each layer. Effort M. Cost C0. Objective PR.
Status OPEN.

**MC-0.3 Every result names its tools.**
Objective: the compiler date (`rust-toolchain.toml`), Lean (`verification/miscis-lean/lean-toolchain`), Kani,
Creusot and their solvers, and QEMU are recorded with every result. Priority P2. Depends on MC-0.2.
Acceptance: each capture's manifest lists them; `verification/Containerfile` and the manifests agree.
Evidence: manifests. Effort S. Cost C0. Objective PR, FC. Status PARTIAL: the Containerfile pins the proof
tools; nothing records them per result.

**MC-0.4 Is the kernel build reproducible?**
Objective: two builds of one commit, on two machines, give the same kernel image byte for byte, per port; and
where they do not, why. Priority P2. Depends on nothing. Acceptance: a recorded comparison per port, and a
script that repeats it. Evidence: digests from two builds. Effort S to M. Cost C0. Objective PR. Status
PARTIAL: the compiler is pinned to a date because an unpinned one produced different RISC-V images.

**MC-0.5 Read what exists, and replace guesses with sources.**
Objective: read seL4's published assurance material, the ELISA and Zephyr safety work, and the public
overviews of IEC 61508 Part 3's routes for existing software, ISO 26262's safety element out of context,
IEC 62443-4-1/4-2 and Common Criteria protection profiles for separation kernels; replace each "to confirm" in
`docs/miscis-certification.md` section 3 with a cited source or a stated uncertainty. Priority P2. Depends on
nothing. Acceptance: section 3 cites a public source for each statement about a pathway. Evidence: the cited
note. Effort M. Cost C0 (no standard is bought). Objective all. Status OPEN.

**MC-0.6 Change impact, mechanically.**
Objective: for a kernel diff, list the invariant registry rows, proof register rows and refinement table rows
whose cited code changed. Priority P1. Depends on MC-0.1. Acceptance: a script prints the affected rows for a
commit range and is proved on a planted change. Evidence: the script, and its output for each kernel commit
from then on. Effort M. Cost C0. Objective PR, FC. Status OPEN.

**MC-0.7 Model citations that go stale say so.**
Objective: MISCIS-Lean's definitions cite the Rust by `file:line` at a recorded commit; flag a citation whose
lines have changed since, so "source-reviewed" cannot silently rot. Priority P1. Depends on nothing.
Acceptance: a script reports current, moved and changed citations, matching the refinement table's columns,
and fails on a new changed one. Evidence: the script and its baseline. Effort M. Cost C0. Objective FC.
Status PARTIAL: the refinement table classifies every citation, by hand, at `d524357f`.

**MC-0.8 Keep raw hardware logs.**
Objective: every hardware card keeps its raw serial capture, the commit and the board. Priority P2. Depends
on MC-0.2. Acceptance: the next card on each board is captured. Evidence: the captures. Effort S per card.
Cost C0. Objective RE, PR. Status OPEN (`docs/ENGINEERING_ASSURANCE.md` 9: hardware logs are not published).

---

## Phase 1: post-v1 assurance preparation

**MC-1.1 A machine-readable requirements registry, and a trace check.**
Objective: every kernel requirement (from CLAUDE.md 3, 4.3 and 7 to 12, and the invariant registry) as an
entry with an id, its constitution section, the code, the proof, the tests, hardware results, known
limitations and the defects that touched it; a checker that every reference resolves (path, symbol, test
name, theorem name) and that every MISCIS responsibility has requirements. Priority P1. Depends on MC-0.1.
Acceptance: the registry exists, the checker runs on every build and is proved on planted defects; no
reference is maintained by hand only. Evidence: the registry and the checker. Effort L. Cost C0. Objective
PR, all. Status PARTIAL: `verification/invariants/registry.md` (9 invariants) and the proof register exist as
prose with citations.

**MC-1.2 The invariant inventory, complete.**
Objective: each invariant with a unique id, its mathematical definition (the Lean statement), its rationale,
the components it covers, preconditions and assumptions, permitted and prohibited transitions, proof status,
implementation correspondence, tests, limitations and open obligations. Priority P1. Depends on MC-1.1.
Acceptance: every field filled or marked open, for every invariant, generated or checked from the registry.
Evidence: the inventory. Effort L. Cost C0. Objective FC. Status PARTIAL: the registry and the proof register
hold most fields for most invariants.

**MC-1.3 Narrow the model-to-code gap, step by step.**
Objective: move refinement table rows from review to pinned (a Creusot contract, a Kani harness or a host
test), following each row's "close with"; the count of review rows may only fall. Priority P1. Depends on
MC-0.7. Acceptance: a ratchet on the review count, held by a script. Evidence: the table and each new pin.
Effort XL, continuous. Cost C0. Objective FC. Status PARTIAL: 73 of 257 rows pinned, 152 review (at `d524357f`).

**MC-1.4 Investigate tools that join Lean and Rust.**
Objective: assess translating the kernel's pure Rust into Lean (Aeneas, through Charon), deductive Rust tools
beside Creusot (Verus), and what each would need of the kernel; prototype on one pure function (the rights
subset check) end to end. Priority P2. Depends on nothing. Acceptance: a written comparison and one working
prototype, or a recorded reason it cannot work. No kernel redesign for a tool. Evidence: the note and the
prototype. Effort M. Cost C0. Objective FC. Status OPEN.

**MC-1.5 Concurrency and memory ordering.**
Objective: a model of cross-core interleavings for IPC wake and block and the capability-check-then-use
window, and a check of the memory ordering the SMP code relies on (for example loom-style exhaustive testing
of the host-buildable primitives, and litmus tests per port). Priority P1. Depends on MC-1.6. Acceptance: the
three stated limits of the registry each either closed or narrowed with what remains written. Evidence: the
model, the tests, their results. Effort XL. Cost C0. Objective FC. Status PARTIAL: the kill-and-claim
handshake is modelled one memory access at a time (MISCIS-Lean limitations, item 23).

**MC-1.6 The hardware, boot and compiler assumption register.**
Objective: for each port, everything the kernel assumes and does not check: MMU and TLB behaviour (CLAUDE.md
10.5), the interrupt controller, memory ordering, the state firmware leaves at entry, the bootloader (Limine,
OpenSBI and U-Boot, the Pi firmware), DMA and the IOMMU (CLAUDE.md 6.4), and what the compiler must preserve.
Priority P1. Depends on nothing. Acceptance: one register, cited from the assurance case, with each
assumption classed as proven, tested, trusted or assumed. Evidence: the register. Effort M. Cost C0.
Objective all. Status PARTIAL: `verification/miscis-lean/docs/assumptions.md` covers the model's abstractions,
not the hardware.

**MC-1.7 The compiler question.**
Objective: list the nightly features the kernel uses per port; try each non-x86 port on stable; write down
what a qualified toolchain would mean (and that one is a cost, register X4). Priority P2. Depends on nothing.
Acceptance: the list, a stable build result per port, the qualification options with their costs. Evidence:
build logs. Effort S to M. Cost C0 (C1 or C2 only if a qualified toolchain is pursued). Objective FS, SA.
Status OPEN.

**MC-1.8 Choose one reference hardware profile.**
Objective: compare the boards already on the bench as a first assessment target, and record for each:
processor and revision, platform, firmware version, toolchain, kernel configuration, memory protection,
interrupt architecture, DMA isolation, assumptions and known errata. Considerations: the T630 is the only
board with an IOMMU confining devices; the VisionFive 2 Lite has an open firmware chain; the Pi 4's boot path
depends on closed firmware. Priority P2. Depends on MC-1.6. Acceptance: one profile chosen by the operator,
with its record. No claim extends beyond it. Evidence: the profile record. Effort M. Cost C0. Objective all.
Status OPEN (decision: the operator's).

**MC-1.9 A certified-configuration identifier.**
Objective: a build of the reference profile that records the commit, toolchain, flags, configuration and the
kernel image's digest, so "this configuration" is one checkable thing. Priority P2. Depends on MC-0.4,
MC-1.8. Acceptance: the record is produced by the build and reproducible. Evidence: the record. Effort S.
Cost C0. Objective PR. Status OPEN.

**MC-1.10 Extend MISCIS-Lean where the brief asks.**
Objective: proofs, in the model, of arithmetic bounds and overflow (generation counters and their wrap, S5),
supervisor respawn semantics (unbounded, reclaim first), failure containment (a task's death touches only its
own state and its peers' capabilities to it), liveness where it applies (a call ends: reply or `ReplyDead`),
and the remaining joins between memory, scheduling and interrupts and the capability model. No property is
claimed until it is machine-checked. Priority P2. Depends on nothing. Acceptance: each property a theorem, or
recorded as out of reach with why. Evidence: the theorems and the proof register. Effort XL. Cost C0.
Objective FC. Status PARTIAL: all six responsibilities are modelled and joined (MISCIS-Lean README).

**MC-1.11 Trust in the verification tools themselves.**
Objective: replay the Lean environment with an independent checker (lean4checker); record which solvers Kani
and Creusot trust and their versions; keep the axiom audit. Priority P2. Depends on MC-0.3. Acceptance:
independent replay passes in CI or a capture; the tool trust is written in MC-1.6's register. Evidence:
replay output. Effort S. Cost C0. Objective FC. Status PARTIAL: `Audit.lean` and `scripts/check.sh` in
MISCIS-Lean refuse any axiom beyond Lean's three.

**MC-1.12 The trusted base for each claim.**
Objective: for each assurance claim, the components it relies on (kernel code, `unsafe`, assembly, compiler
and linker, bootloader and firmware, processor, MMU, interrupt controller, DMA and IOMMU, memory ordering,
verification tools), each marked proven, tested, independently trusted or assumed. Priority P2. Depends on
MC-1.6, MC-2.1. Acceptance: a table generated from or checked against the requirements registry. Evidence: the
table. Effort M. Cost C0. Objective all. Status OPEN.

**MC-1.13 Testing evidence the assurance case will need.**
Objective: capture, on the reference profile and in QEMU, the existing suites as evidence (boundary values,
invalid capability operations, unauthorised memory access, malformed IPC, resource exhaustion, interrupt
storms, concurrency, supervisor failure and restart, repeated failures, fault injection, fuzzing, long-run
stability S6 and S8, regression), and add what is missing: timing analysis (no latency bound is claimed or
measured today), and per-architecture conformance (`backlog/24`). Observed behaviour is labelled as observed,
never as a guarantee. Priority P2. Depends on MC-0.2, MC-1.8. Acceptance: a capture per category on the
profile, and a written gap for each category not runnable there. Evidence: the captures. Effort L. Cost C0.
Objective RE, SA, FS. Status PARTIAL: the CLAUDE.md 22 suites exist and run on x86 QEMU by hand; chaos has run
on all five boards.

**MC-1.14 GDCS's isolation probes as kernel evidence.**
Objective: the conformance suite's Stage 2 probes (forged capability, kernel pointer, gated query, reboot,
directory acquire, fuzzed syscall) already pin kernel refusals from an installed package; capture their
results per release as evidence for the kernel's requirements. Priority P3. Depends on MC-0.2. Acceptance: a
capture per release, referenced from the registry. Evidence: captures. Effort S. Cost C0. Objective SA. Status
OPEN.

---

## Phase 1S: the supervisor, and the two together (post-v1; the same rules)

Added 2026-12-28. The supervisor is in the trusted base (CLAUDE.md 6.1): it holds restart and name authority and supplies the
image of every service. Leaving it out made the kernel's claims clean, and left the question a user has unanswered.

**MC-1S.1 The supervisor's assurance case.**
Objective: the obligations `SV-*` of `verification/supervisor/discovery.md` as claims with evidence: what is granted, under
which name, from which bytes, how often, and to whom the supervisor listens. Its decisions are first separated from its calls
where the discovery report says they are mixed. Priority P1. Depends on MC-1.1. Acceptance: each obligation is proved, tested or
recorded as neither. Evidence: the claims and what backs them. Effort XL. Cost C0. Objective FC, SA. Status PARTIAL: the
obligations are written, and who may command the supervisor is fixed and pinned (`backlog/fixed/118`, A18). Nothing is proved.

**MC-1S.2 What survives a bad supervisor.**
Objective: one table: for each security property, whether the kernel holds it alone, or it needs a correct supervisor, another
component, or the hardware; and what remains when the supervisor is compromised, broken, restarting or out of resources.
Priority P1, and first, since it is reading and not building. Depends on nothing. Acceptance: every property of the registry has
a row, and each "survives" names its theorem or test. Evidence: the table. Effort M. Cost C0. Objective SA. Status OPEN.

**MC-1S.3 The composed case, on one machine.**
Objective: the claims that need both, for the profile MC-1.8 chooses. Two correct parts are not taken to make a correct whole.
Priority P2. Depends on MC-1S.1, MC-1S.2, MC-1.8. Acceptance: every claim names everything it trusts, including the components in
"What the composed case has to admit" below. Evidence: the case. Effort L. Cost C0. Objective SA. Status OPEN.

**MC-1S.4 Component identities.**
Objective: a digest each for the kernel's own code, the supervisor, each `arch/<isa>` and each embedded image, beside the boot
image's, so that an unchanged kernel inside a changed image can be shown to be one. Priority P2. Depends on MC-0.4, MC-1.9.
Acceptance: a build writes them, and changing one service changes only its own and the image's. Evidence: the list, per release.
Effort M. Cost C0. Objective PR. Status OPEN.

### What the composed case has to admit

- **No supported machine confines every driver that can reach memory.** On the Pis and the VisionFive none is confined. On the
  T630 `ehci` and `block-driver` are not (CLAUDE.md 6.4). So on every board today, at least one driver is in the trusted base of
  any isolation claim. The composed case says so, or leaves those drivers out of the assessed configuration.
- **`fs` is trusted for packages.** The trust record and each package's grant are on `/system`, which every holder of `fs` can
  write (CLAUDE.md 14.1). Who published a package is therefore not a claim about the kernel and the supervisor alone.
- **The supervisor can run any bytes under any name.** That is its job, and no proof about the kernel limits it.

### Decided against, with the reason

A fuller programme was proposed on 2026-12-28. Its principles and its three cases are taken above. These parts are not:

| Proposed | Not taken because | Instead |
|---|---|---|
| Assess all four architectures at once | A result on one port says nothing of another, so it is four programmes, none finished | One machine first (MC-1.8). The others are listed as not assessed |
| Twenty-three documents | They would be kept by hand, and go stale one at a time | The registry, the two or three cases, and lists a script writes from them (MC-2.2) |
| A matrix of every requirement of every standard | Common Criteria's requirements apply once a security target selects them. Without one, most rows would be guesses | A short comparison by class now, and the matrix for the pathway chosen (MC-2.3) |
| Freeze the code during the assessment | It would stop v1's work, and leave a known defect in place | An assessment names a commit. A finding gets a backlog entry and is fixed there, on its own |
| Work as an independent evaluator | Nobody who wrote the code, or had it written, can be one | It is called internal everywhere. Independence is Phase 3 |
| The status SATISFIED | It reads as an evaluator's verdict | SUPPORTED, PARTLY SUPPORTED, NOT SHOWN, FAILS, NOT APPLICABLE (with why), NOT ASSESSED |
| The Separation Kernel Protection Profile as a target | It was withdrawn in 2011, and nothing is certified against it now | A technical benchmark only, never named as a route |
| Keep every log in the repository | They are large, and most are of runs that passed | A digest and a summary there, the log with the release |

### Taken as proposed

- Failed results are kept beside the later ones that passed.
- Every check is shown to catch a planted fault, as the gates here already are.
- An unchanged digest does not by itself keep old evidence valid: the compiler, the firmware or an assumption may have changed.
- A change to an unrelated service does not void the kernel's evidence.
- Nothing is called certified, and no assurance level is claimed. Until the assessment is done, nothing says that it was.

---

## Phase 2: internal certification readiness

**MC-2.1 The assurance case.**
Objective: an incremental, structured case: each claim precisely stated, with its evidence, proof references,
tests, assumptions, dependencies, counterexamples considered, residual risks and limitations, open to
challenge; unresolved gaps stay visible, and no requirement is weakened to make a claim fit. Priority P1.
Depends on MC-1.1, MC-1.6. Acceptance: a machine-checked case (every reference resolves) covering every
requirement. Evidence: the case. Effort L. Cost C0. Objective all. Status PARTIAL:
`docs/ENGINEERING_ASSURANCE.md` 3 and 7 are an informal start.

**MC-2.2 The evidence inventory, generated.**
Objective: one list of every evidence item, its capture, its commit and what it supports, generated from the
registry and the captures, never kept by hand. Priority P2. Depends on MC-1.1, MC-0.2. Acceptance: generated
by a script on every build. Evidence: the inventory. Effort M. Cost C0. Objective PR. Status OPEN.

**MC-2.3 A gap analysis against a chosen pathway.**
Objective: once a pathway is chosen (register X1), compare the evidence with what it requires, from public
material, or from the standard's text if bought (X2). Priority P2. Depends on MC-0.5, MC-2.1, the operator's
decision. Acceptance: a written gap list with an item for each gap. Evidence: the analysis. Effort M. Cost C0
(C1 if the standard is bought). Objective SA or FS. Status DEFERRED (waits for the decision).

**MC-2.4 The lightweight process, written down.**
Objective: describe, mapped to what already exists, how requirements, architectural decisions (the
constitution and its history), source control, change impact (MC-0.6), defects (`backlog/`, `audits/`),
regression evidence, dependency provenance (the licensing gate and audit), reproducible builds (MC-0.4),
release identification, artefact integrity (signed packages, `SHA256SUMS`), vulnerability handling
(`SECURITY.md`) and tool versions (MC-0.3) are handled, automated through the existing gates, with no new
bureaucracy and no commercial tooling. Priority P2. Depends on the Phase 0 and 1 process items. Acceptance:
each process names the gate or record that evidences it. Evidence: the description. Effort M. Cost C0.
Objective PR. Status OPEN.

**MC-2.5 A reproducibility drill.**
Objective: from a clean container and a commit, someone other than the author reproduces every evidence item.
Priority P2. Depends on MC-2.2. Acceptance: the drill's log, with every difference explained. Evidence: the
log. Effort M. Cost C0. Objective PR. Status OPEN.

**MC-2.6 Provenance of kernel code.**
Objective: resolve the kernel items of `audits/2026-12-12-driver-provenance.md` section 3 (the StarFive-derived
display code, the cited Circle sequence, the brcmstb PCIe sequence) by recording datasheet provenance or
reimplementing, with approval for any code change. Priority P2. Depends on the operator's approval.
Acceptance: each item resolved or recorded with its reason. Evidence: the register updated. Effort M. Cost C0.
Objective PR, SA. Status OPEN.

**MC-2.7 How assurance survives change.**
Objective: the maintenance procedure of `docs/miscis-certification.md` section 8: configuration
identification, change impact, proof regression, patch handling, compiler and hardware changes, the
reassessment a body would require (to learn before committing), and the guarantee that userspace work never
touches the kernel's evidence. Priority P3. Depends on MC-0.6, MC-1.9. Acceptance: the procedure, with its
automated parts running. Evidence: the procedure. Effort M. Cost C0. Objective PR. Status OPEN.

---

## Phase 3: independent technical review

**MC-3.1 Independent review of MISCIS-Lean and the correspondence.**
Objective: find formal methods researchers (university groups, the Lean community) willing to review the
model, its assumptions, its limitations and the refinement table, and publish what they find. Community peer
review is not accredited certification, and is said so. Priority P2. Depends on MC-1.2. Acceptance: at least
one independent review, published, its findings filed. Evidence: the review. Effort M (ours). Cost C0 to C1.
Objective FC. Status OPEN.

**MC-3.2 Public challenge of the assurance case.**
Objective: publish the case with an explicit invitation to break it; record each challenge and its outcome.
Priority P3. Depends on MC-2.1. Acceptance: published, with a channel for findings. Evidence: the findings log.
Effort S. Cost C0. Objective all. Status OPEN.

**MC-3.3 Funding, without depending on it.**
Objective: identify grants (formal methods, open-source security and research programmes), academic
collaborations, sponsors and an OEM adoption route that could fund Phase 4. Readiness never depends on the
outcome, nor on GodspeedOS's commercial success. Priority P3. Depends on MC-2.1 (a case to show). Acceptance: a
register of options with eligibility and deadlines. Evidence: the register. Effort M. Cost C0 to apply.
Objective all. Status OPEN.

**MC-3.4 A preliminary conversation with a certification body.**
Objective: when the operator judges it worthwhile, an exploratory conversation with a body such as exida,
TÜV Rheinland or TÜV SÜD about a standalone kernel's route. No paid service, purchase, contract or commitment
without explicit approval. Priority P3. Depends on MC-2.3. Acceptance: the conversation's outcome recorded.
Evidence: notes. Effort S. Cost C0 to C2. Objective SA or FS. Status DEFERRED (approval).

---

## Phase 4: accredited certification (funded only)

**MC-4.1 Choose the standard, level and body.**
Objective: the decision, from MC-2.3 and MC-3.4. Priority P3. Acceptance: recorded with its rationale.
Effort S. Cost C0 (the decision). Objective SA or FS. Status DEFERRED.

**MC-4.2 Assessment of one configuration.**
Objective: formal assessment against the agreed standard for the precisely identified profile (MC-1.9).
Priority P3. Depends on MC-4.1 and funding. Acceptance: the assessment's outcome, its scope stated exactly.
Effort XL. Cost C2. Objective SA or FS. Status DEFERRED (funding).

**MC-4.3 Keep it.**
Objective: run MC-2.7's procedure for every release that claims the certificate. Priority P3. Depends on
MC-4.2. Effort continuous. Cost C0 to C2. Objective PR. Status DEFERRED.

---

## Engineering constraints (from the brief)

No change to kernel behaviour, no new kernel responsibility (CLAUDE.md 4.3), no new runtime dependency, no
weakened invariant, the supervisor outside case A (cases B and C are Phase 1S), no delay to v1, no expenditure, and no claim of
certification or compliance that has not been independently established. MISCIS is not redesigned for a
speculative certification requirement.

## Next step

MC-0.1, MC-0.2 and MC-0.7: the boundary file, the evidence capture convention, and the stale-citation check.
All three are zero-cost scripts, and the rest of Phase 0 builds on them. After v1, MC-1S.2 is the first of the supervisor's.

---

## The brief, as given (2026-12-12)

Recorded as the operator gave it; only its em dashes are written as hyphens (CLAUDE.md 21) and its section
titles as headings.

**MISCIS - Independent Certification Readiness Backlog**

### Objective

Create a dedicated, long-term engineering backlog for preparing the MISCIS microkernel for independent verification, assurance assessment and eventual certification.

The scope is strictly limited to the MISCIS kernel, not the entire GodspeedOS operating system.

GodspeedOS is an independently funded open-source project with limited financial resources. Consequently, the immediate objective is certification readiness through disciplined engineering, automated evidence collection, formal verification and reproducible testing, rather than purchasing commercial certification services.

Formal certification is a post-v1 objective and must not become a blocker for the GodspeedOS v1 release.

### 1. Strict certification boundary

Include:

* MISCIS kernel source code.
* Architecture-specific kernel implementations.
* Kernel memory management.
* Capability creation, validation, delegation and revocation.
* Address-space isolation.
* Scheduling.
* IPC mechanisms.
* Interrupt mediation.
* Kernel boot and initialisation.
* Kernel-mediated supervisor restart.
* Unsafe Rust and assembly.
* MISCIS-Lean formal verification artefacts.
* Kernel-level hardware and compiler assumptions.

Explicitly exclude:

* Supervisor implementation.
* Userspace drivers.
* Filesystems.
* Networking.
* Package management.
* Applications.
* System utilities.
* Other GodspeedOS services.
* Distributed computing components.

Where an excluded component is relevant to a kernel guarantee, document its assumptions and interface obligations without expanding the certification boundary unnecessarily.

Do not claim that certification of MISCIS certifies GodspeedOS as a complete operating system or any system built upon it.

### 2. Investigate certification pathways

Research and compare applicable independent assurance and certification pathways, including:

* IEC 61508 functional safety.
* Common Criteria / ISO 15408 security assurance.
* Relevant microkernel and separation-kernel evaluation approaches.
* Independent formal verification assessments.
* Reusable software component certification.
* Open-source certification initiatives.

Study the assurance approaches adopted by established microkernels, particularly seL4.

Distinguish security assurance, functional safety, reliability and formal correctness. Do not treat these as interchangeable.

Determine which pathways are realistic for a standalone microkernel and which require a larger system context.

Do not prematurely commit to a particular standard, assurance level or certification organisation.

### 3. Establish the formal assurance boundary

Create a precise inventory of all MISCIS invariants.

For every invariant, document:

* Unique identifier.
* Mathematical definition.
* Engineering rationale.
* Applicable kernel components.
* Preconditions and assumptions.
* Permitted state transitions.
* Prohibited state transitions.
* Formal proof status.
* Implementation correspondence.
* Associated conformance tests.
* Known limitations.
* Outstanding verification obligations.

Maintain traceability between the architectural specification, Lean model, Rust implementation and executable tests.

Explicitly distinguish a proven mathematical model from a verified implementation.

### 4. Strengthen MISCIS-Lean

Create backlog items covering:

* Completeness of the formal model.
* Proof of invariant preservation across kernel state transitions.
* Capability authority and non-escalation.
* Memory isolation.
* IPC correctness.
* Scheduling properties.
* Supervisor restart semantics.
* Failure containment.
* Arithmetic bounds and overflow.
* Concurrency and interrupt interleavings.
* Deadlock and liveness properties where applicable.
* Identification of unproven assumptions and trusted axioms.
* Correspondence between formal definitions and executable kernel code.

Do not introduce unsupported claims of formal correctness.

Investigate practical approaches to reducing the gap between the Lean model and the Rust implementation.

### 5. Trusted computing base

Identify and document the complete trusted computing base required for each MISCIS assurance claim.

Include:

* Kernel code.
* Unsafe Rust.
* Assembly.
* Compiler and linker.
* Bootloader and firmware dependencies.
* Processor behaviour.
* MMU and interrupt controller.
* DMA and IOMMU assumptions.
* Memory ordering.
* Architecture-specific behaviour.
* Cryptographic primitives where applicable.
* Formal verification tools.

Identify which components are proven, tested, independently trusted or assumed correct.

Minimise the trusted computing base wherever architecturally appropriate, but do not redesign MISCIS solely for speculative certification requirements.

### 6. Requirements and traceability

Establish a machine-readable requirements and evidence registry.

Every kernel requirement should be traceable to:

* Architectural specification.
* Relevant source code.
* Formal proof, where applicable.
* Conformance tests.
* Hardware test results.
* Known limitations.
* Relevant defects and their resolutions.

Automate traceability validation wherever possible.

Avoid manually maintained documentation that can silently become stale.

### 7. Testing and verification evidence

Extend the existing GDCS, self-check and chaos testing infrastructure to produce reproducible kernel assurance evidence.

Create backlog items for:

* Boundary-value testing.
* Invalid capability operations.
* Unauthorised memory access.
* Malformed IPC.
* Resource exhaustion.
* Interrupt storms.
* Concurrent operations.
* Supervisor failure and restart.
* Repeated service failures.
* Fault injection.
* Long-duration stability testing.
* Architecture-specific conformance.
* Hardware fault containment within documented assumptions.
* Fuzzing.
* Regression testing.
* Timing and scheduling analysis.

Retain raw test results, configuration details, source commit identifiers and reproducible execution instructions.

Clearly distinguish observed behaviour from mathematically established guarantees.

### 8. Hardware certification profiles

Investigate defining narrowly scoped reference hardware profiles.

Do not assume that certification on one architecture or hardware configuration automatically extends to another.

For each profile, record:

* Processor and revision.
* Hardware platform.
* Firmware version.
* Compiler and toolchain versions.
* Kernel configuration.
* Memory protection mechanisms.
* Interrupt architecture.
* DMA isolation capabilities.
* Hardware assumptions.
* Known hardware errata.

Prioritise affordable, accessible physical hardware.

Consider initially pursuing assessment for a single well-understood reference platform to minimise cost and complexity.

### 9. Development process and configuration management

Establish lightweight, auditable engineering processes covering:

* Requirements management.
* Architectural decisions.
* Source control.
* Change impact analysis.
* Defect tracking.
* Regression evidence.
* Dependency provenance.
* Reproducible builds.
* Release identification.
* Artefact integrity.
* Security vulnerability handling.
* Verification tool versioning.

Automate these processes through existing CI infrastructure wherever practical.

Do not introduce unnecessary corporate bureaucracy or expensive commercial tooling.

### 10. Assurance case

Develop an incremental MISCIS assurance case.

For every assurance claim, identify:

* The precise claim.
* Supporting evidence.
* Formal proof references.
* Test evidence.
* Assumptions.
* Dependencies.
* Counterexamples considered.
* Residual risks.
* Limitations.

The assurance case must remain open to independent challenge.

Do not conceal unresolved verification gaps or weaken requirements simply to obtain favourable results.

### 11. Independent review strategy

Investigate affordable opportunities for independent review through:

* University research groups.
* Formal methods researchers.
* Operating system security researchers.
* Open-source foundations.
* Academic collaborations.
* Research grants.
* Public technical review.
* Commercial partners.
* Government-funded research programmes.

Distinguish community peer review from accredited certification.

Investigate preliminary consultations with organisations such as TÜV Rheinland, TÜV SÜD and exida when financially appropriate.

Do not commission paid services, purchase standards, enter contractual commitments or incur expenditure without explicit approval.

### 12. Financial constraints

The certification readiness programme must initially operate with no additional mandatory expenditure.

Prefer:

* Open-source verification tools.
* Existing CI infrastructure.
* Existing physical hardware.
* Automated evidence generation.
* Publicly accessible research.
* Academic collaboration.
* Reproducible engineering artefacts.

Identify tasks requiring external expenditure and defer them until funding becomes available.

Investigate whether eventual certification could be funded through grants, sponsorship, commercial partnerships or an OEM adoption programme.

Do not make certification readiness dependent on the commercial success of GodspeedOS.

### 13. Backlog organisation

Create a dedicated MISCIS certification readiness backlog within the existing repository structure.

Organise tasks into the following phases:

Phase 0 - Continuous evidence collection

* Low-cost activities that can begin immediately without delaying v1.

Phase 1 - Post-v1 assurance preparation

* Requirements, traceability, formal verification and implementation correspondence.

Phase 2 - Internal certification readiness

* Complete assurance case, evidence inventory, reproducibility and internal gap analysis.

Phase 3 - Independent technical review

* External academic, community or professional assessment.

Phase 4 - Accredited certification

* Formal assessment against an agreed standard and precisely defined hardware and software configuration, subject to funding.

Each backlog item must contain:

* Unique identifier.
* Objective.
* Priority.
* Dependencies.
* Acceptance criteria.
* Required evidence.
* Estimated engineering effort.
* Financial cost classification.
* Applicable assurance or certification objective.
* Current status.

Inspect existing repository documentation, tests and formal verification artefacts before creating backlog items. Reuse existing work and avoid duplicating completed activities.

### 14. Post-certification maintenance

Investigate how future MISCIS releases would maintain their assurance status.

Include:

* Certified configuration identification.
* Change impact analysis.
* Security patch handling.
* Proof regression.
* Compiler and hardware changes.
* Reassessment requirements.
* Certification scope limitations.

Ensure that ordinary userspace development does not unnecessarily invalidate kernel assurance evidence.

### Engineering constraints

This is a planning and certification readiness exercise.

Do not:

* Modify kernel behaviour.
* Expand MISCIS responsibilities.
* Introduce new runtime dependencies.
* Weaken architectural invariants.
* Include the supervisor in the certification scope.
* Delay GodspeedOS v1.
* Incur expenditure.
* Claim certification or compliance that has not been independently established.

### Deliverables

Produce:

1. A dedicated certification readiness backlog.
2. A proposed certification boundary.
3. A comparison of potential certification pathways.
4. An inventory of existing assurance evidence.
5. A preliminary gap analysis.
6. A prioritised roadmap.
7. A zero-additional-cost evidence collection strategy.
8. A register of external dependencies, expenditure and unresolved questions.

### Guiding principle

MISCIS should become independently assessable as a small, stable, formally specified and verifiable computing foundation.

Certification readiness should emerge naturally from sound engineering practices rather than becoming a separate, expensive engineering programme.

Prepare the evidence now. Pursue independent certification when the technology, opportunity and funding justify it.
