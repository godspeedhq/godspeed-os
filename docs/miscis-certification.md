# MISCIS certification readiness

> **What this is.** The plan for making the MISCIS kernel independently assessable: the boundary of what
> would be assessed, the pathways that exist, the evidence the repository already holds, the gaps, a
> roadmap, and what it would cost. The work items and their status live in `backlog/104-miscis-certification.md`;
> this note explains them.
>
> **What this is not.** MISCIS is not certified, assessed or compliant with any standard, and nothing here
> says or implies otherwise. Certification is a post-v1 objective and does not block v1. Every pathway
> below is described from public information and has not been checked against the purchased text of the
> standard; those descriptions are marked for confirmation.

## 1. The guiding principle

MISCIS should become independently assessable as a small, stable, formally specified and verifiable
foundation. Readiness should fall out of the engineering the project already does (gates, proofs, host
tests, suites, hardware cards), recorded so that a stranger can rerun it, and not become a separate,
expensive programme. Prepare the evidence now; seek certification when the technology, an opportunity and
funding justify it.

## 2. The proposed certification boundary

There are three cases, kept apart (2026-12-28, `backlog/104` Phase 1S):

| Case | What it covers | What it may assume |
|------|----------------|--------------------|
| **A. MISCIS** | The kernel, as drawn below | Nothing about the supervisor: its claims hold for a hostile one |
| **B. The supervisor** | Its policy: what it starts, from which bytes, with which authority, how often, and whom it obeys (`verification/supervisor/discovery.md`) | Case A |
| **C. The two together** | The claims that need both, on one named machine | Whatever else that machine must trust, each named: its unconfined drivers first |

A is the one that could stand alone, so it is never widened to make B or C easier. The rest of this section draws A.

**Inside** (the target of evaluation): the code in `kernel/`, which is what MISCIS is (CLAUDE.md 4.3).

| In scope | Where it is |
|----------|-------------|
| Kernel source, every `arch/<isa>` built for the assessed profile | `kernel/src` |
| Memory management and address-space isolation | `kernel/src/memory`, the arch page tables |
| Capability creation, validation, delegation, revocation, generations | `kernel/src/capability` |
| Scheduling, per-core run queues, preemption | `kernel/src/task` |
| IPC: queues, reply place, routing, the name directory | `kernel/src/ipc` |
| Interrupt mediation | `kernel/src/interrupt`, the arch interrupt code |
| SMP routing and wake-up | `kernel/src/smp` |
| Boot and initialisation, up to the supervisor's spawn | the arch entry paths, `kernel/src/main.rs` |
| The kernel's part of supervisor restart: respawn on death, reclaim first, unbounded by design | `task::spawn_supervisor` and the death path (CLAUDE.md 6.2) |
| Every `unsafe` block and all assembly | `audits/unsafe-audit.md` |
| MISCIS-Lean and the other kernel verification artefacts | `verification/`, `tests/kani`, `tests/creusot`, `tests/host-ipc` |
| Hardware and compiler assumptions the kernel relies on | to be written (backlog/104 MC-1.6) |

**Outside**: the supervisor's implementation, every userspace driver, `fs`, networking, the package
manager, applications, utilities, all other services, and any distributed component.

**How an excluded component appears.** Only as an assumption or an interface obligation. Where possible
a kernel claim is stated so that it holds for ANY userspace, a hostile supervisor included. Most of the
capability theorems already have that form: the model's userspace is adversarial. Where a claim does
depend on the supervisor (it holds `IMAGE_SPAWN`, so it decides which code runs under which name and with
which delegatable privileges, CLAUDE.md 14.1), the claim names that obligation instead of pulling the
supervisor in.

**Three things the boundary must state openly:**

1. **The supervisor's image is inside the kernel's binary** (`SUPERVISOR_ELF`), so an assessed kernel
   binary carries an unassessed program. The certified artefact is the kernel with the supervisor treated
   as data it loads, and the evidence must show the kernel's guarantees do not depend on what that image
   does.
2. **DMA.** Without an IOMMU confining a device, a driver can program its device to write anywhere, so no
   kernel isolation claim survives a malicious DMA-capable driver on that machine (CLAUDE.md 6.4). Every
   isolation claim is therefore conditioned on the profile: on an IOMMU-confined device it is the kernel's;
   elsewhere it is an assumption about every DMA-capable driver.
