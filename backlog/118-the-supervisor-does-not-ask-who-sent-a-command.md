# 118. The supervisor does not ask who sent a command

**Status: OPEN (2026-12-13).** Found by `verification/supervisor/discovery.md` (F1, F2, F3). F3 and F2 have a
fix with no kernel change; F1 waits on one decision, below.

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
