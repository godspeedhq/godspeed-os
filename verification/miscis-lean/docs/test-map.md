# The section 22 tests and the proofs

One row per test in CLAUDE.md 22 and `osdev/src/validator.rs`, saying whether MISCIS-Lean proves the test's claim
about the model, and with which theorems (backlog/fixed/123). `scripts/test_map_check.py` holds it: every test ID in
both places has exactly one row here, every theorem a row names is in `Audit.lean`'s axiom audit, a row that says
`proved` or `partly` names at least one, and a row that says `outside` names none and gives its reason.

**What a row means.** A test runs the real binary on x86 QEMU or a board, and its claim held where it looked. A
proof says the claim holds in every reachable state of the model, for every argument an adversarial task can pass.
They are different evidence and neither replaces the other: the proof covers every case the test samples, and the
test checks that the binary behaves as the model says, which no proof here does (the model is source-reviewed
against the Rust, `limitations.md`). The registry's words stay apart for the same reason
(`verification/invariants/registry.md`).

- **proved**: the test's claim, as the model can state it, is a theorem. The last column says what of the test the
  model does not state at all (most often the error code, which the model does not distinguish).
- **partly**: a theorem covers part of the claim; the last column says which part is not covered.
- **outside**: the claim is not a property of the model. Fuzz is about the implementation (no panic on any input:
  Kani's and Creusot's ground), stress is drift over hours, performance is cycle counts, chaos is degraded hardware,
  and some identity tests are about boot, the timer or a disk. These stay tests.

**Brutal variants.** A `validator.rs` test whose `spec_ref` names a brutal variant (`Brutal Property BP3`, `Brutal
Adv BA4`, `Brutal Chaos BC2`, `Brutal Fuzz BF1`, `Brutal Stress BS5`, `Brutal Perf BP7`) makes the claim of its base
test (P3, A4, C2, F1, S5, B7) at a larger count, and is covered by that test's row. The brutal identity tests
T11 to T13 make claims of their own and have rows.

## Identity (CLAUDE.md 22, Tests 1 to 15)

