# How the constitution got here

`CLAUDE.md` states the law as it stands. This file is how it got there: every amendment the constitution
carried until 2026-12-10, word for word, under the section it amended. When a document cites "the
2026-10-17 amendment" or "6.4's amendment of 2026-12-06", this is where it is.

These are a record, not the law. Where one of them and `CLAUDE.md` read differently, `CLAUDE.md` is
right: the amendments below often correct each other, and the current text folds in the outcome. Paths
and names are as they were on the day each was written, so some point at files since moved or deleted.

A new amendment goes here, under its section, and the section in `CLAUDE.md` is rewritten to the new
rule in the same change, with its date added to that section's History line.

## 2.5 v1 Permanent Decisions

> **Amendment 2026-10-17 (live handover): a running service may be REPLACED without stopping, by a second program -
> code is still never changed inside a running one.** The operator asked for Erlang's upgrade-in-place. What this row
> rejects stays rejected: no new code is ever loaded into a running address space, so W^X holds and the bytes that run
> are always the bytes the supervisor checked from the disk (14.1). What is now allowed is the observable half of
> Erlang's feature, made out of mechanisms the system already has: the new version is a separate, isolated program,
> started BESIDE the running one under the same name; the running one hands it its state over IPC and ends itself
> (`gs::handover`, `docs/developer-services-design.md` 14). What Erlang calls code change is the successor reading the old
> version's state - written by the package, explicitly.
>
> **What the kernel learns: one spawn flag, `SPAWN_FLAG_HANDOVER`.** `SpawnImage` (which only the supervisor can call,
> 14.1) may start a task beside the ONE task already running under its name; the name directory re-points to the new
> endpoint, and the old task's death leaves the name alone (the endpoint-id guard that already handles a respawn racing a
> death). No new syscall, no shared memory, no capability passed between the two except the successor's endpoint, which
> the supervisor sends with the offer. A name never has more than two instances. Not a seventh responsibility: it is
> spawning (4.3), with one refusal relaxed for one caller.
>
> **What is opt-in, and what is not promised.** A package declares `handover = true`; without it, an upgrade stops the
> old version and starts the new as before. Capabilities do not travel (the successor holds its own spawn request's), a
> request sent to the old version after it drained its queue is lost with it - its caller's `gs::call` reports
> `OutcomeUnknown`, exactly as for a death - and the state is one message. Services only; an app's handover (its screen
> moving with its state) is not built.

## 4.1 Layered View

> **Amendment 2026-09-12 (multi-architecture): this document described a single-ISA system, and had
> stopped being true some months ago.** It named `arch/x86_64` in the layered view above, in the
> repository map (§5) and in the TCB table (§6.1), and mentioned RISC-V nowhere at all. There are now
> **four complete ports, all verified on real hardware** - x86-64 (HP T630, Dell Wyse), ARMv7
> (Raspberry Pi 2), AArch64 (Raspberry Pi 4) and RISC-V 64 (StarFive VisionFive 2 Lite) - plus three
> stubs that boot and print (`riscv32`, `loongarch64`, `s390x`). The gap predates the RISC-V work; the
> constitution was not amended for the ARM ports either.
>
> **What this amendment does NOT change is the point of it.** No invariant moves, no kernel
> responsibility is added, and the TCB does not grow: `arch/<isa>` was always the unsafe boundary
> (invariant 5, §18.1), and only the directory built for the machine in front of you is compiled into
> it. What changed is that the noun is now plural.
>
> **The property that makes this affordable is worth stating as law, because it is what is actually
> being defended.** A port is bounded to `arch/<isa>/`: you write that directory and nothing else in
> the kernel changes. Architecture-neutral code reaches hardware only through the `arch::imp` seam and
> must never name an ISA - enforced mechanically by `scripts/arch_boundary_check.py` (neutral layers
> reach hardware only through the seam) and `scripts/arch_seam_check.py` (every arch answers every
> member of it, discovered from usage rather than a hand-kept list). The RISC-V port was the first
> completed with **no neutral kernel CODE naming the ISA** - two comments in `memory/allocator.rs` and
> `task/scheduler.rs` cite it as explanation, which is the honest extent of the claim and the standard
> the others are being brought to. For comparison, neutral code still names `arm` in 8 places,
> `aarch64` in 4 and `x86_64` in 3.
>
> The rule the operator set for that work, recorded here because it is the bar: **an ISA port is not
> complete when it boots. It is complete when architecture-neutral code no longer knows that the ISA
> was added.** Where neutral code still enumerates ISAs by name - the supervisor's `#[cfg(any(...))]`
> spawn arms, the SDK's `hwclass` list - that is acknowledged debt, not the model.

> **Amendment 2026-09-13 (portability-hardening): the debt named above is MEASURED now, not counted by
> hand, and both of its examples are out of date.** The amendment above states the bar correctly and
> then points at two things as the standing debt. One is gone and the other was never an example of it:
>
> - **The supervisor's `#[cfg(any(...))]` spawn arms are gone.** That file carried 49 arch-conditional
>   sites when this branch began; it carries 4. (47 when the spawn-table work itself started - two had
>   already gone in the commit that named the board facts. The 49 is the figure `milestones/` uses, so
>   this says the same thing they do.) The USB host table was FIVE tables, one per arch plus an empty catch-all, and
>   is now one table whose rows are present exactly where their image is; the seven-times-repeated
>   `any(x86_64, aarch64, riscv64)` was one question - is configuration space reachable - and is now
>   one `build.rs` fact. Three service crates went the same way, and where the ISA still answers, it is
>   asked ONCE per fact in a build script rather than at every site that needs it.
> - **The SDK's `hwclass` list is not an ISA enumeration and never was.** It names DEVICE kinds -
>   `NIC`, `XHCI`, `EHCI`, `DWC2`, `FRAMEBUFFER` - plus PCI class-code addressing. That is step D's
>   answer to this problem, not an instance of it: a driver names a device class and the kernel
>   resolves it, which is exactly what stops a new board needing a new name here.
>
> **And the count itself was the wrong instrument.** "Neutral code still names `arm` in 8 places,
> `aarch64` in 4 and `x86_64` in 3" was true when written and had drifted to 6, 4 and 2 before anybody
> re-measured, because a hand count is right on the day it is taken and silently wrong afterwards.
> Worse, nothing was watching: `arch_boundary_check.py` forbids inline assembly and named arch modules
> outside `arch/`, and a `#[cfg(target_arch = "arm")]` in `kernel/src/task/mod.rs` is neither, so the
> debt this paragraph names could grow without failing anything. Userspace had a ratchet
> (`shared_surface_check.py`); the neutral kernel had none.
>
> It does now - the same one, which is the honest shape since it is one property asked of two layers.
> **The standing figure is 39 arch-conditional sites outside `arch/`: 2 in the neutral kernel, 37
> above it** (46 and 44 when this was written; the rise is board facts in `services/supervisor/build.rs` and
> `services/wifi-driver/build.rs` - the Pi 4's radio (+1), the audio drivers (+4) and, on 2026-10-04,
> the VisionFive's radio and nic-driver's radio bridge as its own fact (+4) - blessed together that day;
> and on 2026-10-05 one fewer, when the VisionFive gained the bridge too and the bridge fact became the
> radio fact by derivation rather than a second test of the instruction set (-1); then 54 until 2026-10-28,
> when `nic-driver` stopped choosing its MAC by instruction set (-10 in its `main.rs`, +4 in a `build.rs` that
> names only which backends an image carries) and a supervisor peer list lost one (-1); then 47 until 2026-12-17, see the amendment below; `docs/porting.md` has the per-file tree). It may fall freely and may not rise without a
> recorded reason. What is left is listed
> rather than implied. **The neutral kernel is down to 2**, and both are `target_pointer_width` on
> one constant - a 32-bit address space genuinely cannot hold a 4 GiB virtual address, so the width
> IS the question rather than an ISA standing in for one. Above the kernel, `nic-driver` picked its MAC by ISA on three
> of four boards until 2026-10-28; it now asks the kernel which controller its boot probe found (InspectKernel
> query 29, `soc_nic`, a read of a fact the kernel already held - not a responsibility; `backlog/fixed/21`). `hw-enumerator` packs a host-bridge
> config selector that belongs in `arch/` (`backlog/25`), and the rest are the SDK's syscall seam,
> which §18.1 designates and which is the one place the ISA is genuinely the question.

> **Amendment 2026-12-17 (backlog/fixed/134): the standing figure is 39 - 2 in the neutral kernel, 37 above it.**
> Eight sites went in the December driver-grant work, when each driver was given its device by its
> contract rather than by instruction set: the supervisor's peer lists in `services/supervisor/src/main.rs`
> (-3, `03d61851`), `services/block-driver/build.rs`'s disk table (-4, `a246bf07`) and two arms of
> `services/supervisor/build.rs` (-2, `0109e784`, `0f703c1c`). The ratchet lets a count fall without a
> record, so the baseline and this figure kept the old 47 until a rise forced a re-record. The rise is
> one: `sdk/rust/src/adversarial.rs`, the test-only module §18.1 designates, gains an x86 `int1` for A14,
> so a ring-3 debug exception is shown to kill its task now that the kernel's #DB entry also carries the
> write watch on the core table (backlog/fixed/134). `int1` has no other ISA's spelling, and `probe`, its only
> caller, is built for x86 alone. `docs/porting.md` has the per-file tree.

## 4.4 Kernel Anti-Scope

> **Amendment 2026-06-18 (P2, file-as-capability): delegated resource capabilities do not add
> file logic to the kernel.** The kernel gains the ability to mint, route, and revoke capabilities
> for resources whose *meaning is defined by a service* (§7.10). It still contains **no filesystem
> logic**: it tracks an opaque `ResourceId` and its owning endpoint and nothing more; the owning
> service (`fs`) alone maps `ResourceId → file`. "A file is a capability" thus becomes literally
> true while this anti-scope holds - the kernel never learns what a file *is*.

> **Amendment 2026-12-09 (what stays, and why): five mechanisms look like candidates to leave the kernel, and
> each was checked against one test: can a service do it without being given more than the kernel now does?**
>
> - **The name directory** stays. The supervisor can be restarted, and a directory it held would die with it,
>   leaving no client able to find anything, the supervisor's successor included. The recovery anchor must be
>   the one thing that cannot die (6.2, Path C).
> - **The boot record** stays. Its bytes exist before any service does, and the kernel already holds them in
>   the 11.4 ring; keeping 32 KiB of them readable adds no job.
> - **Turning the machine off** stays. On RISC-V it is a firmware call legal only from the kernel's privilege
>   level; on the Pi 4 it is the power-management block that also holds the SD and USB power domains, so a
>   service given it would be given those.
> - **`DevicePower` and `CpuClock` stay, and they are the ones a tidy-minded pass would move.** On the Pi 4
>   both go through the firmware mailbox, and after boot they are its only users, so handing it to a service
>   is mechanically easy. It would be a widening, not a shrink. The mailbox's owner can ask the firmware to
>   allocate and lock memory and to run code at any bus address it names ("Execute Code", tag `0x00030010`),
>   on a processor that reaches all of RAM, with no IOMMU on that board to contain it. The two syscalls exist
>   to NARROW that channel: one moves one pin, for the device the caller was granted, and the other picks only
>   the firmware's own minimum or maximum clock. The VisionFive's radio pin has the same shape on a smaller
>   scale: it lives in the shared GPIO block, so a service would need every pin to be given one.
> - **The pending shutdown/reboot deadline** is the one item a service could hold without new authority. It
>   stays by the operator's ruling of 2026-10-14 that a shutdown must not be lost with the service that counts
>   it down (12.3).
>
> The rule this records: **a kernel mechanism that narrows an all-powerful channel is smaller than the service
> that would own the channel instead.** Count authority, not lines.

