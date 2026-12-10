# milestones/

What has been built and when, one write-up per milestone. These are dated history: they record what was true
when written and are not updated as the system moves on (the current law is CLAUDE.md, open work is
`backlog/`). [`ALMANAC.md`](ALMANAC.md) is the chronicle, including the days the design overruled its author;
the website publishes it.

## Kernel

[Scaffold and build](kernel/scaffold-and-build.md) · [Boot](kernel/boot.md) · [Memory](kernel/memory.md) ·
[Scheduler](kernel/scheduler.md) · [Capabilities](kernel/capabilities.md) · [IPC](kernel/ipc.md) ·
[SMP and cross-core IPC](kernel/smp.md) · [Services and supervisor restart](kernel/services.md) ·
[Interrupt routing](kernel/interrupt-routing.md) and [its tests](kernel/interrupt-routing-tests.md) ·
[The first milestone](kernel/first-milestone.md) (CLAUDE.md 23)

## Testing

The suites of CLAUDE.md 22: [Identity](testing/identity.md) ([in CI](testing/identity-ci.md)) ·
[Property](testing/property.md) · [Fuzz](testing/fuzz.md) ([second pass](testing/fuzz-additional.md)) ·
[Stress](testing/stress.md) · [Performance](testing/performance.md) ·
[Adversarial](testing/adversarial.md) (A1-A10, as written) · [Chaos](testing/chaos.md)

The apparatus: [Code coverage](testing/code-coverage.md) · [Unsafe audit](testing/unsafe-audit.md) ·
[Static analysis](testing/static-analysis.md) and [its audit](testing/static-analysis-audit.md) ·
[Conformance](testing/conformance.md) · [Mutation testing](testing/mutation-testing.md) ·
[Subsystem property tests](testing/property-subsystem.md) ·
[Subsystem-level property tests](testing/property-subsystem-level.md) ·
[IPC-routing property tests](testing/property-ipc-routing.md) ·
[The `feat/stdlib` hardware matrix](stdlib-hardware-matrix.md)

## Hardware

[Ring-3 bring-up on AMD](hardware/ring3-bringup.md) · [Userspace drivers](hardware/userspace-drivers.md) ·
[IOMMU and DMA safety](hardware/iommu-and-dma.md)

## Storage

[Persistence](storage/persistence.md) · [A file is a capability](storage/file-as-capability.md)

## Resilience

[Kernel hardening](resilience/kernel-hardening.md) · [Fault tolerance](resilience/fault-tolerance.md) ·
[Chaos max-carnage](resilience/chaos-max-carnage.md)

## Shell

[Shell and utilities](shell/shell-and-utilities.md)
