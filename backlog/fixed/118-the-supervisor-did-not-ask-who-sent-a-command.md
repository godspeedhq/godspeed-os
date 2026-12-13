# 118. The supervisor did not ask who sent a command

**Status: FIXED (2026-12-13),** on `feat/registry-address`. Found by `verification/supervisor/discovery.md` (F1, F2,
F3). The operator chose (a), the kernel badge.

## What is wrong

1. **F1, a confused deputy.** `handle_command` (`services/supervisor/src/main.rs`) acts on `RESTART`, `SPAWN`,
   `INSTALL`, `UNINSTALL` and `HANDOVER` for any task holding a send capability to `supervisor`, and reads
   nothing about the sender. The rows that hold one: `shell`, `control`, `chaos`, `godspeed-pm`, `ask` and
   `ask-net` (for read-only questions: `DEATH`, `EVENTS`, `MANAGED`), and the USB hosts `xhci`, `ehci`,
   `dwc2` (for device reports, `lib/usb/src/usbdev.rs`). So `ask` or a USB host can have the supervisor
   restart any service, start a built-in, or install and remove packages. CLAUDE.md 14.4 says a caller
   without `service_control` is refused; that holds for the kernel's `Kill`, not for this path.
2. **F2.** In `spawn_by_image`, peers a caller sends with `SPAWN` or `RESTART` replace the row's
   (`use_peers`) rather than being checked against anything. The kernel requires the caller to hold each with
   GRANT, so a caller passes on only what it could transfer anyway; the hole is F1, which lets the wrong
   caller do it.
3. **F3.** "Restarted at most five times a boot" (CLAUDE.md 6.2, 14.1) is five per supervisor lifetime: the
   count lives in `Installed` in the supervisor's memory and starts at zero after the supervisor is respawned.

## What was found looking for a fix (2026-12-13)

- **Every message arrives on one endpoint, in one receive loop.** A second, command-only endpoint is not
  something a task can wait on beside its first.
- **A delegated resource capability would carry the proof** (CLAUDE.md 7.10): an invocation reaches the
  owner badged by the kernel (`last_recv_badge`), which a plain send cannot forge, and the spawn request can
  install a capability into a child (`set_installs`). But the supervisor holds `RESOURCE_MINT` GRANT-only
  (`kernel/src/task/mod.rs`, "Minted GRANT-only"), so it cannot mint one itself. And a resource is owned by
  an endpoint, so every command capability goes stale when the supervisor is respawned (6.2). The long-lived
  holders, `shell` and `control`, would need a way to get a fresh one that `ask` could not use too.
- **The reply capability does not identify the sender.** A `call`'s reply capability names the caller's own
  endpoint, but a service the shell has called holds a one-shot reply capability to the shell, and could move
  it into a command of its own. The command would run.

## The decision needed

Which of these closes F1:

- **(a) The kernel badges a plain send with one fact about the sender:** whether it holds `SERVICE_CONTROL`
  with WRITE. The supervisor refuses a state-changing command without it, and `godspeed-pm` is given
  `SERVICE_CONTROL`. One field on a path the kernel already has (`LastRecvBadge`), but it is IPC, so MISCIS-Lean,
  `source_order_check.py` and the 22 suites are run again.
- **(b) The supervisor mints its own command capability:** its `RESOURCE_MINT` becomes GRANT|WRITE (a kernel
  change to what the supervisor holds), a WRITE-only copy is installed into `shell`, `control`, `chaos` and
  `godspeed-pm` at spawn, and they invoke it instead of sending. After a supervisor respawn, the long-lived
  holders ask for a fresh one by `call`, and the supervisor replies on the reply capability only when it names
  a holder's endpoint, so the fresh capability can only land with a holder.
- **(c) Take the send capability away from `ask` and the USB hosts:** their questions and reports go through a
  small service that forwards only the read-only commands and the device reports. No kernel change, but one
  more service, and that service holds the send capability instead.

## F2 and F3, no decision needed

- **F2** closes with F1: only an operator tool can then send peers, and the kernel already holds it to what it
  can grant. `supervisor` named as a caller's peer is refused, as it is for a package.
- **F3**: the sentence is made true (CLAUDE.md 6.2 and 14.1 say "per supervisor lifetime"), and the respawn
  line already counts supervisor respawns, so a package that keeps killing the supervisor is visible. Keeping
  the count across a respawn needs storage the supervisor does not depend on, and is not worth it before v1.

## Done (2026-12-13)

- **F1, option (a).** The kernel stamps every message a task sends with whether it holds SERVICE_CONTROL with WRITE
  (`Message::sender_controls`, `kernel/src/ipc/message.rs`), in the one user send funnel beside `sender_ep`
  (`kernel/src/syscall/dispatch.rs`), with the check `Kill` makes. A message the kernel makes carries `false`.
  `deliver` records it with the badge (`set_last_recv_badge`, `pack_last_recv`, bit 40 of `LastRecvBadge`); the
  SDK reads both at once (`ServiceContext::last_recv`), and `last_recv_badge` is unchanged for `fs`. No syscall,
  right or kernel responsibility is added.
- The supervisor reads it straight after each receive and refuses `RESTART`, `SPAWN`, `INSTALL`, `UNINSTALL` and
  `HANDOVER` from a sender without it, answering `FAILED` with the reason and logging it. Questions and USB
  reports stay open. `godspeed-pm` is given SERVICE_CONTROL (its row, `COMMANDMENTS.baseline.toml`).