3. **Certifying MISCIS certifies nothing built on it.** Not GodspeedOS, not a product. A system integrator
   would still assess their own system, using the kernel's evidence as an input.

## 3. Pathways, compared

The four kinds of assurance are different questions and are not interchangeable:

- **Formal correctness**: the code (or a model of it) provably meets a specification.
- **Security assurance**: an evaluator's confidence that security functions resist a defined attacker.
- **Functional safety**: the risk of harm from a failure is reduced to a tolerable level, by process and
  by technique.
- **Reliability**: how often it fails in use, measured.

| Pathway | What it assesses | Fits a standalone kernel? | Cost and shape | Fit for MISCIS today |
|---------|------------------|---------------------------|----------------|----------------------|
| **Independent formal verification review** (academic or community) | Whether the proofs prove what they claim, and how far the model matches the code | Yes, directly | Low money, high effort; needs reviewers | **The first realistic step.** The Lean model, its limitations and the refinement table exist to be challenged |
| **Common Criteria / ISO 15408** | Security functions against a Security Target, usually conformant to a Protection Profile, at an assurance level | A kernel can be a TOE, but evaluation needs a sponsor, an accredited lab and a national scheme; the one written for separation kernels (SKPP, version 1.03, 2007) was withdrawn in 2011 and is a benchmark, not a route. The current edition is CC:2022 | High: lab fees, months to years, a sponsor | Not before an assurance case and a sponsor exist (Phase 4) |
| **IEC 61508** (functional safety) | A safety-related system's development and techniques against a target SIL | Only in the context of a safety function. Part 3 gives routes for pre-existing software (compliant development, proven in use, or assessment of non-compliant development; to confirm against the text). A kernel is assessed as a compliant item for reuse, not "certified" on its own | High: a certification body, process evidence across the lifecycle | Long term; the development process (section 7) would need to grow first |
| **ISO 26262 Safety Element out of Context**, and similar reuse routes | A component developed against assumed requirements, for later integration | The route was made for components like this | High, and domain-specific (automotive) | Only with an automotive partner |
| **IEC 62443-4-1 / 4-2** (industrial security, process and component) | A component's security capabilities and its supplier's development process | Component-level by design | Medium-high, certification bodies | A plausible security route for an OEM partner; to investigate |
| **Open-source and reuse initiatives** (for example the ELISA project's work on Linux in safety systems, and Zephyr's safety effort) | How open projects organise process evidence for later certification | Their methods transfer even where their scope does not | Low: public material | Read now (Phase 0) |

**What seL4 shows.** seL4 is the reference for a formally verified microkernel. Its published proofs run
from an abstract specification down to its C code (and, for some configurations, to the binary), with
security properties (integrity, confidentiality) proved on top, for specific architectures and
configurations, and primarily for single-core configurations. Its lessons for MISCIS, all to be confirmed
against its own papers and documentation:

- the strongest claim was won by **proving refinement to the real code**, not only properties of a model.
  MISCIS's Lean work today stops at the model, with a source-reviewed link (section 5);
- every claim is **bound to a configuration and an architecture**; a proof on one does not transfer;
- the **assumptions are published** (compiler, assembly, boot code, hardware, cache and TLB management),
  which is what MISCIS's `verification/miscis-lean/docs/assumptions.md` should grow into;
- proofs were **maintained with the code**, change by change, which is what made them durable.