> **Amendment 2026-12-14 (backlog/fixed/130): InspectKernel query 31, the k-th ready core.** The kernel stopped
> choosing a core for a spawn that names none (9.2's amendment of the same day), so the supervisor chooses, and must
> name a core that exists. Query 8 gives only the count, and ready ids need not be `0..count`. Query 31 answers the
> id at a position, -1 past the last, gated by `INTROSPECT` like 8. A read of a fact the kernel holds, not a
> responsibility; it shares one SDK call site with query 8, so no `unsafe` line was added (18.5).

> **Amendment 2026-12-23 (backlog/fixed/142): `ResourceHeld` (58) joins the table.** A read of a fact only the kernel holds -
> that a capability went with the task that held it - answered to the resource's owner alone. The text is under 7.10.

> **Amendment 2026-12-29 (backlog/178): `DevicePort` (59) joins the mechanisms beside MISCIS, and a test for the next one.**
> A laptop's keyboard controller answers at I/O ports, which only the kernel may touch. A service cannot be given the port
> instead: the processor can open a port to a program and cannot withhold one command written to it, and this one takes the
> machine's reset (0xFE) beside harmless commands. So whoever holds the port can reboot, and only the kernel can give the one
> without the other: the narrowing rule of 4.4, a third time. Added to the rule: a new device brings such a mechanism facts and
> never behaviour. That is what keeps one call that serves many devices from growing into a driver framework.

> **Amendment 2027-01-01 (backlog/fixed/267): InspectKernel query 32, the PCI device the serial console is on.** On a machine with
> no COM1 the kernel takes a serial port on PCI for its own log, before any service exists, and nothing said so but a line of
> that log. `hardware` therefore called the device undriven. Query 32 answers which one, or -1, gated by `INTROSPECT` like 8.
> A read of a fact the kernel holds and nobody else can: the device's class does not tell, since a machine with a COM1 leaves
> such a port alone. No responsibility, no authority and no `unsafe` line is added (18.5).

> **Amendment 2027-01-02 (backlog/150): InspectKernel query 33, the files the machine was started from.** `os install` puts the running
> system on a drive, and a machine started over the network has that system nowhere but in memory, where the boot loader left the
> file it read, beside the loader's own, which a drive needs to start. Only the kernel can reach them. Query 33 answers the size of
> each and copies pieces of it out, gated by `INTROSPECT` like 27. It is read only, and the kernel does not know what the copies are for
> or what the other files are. The loader keeps them in memory the kernel never hands out. Answered on x86-64; the other ports
> answer a size of 0. No responsibility, no authority and no `unsafe` line is added (18.5).

> **Amendment 2027-01-01 (backlog/fixed/174), 12.3: `CpuClock` (55) is answered on a PC.** A PC stays at the speed its firmware left it
> at, which on one of ours is half of what it can do, and runs as fast idle as busy on others. The syscall, its capability and its one
> holder (`power`) are as they were; what is new is a second platform's answer, in `arch/x86_64`. The choice stays between two ends the
> platform itself names. The register can only be written in ring 0, so no service could do it, and it is not exposed: a speed or a
> voltage cannot be named. Which end, and when, is `power`'s, unchanged.

## 6.1 TCB Members

> **Amendment 2026-06-12 (H1): DMA-capable drivers are no longer an unconditional TCB
> member.** Before H1 they were an *implicit, unstated* member: with no IOMMU a driver
> directs its controller's DMA engine at any physical address - kernel-equivalent power
> the capability model never granted (see the invariant 1 amendment). H1 makes their
> trust **machine-dependent**: confined by an IOMMU, a compromise is bounded to the
> granted arena, so the driver is genuinely least-privilege and restartable and **leaves
> the TCB**; on a machine with no IOMMU it stays trust-critical by necessity. The same
> binary, different posture, with the difference printed at boot. §6.4 is the full
> treatment; §22 Test 12 pins the confined case.

> **Amendment 2026-06-17 (Phase D / FS robustness): `block-driver` and `fs` are no longer
> TCB members.** They were a v1 simplification (§6.3): `fs` owned persistent state it could
> not recover after a crash, so its death - and that of the `block-driver` it depends on -
> was a panic+reboot. The filesystem robustness program closes that gap: `fs` now commits
> every metadata mutation through a **crash-consistent redo-journal** and **recovers to a
> consistent state on mount** (Phase C; `docs/persistence.md` §6.8). With recovery in hand,
> both services are **restartable** like any other: the kernel notifies the supervisor of
> their death, which respawns them; `fs` re-mounts (recovering via the journal) and
> re-registers, `block-driver` re-initialises the controller, and clients reacquire via the
> registry and retry (§14.3, §6.2). `block-driver` holds no persistent state and was already
> operationally restartable. Their *boot-time* spawn must still succeed to bootstrap
> persistence (§11.3); only their *runtime* death is now recovered, not fatal. Worked example
> of invariant 11 and the §6.3 goal reached. §22 Test 13 pins it (`fs` survives its own
> restart). The remaining non-restartable set is now just `init` + `supervisor` + kernel.

> **Amendment 2026-07-25 (ARM/USB): the Phase D recovery guarantee is BACKEND-CONDITIONAL, and the
> backend reports which case it is in.** Phase D (above) dropped `block-driver` and `fs` from the TCB
> *on the strength of* crash-consistent recovery. Bringing up USB mass storage on the ARM32 port showed
> that guarantee is not a property of `fs` alone: a redo journal is **pure ordering** - staged blocks
> durable before the commit record that authorises replaying them, that record durable before any home
> block moves - and ordering can only be enforced by a device that attests durability. Two cases, and
> the difference is a printed fact rather than a hidden assumption (exactly the §6.4 posture):
> - **A backend that attests durability** keeps the guarantee intact. `ahci` issues `FLUSH CACHE EXT`
>   **when `fs` asks for it, at the journal barriers** (amended 2026-08-22: it used to flush after
>   every 512-byte sector, which cost a transaction a stack of full device flushes and made a single
>   file write take tens of seconds on a SATA SSD; the barriers `fs` already declares - staged blocks
>   before the commit record, commit record before any home block - are what the guarantee rests on,
>   and a per-sector flush added nothing to them). The consequence is stated plainly: unflushed FILE
>   DATA can be lost on a power cut, while METADATA stays crash-consistent, which is exactly what this
>   section claims and no more.
>   after every write; SD/EMMC completes a write only after the card releases its busy line. Ordering
>   holds, `fs` recovers to a consistent state on mount, and the Phase D TCB claim stands unchanged.
> - **A backend that cannot** does not. The Pi 2's USB stick refuses `SYNCHRONIZE CACHE` outright, and
>   FUA - which the drive does honour - costs more time per write than the driver's command budget can
>   give it (`USE_FUA`, then in the in-kernel `arch/arm/dwc2.rs`; that file was DELETED by the
>   2026-08-17 amendment below and the driver is `services/dwc2` now - the DEVICE's refusal is what
>   this paragraph turns on, and it is unchanged by where the driver lives). With no barrier
>   available, a power cut can lose the tail of
>   a write sequence, and `fs` says so **once per mount** rather than implying a guarantee it cannot
>   deliver. Metadata is still CRC-verified, so the failure is DETECTED loudly on read; what is lost is
>   automatic *recovery*, not the ability to notice.
>
> So the honest form of the Phase D claim is: **`fs` is restartable everywhere; it is crash-recoverable
> on a backend that can be ordered.** Where it cannot be, `fs` remains restartable (its death is still a
> supervisor restart, never a reboot - §6.2 is untouched) and a *power loss* may require a reformat.
> Recorded rather than closed, per §26.7: the fix is a block path that can wait out a busy device
> without holding the core, which is real work and not a constant.

> **Amendment 2026-09-23 (hardware): the amendment above is RIGHT about the rule and WRONG about its
> only example. The Pi 2 is not a backend that cannot be ordered - it was never tested, and when it
> finally was, it recovered.** The 2026-07-25 amendment names the Raspberry Pi 2's USB stick as the
> worked case of a device that "refuses `SYNCHRONIZE CACHE` outright", and concludes that on that
> board a power loss may require a reformat. Both halves are contradicted by the machine.
>
> **The refusal.** Seven sessions across three USB stacks - `dwc2` on the Pi 2, `xhci` on the Pi 4,
> `xhci` on the VisionFive 2, one physical stick - and `fs` has printed no durability warning on any
> of them. That warning fires at both journal barriers whenever the flush comes back false, so on
> every run where writes committed it ran and stayed silent: the device answered `SYNCHRONIZE
> CACHE(10)` and accepted it. **The only local evidence for the refusal was an instrument that could
> not tell a refusing device from a dead driver** - it fired twice in `build/pi2a.log` immediately
> after `block-driver died, restarting`, blaming the stick for a flush nobody was there to answer.
> That is fixed (`Durable` / `Refused` / `NoAnswer`), and three of the seven sessions ran with the
> corrected instrument.
>
> **The consequence.** On 2026-09-23 a power cut 17 s into `churn 30`, on a PLAIN image with no
> crash-window, at a moment nobody chose, landed inside the commit-to-checkpoint window:
>
> ```
> fs: journal recovered 4 block(s) from an interrupted write
> churn verify: 7 file(s) checked, 0 empty, NONE torn
> check: 13 files, 2 dirs, 0 bad; the free count already agreed with the tree - nothing was repaired
> ```
>
> A replay of 4 blocks means the commit record was durable BEFORE any home block moved. That
> ordering is the whole of the guarantee, and this device enforced it. It took three attempts, which
> is ordinary variance.
>
> **Corrected the same day, in this amendment rather than around it:** the paragraph above first read
> "at the ~2% per-cut odds the window's sub-millisecond life implies". That figure was wrong. It took
> `fs`'s own "normally lasts under a millisecond" comment - written about the Dell Wyse, an AHCI SSD -
> and applied it to a USB stick. The window IS the checkpoint, the interval between the commit record
> becoming durable and the last home block landing, and those writes are slow on a stick, so there it
> is a large fraction of each transaction rather than a sliver of it. **Measured across every
> unassisted cut: six hits in twelve** (T630 two of two, Pi 2 third of three, Pi 4 first,
> VisionFive first, Wyse one of five). At 2% that outcome is about 1 in 10^8, so the estimate is
> refuted rather than imprecise. All five boards have been cut on the same current build. Nothing else in this
> amendment depends on it - the evidence for the Pi 2 is the replay itself, not how many tries it
> took - but the number was acted on, so it is corrected where it was stated rather than left for a
> reader to trip over.
>
> **What does NOT change, and is the reason this is an amendment rather than a retraction.** The
> guarantee stays **backend-conditional**. That reasoning is sound and untouched: a redo journal is
> pure ordering, ordering can only be enforced by a device that attests durability, and a device that
> refuses or LIES about a flush cannot carry the guarantee. `fs-lyingflush` models exactly that case
> in QEMU and it stays. The honest form of the Phase D claim - `fs` is restartable everywhere, and
> crash-recoverable on a backend that can be ordered - is correct as written.
>
> **What changes is that the claim is about a CLASS of device, not about this board.** The Pi 2 was
> the one named instance and it does not belong in it; the sentence naming it stands above as ratified
> history, and this amendment is the canonical state (§1). No board in this project is currently known
> to refuse the barrier. If one is found, it belongs here with the evidence that put it here - which
> is the standard the Pi 2 was held to only after the fact, and the point of recording this at all.
>
> **The FUA half is untouched and still true**: the stick does honour FUA, and FUA costs more per
> write than the driver's command budget can give it. That was never the load-bearing claim - the
> flush is - but it is not contradicted by anything here.
>
> Five boards, four ISAs, three storage backends, **power cut 5 of 5 recovered in the strong form,
> and ALL FIVE cut UNASSISTED** - Wyse, T630, Pi 2, Pi 4 and VisionFive 2, each landing in the commit
> window with no held-open pause helping the device. The Pi 4 and VisionFive also had `crash-window`
> cuts a day earlier; those are superseded, so no result this amendment rests on depends on a window
> held open for the device's convenience. `docs/gsfs-carnage.md` §4 carries the matrix; `backlog/fixed/42` carries the
> investigation, including the two earlier Pi 2 cuts that missed the window and what they did and did
> not measure.

> **Amendment 2026-06-09 (H11): `registry` is no longer a TCB member.** It became a
> real userspace name service (register/lookup over IPC, holding only delegated caps
> and deriving copies). It owns no kernel-critical state, so its
> *runtime* death degrades name resolution temporarily rather than corrupting the
> system, and it is now **restartable** (see §6.2, §6.3). Its *boot-time* spawn must
> still succeed (the name service must come up to bootstrap), which remains fatal
> (§11.3). Worked example of invariant 11 - identity (the name) is stable; the
> registry instance/location is not.

> **Amendment 2026-06-21 (naming Phase 4 / Path C): the `registry` SERVICE is RETIRED.**
> Moving name→endpoint resolution to the supervisor (Phases 0a-3c, `docs/naming-design.md`)
> left the registry's only remaining job - handing a client a cap to a service by name - to a
> **minimal `name → endpoint` recovery directory inside the kernel** (`ipc::names` + the gated
> `AcquireSendCap`). The supervisor wires every service from a `name → cap` map at boot and on
> restart; clients reacquire names through the directory. So the registry *service* is deleted
> outright (crate, config, spawn, §22 Test 11/1B moved off it). This is the bounded "one
> exception" of Path C (§3.7): a thin naming *directory* stays in the kernel - justified by §6.3
> (the recovery anchor must be unkillable) - even though name *policy* lives in the supervisor.
> the registry's own design note was DELETED with the service (`9a880b12`, pre-public cleanup), so
> this amendment and `docs/naming-design.md` are the whole record. This line used to point at the
> file itself, which sent a reader after a document that no longer exists.

## 6.2 Failure Semantics

> **Amendment 2026-06-21 (Path C / Phase 6): the `supervisor` is restartable; its death is no longer
> a kernel panic.** When the supervisor dies (a fault, or a deliberate kill - `chaos kill-storm
> supervisor`, the operator control channel), the **kernel respawns it** - the kernel is the
> last-resort recovery anchor, the one thing that cannot die (§3.7). The respawned supervisor
> re-registers its death-notification endpoint in the kernel directory (so notifications re-point to
> it) and **reconciles**: it adopts the still-running services (reacquiring each by name) rather than
> duplicating them, and respawns any that died. The non-restartable set is now **`{kernel}` alone** -
> §6.3's goal reached at its floor. (`init` removed, Phase 5; `registry` retired, Phase 4;
> `block-driver` + `fs` restartable, Phase D.) Pinned by §22 Test 15.
>
> **The respawn is unbounded - deliberately.** The kernel respawns the supervisor *unconditionally,
> forever*; there is no cap-then-panic. A bound would re-introduce the very reboot this eliminates
> (deferred from 1 death to N) and hand an attacker a trivial denial-of-service (kill the supervisor N
> times to force a reboot). This is **not** unbounded-resource behaviour (§26.6): each respawn first
> reclaims the dead instance's frames/kstack/caps, then allocates fresh, so the footprint is constant
> and reclaimed every time - only a *count* grows, and a count is not a resource. Each respawn is loud
> (logged with a running count, §26.4/§26.7), so a sustained loop is visible and an operator can
> intervene, but the system stays **alive** rather than rebooting. "Assume the worst" → always recover.