- **F2.** A caller naming `supervisor` as a peer of a service it asks to start is refused.
- **F3.** CLAUDE.md 6.2 and 14.1 say "five times in one supervisor's lifetime".
- CLAUDE.md 14.4 states the rule; the amendment is in `docs/constitution-history.md`.
- **Pinned** by A18 (`adv-a18`, a probe with no SERVICE_CONTROL: its restart is refused, its question answered),
  and in MISCIS-Lean by `controls_flag_honest` and `queued_flag_honest` (`MISCIS/Sender.lean`,
  `MISCIS/Proofs/Sender.lean`): a set flag always comes from a task that held SERVICE_CONTROL with WRITE at some
  moment of the run, whatever the queues, receives and capability steps do. The check now audits 264 theorems.
- **Cost:** one scan of the sender's 64-slot table per send, with no lock (`holds_resource`), on the IPC path
  (CLAUDE.md 21: the benchmark is below).
- **Limit, recorded:** the flag says the sender held the capability when it sent, not that it still does when the
  command runs. A holder that sends and then drops it has its command carried out, which it could have done itself.

## Narrowed (2026-12-13, later)

The automated security review of the commit flagged `godspeed-pm`'s SERVICE_CONTROL as over-broad: it asked only
for package commands, and the privilege also let it `Kill` any task. The operator agreed it read as ambient
authority and chose a privilege of its own over moving the supervisor calls into the shell.

- **PACKAGE_CONTROL** (resource 20, `privbits::PACKAGE_CONTROL` bit 15): minted at spawn, delegatable, and checked
  by NO syscall. The send funnel stamps it beside the first fact (`Message::sender_packages`, bit 41 of
  `LastRecvBadge`; `pack_last_recv` moved to `ipc/message.rs`, where `cargo test -p kernel --lib` now pins both bits).
- The supervisor does `INSTALL`, `UNINSTALL` and `HANDOVER` for a holder of either privilege, and `RESTART` and
  `SPAWN` for a SERVICE_CONTROL holder only. `godspeed-pm` holds PACKAGE_CONTROL alone.
- **Pinned** by A18's second probe, `adv-a18p` (PACKAGE_CONTROL, no SERVICE_CONTROL): its restart is refused, its
  package command passes the gate. MISCIS-Lean's Sender model takes the stamped resource as a parameter, so
  `controls_flag_honest` holds for both; `packages_flag_honest` names the second (265 theorems).
- **Cost:** a second scan of the sender's table per send. CLAUDE.md 14.4 and `docs/constitution-history.md` record
  the amendment.
- **Benchmark** (B1-B10, `5b3b8eb5` before against `3e114ccb` after, three interleaved runs each, KVM in WSL, one
  QEMU at a time; the scripts are the 118 round's). Median change: B1 p50 +9.5%, B2 p50 +41% (its runs spread
  2.0M-4.4M cycles), B3 +0.4%, B4 +7.7%, B5 +28.5%, B6 +37.2%, B7 +35.4%, B8 +8.9%, B9 +5.3%, B10 +18.5%. Most of
  those ranges overlap between before and after, so they are noise at this sample size. **B6 does not overlap:**
  restart cost was 12.1M-13.9M cycles before and 17.5M-24.5M after, in all three pairs. It rose in the 118 round
  too (11.2M-13.3M to 13.1M-15.9M), and that round's after agrees with this round's before, so the two rises add up.
  **Not explained.** Neither change adds more to a restart than a few table checks and one more privilege row,
  hundreds of cycles against millions. Recorded rather than explained away; finding the cause is open.

## Benchmark (2026-12-13)

`osdev test perf` (B1-B10), KVM in WSL, one QEMU at a time, three runs each of the commit before (ac4b57f8) and of
this change, interleaved. Cycles; the median of three, and the change in it:

| | before | after | median |
|---|---|---|---|
| B1 same-core round trip p50 | 839,588 / 1,082,722 / 1,111,154 | 988,582 / 1,139,500 / 1,224,032 | +5.2% |
| B2 cross-core round trip p50 | 1,774,090 / 5,086,878 / 2,427,088 | 1,344,006 / 2,636,242 / 2,695,902 | +8.6% |
| B4 cap validation | 240,234 / 237,293 / 310,240 | 225,192 / 275,533 / 253,650 | +5.6% |
| B9 4 KiB send | 2,569,620 / 2,260,681 / 2,495,964 | 2,626,811 / 2,405,442 / 2,539,674 | +1.8% |
| B6 kill + spawn | 11,305,346 / 13,251,184 / 11,238,342 | 13,084,210 / 14,642,892 / 15,917,371 | +29.5% |

- **The IPC path moves inside its own noise.** B1, B2, B4 and B9 change by 2-9% at the median, while the three
  runs of the SAME build differ by up to 30% (B1) and 3x (B2). The stamp is at most 64 slot compares per send
  against a round trip near a million cycles, which is below what this rig can see.
- **B7 and B8 each had one wild run** (858,139 and 617,678) and a third that matches before (391,708 against 380,853;
  268,262 against 262,788). B8 is an `AllocMem` loop with no IPC in it.
- **B6 is NOT explained.** All three runs after are above all three before. The stamp is not on that path: `kill`
  and a spawn make no user send, and the death notice the kernel makes carries `false` without a scan. Recorded as
  seen, not explained away; a hardware run of BP6 (`iso-bp5`) is what would say whether it is real.