| Test | Claim | Status | Lean | Not covered, or why outside |
|---|---|---|---|---|
| 1A | a healthy multi-core boot reaches steady state | outside | | boot and console output on a machine; the model starts from the state before the supervisor exists |
| 1B | a corrupt supervisor image panics the kernel | outside | | ELF loading and a panic; the model has no image bytes |
| 2A | a task holding `log_write` can log | outside | | the log syscall changes no modelled state |
| 2B | a task without `log_write` is refused | outside | | the log syscall changes no modelled state; its gate is `scripts/syscall_gate_check.py`'s |
| 3A | a send with a SEND capability is received | proved | `delivers_step`, `Tests.Join.sup_delivers` | that the receiver's `recv` returns it is the `recvNone` step, not a theorem |
| 3B | a send without the SEND right is refused, the queue untouched | proved | `message_needs_send_cap`, `Tests.Join.child_refused` | the error code (`CapInsufficientRights`) |
| 4A | a send to a dead endpoint fails | proved | `ended_never_valid`, `message_needs_send_cap` | the error code (`EndpointDead`) |
| 4B | a sender blocked on a full queue wakes when the endpoint dies | proved | `no_wait_on_dead`, `Tests.IPC.blocked_reachable` | the error code it wakes with |
| 5A | a capability with GRANT moves to the receiver and leaves the sender | proved | `post_moves`, `install_moves`, `Tests.Flight.moved_not_copied` | |
| 5B | a capability without GRANT cannot be sent; the sender keeps it | proved | `provenance_step` | the error code (`CapNotGrantable`) |
| 6A | a restarted service comes back as a new task | outside | | the restart is the supervisor's policy; what the respawn's endpoint is, is 6B's and P8's |
| 6B | a capability from before a restart is dead; reacquiring by name works | proved | `stale_never_valid`, `name_repointed_fresh`, `Tests.Owner.old_cap_not_live` | the error code |
| 7A | allocation within the limit succeeds | outside | | a successful allocation needs free frames on the machine, which the model does not bound |
| 7B | allocation past the limit is refused; a protection fault kills the task | partly | `within_budget` | the fault: a task may die at any step in the model, which does not show that a fault kills it |
| 8A | a yielding service and another share a core | outside | | timer preemption and fairness |
| 8B | a tight loop is preempted | outside | | timer preemption and fairness |
| 9A | a send crosses cores | partly | `delivers_step`, `j5a_actor_pinned` | the send step has no core condition, so it is the same on any core; the IPI that wakes the receiver is not modelled |
| 9B | a forged capability is refused across cores | proved | `no_right_from_nowhere`, `provenance_run` | the error code |
| 10A | a restart with a placement override runs on the new core | outside | | placement is the supervisor's and the scheduler's choice of core, not modelled as policy |
| 10C | a contract that requires a core the machine does not have is refused, never moved | outside | | placement is the supervisor's and the scheduler's choice of core, not modelled as policy |
| 10B | after a restart on another core, the old capability is dead and the name resolves anew | proved | `stale_never_valid`, `name_repointed_fresh`, `Tests.Owner.old_cap_not_live` | which core the new instance runs on |
| 11 | a name resolves to the new instance after a restart | proved | `name_repointed_fresh`, `Tests.Owner.restart_repoints` | the supervisor's restart and its log lines |
| 12 | a confined driver cannot DMA outside its arena | partly | `who_writes`, `Tests.Memory.unconfined_reaches_private` | the model takes a confined device's reach as its arena; whether the IOMMU really refuses is what the test checks |
| 13 | `fs` survives its own restart with its data | outside | | a disk, a journal and a mount |
| 14 | a file is a capability: unforgeable, non-escalating, revocable | partly | `no_right_from_nowhere`, `resourceMint_sub`, `narrowRecv_sub`, `ended_never_valid` | `fs` refusing a write carried under a read-validated badge is `fs`'s code |
| 15 | the supervisor survives its own restart | partly | `at_most_one_supervisor` | the respawn happening (a liveness claim) and the reconcile, which is the supervisor's code |
| IR1A | an interrupt is delivered to the driver that routed it | partly | `j4_routes_live`, `Tests.JoinIrq.delivered` | the hardware line and the vector |
| IR1B | an interrupt nobody routed is discarded, no panic | partly | `route_owned` | that the kernel does not panic on it |
| T11 | a queue takes exactly sixteen, and the seventeenth send blocks | proved | `queue_bounded`, `send_outcome_exhaustive`, `blocks_step` | |
| T12 | a capability passed A to B to C moves each time and needs GRANT each time | proved | `provenance_step`, `post_moves`, `obtained_by_granter` | |
| T13 | a sender blocked across cores wakes when the endpoint dies | proved | `no_wait_on_dead` | the cross-core IPI; nothing in the model depends on the core |
| SMP-2 | boot at two cores | outside | | as 1A |
| SMP-8 | boot at eight cores | outside | | as 1A |
| SMP-16 | boot at sixteen cores | outside | | as 1A |

## Property (P1 to P10)