**Not decided:** which standard, which assurance level, which body. That decision waits for Phase 2's gap
analysis and for a concrete opportunity (a partner's domain decides between safety and security).

## 4. The evidence that already exists

The evidence is unusually strong for a project of this size, and it is mostly machine-run.

| Evidence | What it establishes | Where | Runs |
|----------|---------------------|-------|------|
| The invariant registry | Nine kernel invariants (CAP-001/002, MEM-001, IPC-001/002, SCH-001/002, INT-001, SMP-001), each with its code, its checks and what is not established, in a fixed five-word vocabulary | `verification/invariants/registry.md` | by hand, cited by gates |
| MISCIS-Lean | Machine-checked theorems about a model of all six responsibilities, joined; resting only on Lean's three standard axioms | `verification/miscis-lean` (proof register, assumptions A1 onward, limitations, refinement table) | `.github/workflows/verify-miscis.yml` on a kernel or model change |
| Refinement table | For each of 257 model steps, what links it to the Rust: 73 pinned, 15 partial, 152 review only (at `d524357f`) | `verification/miscis-lean/docs/refinement.md` | by hand |
| Kani | Bounded model checking of the real capability files | `tests/kani` | `.github/workflows/verify.yml` on a pull request |
| Creusot | Deductive proofs of contracts on production functions | `tests/creusot` | by hand or in the container |
| Host tests | The real IPC, routing and naming files on the host, including scenarios that pin each fixed defect | `tests/host-ipc`, `cargo test -p kernel --lib` | every build |
| Mutation testing | Which kernel mutants survive the host tests; the survivor list may only shrink | `kernel/mutants-survivors.txt`, `scripts/mutants_check.py` | dispatched |
| Architectural gates | The six responsibilities, syscall gating, arch boundary, unsafe audit, source orders the proofs assume | `scripts/commandments.py`, `scripts/syscall_gate_check.py`, `scripts/source_order_check.py`, `scripts/unsafe_check.py` and others | every build |
| QEMU suites | Identity Tests 1-15, property P1-P10, fuzz F1-F8, stress, adversarial A1-A20, chaos | `osdev/src/validator.rs` | by hand; x86 QEMU only |
| Hardware cards | Five boards per fix | `backlog/90` and the fixed entries | by hand |
| Reproducible proof environment | Pinned Ubuntu, Rust, Kani, Creusot | `verification/Containerfile` | by hand |
| Pinned compiler | A dated nightly, so a commit names its compiler | `rust-toolchain.toml` | every build |
| Defect record | Every defect found, with its evidence and fix | `backlog/`, `audits/` | always |
| Honest-claims document | What is and is not established, by area | `docs/ENGINEERING_ASSURANCE.md` | by hand |

## 5. Preliminary gap analysis

Ordered roughly by how much each would weigh with an assessor.

1. **Model-to-code correspondence is review, not proof.** 152 of 257 steps are linked by reading only;
   no tool reads Lean and Rust together. This is the largest gap between "a proven model" and "a verified
   kernel", and the two must never be conflated.
2. **No concurrency.** Steps are atomic in the model; weak memory and cross-core interleavings are not
   modelled or checked on any port (registry, three stated limits). The kernel is SMP.
3. **Memory, scheduling and interrupts are mostly review** (105 of 115 steps).
4. **The compiler is an unqualified nightly**, needed by an x86-only crate; whether the other ports
   build on stable is untested.
5. **Hardware and boot assumptions are not written as one list** (MMU, TLB, interrupt controller, memory
   ordering, firmware state at entry, Limine, OpenSBI, the Pi firmware).
6. **No requirements registry.** Requirements live in CLAUDE.md prose, the registry and the proof
   register, joined by citation, not by a machine-checked trace.
7. **The QEMU suites run only on x86 and only by hand**; CI minutes are paused for them; hardware logs
   are not published.
8. **No independent review** of any of it (`docs/ENGINEERING_ASSURANCE.md` 9).
9. **No assurance case** joining claims to evidence.
10. **Process evidence** an assessor expects (change impact, configuration identification, tool
    versions per result) exists in practice but is not recorded in an assessable form.
11. **Kernel code derived from GPL vendor drivers** (`kernel/src/arch/riscv64/display.rs`) and a sequence
    cited to a GPL-3.0 project (`audits/2026-12-12-driver-provenance.md` section 3): a provenance question
    an assessor or a partner's lawyer will ask.

## 6. Roadmap

| Phase | When | Aim | Exit |
|-------|------|-----|------|
| **0. Continuous evidence** | Now, alongside v1, never delaying it | Record what already runs: tool versions, commits and raw outputs; write down the boundary and the assumptions | Every evidence item in section 4 reproducible from a commit by a stranger |
| **1. Assurance preparation** | After v1 | Requirements registry and trace check; close correspondence gaps; extend Lean (concurrency, memory, scheduling); a reference profile chosen | A trace from every requirement to code, proof or test, checked on every build |
| **2. Internal readiness** | After Phase 1 | The assurance case, the evidence inventory, an internal gap analysis against a chosen pathway | A case a stranger can challenge, with its residual risks written |
| **3. Independent review** | When reviewers are found | Academic, community or professional review of the proofs and the case | A published review, and the findings worked into the backlog |
| **4. Accredited certification** | Only with funding and a partner | Assessment against an agreed standard, for one profile | A certificate for a precisely identified configuration |

## 7. The zero-additional-cost strategy

Everything in Phases 0 to 2 can be done with what the project already has:

- **Open tools only**: Lean, Kani, Creusot, proptest, cargo-mutants, Miri, QEMU, Python. Already pinned.
- **Local runs, captured.** CI minutes are paused, so evidence is produced locally and committed: the
  command, the commit, the tool versions and the raw output, under an evidence directory, with digests.
  A local run whose output is committed is as reproducible as a CI run.
- **Existing boards.** Five boards are already on the bench; a reference profile is chosen from them.
- **Gates, not documents.** Every new record is checked by a script on every build, as the registry, the
  baselines and the refinement count already are, so nothing becomes silently stale.
- **Public research.** seL4's papers and documentation, ELISA's and Zephyr's public material, the public
  parts of each standard's ecosystem.

**What would cost money** (deferred; nothing is spent without the operator's approval): the purchased text
of a standard; a certification body's or evaluation lab's fees; a qualified compiler toolchain; a sponsor
for a Common Criteria evaluation; dedicated CI capacity; additional reference hardware.

**How it might be funded**, to investigate, not to depend on: research grants (formal methods and
open-source security programmes), academic collaborations, sponsorship, an OEM adoption programme. The
readiness work does not depend on any of them.

## 8. Post-certification maintenance

A certificate names one configuration. Keeping it means:

- **Configuration identification**: the certified commit, profile, toolchain and build flags, recorded
  and reproducible (MC-0.3, MC-1.9).
- **Change impact analysis**: every kernel change says which requirements, proofs and tests it touches;
  a change outside `kernel/` touches none, so ordinary userspace development never invalidates the
  kernel's evidence. That separation is already structural (the kernel is one directory, and the gates
  can tell).
- **Proof regression**: the Lean, Kani and Creusot runs on every kernel change, as CI already does.
- **Security patches**: a fix ships with its impact analysis and the reruns it requires; the reassessment
  a body requires for it is that body's rule and must be learned before committing.
- **Compiler and hardware changes**: a new toolchain or board is a new configuration until shown
  otherwise.
- **Scope**: the certificate's limits are restated with every release that claims it.

## 9. Register of external dependencies, expenditure and open questions

| # | Item | Kind | Cost | Status |
|---|------|------|------|--------|
| X1 | Which pathway (security, safety or both) | decision | none | open: waits for a partner's domain |
| X2 | The text of the chosen standard | purchase | standard's price | deferred |
| X3 | An accredited body or lab (exida, TÜV Rheinland, TÜV SÜD and others) | service | fees | deferred; a preliminary consultation only with approval |
| X4 | A qualified Rust toolchain, or a qualification argument for rustc | tool | possibly a subscription | open |
| X5 | Whether the kernel builds on stable Rust on each port | question | none | open (MC-1.7) |
| X6 | Independent reviewers of MISCIS-Lean | people | none to modest | open (MC-3.1) |
| X7 | Which reference profile | decision | none if an existing board | open (MC-1.8) |
| X8 | Closed firmware in the boot path (the Pi's VideoCore firmware; the PCs' UEFI) | assumption | none | open: weighs on X7 |
| X9 | Kernel code with GPL-derived provenance | legal/provenance | none | open (`audits/2026-12-12-driver-provenance.md`) |
| X10 | Copyrightability and authorship of AI-assisted code, for an assessor's process questions | legal | review fees | open (licensing audit L1) |
| X11 | CI capacity for the suites | infrastructure | minutes | deferred; local capture instead |
| X12 | Funding: grants, sponsors, OEM programme | funding | none to apply | to investigate (MC-3.3) |