> **Amendment 2026-10-11 (`ask`): the death notice says HOW the task ended, because the kernel already
> decides it and was throwing it away.** A task ends in exactly two ways: the `kill` syscall, or a CPU
> fault in user mode (a service that panics ends as the second - its panic handler reads address 0). The
> kernel takes that path every time, and then told the supervisor only the name, so "why did `fs`
> restart?" could be answered nowhere in the system: a deliberate `kill` and a crash looked the same.
>
> The notice now carries it: the name, a NUL, then `K` and the name of the task that called `kill`, or
> `F`, a fault kind (memory, instruction fetch, illegal instruction, protection, alignment, or one the
> port does not classify) and the address the port has for it (`task::death`, the SDK's `death`). Each
> port's user-fault path names the kind; x86's shared exception stub does not know its vector and says
> so rather than guessing. The supervisor keeps the newest per name and answers `supcmd::DEATH`; its
> "died, restarting" line now ends ` - killed by shell` or ` - memory fault at 0x0`.
>
> **What this does NOT add, which is why it is an amendment and not a seventh responsibility.** No
> syscall, no capability, no new authority and no record held by the kernel: the cause rides the notice
> the kernel already sends, to the one task that already receives it, for exactly the tasks it already
> reports. The kernel learns nothing about any service; it reports a fact about its own kill path. The
> record - bounded, newest per name, volatile across a supervisor restart - is the supervisor's, which
> already recorded THAT the service died. Mechanism, not policy (26.10): whether a kill was justified is
> the killer's to say, and nothing here tries to.
>
> Verified in QEMU on all four ports (a kill named on each; a fault on AArch64 through `net-stack`'s
> `el0-fault-test`); `osdev test identity` 24/0 and `adv` 15/0. `docs/ask-design.md` 6 recorded this
> as the missing contract.

> **Amendment 2026-12-13 (backlog/fixed/118, F3): "five times a boot" is five times in one supervisor's lifetime.**
> The restart count of an installed package lives in the supervisor's memory and starts at zero when the supervisor
> is respawned, so the sentence promised more than the code kept. The sentence is made true rather than the count
> made durable: keeping it across a respawn needs storage the supervisor does not depend on, and the respawn line
> already counts supervisor respawns, so a package that keeps killing the supervisor is visible.

## 6.4 DMA-Capable Drivers and the IOMMU (H1)

> **Amendment 2026-06-12 (H1).** Adopts IOMMU DMA-confinement as the mechanism that
> brings DMA-capable userspace drivers into the least-privilege model (invariant 1).

> **Amendment 2026-09-12 (multi-architecture / DMA census): this section names its members as a LIST,
> and the list was short. The rule is restated by PROPERTY.** §6.1's table and this section's opening
> sentence enumerate `xhci`, `ehci` and `dwc2` as the DMA-capable drivers whose trust is
> machine-dependent. That enumeration is not the rule - the rule is the argument two paragraphs above,
> which turns only on a device being able to DMA: **any service granted a DMA arena is trust-critical on
> a machine that cannot confine it.** Two services meet that test and were never listed:
> `block-driver` (the AHCI command list / FIS / PRDT / data buffers) and `nic-driver` (the TX/RX
> descriptor rings and packet buffers on e1000, RTL8168, GENET and dwmac alike). Their absence
> understated the TCB rather than changing it - both were always in it by this section's own reasoning.
>
> **What confinement actually covers today, stated as fact rather than intent:**
> - **`xhci` is the only confined driver in the system.** `ehci` and `block-driver` keep a stale
>   firmware DMA pointer that confinement would fault, so both run in deliberate passthrough
>   (`kernel/src/task/mod.rs`, the `confine` flag on `HwClass::Pci` - this cited a `DeviceSpec` type that
>   has never existed, and it was introduced to replace a rotting line number on the grounds that a
>   field name cannot drift); `nic-driver` is spawned `confine=false`.
> - **AMD-Vi is x86-only.** Every `iommu::` entry point on `arm`, `aarch64` and `riscv64` is a stub and
>   `confine_device` returns `false`. Three of the four shipping ports are therefore entirely in the
>   "without an IOMMU" case, with no confined driver at all.
>
> So the honest reading of this section is: the machine-dependent posture is real and the mechanism
> works, but it currently bounds exactly one device on one architecture. Everything else that can DMA is
> trust-critical. This is recorded rather than closed (§26.7) because the remaining cases are blocked on
> hardware (no SMMU is wired up on any non-x86 board) and on a firmware quirk (the stale pointer), not
> on effort. `docs/networking.md` and `docs/ahci.md` each carried the opposite claim for their own
> driver and are corrected in the same change.

> **Amendment 2026-10-03 (audio): there are TWO confined drivers now, and the kernel releases a
> confinement by the device, not by name.** The amendment above says `xhci` is the only confined driver
> in the system. `audio-driver` (Intel High Definition Audio, `docs/audio.md`) is spawned confined as
> well: every DMA its controller makes - the command rings, the buffer descriptor list, the ring of
> sound - is inside its arena, so confinement refuses nothing it does legitimately. Verified in QEMU on
> q35 with `amd-iommu`: the confinement selftest passes, the tone plays through the confined domain, and
> a kill and restart releases and re-confines the device (`build/audio_iommu_qemu.log`). Its controller
> uses plain MSI, so the interrupt message is in configuration space, out of the driver's reach.
>
> **The kernel change it needed adds no responsibility.** On a driver's death the kernel reverted the
> device's confinement only for `xhci` and `ehci`, named; a third confined driver would have leaked its
> I/O page table on every restart. It now releases for ANY task that holds a device, which is exact
> because the release does nothing for a device that was never confined. The bus-master clear beside it
> moved from a list of four names to the same per-task device record in the same change. Both are
> memory isolation the kernel already enforced (§4.3), now keyed on what a task holds.
>
> **What does not change:** AMD-Vi is still x86-only, `ehci`, `block-driver` and `nic-driver` are still
> in passthrough, and on the T630 the audio driver does not yet use DMA at all (`docs/audio.md`, A6), so
> on real hardware `xhci` is still the one confined device. The mechanism now bounds two devices, on one
> architecture, one of them in QEMU only.
>
> *(Note 2026-10-08: the T630 confines the audio controller too - its log shows `xhci` and 00:01.1 each
> confined with an arena - so on real hardware there were two confined devices, and they shared one IOMMU
> domain ID. AMD-Vi caches translations by domain ID, so that sharing was a defect; each confined device
> now has its own (`kernel/src/arch/x86_64/iommu.rs`, `domain_of`). Found under an `xhci` that stopped
> completing commands in a chaos run, `docs/wifi-usb.md` 51.)*

> **Amendment 2026-12-06 (drivers by contract): `nic-driver` ASKS for confinement now, and the card that
> proves it on the T630 is still owed.** The census above says `nic-driver` is spawned `confine=false`. That
> was its spawn-table row, which asked for no confinement with no reason recorded beside it. The row is gone:
> every in-tree driver but `block-driver` is granted by its contract, through the door a contributor's driver
> uses (`docs/driver-library.md`, "The contributor's door"), and a contract asks for confinement, as 14.1 says
> of every driver package. Whether a device IS confined stays the kernel's, per device, exactly as before.
>
> **What is shown.** In QEMU, on q35 with `amd-iommu,dma-remap=on` and an e1000: the device confined to its
> 132-page arena, DHCP and ping 300/300 through it, a kill releasing the domain and the restart re-confining
> it, 2,163 DMA translations all inside the arena and no fault (commit `c5596f68`).
>
> **What is NOT shown, recorded rather than hidden (26.7).** The T630's RTL8168 has not been booted
> confined as `nic-driver`. A driver PACKAGE given that controller confined (`kind-rtl`, on the T630 itself)
> made one DMA read the IOMMU refused, at `0x99300`, outside any arena - placed, not explained
> (`docs/developer-services-design.md`) - so the card may fault where the e1000 does not; if it does, the T630
> may lose its cable network, and the kernel's event-log drain says so (`iommu faults: ... other=N`). The
> operator chose to merge ahead of that card (2026-12-06), so that the law says what the code does meanwhile. The card on the T630 settles
> it: a pass closes this paragraph, and a fault is fixed in the driver or recorded here with its evidence -
> never by spawning the driver unconfined again without a reason written beside it.
>
> **So the honest census is:** `xhci` and `audio-driver` are confined, `nic-driver` is confined in QEMU and
> asks to be on hardware (shown on no card yet), and `ehci` and `block-driver` stay in passthrough for the
> reasons above. AMD-Vi is still x86-only, so every non-x86 board is unchanged. No kernel change, no new
> authority: a request for less reach than before.
>
> *(Note 2026-12-08: the card is done and it passed, so the paragraph above that says what is NOT shown is closed.
> On the T630 the RTL8168 confined as `nic-driver` at boot (`01:00.0`, its 132-page arena), took a DHCP lease and
> answered ping through the domain, was released and re-confined by `kill nic-driver`, and stayed confined through
> 1,000 rounds of `chaos max-carnage`, with no IOMMU fault reported in any of it; the board round at `183afd7f`
> showed the same at boot. The `kind-rtl` package's refused read at `0x99300` did not recur here, so it stays a
> package's and unexplained (`docs/developer-services-design.md`). The census is now: `xhci`, `audio-driver` and
> `nic-driver` are confined on the T630, `ehci` and `block-driver` stay in passthrough, and AMD-Vi is still
> x86-only. `backlog/90` D38.)*

> **Amendment 2026-07-16 (SEC-2): a confined USB driver's least-privilege claim is bounded by the
> console it drives.** A USB *keyboard* driver is, by function, the machine's input path: it delivers
> keystrokes to the shell via `CONSOLE_PUSH`, and keystrokes *are* commands. The kernel cannot
> distinguish a faithfully-decoded key-press from a synthesized one, so no code check can let a real
> keyboard type a privileged command while stopping a compromised driver from injecting the same bytes
> (both reach the shell through the same input ring). **`CONSOLE_PUSH` holders are therefore inside the
> shell's trust perimeter** - IOMMU confinement bounds the driver's *DMA*, not its console-injection
> authority. What the code *can* do is deny the driver any authority it does not need for that role:
> SEC-2 removed **`REBOOT`** from the USB drivers, so a compromised driver can no longer hard-reset the
> machine directly from any context - reboot lives only with the shell (its `reboot` command). The
> residual (a keyboard can type) is inherent to being a keyboard, and is recorded here rather than
> papered over. `audits/security-audit.md` SEC-2.
>
> **Amendment 2026-07-19 (SEC-2 follow-up): Ctrl+Alt+Del is restored, routed through the shell.** The
> chord initially became ordinary keystrokes, which removed a familiar affordance. It now works again
> without giving the driver back anything: the USB driver only **signals** the chord on the console
> stream (`hid::CTRL_ALT_DEL_SIGNAL`, a byte outside ASCII that no typed key produces) and the
> **shell** - the principal that legitimately holds `REBOOT` - makes the decision. What SEC-2 actually
> won is intact: a driver still cannot issue the reboot syscall, in any context, even when no shell is
> listening. And it grants the driver no new authority, because a `CONSOLE_PUSH` holder could already
> type `reboot` - the residual named just above. Scope: the chord is handled at the shell prompt; while
> a full-screen app owns the console the shell is not reading, so quit it first.

> **Amendment 2026-08-09 (Pi 4 / AArch64): the USB stack is OUT of the kernel, and the in-kernel
> driver is DELETED.** The amendment below records that on ARM the USB drivers are in-kernel TCB
> members "by construction", and calls the userspace split "future work awaiting device-IRQ-to-userspace
> routing". On **AArch64 (Raspberry Pi 4) that work is done**: `kernel/src/arch/aarch64/xhci.rs` (2742
> lines of ring-0 code parsing descriptors supplied by whatever was plugged in) no longer exists. The
> `xhci` SERVICE drives the controller through an MMIO capability and a DMA arena granted at spawn,
> reaches the console through `CONSOLE_PUSH`, and serves storage over the block IPC protocol that
> `block-driver` already spoke. The kernel's entire remaining involvement with USB is to establish that
> the controller is present and reachable and to say so.
>
> This was a **feature flag** first (`xhci-userspace` / `usb-via-xhci`) so both drivers could exist
> while the service was proven on hardware. The flags are now deleted too: a flag that selects between
> a compliant and a non-compliant kernel leaves the violation one build away, and it was a genuine
> footgun (it had to reach three crates; setting some of them gave two drivers on one controller, or
> none, with every half booting fine alone). **There is no build of AArch64 GodspeedOS in which the
> kernel drives USB.** Commandment I is closed on this port, not merely satisfiable.
>
> **What this does NOT buy: the driver is still a TCB member on this board (SEC-33).** The Pi 4 has
> no IOMMU/SMMU wired up - every `iommu::` entry point on aarch64 is a stub and `confine_device`
> returns `false` - and the service is granted its controller's BAR plus a DMA arena including its
> physical base. So it can point the controller's DMA at any address, which is kernel-equivalent reach
> by §6.4's own rule, exactly as an unconfined x86 driver would be. The honest statement is therefore:
> **a buggy USB driver on the Pi 4 is now bounded; a compromised one is still kernel-equivalent.**
>
> That distinction is worth being precise about, because the milestone is real but narrower than
> "Commandment I closed" sounds. What the move genuinely bought is (a) the ACCIDENT surface - ring-0
> descriptor parsing became a restartable service, which is the whole content of SEC-29, now closed on
> aarch64 - and (b) ambient authority: SEC-2's no-REBOOT win travels here (unlike arm32, where an
> in-kernel driver implicitly holds every kernel authority), and the service holds only CONSOLE_PUSH,
> its log, its endpoint, its BAR and its arena. The kernel-scope violation is closed; the TRUST posture
> is unchanged until an SMMU confines the device. Also unmet on this port: §6.4 requires the confinement
> case to be "reported loudly at boot", and nothing is printed either way (SEC-34).
>
> **ARM32 (Pi 2) has since followed** - see the 2026-08-17 amendment below. When this was written its
> DWC2 stack was still in the kernel and still a TCB member; that is no longer true, and the sentence
> that said the two ports "differ in exactly this" is superseded.
> Verified: chaos max-carnage 100 rounds, selfcheck 349, hot-plug of keyboard and mass storage in both
> directions, all on the userspace driver.

> **Amendment 2026-08-17 (ARM32 / Pi 2): the DWC2 stack is OUT of the kernel too, and
> `arch/arm/dwc2.rs` is DELETED.** The amendment below (SEC-29/SEC-30) records the in-kernel ARM USB
> stack as a machine-dependent posture that could not be fixed on this hardware, because ARM did not
> route device IRQs to userspace. **It does now**: `services/dwc2` registers for `USB_VECTOR`
> (`arch/arm/irq.rs`) and is driven by the interrupt rather than the core-0 timer tick. So the two
> consequences that amendment draws no longer hold as stated: the memory-safety of `arch/arm/dwc2.rs`
> is not TCB-critical because that file does not exist, and **SEC-2's win DOES now travel to ARM** - the
> ARM USB driver is a service holding only the capabilities its contract grants, so it cannot call
> `hardware_reset` and does not sit inside the kernel trust perimeter.
>
> What does NOT change, and is the same caveat the Pi 4 carries: the Pi 2 has no IOMMU/SMMU, so the
> driver's DMA is unconfined and a COMPROMISED driver is still kernel-equivalent by §6.4's own rule. A
> buggy one is now bounded and restartable; a malicious one is not. The ACCIDENT surface is what closed
> here, exactly as on aarch64. The residual that is inherent everywhere also stands: a keyboard's
> keystrokes are commands (SEC-2).
>
> The same is now true of the DISPLAY on this port: `kernel/src/fbcon` (1,172 lines of terminal
> emulation) left the kernel for `services/console`, leaving only the §11.4 boot/panic blit
> (`docs/console-service.md` §9). Verified on hardware: chaos 50 rounds, 0 kernel panics, 0 liveness
> wedges, selfcheck 350/0.