| Test | Claim | Status | Lean | Not covered, or why outside |
|---|---|---|---|---|
| P1 | random bytes are never accepted as a capability | partly | `no_right_from_nowhere`, `provenance_run` | a slot number out of range cannot be written in the model (`Slot` is `Fin 64`); decoding raw syscall words is the implementation's (F1, F6) |
| P2 | a generation only goes up | proved | `gen_mono_star` | |
| P3 | rights never widen on a transfer | proved | `derive_sub`, `narrowRecv_sub`, `installCopy_sub`, `resourceMint_sub`, `no_right_from_nowhere` | |
| P4 | allocation accounting is exact | partly | `within_budget` | that the count equals the pages mapped is not stated; the model proves only that it never passes the limit |
| P5 | every live endpoint has exactly one owning task | proved | `endpoint_one_owner`, `Tests.Owner.restarted_one_owner`, `Tests.Owner.twoOwners_unreachable` | the reply endpoint, which the model does not have |
| P6 | a queue's head, tail and count agree, within sixteen | partly | `queue_bounded` | the queue is a list in the model; head and tail are Creusot's (`verification/invariants/registry.md`) |
| P7 | no core reads a dead task's frames through a stale translation | partly | `freed_only_by_reclaim`, `j6_reclaim_quiescent`, `zero_on_handout` | translations and the TLB are not modelled; the proofs say a frame is freed only once no core runs its task, and handed out zeroed |
| P8 | after a restart, the name resolves at a higher generation | proved | `name_repointed_fresh`, `Tests.Owner.restart_name_newer` | |
| P9 | ending a resource invalidates every holder's capability | proved | `stale_never_valid`, `ended_never_valid` | |
| P10 | every send has exactly one outcome | proved | `send_outcome_exhaustive`, `send_outcome_exclusive` | which error code a refusal returns |

## Fuzz (F1 to F8)

| Test | Claim | Status | Lean | Not covered, or why outside |
|---|---|---|---|---|
| F1 | random syscall arguments never panic the kernel | outside | | about the implementation, not the model: Kani's and Creusot's ground |
| F2 | random syscall numbers never panic the kernel | outside | | about the implementation |
| F3 | mutated ELF images never panic the kernel | outside | | about the implementation; the model has no image bytes |
| F4 | malformed contracts are refused | outside | | `osdev`'s validator, not the kernel |
| F5 | random message bodies never panic the kernel | outside | | about the implementation; a message is a number in the model |
| F6 | malformed embedded capabilities never panic the kernel | outside | | about the implementation |
| F7 | random generations never panic the kernel | outside | | about the implementation; that a wrong generation authorises nothing is P9's |
| F8 | random memory requests never panic the kernel | outside | | about the implementation; the budget is 7B's |

## Stress (S1 to S10)

