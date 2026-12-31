# docs/

Narrative documentation: design notes, plans and as-built records. They explain decisions; they do
not make law. The root `CLAUDE.md` is the law and wins on any conflict (CLAUDE.md 1); read its
section first (capabilities 7, IPC 8, scheduling 9, bootstrap 11, lifecycle 14), then the note here.
`audits/` holds evidence, not documentation. Open problems are files in
[`backlog/`](../backlog/README.md), not here.

## Rules for this directory

- **This file is the index.** `scripts/docs_index_check.py` fails the build if a file in `docs/` is
  named nowhere in it. Add a row when you add a document, or delete the document.
- **A document's own Status line is the authority on what is built.** A row below is a map; when it
  disagrees with its document, the row is wrong.
- Paths, code names, numbers and `gsh>`/`osdev test` invocations in a document are checked on every
  build (`doc_refs.py`, `doc_symbols_check.py`, `facts_check.py`, `line_ref_check.py`,
  `doc_command_check.py`). Cite functions and types, not line numbers. A `gsh>` mockup of a command
  that does not run yet needs `<!-- doc-command-ok -->` on the line before its fence.

## Files

| File | Contents |
|------|----------|
| **Law, evidence and process** | |
| `constitution-history.md` | Every amendment `CLAUDE.md` carried, under the section it amended. A record, not law |
| `ENGINEERING_ASSURANCE.md` | How the project's claims can be examined: invariants, evidence, limitations |
| `conformance.md` | `osdev conform` (`scripts/conform.py`) and its output contract |
| `x-residue.md` | What the Commandment X checker does not prove |
| `anti-patterns.md` | Constitutional violations, each with the correct pattern (CLAUDE.md 21) |
| `stranger-test.md` | The protocol for CLAUDE.md 22.7 |
| `compatibility.md` | What v1 promises not to break (gated by `scripts/surface_check.py`) |
| `licensing.md` | The split licensing model: GPL-2.0-only core, `MIT OR Apache-2.0` interfaces, Apache-2.0 elsewhere; the FAQ; why `nonfree/` firmware is committed |
| `system-interface-exception.md` | The syscall/IPC exception for the kernel and supervisor: a DRAFT under legal review, not in force |
| `miscis-certification.md` | Making MISCIS independently assessable: the boundary, pathways compared, existing evidence, gaps, roadmap and costs (`backlog/104`) |
| `verification-road-map.md` | Post-v1 verification work (non-normative) |
| `cluster-design.md` | Multi-node cluster mode, far future (CLAUDE.md Appendix C.4) |
| `prime.md` | GodspeedOS Prime, a minimal self-installing core. Design, not built |
| **Kernel mechanisms and service ownership** | |
| `naming-design.md` | Naming out of the kernel (Path C): `ipc::names`, `AcquireSendCap` |
| `service-ownership.md` | Who owns a service: images, authority, discovery, trust (CLAUDE.md 14.1) |
| `probe-params-design.md` | How the test-probe rows left the kernel's service catalogue |
| `service-control-cap.md` | Gating kill and restart behind `service_control` |
| `introspection-capability.md` | Gating `InspectKernel` and `TaskStat` behind `INTROSPECT` |
| `attachment-design.md` | 64 KiB beside a call's message, still copied: why, the rules, what it was chosen over |
| `reply-design.md` | How a `Call` gets its reply: the defects, the options, the decision |
| `ipc-efficiency.md` | IPC cost analysis; one idea built (batched block ops) |
| `iommu.md` | IOMMU DMA confinement on AMD-Vi (CLAUDE.md 6.4) |
| `power.md` | Idle and power efficiency, and the `power` service's clock leases |
| `shutdown.md` | `shutdown` and timed `reboot`: the kernel's one deadline, per-board behaviour |
| `ps2-keyboard.md` | A laptop's built-in keyboard, driven by a package |
| `network-card-package.md` | A package that drives the network card, behind `nic-driver`: how it is wired, what the operator is asked, what it costs |
| `embedded-controller.md` | A laptop's lid, battery, fan and temperatures: the chip that knows them, and why it is only read |
| `processor-temperature.md` | How hot an AMD processor says it is: one register, and why the kernel reads it for the driver |
| `memory-sticks.md` | What a memory stick says of itself on an AMD chipset, and why a driver can only read it |
| `random-numbers.md` | Random numbers for keys: what is gathered, what is counted, and what a machine without a generator does |
| **Ports and hardware** | |
| `porting.md` | Adding an ISA: what you write under `arch/<isa>/` and the checkers |
| `multi-arch.md` | Evidence that one neutral kernel builds and boots on several ISAs |
| `aarch64.md` | The Raspberry Pi 4 (AArch64) port |
| `arm32-status.md` | The Raspberry Pi 2 (ARMv7) port: build, boot, gotchas |
| `arm32-usb-userspace.md` | Moving the DWC2 USB stack out of the arm32 kernel into `services/dwc2` |
| `connecting.md` | Every machine here: its cable, how to see and type on it, and the commands that start it on a new build |
| `pi2-deploy.md` | Preparing the Pi 2's boot card and storage stick |
| `pi4-netboot.md` | Booting a Pi 4 over the network: the one change to its boot loader, and the command |
| `hw-bare-metal-freeze-j5005.md` | The Wyse 5070 (J5005) boot freeze. Resolved |
| `hardware-design.md` | The `hardware` utility (`utilities/58_hardware.md`) |
| **Drivers** | |
| `driver-porting.md` | Porting a driver: reading a C driver and writing ours, shown on every driver in the tree |
| `driver-library.md` | `gs::driver`: the device-neutral mechanisms a driver is built from |
| `ahci.md` | The AHCI (SATA) backend of `block-driver` |
| `usb-hub.md` | Enumeration through USB hubs in `xhci` |
| `xhci-topology.md` | The topology model `xhci` needs |
| `xhci-split.md` | Splitting keyboard input from storage work in `xhci` |
| `xhci-completion-correlation.md` | Completion correlation in `xhci`: root cause and fix |
| `usb-device-drivers.md` | Starting and stopping USB device drivers as devices come and go |
| `usb-device-capability-design.md` | A USB driver holds its own device and no other: built for every USB host |
| `audio.md` | Intel HD Audio (`audio-driver`) and the Pis' PWM jack (`pwm-audio`) |
| **Storage** | |
| `persistence.md` | Block driver and GSFS: format, journal, file-as-capability (CLAUDE.md 7.10, 15) |
| `filesystem-layout.md` | Where state lives on disk (`/system/...`, `/users/default/`) |
| `drives.md` | The `drives` multi-drive model (`utilities/15_drives.md` onward) |
| `gsfs-carnage.md` | GSFS under maximum carnage, and the `osdev test fs-all` suites |
| `gsfs-hardware-pass.md` | The GSFS hardware pass on the five boards, including power cuts |
| `gsfs-next.md` | Scope of the `feat/gsfs` work |
| **Networking** | |
| `networking.md` | `net-stack` and `nic-driver`; a socket is a capability |
| `tcp-design.md` | TCP over sockets-as-capabilities (`utilities/48_tcp.md`) |
| `net-tags-design.md` | Correlation tags between `net-stack` and `nic-driver` |
| `wifi.md` | WiFi on the Pi 4 (CYW43455) (`utilities/56_wifi.md`) |
| `wifi-aic8800.md` | WiFi on the VisionFive 2 Lite (AIC8800D80) |
| `wifi-usb.md` | WiFi on a USB dongle (RTL8188CUS) as `wifi-usb` |
| **Shell, console and userspace** | |
| `console-service.md` | The `console` service, and the kernel's `bootcon` floor (CLAUDE.md 11.4) |
| `scripting.md` | `gsh`, the shell language |
| `pipes.md` | Capability-mediated pipes (CLAUDE.md Appendix D.3) |
| `records.md` | Structured records: typed pipes over the shell |
| `job-control-design.md` | `jobs`, `background`, `foreground` |
| `ask-design.md` | `ask` (`utilities/60_ask.md`) |
| `observability.md` | Metrics, logs and traces without a kernel endpoint |
| `logging.md` | What the `events` service is for |
| `stdlib-brief.md` | The operator's requirement for the standard library, annotated |
| `stdlib-design.md` | The standard library (`gs`, `stdlib/rust`): design and as-built record |
| `developer-services-design.md` | Services from outside the tree: the platform file, packages, `.gsp` files |
| `driver-discovery.md` | PROPOSED: from a device with no driver to the packages for it, with or without a network |
| `self-hosted-registry.md` | A package registry of your own: what the server must do, mirroring one, what is not built |
| `registry-address.md` | The official registry moved to its own domain: what to change on a machine, the tool or a CI job set up before |