> **[SUPERSEDED IN PART by the 2026-08-17 amendment above - read that first.] The in-kernel ARM USB
> stack this describes NO LONGER EXISTS: `arch/arm/dwc2.rs` is deleted and `services/dwc2` drives the
> controller from userspace on `USB_VECTOR`. Kept because §1 makes an amendment ratified history - this
> records why ARM USB was ever a TCB member, which is what the later amendment is a reply to. What
> still holds is the DMA half: the Pi 2 has no IOMMU/SMMU (`iommu::confine_device` returns `false` on
> this arch), so a COMPROMISED driver remains kernel-equivalent by §6.4's rule. A buggy one is now
> bounded and restartable. This block is placed out of date order, after the amendment that supersedes
> it, so it is marked rather than left to be read as current.]**
>
> **Amendment 2026-07-23 (SEC-29/SEC-30): on the ARM32 (Raspberry Pi 2) port the USB drivers are
> in-kernel TCB members - a machine/arch-dependent posture, the ARM analog of the no-IOMMU case above,
> and larger.** The amendments above concern *userspace* USB drivers (`xhci`/`ehci`) confined - or not -
> by an IOMMU. The ARM port has no such split yet: the DWC2 USB host driver (keyboard, CDC-ECM/`smsc95xx`
> networking, mass-storage) runs **in the kernel** (`arch/arm/dwc2.rs`, driven from boot + the core-0
> timer tick), because ARM does not yet route device IRQs to userspace (`arch/arm/CLAUDE.md`, "Drivers on
> ARM"). So on ARM the USB stack is **ring-0 code that parses untrusted device-supplied descriptors and
> frames**, and it is a TCB member by construction. This is **strictly more** than the no-IOMMU x86 case:
> there the driver is untrusted-but-userspace with only its *DMA* unconfined; here the driver *is* the
> kernel. It is not fixable on this hardware - the Pi 2 has no IOMMU/SMMU to confine USB DMA regardless,
> and the userspace-driver split awaits device-IRQ-to-userspace routing - so, per §26.7, it is **recorded**
> rather than closed. Two consequences follow: (a) the memory-safety of `arch/arm/dwc2.rs` is TCB-critical
> (audited: `audits/unsafe-audit.md`, `audits/security-audit.md` Audit 2, no UB/OOB/race); (b) **SEC-2's win
> does not travel to ARM** - "REBOOT lives only with the shell, not the USB driver" is an x86 property; an
> in-kernel ARM driver implicitly holds all kernel authority (it could call `hardware_reset` directly), so
> the ARM keyboard driver sits inside the *kernel* trust perimeter, not merely the shell's. The residual
> that IS shared with x86 is inherent: a keyboard's keystrokes are commands (SEC-2). `audits/security-audit.md`
> Audit 2 (SEC-29/30) is the full treatment.

> **Amendment 2026-12-14 (backlog/fixed/129): a device kind is confined on the contract's word.** The kernel decided
> confinement for a device kind (an xHCI by kind was confined, anything else not), so `ehci`'s passthrough was a
> kernel rule its contract could not state. A kind now carries the request's confinement bit as a PCI class does;
> `ehci`'s contract says `hw_confine = false` and the supervisor's `UNCONFINED` records why, beside `block-driver`.

> **Amendment 2026-12-29 (backlog/178): the keyboard driver may be a package.** 6.4 described the holders of `CONSOLE_PUSH` as USB
> drivers built into the system. A built-in keyboard's driver may be an installed package (14.1), so its keys are trusted by
> the operator's answer and not by being in the image. It holds no DMA and no way to reset the machine.

## 7.8 Capability Table Concurrency

> **v1 implementation note:** A single global lock is acceptable for the v1 milestone. Syscall-path serialization is a known performance cost; sharded or RCU-based designs are explicit v2 work and require benchmarks before adoption.
>
> **Amendment 2026-09-12: it is a `SpinLock`, not an `RwLock`, and this section claimed a property the code never had.** `GLOBAL_RESOURCES` is a `SpinLock<GlobalResourceTable>` (`kernel/src/capability/table.rs`); there is no `RwLock` type anywhere in the kernel. So "reads are wait-free under common cases" was never true: a cap lookup takes the same exclusive lock a spawn does and can spin behind it. The bullet above is corrected. This does not weaken any guarantee - §7.8's actual requirements (reads correct, writes serialized, revocation visible within bounded time) all hold under plain mutual exclusion, and it is strictly more conservative than the `RwLock` this described. What changes is the performance claim, which B7 measures.

## 7.10 Delegated Resource Capabilities (P2 - file-as-capability)

> **Amendment 2026-06-18 (P2).** Extends the capability model so a resource's *meaning* can be
> owned by a service while the kernel still mints, validates, routes, and revokes its caps. This is
> the mechanism that makes "a file is a capability" literally true (`docs/persistence.md` §7.2).

> **Amendment 2026-12-23 (backlog/fixed/142): `ResourceHeld`, syscall 58 - an owner may ask whether anybody still holds its
> resource.** A task that dies takes its capabilities with it, and the kernel told nobody. So an owner could not tell a
> client that was quiet from one that was gone: `net-stack` guessed, letting a connection go after 15 s unused, and `fs`
> did not guess, so a killed program's open file kept its slot until `fs` restarted.
>
> **What it is.** The owner, and only the owner, asks about one resource, and the kernel answers yes or no. It looks for
> a capability to that resource in its present life: first in every message on its way (queued, in a reply place, or
> taken by a receiver and not yet installed), then in every live task's table. A capability only travels in that
> direction, so one that moves while the kernel looks is met later in the look, and "no" is never early. "No" is also
> final, because GRANT is taken off a delegated capability when it is delivered (SEC-7), so no holder can make another.
>
> **What it is not.** Not a count: a count must be kept right at every place a capability is made, moved or dropped, and
> one missed place makes it wrong for ever. Not a notice: nothing is woken and nothing is queued. Not a name: the answer
> never says who. Not policy: when to ask and what to do about the answer are the owner's (26.10).
>
> **What it costs.** Nothing on any other path but one test of a message's capability on receive. The look was measured
> on the Pi 2 before it was built (backlog/fixed/142): about 0.15 ms, asked for only when an owner is out of room. The
> messages are searched one endpoint per hold of the routing lock, so a look never holds that lock for its whole length.

## 8.2 Syscalls

> **Amendment 2026-08-21 (`CallDeadline`, syscall 50): `call` gains a BOUND, because the unbounded one
> was being worked around in a way that lost messages.** `call` is the only primitive that dequeues the
> REPLY specifically (matched to the reply cap), leaving every other message queued - but it blocks
> forever, so the SDK hand-rolled a bounded variant out of `send` + a plain endpoint `recv`. A plain
> recv takes whatever is next, and a service that SERVES clients on the endpoint it awaits replies on
> would therefore consume an unrelated client request, fail to match it, and drop it: the request lost
> outright, and the real reply arriving later as an orphan that desynced every following exchange.
> Observed on both the Pi 2 and the Pi 4 as `fs` clients hanging and the block protocol "losing step".
>
> The fix is not a workaround at the caller. It is the correct primitive made usable: same reply-cap
> semantics, same `call_dequeue`, plus the deadline machinery `RecvTimeout` already uses. This is
> **mechanism, not policy** (§26.10) - the kernel learns a deadline, not what the caller is waiting for
> - and it is what §26.6 asks of every wait in the first place. `Ok(None)` means the deadline passed;
> the reply cap is the caller's to reclaim, exactly as on any other failure (§8.5).
>
> A new syscall is a new kernel responsibility and the surface is pinned (Commandment I), so this is
> recorded here rather than merely added: it is `call` with a bound, not a new capability, and the
> enforcement layer refused the change until this amendment existed.

> **Amendment 2026-11-01 (backlog/90 D5): "one-shot" is the kernel's to keep now, not a convention.** This
> document has called a reply cap one-shot since `Call` existed, and it was an ordinary SEND|GRANT cap: a
> replier could keep it, copy it, hand it on and send on it for ever. The harm is bounded - a later message
> from the same replier could satisfy the caller's next `Call` to it, and any holder could fill the caller's
> queue - but the law and the code disagreed, and section 1 says which of those is wrong.
>
> **What the kernel enforces.** `DeriveCap` takes a flag that sets `ONCE` on the copy, and the SDK makes every
> reply cap that way. A cap with `ONCE` cannot be copied, and `narrow` keeps the bit. It may still be MOVED, so
> a server can hand a request to a worker. The first send the kernel accepts spends it: a send that fails, a
> full queue under `TrySend` among them, leaves it usable, so a retry works. A later send is refused with
> `CapRevoked`, and the kernel logs the task that tried, because nothing correct does it.
>
> **Spent is not removed.** The cap keeps its slot until its holder removes it, as every holder already does
> after answering. Emptying the slot would let the next received cap land there, and the holder's removal
> would destroy that one, which is `backlog/fixed/67` in the other direction. So no service changes.
>
> **What it adds and what it does not.** No syscall, no responsibility: one flag on `DeriveCap`, one bit in
> the rights byte, and a check that adds nothing to a send on an ordinary cap beyond reading its rights. A
> setting of the bit can only take authority away, so it is the one bit a derive may add, and non-escalation
> (7.3) holds. A cap a service passes on deliberately, without `ONCE`, stays an ordinary cap: only the SDK's
> reply paths mark theirs, so the promise covers reply caps made through it. Pinned by A17, and the suites
> logged no service sending twice.
>
> *(Note 2026-11-02, Audit 28: three things above claim more than the code does. "Every reply cap" holds for
> the SDK's request paths and `gs::resource`; a reply cap made by hand with `gs::cap::duplicate` is still an
> ordinary cap - `time`'s requests, the shell's `fc_invoke`, `examples/holder` - because `gs` has no one-shot
> form yet. "Cannot be copied" holds for `DeriveCap`; `SpawnImage`'s `installs` does not yet refuse a `ONCE`
> cap, which only the supervisor can reach. Those two are the code falling short of this text, recorded in
> `backlog/90` D5. "Logs the task that tried" is rate-limited on one count across all tasks, at each power of
> two, so the first refusal is always named and a later one, by another task, may not be: there the code is
> deliberate and this text is what was loose.)*
>
> *(Note 2026-11-02, later: the first two are closed, so the amendment now holds as written. `gs::cap::duplicate_once`
> is the one-shot form, and every reply cap in the tree uses it or the SDK's request paths; a package that hands
> out a plain `duplicate` still makes an ordinary cap, as the amendment says of any cap passed on without `ONCE`.
> `SpawnImage` refuses to install a `ONCE` cap. And `ResourceInvoke` was a send path this amendment missed: an invocation now
> spends a `ONCE` cap and a spent one is refused, and it refuses a right byte that names `ONCE` or nothing.)*

> **Amendment 2026-12-08 (`docs/reply-design.md`): "matched to the reply cap" is true now, and a reply cap moved to a
> worker works.** MISCIS-Lean showed that the kernel matched a reply by its SENDER - the oldest message from the called
> incarnation - and not by the reply cap this section names. So a reply that came after a `CallDeadline` gave up answered
> the caller's NEXT call to the same server, an ordinary message from the server was taken as the answer, and a reply sent
> by a worker the cap was moved to (the 2026-11-01 amendment above) was never taken at all. `fs` and the SDK worked around
> the first two by hand.
>
> **What the kernel does now.** `Call` requires its reply cap to name the endpoint the call waits on, makes the copy it
> sends one-shot (a package built before reply caps were one-shot passes an ordinary cap, and that is not refused), and
> stamps that copy with a number from the endpoint's own counter, recorded as the call awaited. A send on the cap carries
> the number, whoever sends it; the caller takes as its reply only a message carrying the number it awaits, and the reply
> waits in the endpoint's reply place, never its queue (8.5, amendment of this date). A reply to a call that is over -
> answered, given up, or ended with its caller - is refused, and its sender is told `ReplyDead`: the call it answers is
> gone. Every exit from `Call` ends the call.
>
> **What is unchanged.** `ReplyDead` still wakes the caller when the CALLED endpoint dies. A server that hands the cap to a
> worker and then dies therefore ends the call with `ReplyDead` though the worker might still answer, and that answer is
> refused: loud, never a hang. Waking the caller exactly when the cap's last holder dies would need the kernel to follow
> the cap through queues and tables, and it does not.
>
> **What it adds.** No syscall, no right and no responsibility: a number on a capability (`Capability::call`, 0 on every
> other cap), a counter and an awaited number per endpoint, and one refusal (`CapWrongScope`, said in the log) for a reply
> cap to another endpoint than the one the call waits on, which no caller in the tree passes. Kernel-internal, so the ABI
> does not change. Pinned by `tests/host-ipc/tests/t12_reply_finds_its_call.rs`, and in MISCIS-Lean by the
> two theorems of its reply-tag model (on `feat/miscis-lean`); the benchmark before and after is in `docs/reply-design.md`.

## 8.5 Message and Queue Format

> **Amendment 2026-12-08 (the reply place): a reply never waits in the queue, so a full one cannot lose it.** A reply to a
> mailbox already holding sixteen messages was refused - `gs::ipc::reply` must use `try_send` (8.9) - its reply cap was
> gone with it, and the caller waited out its deadline for an answer the server had sent (MISCIS-Lean, its mailbox
> model). Each endpoint now has one REPLY PLACE beside its queue, which holds only the reply its owner's `Call` awaits
> (8.2, amendment of this date). A task has one call in flight, so one place is always enough.
>
> **The bound is therefore 16 messages plus the one awaited reply, per endpoint, fixed.** A reply never blocks its
> sender. The cost is one more message per endpoint, about 400 KiB of kernel memory on every port; with the wider
> capability 8.2's amendment of this date adds, about 580 KiB in all, measured (`docs/reply-design.md`, "Built").

> **Amendment 2026-12-30 (backlog/221): a call may carry an attachment.** Up to 64 KiB goes beside a call's message, each way, copied by the kernel
> through one of eight places it owns. Two syscalls: `CallAttached` (60), which is `CallDeadline` with two pieces of the caller's memory, and
> `Attachment` (61), with which the holder of the reply capability copies out of what was sent and into the answer, until it answers.
>
> **Why.** On the T630 copying 4 KiB takes 0.7 us and one exchange between two services 40 to 50, so data moves at a tenth of what a gigabit cable
> carries whatever is done to the copy. The exchange was traced and nothing in it dominates: only more bytes for each one changes the order of the figure.
>
> **Why this and not memory shared between services.** Zero-copy stays rejected (2.5). The copies are not the cost, and a shared page would let one
> program change what another is reading. Handing pages over would change live mappings, which 10.5 does without.
>
> **Why in the kernel.** Moving bytes between two address spaces that share nothing is IPC and memory isolation. A service between them would copy as
> often and add two exchanges. The kernel never learns what the bytes are, the queue and its depth do not change, and no right is added: the
> authority is the one-shot, numbered reply capability of 2026-11-01 and 2026-12-08. The bound is loud: with no place free nothing is sent.

> **Amendment 2026-12-31 (backlog/191): a capability can be given without waiting.** `SendWithCap` blocked on a full queue, and `TrySend` could not carry a capability, so a
> service giving one to a program it does not trust could be held for ever by one that never receives. `lib/usb` sent a note first to see whether there was room, which was
> no guard: the note could take the last place. One bit of the call's first argument now asks for `TrySend`'s answer, `QueueFull`, with nothing sent and the capability still
> the sender's (`gs::ipc::try_send_granting`). No system call and no right is added, and the order MISCIS-Lean assumes, that only an accepted send takes the capability, holds.
> Pinned by A16.

## 8.6 Failure Semantics

> **Amendment 2026-06-30 (reply-side death-wake): a caller blocked awaiting a reply wakes with
> `ReplyDead`, completing the sender side of this table.** The rows above already wake a blocked
> *sender* when its target endpoint closes (`EndpointDead`); the reply side was the missing twin. A
> synchronous request/reply caller (the SDK `request_with_reply`, on which `fs`'s `block_rpc` rides)
> sends a request carrying a one-shot **reply cap** and then blocks awaiting the reply on its own
> endpoint. If the replier died after receiving the request but before replying, that blocked `recv`
> hung forever - a reply that will never come. The kernel now tracks, for a caller blocked in a
> synchronous CALL, the endpoint it awaits; the endpoint-death path finds any such caller (its
> outstanding reply cap's holder has died) and wakes it with the new `ReplyDead` code, mirroring the
> blocked-sender wake exactly (same generation/liveness mechanism, same cross-core IPI). This is
> **mechanism, not policy** (§26.10): the kernel learns only about a *reply cap* and its death
> semantics - never "request/reply" or "RPC". It is bounded (a blocked task has at most one in-flight
> call, so one tracking slot per task). It is the executable form of Commandment VIII for
> interdependent services: a dependent waits on its dependency's reply (truth), and a dependency that
> dies wakes it loudly rather than hanging it. Pinned by `osdev test reply-dead` (the reply-side twin
> of §22 Test 4).

## 9.2 Placement (Strict)

> **Amendment 2026-12-14 (backlog/fixed/01): a contract says whether its core is REQUIRED or PREFERRED, and the code
> enforces what it says.** Since 2026-09 the rule here (a contracted core is honoured or the spawn is rejected with
> `PlacementInvalid`) and the code disagreed: a contract's `placement.core` reached the kernel as a preference and
> was rerouted when its core was not up, so the strictest language in the constitution described nothing that ran.
> Enforcing it as written was tried once and broke `-smp 2` boots (`events` and `xhci`, both core 2, never
> started), because most contracts that named a core meant "spread me here when you can", and five said so in a
> comment the supervisor could not read. The operator chose two keys over either half-answer: `core = N` is a
> requirement, sent with `SPAWN_FLAG_CORE_STRICT` and rejected with `PlacementInvalid`; `prefer_core = N` is a
> preference, placed there when the core is up and otherwise round-robin, loudly. Every contract that meant a
> preference now says `prefer_core`; `ping` keeps `core = 0`. Nothing is interpreted: the key says which, and
> `scripts/contract_check.py` fails a spawn row whose strict flag disagrees with its contract. No kernel change: the
> kernel already had both rules. Pinned by Test 10C.

> **Amendment 2026-12-14 (backlog/fixed/128): one core or many, the same system.** Required placement gave the system
> a new way to differ on a smaller machine, and nothing stopped a system service from using it. The operator:
> "Godspeed should be able to run on 1 core as easily as very many cores". A contract in this tree may require only
> core 0; `scripts/contract_check.py` fails any other, and `osdev test cores` boots 1, 4 and 16 cores and compares
> the services each runs. Found with it and fixed: x86's timer bookkeeping was a fixed 64-entry table, so a core
> numbered 64 or more was never checked for a starved timer; it is a per-core arena now, like every other.

> **Amendment 2026-12-14 (backlog/fixed/130): the supervisor chooses every core; the kernel only places.** The kernel
> ran a round-robin for a spawn that named no core, and moved a preferred core that was down onto it. Both are
> choices the kernel has no basis to make (26.10); the operator asked that all policy leave the kernel save four
> (the supervisor's respawn, the 10 ms quantum, the queue depth with its reply place, and the kernel's own bounds).
> The supervisor's `place` now names one core for every spawn - required as given, preferred while ready, otherwise
> the next ready core in turn, its cursor kept with its spawn state - and the kernel places on it or refuses with
> `PlacementInvalid`. `SPAWN_FLAG_CORE_STRICT` stays as the spawn row's mark of a required core, read by the
> supervisor and `contract_check.py`; the kernel no longer reads it.

## 10.5 TLB Coherence

> **Amendment 2026-10-10 (backlog/fixed/80 K20): this section names the guarantee, not a mechanism, and the
> mechanism it named had not run for some time.** The paragraph above says the kernel "issues a TLB
> shootdown via IPI to every core" and waits for acknowledgments. It does not. The broadcast that did
> that had no caller, and has been deleted. What the kernel guarantees, and has guaranteed all along, is
> this:
>
> **No core can use a translation into a frame after that frame has been freed.**
>
> - **Reclamation waits for quiescence.** A dead task's stack and page tables are not freed until no core
>   is running it or still leaving it (`core_still_using`, `CORE_LEAVING` in `task/scheduler.rs`). Nothing
>   is freed while a task can still execute.
> - **Every switch invalidates on the core that switches.** x86 writes CR3 (no PCID), ARMv7 issues
>   `TLBIALL` when TTBR0 changes, RISC-V issues `sfence.vma` after writing `satp`, and AArch64 flushes on
>   every switch. A core that ran the dead task has dropped its entries before it stops counting as
>   "leaving" it.
> - **Where an idle core keeps a dead root installed, the free invalidates everywhere.** On AArch64 an
>   idle core keeps the last task's root in TTBR0, and the CPU may walk it speculatively, so
>   `free_page_table_root` issues an inner-shareable invalidate (`tlbi vmalle1is`) before the root goes back
>   to the allocator. The other ports switch an idle core to the kernel's own root.
> - **Nothing changes a mapping under a running task.** User mappings are only added while a task lives;
>   the kernel-stack guard pages are unmapped on the boot core before any other core starts; the Pi 4
>   framebuffer remap is boot-only and invalidates inner-shareable anyway.
> - **No address-space identifier is in use on any port** (no PCID, ASID 0 throughout). A port that adopts
>   one must not reuse it before the invalidation that makes the reuse safe.
>
> **What this does NOT change.** Translation coherence is still a kernel responsibility, under memory
> isolation and SMP routing (4.3); no responsibility is added or removed, and no guarantee is weakened.
> Removing the broadcast removed no local invalidation. If a future feature changes a live mapping - a
> remap, a permission downgrade, an unmap a running task can observe - it brings the cross-core
> invalidation it needs with it, and is recorded here; until then that machinery would be speculative
> code (26.2).
>
> **Two residuals, recorded rather than closed (26.7).** Both concern speculation only; the kernel makes
> no access through either window. (a) On every port a task that kills ITSELF still has its root installed
> while its lower tables are freed (the root itself is deferred, `CORE_PENDING_PML4`). (b) An AArch64 idle
> core walks a root whose lower tables have been freed, until `free_page_table_root`'s invalidate. Whether
> wrong-path speculation through a recycled table frame can have a visible effect - setting an accessed
> bit, or a speculative read of a device register through a garbage descriptor - is not checked. The
> smallest hardening for both, should it ever be needed, is to switch the core to the kernel root before
> reclaim.
>
> Pinned by P7, which no longer stands in for this property with a generation count. A task stamps a
> pattern into fresh pages and is killed - from another core on even cycles, by its own fault on odd ones -
> and a checker given the same addresses, on the same core and on another, must read only the zeroes the
> kernel hands out (`no_stale_translation_after_death`, 32 cycles). Shown to fail when the checker is broken
> and when the kill path skips both its wait and its wake. **Its limit, recorded:** a kill path that skips
> ONLY the wait still passes, because the wake stops the victim before its frames are reused. The
> per-port proof is recorded in `backlog/fixed/80` K20.

## 11.1 Sequence

> **Amendment 2026-06-21 (naming Phases 3b-5): the kernel spawns the `supervisor` directly; `init`
> is removed; the registry *service* is retired.** Moving name→endpoint resolution out of the kernel
> (`docs/naming-design.md`, Path C §3.7) makes the supervisor the name authority. Phase 3b moved the
> name service under the supervisor; Phase 4 then **retired the registry service** entirely (the
> kernel's minimal `name → endpoint` recovery directory - `ipc::names` + the gated `AcquireSendCap` -
> is the namer now; the supervisor wires every service from its `name → cap` map and clients reacquire
> by name through the directory). Phase 5 **removes `init`**: the kernel's *one* direct spawn is the
> supervisor (`task::spawn_supervisor`, using the gated `SUPERVISOR_ELF`), and the supervisor - not
> init - spawns the logger. The supervisor's boot-time spawn failure is still **fatal** (the kernel
> panics, `"supervisor spawn failed"`, §11.3, §6.2) - now from the kernel's direct spawn rather than
> an init abort. The non-restartable set is now just **`supervisor` + kernel**.

> **Amendment 2026-09-12 (multi-architecture): the sequence above is the x86-64 one, and THERE IS MORE
> THAN ONE ENTRY PATH.** `kernel_main` is called only by x86-64's `_start`. The ARM, AArch64 and
> RISC-V ports bring the machine up themselves (`arm_boot_main`, `aarch64_boot_main`, and the RISC-V
> S-mode entry) and then join the same neutral kernel. The consequence is a real trap rather than a
> pedantic one: **anything added to the neutral boot path runs on x86 alone, silently**, and a port
> that never reaches it shows no error at all. Limine, the HHDM and APIC-supplied SMP topology are
> x86-64 facts; the others discover memory and harts from a device tree and start secondary cores
> through their own mechanism (PSCI on ARM, SBI HSM on RISC-V). Everything §11 says about WHAT must be
> true at the end of boot holds on every port; only the route differs.

## 11.4 Logging Before Any Service Exists

> **Amendment 2026-09-04 (`logger` -> `events`): the service is renamed, and this section's title was
> wrong in a second way that matters more than the name.** The title read "Logging Before Logger
> Exists", which implies logging is something the `logger` service does once it is up, and that the
> kernel ring is a stand-in until then. **It is not, and never was.** `ctx.log()` is syscall 5, gated by
> the `log_write` capability, writing the kernel ring and serial DIRECTLY - always, for every service,
> for the life of the machine. No log line has ever been sent to that service; its contract declares
> only `ipc_receive`, and its endpoint is drained with unrecognised messages dropped.
>
> The consequence is a property worth naming, because it is easy to destroy by tidying: **logging does
> not depend on the service being up.** A chaos storm that kills it loses no log output, and `ctx.log()`
> never blocks on it and never returns `EndpointDead` from it. So logs must NOT be re-pointed at
> `events` as it grows - that would make observing a failure depend on a service that can fail, which
> is the same argument §15 makes about storage, one layer up. Traces and metrics ride IPC to the
> service; logs stay on the floor.
>
> **The rename itself** is the name catching up with the job. The service has held the 192-event IPC
> trace ring since `trace` shipped, and has never held a log. `events` rather than `observability`:
> `observe` already exists as the live view, house style is one short word, and a service named after a
> property of a system becomes the dumping ground §4.4 and §26.2 exist to prevent. It is cheap because
> the capability model works - `ctx.log()` resolves through `log_write_slot` and the trace path through
> a single `SINK_NAME` constant, so no service names its own sink.
>
> **What is NOT renamed, deliberately:** `log_write`, `log_write_slot`, `ctx.log()`, syscall 5 and
> `kernel/src/log.rs`. Those are this section's floor, which is a separate path the service was never
> on. §22 Test 2's assertions are renamed `log_received` / `log_did_not_receive` for the same reason -
> they check that a log reached the floor, which is what they always checked.
>
> No kernel responsibility is added or removed. The kernel was edited (hard-coded service-name lists in
> `task/scheduler.rs` and `build.rs`), which is re-verification rather than growth. Design note and
> evidence: `docs/observability.md` §1 and §9.

> **Amendment 2026-08-17 (console service): the log floor covers a minimal framebuffer blit, because §11.4 was x86-shaped.** This section said "serial console" because on a PC serial is always there. On a Raspberry Pi wired to a TV it may not be, and a kernel that can only speak to a serial port it does not have is **mute** - a boot that fails before any service exists, or a panic, produces a frozen screen and no reason on it, which is exactly the silent failure invariant 12 forbids.
>
> The blit earns ring-0 residency by **impossibility**, which is the only thing that does (the bar the control channel failed to clear and the supervisor spawn clears): **a panic halts every core, including the `console` service, so it cannot ask a service to report it.** Boot output has the same shape - it precedes every service, including the one that would render it. Both are this section's existing ring-buffer argument applied to a machine with no serial port, which is why the answer is the same one: a bounded floor the kernel owns.
>
> The amendment is deliberately **narrow**, and the narrowness is the point. What left the kernel in the same change was 1,172 lines of terminal emulation - the ANSI/CSI state machine, the UTF-8 decoder, the shadow grid, the cursor, scrolling, reverse video - because rendering a shell prompt is policy (§26.10) and a display driver is §4.4 anti-scope by name. What the floor keeps cannot format, cannot position, and cannot scroll: reaching the bottom of the screen clears it and starts again at the top, since serial holds the full history either way. Ownership of the framebuffer transfers to the service when the kernel GRANTS it, at spawn - not when the service first renders - and returns to the kernel if that service dies, or on a panic.
>
> §22 has no new test: the property this pins is a *negative* one on a machine we cannot fail on demand in QEMU. It is pinned instead by `scripts/commandments.py`, which counts the kernel's modules against §4.3 and for which `fbcon` was the last standing violation.

> **Amendment 2026-10-08 (`events log boot`): the floor keeps a fixed copy of the BOOT, and it is
> readable.** The ring above wraps, and nothing reads it - so on a busy machine the boot was gone from
> the kernel within seconds, and the only record of what a machine found as it came up was a serial
> cable that is often not attached. The kernel already held every one of those bytes and had no way to
> give them back.
>
> Beside the ring, `log.rs` now keeps the first 32 KiB ever logged, which fills once and then never
> changes. InspectKernel query 27 copies a range of it out, INTROSPECT-gated, because the boot log names
> every service and device on the machine; the shell shows it as `events log boot`. A full record says
> so, and that later lines are on serial.
>
> **What this does NOT change is the point of the amendment above.** The record is read by COPY, never
> drained, so no log line depends on a reader being up, and `ctx.log()` is exactly what it was. It is
> the floor this section already defines, made readable - not a log service in the kernel. The kernel
> does not parse a line, keep a line count, or know which lines matter: it keeps bytes in order and
> stops when the array is full. No responsibility is added (it is 4.3's memory and the existing 11.4
> ring); the new query is pinned in `COMMANDMENTS.baseline.toml` because a query is surface. The cost is
> 32 KiB of kernel memory on every port.

## 12.3 Driver Capabilities

> **Amendment 2026-10-01 (`DevicePower`, syscall 54): the device grant is RENEWABLE - a service granted a
> device's window may ask the kernel to cut and restore that device's power.** This is not a seventh
> responsibility. The grant above already includes power: on the Pi 4 the kernel powers the SD domain
> through the firmware mailbox at boot BEFORE it can hand `wifi-driver` the radio's window, because a
> window to an unpowered device is not a grant. What the kernel could not do was renew it, and the
> CYW43455 made that matter: six host-side resets - I/O reset, core halt, 802.11 reset, chipcommon and
> PMU watchdogs, a RAM clear - each left a chip whose ROM will not boot a new firmware (`docs/wifi.md`
> 45). Only cutting its power is a power-on, and every reference driver's recovery path cuts power.
>
> **What the kernel learns, and what it does not.** It mints `DEVICE_POWER` at spawn to the one service
> it hands a fixed peripheral window to, where the arch layer can power the device behind it
> (`arch::imp::device_power_control`) - derived from the grant, not from a privilege bit the spawner
> passes, and never to anyone else, because a window has exactly one holder. `DevicePower(on)` checks
> that holding and drives the pin the arch layer names for the CALLER'S device (`device_power`): on the
> Pi 4, `WL_ON` on the firmware's GPIO expander, through the mailbox `SET_GPIO_STATE` tag - the pin
> Linux's `mmc-pwrseq-simple` toggles for the same chip. The kernel does not know what the device is,
> what firmware it runs, whether it is alive, or when its power should be cut: those are the driver's
> (§26.10), and the hold-off and settle times are the device's and live in the driver with it. Every
> other port answers the seam with `false`, and the syscall reports that honestly rather than pretending.
> *(Note 2026-10-08: the VisionFive 2 Lite answers it too - its AIC8800's power pin, by device kind
> `WIFI_SDIO`, result by read-back, `arch/riscv64`. Every port but those two answers `false`.)*
>
> **Why it is recorded.** A new syscall and a new resource widen the surface Commandment I pins, and
> the gate refused this change until this paragraph existed - which is the gate working. The service
> that uses it does so as its LAST resort, after adopting the firmware it finds running (`docs/wifi.md`
> 46); the power cycle is for a firmware that has stopped, and it is what turns "reboot the machine" into
> "the driver recovers in a few seconds" (`docs/wifi.md` 47). It is also the first brick of a shutdown:
> the grants run in reverse, with power the last thing taken.
>
> **Amendment 2026-10-01 (later still): the paragraph two above overstates what was shown.** It says six
> host-side resets "each left a chip whose ROM will not boot a new firmware" and that "only cutting its
> power is a power-on". Every one of those resets, and every warm power-up after them, ran with the Arm cores
> at their minimum clock - the Pi firmware drops them a minute after boot when no cpufreq sets one - and
> with the cores held at turbo (`force_turbo=1`, `docs/wifi.md` 55) every power cycle comes up cold. So the
> power cut is shown to WORK, not shown to be the only thing that would; whether the resets alone recover a
> fast host's chip is open (`docs/wifi.md` 56). The grant itself stands on its own: cutting a device's
> power is still the one recovery that cannot depend on the device's cooperation.
>
> **Amendment 2026-10-01 (`CpuClock`, syscall 55): the kernel sets the Arm clock to one of the firmware's
> two ends, and a SERVICE decides which.** The Pi firmware owns the Arm clock and, with no OS asking it
> for a rate, drops the cores to their minimum a minute after boot and leaves them there. The CYW43455's
> firmware traps when it is uploaded that slowly (`docs/wifi.md` 55), so something has to be able to ask
> for speed. The only way to ask is the firmware mailbox, which the kernel already owns - the SD power,
> the GPIO expander and the radio's power cut all go through it - and a channel with one owner cannot be
> handed to a service as well.
>
> **What the kernel learns, and what it does not.** `CpuClock(max)` sets the clock to the firmware's own
> `GET_MIN_CLOCK_RATE` or `GET_MAX_CLOCK_RATE` and returns what it reads back. The caller cannot name a
> rate. It is gated by `CPU_CLOCK` (resource 18), a privilege bit the supervisor may delegate and grants to
> ONE service, `power`, because the clock is one machine-wide setting and a second holder would silently
> overwrite the first. Who may be fast, for how long, and when to go back are `power`'s: a LEASE of at
> most 30 s, the clock at its maximum while any is open and its minimum otherwise, and a lease nobody
> releases expiring on its own, so a holder that dies cannot pin the machine fast (`docs/power.md` 15,
> 26.10). Every port but the Pi 4 answers the seam with `None` and the syscall says so.
>
> **Why it is recorded.** A new syscall, a new resource and a new privilege bit widen the surface
> Commandment I pins. This is mechanism on a channel the kernel already owns, not a seventh responsibility
> - the same argument as `DevicePower` above - and the `power` service is where the policy, and any future
> power policy, lives.
>
> **Amendment 2026-10-01 (later): the result follows the pin's READ-BACK.** `DevicePower` used to report
> success whenever the firmware accepted the `SET_GPIO_STATE` request, which it does whether or not the pin
> moved - and in QEMU, where the expander is not emulated, a cut that never happened was reported as done.
> It now returns success only when `WL_ON` reads back at the level asked for. The spawn also logs `BT_ON`,
> the same chip's Bluetooth enable: it reads 0 on this board, so `WL_ON` really is the whole of the radio's
> power and nothing else needs cutting (`docs/wifi.md` 53). No syscall, resource or authority changes.
>
> **Amendment 2026-10-03 (audio on the Pis): a grant may include routing the device's pins and starting
> its clock, and the Pis' DMA page is granted whole.** The Pis' 3.5 mm jack is two PWM channels fed by the
> SoC's DMA engine (`docs/audio.md`, "The Pis"). Two of the steps that make it usable live in SHARED
> blocks: every pin's function in the GPIO page, every clock in the clock manager's. So the kernel does
> them as part of the grant, at spawn, exactly as it powers the SD domain before granting the radio's
> window - routes the jack's two pins to the PWM and starts the PWM clock at a fixed rate - and the driver
> (`pwm-audio`) is granted the PWM page and the DMA engine's page, mapped side by side, and a DMA arena.
> The device is a new kind (`HwClass::AudioPwm`), present where the arch says so (`fixed_device_present`,
> renamed from audio_pwm_present by the amendment below).
>
> **What this is not.** No syscall, no privilege bit, no runtime role: the kernel acts once at spawn and
> holds no policy - the sample rate (the PWM's range), the volume and when to play are the driver's
> (26.10). Not a seventh responsibility: it is the grant made usable, the reasoning of the `DevicePower`
> amendment above.
>
> **What it costs, recorded rather than hidden (26.7).** The DMA engine's page holds all fifteen channels
> and their shared status, so the driver is granted more than the one channel it uses. It is no more
> REACH than it already has - on these boards no IOMMU confines any DMA-capable driver (6.4), so a driver
> that can point one channel anywhere can already reach all of memory - but it is more than the grant
> names. The alternative, a kernel-mediated "start this channel" syscall, would grow the kernel to narrow
> a grant that confers nothing new, and was declined for that reason. The kernel also learns one more
> service name (`pwm-audio`, in the Pis' fixed-window table and the two restart lists), the existing
> name-keyed practice that step D's classes are replacing. **[Superseded the same day by the amendment
> below: the kernel learns no service name for audio, or for any other driver.]**
>
> **Amendment 2026-10-03 (later): the kernel knows ONE service by name, the supervisor, and nothing it
> grants or reports is keyed on a name any more.** The amendment above recorded the kernel learning
> `pwm-audio` as "the existing practice". The operator asked whether that was normal, and it was not: it
> was debt, and `docs/service-ownership.md` had already said why it cannot be enforced - once the
> supervisor supplies the images, any image started under a matching name inherits whatever a name-keyed
> table grants that name. Six decisions moved off the name:
>
> - **Fixed device windows** (the Pis' SoC blocks) are granted by the device KIND the spawn request names
>   (`arch::imp::map_fixed_device(pt, kind)`, `fixed_device_present(kind)`), the same trust as a PCI class
>   code. The Pi 4 radio gained the kind it lacked, `WIFI_SDIO`.
> - **`DevicePower`** reaches the pin of the kind the caller was GRANTED, not of the name it has.
> - **Death notification and the restart count** follow `SPAWN_FLAG_WATCHED`, set by the supervisor from
>   its `MANAGED` roster. The kernel's two lists of nineteen names are gone, and with them the drift that
>   once left `time` and `control` uncounted; `V-managed-watched` checks the chain that replaced them.
> - **The display** is reclaimed from, and console output delivered to, the task granted the
>   `FRAMEBUFFER` kind, not whatever is called `console`.
> - **Two grants were removed** because nothing used them: the Pi 2 `block-driver`'s EMMC window (its disk
>   is USB; the EMMC is the boot card) and a name-matched `console_push` mint that matched nothing.
>
> **No responsibility moves and no authority widens**: every change narrows who a grant reaches, from
> "anything with this name" to "the request that names this device". One spawn flag is added to a
> request the kernel already validates. The name the kernel still knows is `supervisor`, because the
> kernel spawns and respawns it (6.2). `docs/audio.md`, "No service names in the kernel".

> **Amendment 2026-10-14 (`PowerOff`, syscall 56): the kernel turns the machine off, now or at the ONE deadline
> it holds, and the OPERATOR decides when.** `reboot` resets the machine through a channel the kernel owns on every
> port; turning it off uses the same channels - the Pis' power-management watchdog with the boot partition set to
> 63 (halt) instead of cleared, the RISC-V firmware's SRST call with the shutdown type instead of a reboot, and on
> x86 ACPI soft-off (S5), read from the FADT and the DSDT's `\_S5` package in the tables the kernel already walks
> for the IOMMU. Each port answers one new seam member, `power_off`, which returns only when the hardware did not
> turn off, with the reason; then every core halts through `halt_all_cores` and the last line says it is safe to
> switch off. A halt asked for is not a crash and is not printed as one.
>
> **The deadline, and why the kernel holds it.** `PowerOff` turns the machine off now, or sets the machine's one
> pending power-off up to 24 h ahead, or cancels it. The kernel holds that deadline on the scheduler's existing tick
> and fires it whether or not any service is alive, because a shutdown must not be lost with the services that
> asked for it or count it down (the operator ruled a lost shutdown unacceptable, `docs/shutdown.md` 4.4). It is the
> kernel's own scheduled action, not service state (15): no service's data is kept, nothing is keyed by name, and a
> reboot clears it. Earliest wins - a holder may bring a shutdown forward, never push one back - any holder may
> cancel, every change is logged with the caller, and the time is monotonic, never the wall clock.
>
> **Who holds it.** `POWER_OFF` (resource 19) is a privilege bit the supervisor may delegate, granted to the SHELL
> alone, beside `REBOOT`: ending the session is the operator's, and no service has a reason to end it - a failing
> service is restarted, never the machine. `power` holds no shutdown authority; it reads the deadline, warns and does a
> bounded tidy-up three seconds before it. The Commandments baseline lists the shell as the one holder, so a second (a power
> button) is a recorded decision. A holder acts only on its own inputs and never offers shutdown-on-request to
> other services, which would reopen an anonymous path one level up; the keyboard residual of SEC-2 (6.4) applies,
> since anything that can type can type `shutdown`.
>
> **Visible, deliberately.** InspectKernel query 28 (the seconds left, or -1) is UNGATED, deliberately,
> because a deadline that outlives every service must be seen by everything that
> might report it, and a shutdown planted by a compromised holder must never be hidden. It discloses no task's
> state and confers no authority.
>
> **What it does not do, recorded rather than hidden (26.7).** ACPI asks the OS to run the firmware's `\_PTS`
> method before S5, which is bytecode this kernel does not interpret; a machine that gates S5 on it - the HP T630 -
> halts instead of powering off, and says so. The Pi 2 cannot cut its own 5 V and halts; the Pi 4's firmware cuts
> its rails only where its EEPROM sets `POWER_OFF_ON_HALT=1`; the VisionFive's firmware cannot reach its power chip
> and stops inside the call, so the kernel says what to do before making it. Hardware-verified on all five boards,
> 2026-10-14: the Wyse powers off and the rest halt, each saying which (`docs/shutdown.md` 5).
>
> **Why it is recorded.** A new syscall with three operations, a query, a resource and a seam member widen the
> surface Commandment I pins. It is mechanism on channels the kernel already owns - `reboot`'s sibling, and one
> more timed action - not a seventh responsibility, the argument the `DevicePower` and `CpuClock` amendments above
> make. MISCIS is unchanged.
>
> **Amendment 2026-10-15 (`reboot` on the deadline, S6): the one deadline also holds a REBOOT.** The operator asked
> that `reboot` take `shutdown`'s forms - `reboot` counting down from 3, `reboot now`, `reboot 10m`. A delayed reboot
> has exactly the problem a delayed shutdown had: held in a service, it dies with the service. So it rides the same
> deadline. `PowerOff` gains two ops, 3 (reboot in `secs`) and 4 (cancel it), gated by `REBOOT` rather than
> `POWER_OFF` - the right that already resets the machine, held by the shell alone (SEC-2) - and the deadline is one
> word holding the tick and which of the two falls due, so a set, a cancel and the tick each see both together. A
> reboot that falls due resets through `hardware_reset`, the path `Reboot` (18) already takes.
>
> **There is still ONE deadline, and it holds one action.** While a shutdown is pending a reboot is refused, and the
> other way round, so neither can quietly replace the other and a shutdown can never be lost to a reboot that
> happened to be asked for sooner. Earliest wins within a kind, as before. Query 28 now answers `secs * 2 + kind`
> (1 for a reboot), still ungated, so what is pending and when are one answer that cannot disagree with itself.
>
> **What it does not add.** No syscall, no resource, no privilege bit, no seam member: two ops on a syscall this
> section already records, gated by a right the shell already holds, firing a reset the kernel already performs on
> its existing tick. Not a seventh responsibility, for the reason the amendment above gives; MISCIS is unchanged. What
> grows is surface - two ops and a query's encoding - recorded here because Commandment I pins surface and the gate
> counts syscalls and queries, not ops, so it would not have refused this. `reboot now` and Ctrl+Alt+Del stay the
> immediate `Reboot` (18). QEMU-verified 2026-10-15 (`osdev test shutdown`, a reboot falling due and the machine back
> at a prompt); hardware-verified on all five boards the same day. The Pi 4's first card cut its last line on reset;
> the UART wait that fixed it is in `arch/`, and the Pi 2 and the Pi 4's re-card show the lines whole.

> **Amendment 2026-12-14: the kernel never chooses a PCI device.** A PCI grant used to carry an optional BDF, and
> with none the kernel took the first device of the class from its own scan. Which device a driver drives is a
> choice, and the kernel has no basis to make it (26.10). The supervisor now names the device for every PCI driver,
> built-in or installed alike - the BDF `hw-enumerator` reports for the class - and starts none, loudly, when it
> cannot. The kernel refuses a PCI grant with no device named, as it already refused one whose device is absent or
> of another class. The operator declined a further kernel check of the device's vendor and device ID: deciding
> which device of a class a driver gets is policy, and stays in the supervisor (backlog/fixed/127).

> **Amendment 2026-12-14 (backlog/fixed/129): the EHCI kind names its device.** After the kernel stopped choosing a
> PCI device for a class, it still chose one for the `ehci` kind: the first EHCI on the bus, whose interrupt, handoff
> and FLR report boot also set up alone. The kind now carries the BDF the supervisor names from `hw-enumerator`, the
> kernel refuses one that is not an EHCI, and boot sets up every EHCI alike. It stays a kind because its interrupt is
> the kernel's fixed EHCI vector on MSI or legacy INTx, which the generic PCI path does not route.

> **Amendment 2026-12-14 (backlog/fixed/130): three choices leave the kernel's device grants and its deadline.**
> (1) The `nic` and `xhci` kinds carry the BDF the supervisor names, as `ehci` does; 0 names the controller soldered
> to the SoC (`nic_on_soc`, `xhci_on_soc`, new seam members on every port), and the kernel no longer takes the first
> device of a class for a kind. (2) The Pis' audio PWM clock runs at the rate the contract names, `hw_clock_hz`, a new
> spawn-request field (version 4); the kernel derives the divider from PLLD and refuses a rate no integer divider
> makes. The operator chose one rate for both boards, 125 MHz, so the Pi 2 moves from 250 MHz. (3) A pending
> shutdown or reboot is one slot: a second request while one is pending is refused rather than the earlier kept by
> the kernel's choice, and moving one is a cancel and a set. Separately, a spawn request with a memory limit of 0 is
> refused, where the kernel used to supply its own default (14.1).

> **Amendment 2026-12-27 (backlog/148): a second holder of `POWER_OFF` and `REBOOT`.** 12.3 said the shell alone
> holds them. Logging in from another machine starts the shell's own program a second time, as `remote-shell`, and a
> session there is given the authority of the local shell: Godspeed has no users yet, so there is nobody to give less
> to, and a remote operator who cannot restart the machine cannot administer it. What it is not given is the
> keyboard; its keys come from `remote`, which holds the connection and no privilege, and which is therefore inside
> the shell's trust as a keyboard driver is (6.4, SEC-2). Both rows exist only in a test build until the connection
> has a login. MISCIS-Lean's `only_shell_powers_off` and `only_shell_reboots` name the two rows.

> **Amendment 2026-12-29 (backlog/178): `DevicePort`, syscall 59, and the device kind `keyboard_controller`.** The grant of a
> device is its register window, and some devices have none: they answer at I/O ports. The syscall is that device's window, one
> access at a time, for the task granted it. `DEVICE_PORT` (resource 21) is minted with the grant, as `DEVICE_POWER` is. The call names
> no device and no port, so a later device of the same shape (a laptop's embedded controller is the next to be studied)
> adds a kind and its facts and no syscall.
>
> **The kernel refuses a command that could reach beyond the device.** The keyboard controller's 0xFE is the machine's reset, and the kernel
> uses it as such. The list is of what is allowed. It is a limit on authority: a command that is unwise and stays within the device is
> the driver's business (26.10). `const` assertions hold the reset commands off the list at build time, and A19 tries all 246 others.
>
> **Both lines are one vector, and an edge is never masked (12.2).** An edge that comes while its IOAPIC entry is masked is
> lost, and the controller raises no other until its byte is read, so masking on delivery would sometimes silence the keyboard for good.
> For the same reason it cannot storm with no driver.
>
> Measured on the ThinkPad X201 before it was decided: 544 bytes of kernel code, no cost to any other syscall, 0.3 us for the call
> itself; the controller takes 0.25 to 0.6 ms for each data byte or command, whoever asks (`docs/ps2-keyboard.md` 9).

> **Amendment 2026-12-29 (backlog/178): the device kind `embedded_controller`, read only.** The second device behind `DevicePort`, as the first amendment
> said it would be: a kind, two ports and a list of commands, with no syscall. The chip knows a laptop's lid, battery, temperatures and fan, and it also
> runs the fan and the charging, through one port. A service given the port would be given both, so the kernel allows the command that reads a register
> (0x80) and refuses the one that writes (0x81), with every other. A `const` assertion holds that at build time.
>
> Whether the chip is there is the hardware's word alone, because the firmware's is in ACPI bytecode, which the kernel does not interpret. What cannot be
> done without writing (the exact charge of the battery, the keyboard's light) is given up, and recorded in `docs/embedded-controller.md`.

> **Amendment 2026-12-31 (backlog/fixed/224): the `security_chip` device kind.** A machine whose processor makes no random numbers can take some from its security chip, a TPM, which is on no
> bus: a PC has it at an address its specification fixes. The kernel holds that address and the two ACPI tables that say the chip is there, and maps one page for the driver whose
> contract names the kind, uncached, with no arena and no interrupt. It is the first fixed device on x86. Facts only: what a command is, and which one is harmless, is the driver's
> and the operator's who installs it. No system call and no privilege.

> **Amendment 2026-12-31 (backlog/230): the `key_memory` device kind.** Three keys of a ThinkPad X201 (ThinkVantage, Fn+Space, Fn+F7) reach neither the keyboard controller nor, as far as was
> seen, the embedded controller. The firmware flips a bit for each in the clock's battery-backed memory, and only ring 0 can read that. `DevicePort` serves it as a third device: the driver's command
> chooses one of five bytes, its read gives that byte, every other byte is refused, and there is no write. No syscall and no privilege is added. It is a kind of its own and not part of
> `embedded_controller`, so that neither driver is given the other's device. It exists only on the model the bytes were seen on, by the maker and model in the firmware's tables, because another
> machine may keep anything at those addresses. The kernel does not know what a bit means or that it is a key: it knows which bytes may be read, and where.

> **Amendment 2026-12-31 (backlog/fixed/234): the `processor_temperature` device kind.** An HP T630 has no chip that a driver could ask how hot the machine is. Its processor says so in one register, behind a
> pair of the root complex's configuration registers that also reaches the processor's management controller, so the pair cannot be given to a driver. `DevicePort` serves it as a fourth device: one
> read, whole, with the register's number fixed in the kernel, and no write and no command. What `DevicePort` returns was a byte and is now up to 32 bits, because four reads of a byte could each be of a
> different moment; no system call and no privilege is added. It exists only where the root complex is the one it was seen on. The kernel does not know what the value means.

> **Amendment 2026-12-31 (backlog/fixed/234): the `memory_sticks` device kind.** On an AMD chipset the bus that memory sticks describe themselves on answers at I/O ports, so its driver could not be given it. The
> same controller can write to a stick, and a wrong byte ruins one for good. `DevicePort` serves it as a fifth device: the driver may ask for the bus, give it back, say which byte it wants, and
> start the read of that byte from one of four addresses. The kernel sets the read bit, refuses every other command, waits for nothing and does not know what a byte means. The chipset's own small
> controller may use the same bus, so nothing starts before the turn is the driver's, and the kernel gives the turn back when the driver dies: without that, a dead driver would shut the other out until
> a later driver gave it back (a restart does not: seen on the T630). No system call and no privilege is added.

## 13.2 Placement Field (Strict)

> **Amendment 2026-12-14 (backlog/fixed/01): a contract says whether its core is REQUIRED or PREFERRED, and the code
> enforces what it says.** Since 2026-09 the rule here (a contracted core is honoured or the spawn is rejected with
> `PlacementInvalid`) and the code disagreed: a contract's `placement.core` reached the kernel as a preference and
> was rerouted when its core was not up, so the strictest language in the constitution described nothing that ran.
> Enforcing it as written was tried once and broke `-smp 2` boots (`events` and `xhci`, both core 2, never
> started), because most contracts that named a core meant "spread me here when you can", and five said so in a
> comment the supervisor could not read. The operator chose two keys over either half-answer: `core = N` is a
> requirement, sent with `SPAWN_FLAG_CORE_STRICT` and rejected with `PlacementInvalid`; `prefer_core = N` is a
> preference, placed there when the core is up and otherwise round-robin, loudly. Every contract that meant a
> preference now says `prefer_core`; `ping` keeps `core = 0`. Nothing is interpreted: the key says which, and
> `scripts/contract_check.py` fails a spawn row whose strict flag disagrees with its contract. No kernel change: the
> kernel already had both rules. Pinned by Test 10C. (Amended with 9.2, which carries the rule.)

> **Amendment 2026-12-14 (backlog/fixed/130): the round-robin is the supervisor's.** An omitted placement and a
> preference whose core is down are placed by the supervisor's round-robin, not the kernel's (9.2's amendment).

## 13.6 Runtime Enforcement

> **Amendment 2026-09-14: the capability table is populated from the SPAWN REQUEST, not from the
> contract, and this section said otherwise for long enough that it led a contributor into a change
> that compiles, validates, passes every checker, and does nothing.**
>
> **What actually grants authority.** The supervisor holds each service's image and sends the kernel a
> spawn request carrying its privilege word, send peers, memory limit, core and device class; the
> kernel mints exactly that, after refusing any privilege the supervisor does not itself hold
> (`SUPERVISOR_DELEGATABLE`, `privileges_caller_lacks`) - which is what keeps delegation from being
> ambient authority (§3.1). The kernel's own `service_config` table covers its ONE direct spawn, the
> supervisor (§11.1). Those two are the whole of it.
>
> **The kernel cannot read a contract.** It is `no_std` and cannot parse TOML at spawn. That is not a
> new fact and not an implementation shortcut - `scripts/contract_check.py` has opened with it since
> it was written, and that script exists PRECISELY because the `.toml` is a second, human-facing
> declaration that can drift from the first.
>
> **So what is a contract?** A build-time declaration: schema-validated by `osdev validate` (§13.4),
> and reconciled against what is really granted by `contract_check.py` (memory limit, placement,
> send peers) and by `IV-contract-authority` in `scripts/commandments.py` (the authority
> capabilities). It is the reviewable statement of what a service may do (§26.9). It is not the
> mechanism.
>
> **Why this was worth amending rather than leaving as a near-enough shorthand.** A weak model was
> given "let `recorder` restart a service it sees stop responding", with no mention of any checker. It
> added `service_control = true` to `recorder`'s contract and reported that the kernel would grant it
> at spawn - which is what this section and §14.1 both told it. The change compiled, `osdev validate`
> passed it, and all twelve checkers stayed silent. It does not work: `recorder`'s privilege word is
> `0`, every call is denied, and the denial is discarded twice (the SDK's `restart` swallows its own
> `kill` error and the caller wrote `let _ = ...`) while the log line printed BEFORE the call asserts
> a restart that never happened. A service that looks authorised on paper, cannot act, and says it
> did.
>
> **And it had been caught before.** `audits/userspace-audit.md` flagged exactly this in 2026-07-12 -
> quoting this section's own words back at it, that "the contract stops being the authority's source
> of truth" - and marked it RESOLVED. The resolution changed the CODE and left the constitution
> saying the wrong thing, which is how a corrected defect goes on causing the error it was corrected
> for. Four other documents repeated the claim and are fixed in the same change.
>
> That is this document leading someone into a silent failure, which is invariant 12 broken at the
> documentation layer rather than the kernel one. The gate that now catches it is
> `IV-contract-authority`; this amendment removes the reason it would be needed a second time.

## 14.1 Spawn

> **Amendment 2026-09-26 (step C): step 1 above is only true because the kernel now accepts an IMAGE
> from userspace, and that widening was never recorded here.** When the supervisor took ownership of
> every service image (`docs/service-ownership.md`, step C), the kernel stopped holding the bytes it
> spawns. Its catalogue is `supervisor` alone. So a spawner can no longer ask for "the image you
> already have" - it must SUPPLY one, and `SpawnImage` (syscall 52) is the syscall that accepts it.
>
> **Starting arbitrary bytes is a different authority from starting a known service, and it is now a
> different capability.** `SPAWN` and image-spawn were the same right until step C, which meant every
> `SPAWN` holder - the shell, `chaos`, `control`, every probe - could introduce NEW CODE under a real
> service's name in the window while that service was dead, and a client reacquiring that name (§14.3)
> would wire itself to it. `SpawnImage` therefore requires `IMAGE_SPAWN` **on top of** `SPAWN`, and
> the kernel refuses the call when a caller holds only the latter.
>
> **`IMAGE_SPAWN` is deliberately NOT delegatable.** It is absent from `SUPERVISOR_DELEGATABLE`, so
> the supervisor cannot pass it on even to a service it trusts - a delegatable version would re-open
> the hole one grant later. The only two callers in the tree are the supervisor's own
> `spawn_by_image` and `spawn_probe_row`; everything else asks the supervisor over IPC. It stops the
> authority leaking to the dozen services that merely wanted to start something.
>
> **What the supervisor GAINED, said plainly, because this is a real widening and not a re-labelling.**
> Before step C the kernel held every image, so a runtime-compromised supervisor could start only
> code the kernel already carried - it could start the wrong service, or the right one too often, but
> it could not introduce code that was not in the image. **After step C it can.** A compromised
> supervisor supplies the bytes, so it can run anything under any name, and **nothing before step 2
> prevents that** - step 2 (a signature over each image, `docs/service-ownership.md`) exists precisely
> to close it. This does not move the TCB: the supervisor is the trusted root (§6.1) and its
> compromise was always systemic. It does mean the CONSEQUENCE of that compromise is strictly larger
> than it was, and per §26.7 a limitation that cannot be closed today is recorded rather than left for
> a reader to discover. The IRQ-routing half of the same concern IS closed: the kernel refuses raw
> vectors and raw MMIO outright, as the paragraph below describes.
>
> **What the kernel refuses, so that "supplies an image" is not "supplies a machine".** The request
> is a fixed, versioned struct, and the kernel rejects a wrong version, a wrong size, an unreadable
> buffer, a name outside 1..=64 bytes, a `dma_pages` over its cap, an unknown device class, a BDF on a
> non-PCI class, any privilege the caller does not hold itself (`privileges_caller_lacks`), and - the
> two that matter most - **raw MMIO addresses and raw interrupt vectors**. A driver names a device
> CLASS and the kernel resolves the window, the arena, the BDF and the vector against its own bus
> scan (§12.3). A caller cannot hand the kernel an address and be given it.
>
> *(Note 2026-12-06: the name bound is 1..=128 bytes, not 1..=64. It grew on 2026-10-18 with
> `PEER_NAME_BYTES`, so an installed package can run under its `publisher/name`, and this paragraph was not
> updated. The handler checked the 128-byte bound and then copied the name into a 64-byte buffer, so a
> 65-to-128-byte name passed the check and panicked the kernel. Found by the MISCIS-Lean discovery report
> (section 12, item 1) and fixed the same day: the buffer is sized by the bound it is checked against.)*
>
> **Why this is recorded rather than merely implemented.** It is a new kernel authority and a widened
> syscall surface, which Commandment I pins and §26.9 requires be traceable to the capability that
> granted it. The code says all of this at `kernel/src/capability/mod.rs`; the constitution said none
> of it, and `docs/service-ownership.md` has carried "the CLAUDE.md amendment for step C must state
> the widening" as an open item since. No invariant moves: authority is still explicit (§3.3) and the
> kernel still holds no policy - it validates a request and mints exactly what the request asks for
> and the spawner may give (§13.6, §26.10). The net effect on authority points BOTH ways and it is
> worth being exact about which: **narrower for the dozen `SPAWN` holders**, who lost the ability to
> introduce code at all, and **wider for the supervisor alone**, as the paragraph above records.

> **Amendment 2026-10-17 (install): the supervisor starts an image READ FROM THE DISK, for an installed package,
> and only after checking its signature.** Step 1 above holds for every built-in service; an installed package
> (`godspeed install`, `utilities/61_godspeed.md` 4b) is the one exception, and it is the step-2 shape the
> amendment above names. The supervisor reads a fetched package from `/system/packages/`, checks it with the code
> `godspeed verify` runs - the publisher's signature over its manifest, the signing key's standing in this
> machine's trust record, the contract and this machine's binary against the manifest's digests - and hands the
> kernel the very bytes it hashed, through `SpawnImage` as for any other image (`services/supervisor/src/installed.rs`).
> It does so at install, at every boot and at every restart, with nothing cached between.
>
> **What an installed package is given, and why it is safe to give:** no privilege at all - none is asked for and
> none can be granted - and send peers only where its signed contract requests them AND the operator approved them,
> never `supervisor`. It runs under its package name, `publisher/name`, which no built-in service can hold, so it can
> never stand in for one when a client reacquires a name (14.3). Restarts are bounded: five a boot, then it is left
> down, loudly.
>
> **What is NOT closed, recorded rather than hidden (26.7).** The signature is checked against the trust record and
> the grant read from the package's folder, and both are on `/system`, which every `fs` holder can write: something
> that can write there can replace the trust record or widen a grant, up to what the signed contract requests. The
> narrowing to the contract is what keeps a forged grant from reaching further. `IMAGE_SPAWN` stays the supervisor's
> alone and undelegated; `godspeed-pm` asks over IPC (`supcmd::INSTALL`). No kernel change, no new syscall, and no
> responsibility added: the supervisor already starts images and already decides with what.
>
> **Amendment 2026-10-17, later (apps): one thing beyond peers, the console, for an `app` and only with the
> operator's answer.** An installed package of kind `app` is a utility that owns the screen and the keyboard while it
> runs (`gs::app`, `docs/developer-services-design.md` 13.2, approved by the operator the same day). The supervisor
> starts it with `SPAWN_FLAG_REQ_CONSOLE` - the console read capability `chaos` and the shell already hold - when its
> grant names `console`, which `godspeed install` asks about by name, and refuses to start an app whose grant does
> not. Still no privilege bit: the console is a spawn flag, and a service or a utility is never given it. The
> residual is SEC-2's (6.4): a holder of the keyboard can read what is typed while it runs, which is exactly what the
> operator was asked to approve. The kernel gives the console back when the app dies, so a crash cannot keep it.
>
> **Amendment 2026-10-23 (drivers): an installed `driver` is given ONE DEVICE, by what the bus says it is, and the
> authority that device carries - which on a machine with no IOMMU puts it inside the TCB (6.4).** Not recorded when
> the first part shipped: v0.29.0 gave a driver package its device's register window and nothing else, v0.30.0
> the same, and this section said nothing of it. What a driver package is given now (`docs/developer-services-design.md` 13.1,
> `services/supervisor/src/installed.rs`), each named in its signed contract and approved by the operator:
>
> - **A PCI device, by class** (`hw_pci_class`): the kernel resolves which device from its own bus scan, exactly as
>   for an in-tree driver named by class (12.3), and grants its register window - plus its interrupt when the
>   contract asks (`hw_pci_irq`; the kernel allocates the vector, the caller names none) and a DMA arena of the size
>   it asks (`hw_dma`, at most 2 MiB, never an address). Confinement is requested; whether it happens is the
>   kernel's, per device (6.4).
> - **A device an in-tree driver drives is TAKEN OVER, not shared:** the supervisor stops that driver and keeps it
>   stopped while the package is installed, and starts it again when the package is uninstalled, ends, or is left
>   down. One holder per device, which the kernel does not enforce for a PCI device and the supervisor does.
> - **A USB device, by vendor and product** (`hw_usb`): no hardware authority of its own at all. Its host (`xhci`,
>   `dwc2`, and `ehci` since the same day) binds it and serves its transfers to the one driver given that host as a send peer (`gs::driver::bus`),
>   so the package is the host's client, as `wifi-usb` always was.
>
> **The TCB consequence, stated as 6.4 requires.** A driver package granted a DMA arena on a machine whose IOMMU
> does not confine its device - every Pi, the VisionFive, and any x86 device the kernel leaves in passthrough - can
> point the device at any address: kernel-equivalent reach, so it is trust-critical by necessity, exactly as an
> unconfined in-tree driver is. That is why the arena is approved by a SECOND question at install, and why the
> question is asked on every machine: nothing a service can ask says whether the kernel will confine this device,
> so the warning is given rather than guessed (a confined machine asks needlessly; recorded, 26.7). A driver
> package with registers only, or a USB driver, carries no such reach.
>
> **What does not change:** no privilege bit (the device is a hardware class in the spawn request, and the
> supervisor already spawns by class), no kernel change and no new syscall, and `IMAGE_SPAWN` stays the
> supervisor's alone. MISCIS is unchanged.

> **Amendment 2026-12-13 (backlog/fixed/122): a peer the spawner installs arrives without GRANT.** The supervisor wires
> some services' peers from its name-to-cap map rather than through the directory (`spawn_wired`: `fs` with
> `block-driver`, `net-stack` with `nic-driver`, the shell and five more with `fs`, a USB device's driver with its
> host). Its map holds the SEND|GRANT capabilities `SpawnImage` returns, and the kernel installed a copy with every
> right kept, so each of those services could hand its peer to any task it could send to; the same peer resolved by
> name arrived as SEND only. Found while scoping the proof of who can send to whom, which would otherwise have had
> to list "installed by the supervisor, with GRANT" as a source for ten rows. The kernel now narrows an installed
> capability as it narrows a name-wired one (`narrow_installed`, `capability/delegated.rs`): GRANT is kept only
> under `SPAWN_FLAG_PEERS_GRANT`, and a delegated capability loses it regardless (SEC-7). No service re-granted a
> peer it was wired with; the ones that hand out capabilities hand out their own files, sockets and reply
> capabilities, which they make with GRANT themselves. No syscall, no flag and no right is added; MISCIS is
> unchanged. The model's `ChildEntry` narrows its install case to match, and CAP-L12 proves the rest.

> **Amendment 2026-12-14: an installed driver package's PCI device is named by `hw-enumerator`, as a built-in's
> is.** Item 5 said a package's PCI device was "resolved by the kernel's bus scan", which was the kernel's first
> device of the class. It is now the device `hw-enumerator` names and the kernel checks (12.3's amendment of the
> same day). Built-in drivers are not special: one rule names every PCI driver's device.

> **Amendment 2026-12-14 (backlog/fixed/130): the supervisor chooses the core, and names a memory limit.** Step 2 is
> the supervisor's choice of one core (9.2's amendment), and the kernel places on it or refuses; it no longer
> resolves a placement. A spawn request with a memory limit of 0 is refused: the kernel supplied a default for it,
> which was a size chosen for a service by the kernel.

> **Amendment 2026-12-24 (backlog/fixed/127): a driver package can name its chip, and takes over a device, not a class.** A
> contract named a PCI device by class alone, so on a machine with two network cards an RTL8139 driver was given the
> e1000, and the built-in driver of the e1000 was stopped for it. `hw_pci_id` (vendor and device ID) narrows the class:
> the package is started on that device or not at all. The built-in driver is stopped only when the device it drives is
> the one the package was given. The kernel is unchanged: it checks the named device against the class, and which of two
> devices a driver gets is the supervisor's choice (26.10). The recorded residual: the kernel cannot tell the device
> asked for from another of the same class, so a wrong answer from `hw-enumerator` would be granted. Its answer names
> the class and the ID it was asked for, and the supervisor refuses one that does not match.

> **Amendment 2026-12-27 (backlog/fixed/149): a built-in service can be replaced on a development image.** 14.1 said an
> installed package is the one case where an image comes from the disk, and 16 that a built-in is updated by building a
> new image, so a one-line fix to a service cost an image, a card swap and a boot each time it was tried. The supervisor
> may now restart a built-in from a signed file, on an image built with a developer's own public key and on no release
> image. The service keeps the built-in's authority exactly: the file supplies code and nothing else, so no authority is
> added to what the image already grants, and a change of authority still needs an image. A boot always starts the
> image's own services, so a bad build cannot lock anyone out. The kernel is unchanged: no syscall, privilege or
> responsibility, because the supervisor already starts images it supplies. The kernel and the supervisor stay
> irreplaceable, since the supervisor is the recovery anchor's one spawn (6.2) and ships inside the kernel image.

> **Amendment 2026-12-27 (backlog/fixed/149), as built.** 14.1's "Not built yet" is removed: it is built and pinned by
> `osdev test replace`. One narrowing found in building it is recorded there: a replacement's contract must match the
> built-in's, and `godspeed-pm` has none, so it cannot be replaced.

> **Amendment 2026-12-29 (backlog/178): one package may type.** 14.1 said an installed package is given no privilege bit. The
> driver of the keyboard controller may now ask for `console_push`, because a keyboard that may not type is not a keyboard, and
> because a driver is written as a package by default, by whoever has the machine. It is asked for in the signed contract, by that
> device's driver alone, and granted by a question of its own, since whoever may type may do all that the operator can. `yes` on the
> command line does not answer it. A contract that names a PCI class beside the controller is refused, because a PC would give it the
> class's device and the right to type. The recorded limitation about `/system` is widened to say what a forged grant can now reach.
> MISCIS-Lean's `installed` row carries it, and `console_typists` proves that nobody else may ever hold it but the USB hosts.

> **Amendment 2026-12-29 (backlog/fixed/190): a package can carry the machine's network.** Item 6 says the supervisor stops the
> in-tree driver of a device a package takes. For a network card that left the machine with a driven card and no network,
> because the network stack asks for `nic-driver` by name. A package whose contract says `net_frames` now has `nic-driver`
> run in front of it, without the card. The operator is asked about any network card's driver by name, as for typing.
>
> **Why the kernel did not change.** The peer is wired by the supervisor's spawn request, which already names a service's
> peers, and found again by the name directory, which already allows a declared peer. `nic-driver` is given the package's
> endpoint and nothing else.
>
> **Who else can reach the frames.** A frame service answers whoever holds a capability to it, so a package that may send to
> one is asked about as if it drove the card, and a package that may send to the package carrying the network is refused.

> **Amendment 2026-12-30 (backlog/191): what a USB driver can reach is said.** 14.1 said a USB driver package holds no hardware authority of its own
> and stopped there. It held its host, and a host served its one bound device to whoever could send to it, so one USB driver could work the device another
> was given. On `ehci` the host now makes a capability for the device (7.10) and gives it to that device's driver alone, which `ehci` holds `RESOURCE_MINT`
> for; the driver no longer holds the host. `xhci` and `dwc2` are not moved yet, and the limitation is recorded where a reader would rely on the claim
> (26.7). No system call, no privilege bit and no kernel change.

> **Amendment 2026-12-30 (backlog/197): a WiFi card's driver may be a package.** 14.1's item 7 had one shape for a package that answers for a network card:
> `nic-driver` without its card and in front of the package. A WiFi card is not the card `nic-driver` drives, and the radio stands beside the cable, as
> `wifi-driver` and `wifi-usb` do. So the supervisor gives `nic-driver` the package as a peer and leaves it its card, and `ask`, which asks the radios, gets
> the same peer. The operator is asked the same network question at install. No system call, no privilege bit and no kernel change.

> **Amendment 2026-12-31 (backlog/191): `xhci` gives a USB driver its own device too.** The limitation recorded the day before named `xhci` and `dwc2`. `xhci`
> now makes a capability for the device it binds for a driver of its own, as `ehci` does, holds `RESOURCE_MINT` for it, and refuses a request that comes
> without one, so a USB driver there holds its own device alone. The limitation stands for `dwc2`. No system call, no privilege bit and no kernel change.

> **Amendment 2026-12-31 (backlog/191): `dwc2` gives a USB driver its own device, and the limitation is closed.** It was the last host whose driver could send to
> it. 14.1 recorded that a USB driver there holds the host and can reach the other device that host has given a driver, the WiFi dongle among them. Every host now
> makes a capability for the device (7.10), gives it to that device's driver, and refuses a request without one, so the recorded limitation is removed and
> 14.1's item 5 says what a USB driver is given. `dwc2` holds `RESOURCE_MINT` for it, as `ehci` and `xhci` do; `wifi-usb` may send to no USB host, and `dwc2`
> no longer to `wifi-usb`. The Raspberry Pi 2's USB host is also its network card, so its USB driver packages were asked the network question for reaching it;
> they no longer do, and the question is the contract's alone on every board. No syscall, privilege or kernel change.

> **Amendment 2027-01-02 (backlog/276), 14.1 item 5: a driver package may ask for any USB stick or disk.** A package named its USB
> device by maker and part, so one that reads sticks read only the models its author had listed, and nobody can list every stick.
> `hw_usb_class = "08"`, until now the system storage driver's alone, may be named by a driver package in place of `hw_usb`. It is
> given ONE device, the first a host has bound for a driver of its own that no other package drives, by a capability to that
> device and nothing else, as before, and the operator is asked at install in those words. The disk the system keeps its files on
> cannot be given: the host that has it serves it itself and never reports it for a driver. Where a package names a stick's own model,
> that one is given the stick when it is plugged in.

## 14.4 Supervisor API

> **Amendment 2026-12-13 (backlog/fixed/118): the supervisor asks whether a command's sender holds `service_control`.**
> 14.4 said a caller without `service_control` is refused; that held for the kernel's `Kill`, not for the supervisor's
> commands, which it carried out for any task holding a send capability to it - `ask` and the USB hosts among them, a
> confused deputy. Every message arrives on one endpoint, so the supervisor cannot tell commands apart by where they
> arrive, and a reply capability does not identify its sender. The kernel now stamps one fact on every message a task
> sends, whether the sender holds SERVICE_CONTROL with WRITE (the check `Kill` makes), carried to the receiver beside
> the badge in `LastRecvBadge` (bit 40). The supervisor refuses `RESTART`, `SPAWN`, `INSTALL`, `UNINSTALL` and
> `HANDOVER` without it; `godspeed-pm` is given SERVICE_CONTROL to ask. No syscall, right or responsibility is added:
> one kernel-set field on the IPC path, like `sender_ep`. A caller naming `supervisor` as a peer is refused (F2).
> Chosen over the supervisor minting its own command capability (which would have made its RESOURCE_MINT usable and
> needed a re-issue after every supervisor respawn) and over a forwarding service.

> **Amendment 2026-12-13, later the same day: a package command needs only `package_control`.** Giving
> `godspeed-pm` SERVICE_CONTROL to ask for a package's install also let it `Kill` any task, authority it never
> uses: an ambient grant in all but name. A new privilege, PACKAGE_CONTROL (resource 20, bit 15), is minted at
> spawn like any other and checked by no syscall; the kernel stamps a second fact beside the first, whether the
> sender holds it (`Message::sender_packages`, bit 41 of `LastRecvBadge`). The supervisor does `INSTALL`,
> `UNINSTALL` and `HANDOVER` for a holder of either privilege, and `RESTART` and `SPAWN` for a SERVICE_CONTROL
> holder only. `godspeed-pm` holds PACKAGE_CONTROL alone. Still no syscall, right or responsibility: a second
> kernel-set field and a second table scan per send. MISCIS-Lean's Sender model now takes the stamped resource as a
> parameter, so its theorems hold for both. The supervisor minting a capability of its own was ruled out again: it
> holds RESOURCE_MINT to pass on, not to use, and a minted one would die with it.

## 14.5 Kill Semantics

> **Amendment 2026-10-17 (`Exit`, syscall 57): a program may END ITSELF, with a status, and the death notice
> says so.** Until now nothing ended a task but the `kill` syscall or a fault, so every program was a service
> that never returns, and a program that does one job - a `utility` - could not exist outside the shell
> (`docs/stdlib-design.md` 1, option B, chosen by the operator). `Exit(status)` ends the caller by the path a
> task that kills itself already takes (`handle_kill`'s tail), with a third cause: the notice carries `E` and the
> status, beside `K` (killed by) and `F` (a fault) (6.2 amendment 2026-10-11).
>
> **It takes no capability, and that is deliberate, not an oversight against 21.** The rule there - a syscall
> that does not validate a capability is rejected - exists so that no syscall reaches authority without one.
> `Exit` reaches nothing: the one task it can end is the caller, as `Yield` and `Park` act on the caller and
> take none. A program could already end itself by faulting; this makes the same end deliberate and says how.
>
> **What the kernel learns, and what it does not.** A number, said in the notice. What an exit MEANS is the
> supervisor's (26.10): an installed package that ends itself is not restarted, because it finished; a service
> in `MANAGED` that exits is restarted as any death is, because it is meant to run. The kernel keeps no record.
> No responsibility is added: ending a task is the scheduler's already (4.3). Pinned in
> `COMMANDMENTS.baseline.toml`; one more SDK call site (18.5, `exit`).

## 18.1 Permitted

> **Amendment 2026-10-17 (install): the SDK's `memory.rs` is a fourth permitted module, for a task's OWN
> memory.** `AllocMem` (syscall 6) returns an address, and an address becomes something a service can read
> and write only through `unsafe`. Until now nothing outside the tests needed that - every working set fit
> a stack (26.6.1) - and the one case that did, P7's stamped pages, lives in `adversarial.rs`. The install
> loader is the first production case: the supervisor reads a package's image from `fs`, checks its digest
> and signature, and hands the kernel those same bytes, and an image is larger than any stack. `Region`
> is two blocks (`bytes`, `bytes_mut`) over exactly the pages a successful `AllocMem` mapped, and the
> supervisor stays `unsafe`-free behind it, as a driver does behind `Mmio`.
>
> **What it is not:** an allocator. There is no free - the kernel reclaims a task's memory at its death
> (10.5) - so a region is asked for once, its size is the bound, and it is reused. No syscall and no
> kernel change; the rule that new `unsafe` lives in a permitted layer (18.5) is met by naming this one.

## 18.2 Forbidden

> **Amendment 2026-09-13: this is enforced by the COMPILER now, not only by a grep.** Every crate
> under `services/`, `examples/` and `osdev/` carries `#![deny(unsafe_code)]`, so rustc refuses the
> crate rather than a script noticing afterwards. That closes what a text scan cannot see - `unsafe`
> produced by a macro expansion, or spelled across lines - and it fails at the author's keyboard
> instead of at the next CI run.
>
> `deny` rather than `forbid`, for exactly one reason, stated so nobody "tightens" it and breaks the
> build: a `#[no_mangle]` declaration is itself covered by the `unsafe_code` lint (an exported symbol
> can collide, which is a soundness hole), and every service needs `#[no_mangle] service_main` because
> `build.rs` links with `--entry=service_main`. `forbid` cannot be relaxed even for that. So the
> crates carry `deny` plus ONE `#[allow(unsafe_code)]` on the entry symbol, and
> `scripts/unsafe_check.py` asserts both halves: that the attribute is present, and that the only
> `#[allow]` sits on `#[no_mangle]`. An `#[allow]` anywhere else fails the check - the exception
> cannot become a door.
>
> No policy changes here. §18.2 already forbade this; what changed is who enforces it.

## 18.5 Grandfathered Floors

> **Amendment 2026-09-12: the SDK's `service_context.rs` (82) and `ipc.rs` (8) are recorded as
> grandfathered floors, and this list gains `loader.rs` and `main.rs`, which it had always omitted.**
> Neither is new `unsafe` - both are the state of the tree being written down for the first time.
> `scripts/unsafe_check.py` scanned only `kernel/src/` and `services/`, so the SDK's ~125 `unsafe`
> lines were audited by nothing at all while §18.4 claimed CI checks the audit against source
> (`backlog/fixed/18`). The scan now covers `sdk/`, which is what makes these floors enforceable rather
> than merely stated.
>
> **They are one design consequence, not 90 violations.** 86 of the 90 are `unsafe { raw_syscall(..) }`
> call sites: `raw_syscall` is an `unsafe fn` because it issues the trap instruction, so every caller
> opens a block - and these two files ARE the wrapper layer §18.1 describes, the one that exists so
> that driver and application services need no `unsafe` of their own. **That worked: `services/` is at
> ZERO**, mechanically enforced. The isolation stopped one layer short of itself.
>
> The fix that would actually close this is a SAFE `raw_syscall` wrapper - the kernel validates every
> user pointer, so passing integers to a validating callee is sound - which collapses ~86 of them and
> leaves the SDK at roughly the 35 lines §18.1 sanctions. That is an SDK redesign on every service's
> call path, so per §26.7 it is recorded here as the known route rather than half-done. Until then the
> floors may only fall.

> **Amendment 2026-12-04 (`soc`): `sdk/rust/src/service_context.rs` 75 -> 76.** One call site, `soc`: one
> `unsafe { raw_syscall(13, 30, ..) }` behind the safe `ServiceContext::soc` and `gs::driver::device::soc`, for
> InspectKernel query 30 - which system-on-chip this board is built on (BCM2836, BCM2711, JH7110, or none). The
> operator's rule for drivers (2026-12-04, `docs/driver-library.md`, "The contributor's door") is that each is
> granted by its contract alone, as a contributor's is; `pwm-audio` learned which Pi it was on from a word its
> spawner passed, decided by the instruction set in the supervisor's `build.rs`, and a contract is one file for
> every board. The kernel already holds the answer - each port is built for its SoC or reads it from its device
> tree - so this is a read of a fact, query 29's twin, not a responsibility: MISCIS is unchanged, the query is
> ungated, discloses no task's state and confers no authority, and every port answers it (the stubs with
> `NONE`). It names a CHIP, never an ISA, so a contributor's driver for a fixed device gets the same answer.
> Necessity: a service cannot reach a query any other way. Safety: integers only, no pointer. Pinned in
> `COMMANDMENTS.baseline.toml` (`introspect_queries`, `introspect_ungated`).

> **Amendment 2026-10-28 (`soc_nic`): `sdk/rust/src/service_context.rs` 74 -> 75.** One call site, `soc_nic`:
> one `unsafe { raw_syscall(13, 29, ..) }` behind the safe `ServiceContext::soc_nic` and
> `gs::driver::device::soc_nic`, for InspectKernel query 29 - which ethernet controller the kernel's boot probe
> found soldered to the SoC, query 14's twin for a MAC on no bus. `nic-driver` chose its backend by instruction
> set because nothing else could say which silicon it had been granted (`backlog/fixed/21`); it now asks the board.
> Necessity: a service cannot reach a query any other way. Safety: integers only, no pointer.

> **Amendment 2026-10-17 (`Exit`): `sdk/rust/src/service_context.rs` 79 -> 80.** One call site, `exit`: one
> `unsafe { raw_syscall(57, ..) }` behind the safe `ServiceContext::exit` and `gs::program::exit`, for the 14.5
> amendment of the same date. Necessity: a program cannot reach a syscall any other way. Safety: one integer and
> no pointer, and the syscall does not return.

> **Amendment 2026-10-14 (`PowerOff`): `sdk/rust/src/service_context.rs` 77 -> 79.** Two call sites behind
> the §12.3 amendment of the same date: `power_off_call`, one `unsafe { raw_syscall(56, ..) }` behind the three
> safe wrappers `power_off`, `power_off_in` and `power_off_cancel`; and `power_off_pending`, one
> `unsafe { raw_syscall(13, 28, ..) }`. The same single design consequence as the `CpuClock` amendment below.
> Necessity: a service cannot reach a syscall any other way. Safety: integers only, and the kernel checks the
> capability before acting; query 28 takes no pointer.
>
> **Amendment 2026-10-08 (the boot record): `sdk/rust/src/service_context.rs` 83 -> 84.** One more
> `unsafe { raw_syscall(13, 27, ..) }` call site, `boot_record_query`, behind the safe
> `boot_record_size` and `boot_record_read` of the 11.4 amendment of the same date - one block for both,
> the same single design consequence as the two below. Necessity: a service cannot reach a syscall any
> other way. Safety: the read's buffer is typed at the kernel's chunk size, and the kernel validates the
> range before writing into it.
>
> **Amendment 2026-10-01 (`CpuClock`): `sdk/rust/src/service_context.rs` 83 -> 84.** One more
> `unsafe { raw_syscall(55, ..) }` call site, the wrapper `cpu_clock` behind the §12.3 amendment of the
> same date - the same single design consequence as the `DevicePower` amendment below. Necessity: a
> service cannot reach a syscall any other way. Safety: one integer to a kernel that checks the
> capability before asking the firmware anything.
>
> **Amendment 2026-10-01 (`DevicePower`): `sdk/rust/src/service_context.rs` 82 -> 83.** One more
> `unsafe { raw_syscall(54, ..) }` call site, the wrapper `device_power` behind the §12.3 amendment of
> the same date. It is the same single design consequence the 2026-09-12 amendment describes - the
> SDK IS the wrapper layer, so a new syscall is one more block here and zero in any service - and the
> safe `raw_syscall` that would collapse all of them remains the recorded route. Necessity: a service
> cannot reach a syscall any other way. Safety: the kernel validates the capability before touching
> any pin, and the call passes two integers.

## 16. Update Model

> **Amendment 2027-01-02: the system itself is updated from a signed file.** The section covered services, and said that built-in ones are updated by building a new image, which then had to be
> carried to the machine. `os install` put the system on a PC's own drive (`backlog/150`), so replacing it there needs a rule: the same verification as for a package, by a key of its own, the new
> one beside the running one and never over it, and the other copy as the way back. §2.5 stands: nothing is loaded into a running address space, and the new system runs from the next start.
>
> **Why `fs` checks it.** It is the one that writes. A check by anybody else would be of bytes that could change before they were written. It gains the signature code that the supervisor and
> `godspeed-pm` have, and no authority: it holds the disks already. The kernel is not changed.

## Test 10: Restart With Core Reassignment

> **Amendment 2026-12-14: Test 10C, a required core that is not up is refused.** Tests 10A and 10B pin a restart's
> placement override. Nothing pinned a CONTRACT's required core, because none was enforced (9.2's amendment of the
> same day). 10C spawns a probe that requires core 15 on a four-core boot and asserts `PlacementInvalid`, and that
> the preference fallback line never appears, so the probe was refused rather than moved.

## Test 11: Name Resolves After Restart, via the Kernel Directory (Path C / Phase 4)

> **Amendment 2026-06-21 (naming Phase 4): the registry *service* is retired** (`docs/naming-design.md`
> §3.7, "Path C"). Name→endpoint resolution is a **minimal directory inside the kernel** (`ipc::names`
> + the gated `AcquireSendCap`); the supervisor wires services from a `name → cap` map and clients
> reacquire names via the directory. There is no registry service to kill. This test was
> *"registry survives its own restart"* (H11); it now pins the directory's restart property - a
> restartable service killed and respawned must re-establish without a kernel panic, and its name
> must resolve to the **new** instance (the directory re-records it on respawn). `block-driver` is the
> disk-free restartable target (it idles with no disk in the identity build).

## Test 12: Confined Driver Cannot DMA Outside Its Arena (H1)

> **Amendment 2026-12-04 (backlog/90 E8): the fault is LIVE in QEMU now, and the paragraph above was
> wrong about why it was not.** QEMU's `amd-iommu` is not lenient. Its `dma-remap` property is OFF by
> default, and with it off no device's DMA reaches the IOMMU at all - the page tables were installed and
> never consulted, so a DMA to an unmapped page went through and looked like leniency. With
> `-device amd-iommu,dma-remap=on` QEMU translates every DMA and refuses one outside the domain, and the
> kernel's event-log drain reports it exactly as on the T630. Found while confining `nic-driver`
> (`docs/driver-library.md`, "`nic-driver` confined, in QEMU").
>
> So Test 12 now asserts the fault itself, in two boots, both with `dma-remap=on`: the normal build (the
> selftest as before, the keyboard enumerating THROUGH the confined domain, and NO fault reported), and the
> `iommu-fault-test` build (the device confined to an empty domain, its DMA refused and reported -
> `iommu faults: xhci=N`, N > 0 - and STOPPED: the keyboard never comes up). The selftest stays: it is the
> CPU-side walk of the same table, and it is cheap.
>
> **Why this is an amendment and not a test edit.** The section said a live fault "cannot be observed under
> QEMU", and a test that says it cannot see something is one nobody asks to. With the old setup the new
> test FAILS on exactly the two live checks: a driver confined to an EMPTY domain still found its keyboard,
> because its DMA never met the IOMMU. That is the measure of what the structural form could not see. The
> guarantee is unchanged; what pins it is stronger, and an emulated IOMMU now carries part of what only the
> T630 could carry.

## Test 13: Filesystem Survives Its Own Restart (Phase D)

> **Amendment 2027-01-01: the test's format command is `drives flash drive as data`.** `drives flash` now always says which drive it
> erases, and a label is given with `as` (`backlog/276`). The test asks nothing else than it did.

## Test 15: Supervisor Survives Its Own Restart (Path C / Phase 6)

> **Amendment 2026-06-21 (Path C / Phase 6): the supervisor is restartable.** Killing it (a fault, or
> a deliberate `chaos kill-storm supervisor` / the operator control channel) must **not** panic the
> kernel. The kernel respawns it - unconditionally, forever (no bound: a bound would re-introduce the
> reboot and be a DoS, §6.2) - and the respawned supervisor **reconciles**: it adopts the still-running
> services (reacquiring each by name from the kernel directory) instead of duplicating them. The
> running services (pong/ping cross-core IPC, the shell) keep going throughout - the shell survives
> killing its own spawner. This is the executable proof that the unkillable set is `{kernel}` alone.