| Test | Claim | Status | Lean | Not covered, or why outside |
|---|---|---|---|---|
| S1 | an hour of `try_send` on a full queue | outside | | drift under load over time |
| S2 | 100k kill and respawn cycles | outside | | drift under load over time |
| S3 | all-to-all IPC across cores | outside | | drift under load over time |
| S4 | 100k capability creates and destroys | outside | | drift under load over time |
| S5 | the generation counter wraps | outside | | the kernel panics before 2^32, and the model takes no step past it (`KillGens`) |
| S6 | 24 hours of ping and pong | outside | | drift under load over time |
| S7 | 10k allocate-and-free cycles | outside | | drift under load over time |
| S8 | 24 hours idle | outside | | drift over time |
| S9 | an interrupt and IPI storm | outside | | drift under load over time |
| S10 | killing a service held by many revokes every holder | partly | `stale_never_valid` | the proof is the propagation (one generation ends every holder's capability at once); the load is not modelled |

## Performance (B1 to B10)

| Test | Claim | Status | Lean | Not covered, or why outside |
|---|---|---|---|---|
| B1 | same-core IPC latency | outside | | a measured number |
| B2 | cross-core IPC latency | outside | | a measured number |
| B3 | the `yield` floor | outside | | a measured number |
| B4 | the cost of a capability check | outside | | a measured number |
| B5 | the cost of a spawn | outside | | a measured number |
| B6 | the cost of a restart | outside | | a measured number |
| B7 | capability table contention | outside | | a measured number |
| B8 | allocator throughput | outside | | a measured number |
| B9 | a 4 KiB message copy | outside | | a measured number |
| B10 | a scheduler decision | outside | | a measured number |

## Adversarial (A1 to A20)

| Test | Claim | Status | Lean | Not covered, or why outside |
|---|---|---|---|---|
| A1 | random values used as capabilities authorise nothing | partly | `no_right_from_nowhere`, `provenance_run` | as P1: raw values outside a slot's range |
| A2 | brute-forcing endpoint ids reaches nothing | proved | `message_needs_send_cap`, `blocked_needs_send_cap` | the error code |
| A3 | allocating past the limit fails on every path | partly | `within_budget` | the model counts `AllocMem`; other paths that take frames (a spawn's image, a DMA arena) are bounded by review |
| A4 | a capability is not used for a right it lacks | proved | `message_needs_send_cap` | the error code |
| A5 | racing a send with the revocation of its capability | partly | `stale_never_valid`, `ended_never_valid` | the model's steps are atomic by assumption (`docs/assumptions.md`); the race inside the kernel is what the test exercises |
| A6 | filling the capability table does not deny the kernel | outside | | the table's size is the type `Slot`; that a full table is refused without a panic is the implementation's |
| A7 | IPC timing does not reveal a partner | outside | | timing |
| A8 | a tight loop cannot monopolise a core | outside | | timer preemption |
| A9 | a task cannot spawn without the supervisor | proved | `only_supervisor_holds_image_spawn` | |
| A10 | kernel addresses as syscall arguments are refused | partly | `UserPtr.x86_sound`, `UserPtr.a64_sound`, `UserPtr.rv64_sound`, `UserPtr.arm_sound`, `UserPtr.wrap_refused` | the check is proved; that every syscall uses it is reviewed |
| A11 | `InspectKernel` system queries need `INTROSPECT` | partly | `holder_row` | who can hold `INTROSPECT` is proved; the gate is `scripts/syscall_gate_check.py`'s |
| A12 | `Reboot` and `PowerOff` need their capability | partly | `only_shell_reboots`, `only_shell_powers_off` | who can hold them is proved; the gate is `scripts/syscall_gate_check.py`'s |
| A13 | `AcquireSendCap` needs a declared peer or `ACQUIRE_ANY` | proved | `endpoint_holder` | the error code |
| A14 | a ring-3 CPU exception kills the task, not the kernel | outside | | CPU faults are not modelled |
| A15 | a bad user pointer kills the caller, not the kernel | partly | `UserPtr.x86_sound`, `UserPtr.wrap_refused` | the pointer check is proved; the kill is not modelled |
| A16 | `CallDeadline` returns on its deadline | outside | | time is not modelled |
| A17 | a reply capability carries one message | proved | `once_step`, `spent_sends_nothing`, `Tests.Once.no_duplicate` | |
| A18 | a task without `service_control` cannot have the supervisor restart a service | partly | `controls_flag_honest`, `queued_flag_honest` | the stamp the supervisor reads is proved honest; the supervisor's refusal is its code, reviewed and run by A18 |
| A19 | the keyboard controller's driver cannot reset the machine | partly | `only_shell_reboots`, `provenance_step` | who can hold `REBOOT` is proved, and that the device grant is made only at a spawn; which commands the kernel sends is `device_port.rs`, checked at build time and run by A19 |
| A20 | an attachment opens for its own call alone | partly | `once_step`, `provenance_step` | that the reply capability it is opened with is one-shot and unforgeable is proved; the life of a place is not modelled: `tests/host-ipc/tests/t19_attachment.rs` runs the real code, and A20 the two ends |

## Chaos (C1 to C7)

| Test | Claim | Status | Lean | Not covered, or why outside |
|---|---|---|---|---|
| C1 | boot survives APs that do not start | outside | | degraded hardware |
| C1B | boot on one core | outside | | degraded hardware |
| C2 | a corrupt service image is survived | outside | | ELF loading |
| C3 | allocation failures at random points | outside | | the allocator under injected failure |
| C4 | a degraded boot environment | outside | | degraded hardware |
| C5 | a deeply nested syscall near the stack's end | outside | | the kernel stack |
| C6 | a core's timer is dropped | outside | | degraded hardware |
| C7 | a delayed TLB shootdown | outside | | translations are not modelled |
