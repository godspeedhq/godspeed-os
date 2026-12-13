# 122. Who can send to a service is not proved, and wired peers arrive grantable

**Status: FIXED (2026-12-13).** Asked for by the operator the same day, after backlog/fixed/121 proved who can hold
each privilege and left send peers out.

## What is wrong

backlog/fixed/121 answers "who can ever hold POWER_OFF?" from the pinned grants. The same question for an
endpoint, "who can ever send to `block-driver`?", has no answer anywhere: Commandment VII pins each row's
`peer:` names, MISCIS-Lean proves every capability has an origin (CAP-L1), and nothing joins the two.

It is a larger question than a privilege's, because an endpoint capability can move. A privilege reaches a child
with READ or WRITE and never GRANT, so it stays where the pin put it. An endpoint capability with GRANT can be
handed on by `SendWithCap`, and several always exist:

- every task holds SEND|GRANT to its own endpoint (`ChildEntry`), which is how a reply capability is made;
- the supervisor receives SEND|GRANT to every child it spawns (`syscall/dispatch.rs`, the `SpawnImage` return);
- an ACQUIRE_ANY holder may ask the directory for SEND|GRANT (`acquire`, SEC-6): the rows `shell`, `chaos`,
  `cap-grant` and `probe-table`;
- a row spawned with `SPAWN_FLAG_PEERS_GRANT` gets every peer capability with GRANT: only `probe-5a-send`
  (`services/probe/src/table.rs`, `peers_grant_of`).

**Found while scoping this: a wired peer arrives with GRANT.** `spawn_wired` (`services/supervisor/src/main.rs`)
provides a child's peers from the supervisor's name-to-cap map instead of the directory. Those map entries are the
SEND|GRANT capabilities `SpawnImage` returned, and the install path copies a capability with its rights unchanged
(`syscall/dispatch.rs`, the `SpawnWithCaps` installs: "a copy the caller already held"). So `fs` holds SEND|GRANT
to `block-driver`, `net-stack` to `nic-driver`, `shell`, `counter`, `wifi-driver`, `audio-driver` and
`pwm-audio` to `fs`, `wifi-driver` to `power`, and an installed USB device driver to its host. The same peer
name-wired by the kernel arrives as SEND only. Each of these services can therefore pass its peer on to any task
it can send to, which CLAUDE.md 8.5's third check ("do not pass GRANT onward unless the receiver is meant to
re-delegate") says it should not be able to. Whether any of them does has not been checked; the point is
that nothing prevents it.

## What is ruled out

- **A proof that nobody else can ever send to X.** False by design: X hands out caps to its own endpoint (every
  reply capability is one), and a GRANT holder can hand on what it holds. The provable statement is about
  provenance: a holder is justified by its row, or a task that held the capability with GRANT gave it one.
- **Proving the theorem for the system as it is, and calling that done.** It would have to list "installed by the
  supervisor" as a source of GRANT for ten wired rows, which proves the gap rather than closes it.

## The next step

1. **Close the gap**, so a wired peer arrives as the name-wired one does: the kernel narrows an installed endpoint
   capability to SEND (keeping GRANT only under `SPAWN_FLAG_PEERS_GRANT`, as for name-wired peers). A kernel
   change in `spawn_service_with_image`; the model's `ChildEntry` install case narrows with it; `adv`, `identity`,
   `godspeed` and `shell` suites, then the cards. Alternatively the supervisor wires these peers by name and
   keeps the map only for its own use; the kernel rule is smaller and holds for any future spawner.
2. **The join**, as CAP-L11 did: `grant_table_check.py` also generates each row's pinned peers and its
   PEERS_GRANT flag into `GrantTable.lean`, and checks the supervisor names a spawn's peers only from its row
   (`Row::peers`, `probes::peers_of`, an installed package's approved peers, never `supervisor`).
3. **The proofs**, over a ghost `obtained` (which task received which endpoint at which generation by a transfer):
   - `endpoint_holder`: a live task holding a current capability to x's endpoint is x, the supervisor, an
     ACQUIRE_ANY row, a row pinning `peer:x`, or was given it;
   - `endpoint_grant_holder`: the same with GRANT is x, the supervisor, an ACQUIRE_ANY row, a PEERS_GRANT row
     pinning `peer:x`, or was given it;
   - `obtained_by_granter` (planned as given_by_granter): a task is given a capability only by a task that held it with GRANT;
   - a completeness lemma: every kernel step is a ghost step (a spawn when its request is its row's), so the
     theorems cover every run the kernel has, not a chosen subset.
4. Tests: a reachable run where `fs` holds SEND to `block-driver` and cannot give it on; a forged state where it
   holds GRANT breaks the invariant.

## Done

On `feat/registry-address`:

- **The gap, closed in the kernel** (the operator chose "kernel narrows", and kept it after the alternatives below
  were laid out): `narrow_installed` (`kernel/src/capability/delegated.rs`) takes GRANT off a capability
  `SpawnImage` installs unless the spawn is `SPAWN_FLAG_PEERS_GRANT`, as `kernel/src/task/mod.rs` already did for a
  name-wired peer. Host test `an_installed_cap_arrives_without_grant_unless_peers_grant`. QEMU, x86: `adv` 18/0,
  `identity` 24/0, `resource-server` 5/0, `examples` 12/0, `file-cap` 16/0, `godspeed` 170/0, `shell` 277/0 (2
  skipped); the full `osdev build` passes. **The hardware cards are owed** for this kernel change.
- **The model:** `ChildEntry`'s install case is `InstallCopy` (narrowed as it arrives), and the capability,
  provenance, ONCE and grants proofs carry it.
- **The join:** `scripts/grant_table_check.py` generates each row's peers, PEERS_GRANT flag and whether its peers
  are chosen per spawn into `GrantTable.lean`, and checks every place the supervisor names peers (12 mutants).
- **The proofs** (`MISCIS/Peers.lean`, `MISCIS/Proofs/Peers.lean`, `Tests/Peers.lean`), CAP-L12: `peerInv_reach`,
  `obtained_by_granter`, `endpoint_holder`, `endpoint_grant_holder`, `pinned_peer_no_grant`,
  `supervisor_senders`, `block_driver_senders`; tests `reach_ask`, `observe_cannot_name_supervisor`,
  `command_cannot_name_supervisor`, `forged_unreachable`. 291 audited theorems, no axiom beyond the accepted
  three. **Shown to bite:** widening `observe`'s peers to `supervisor` turns `supervisor_senders` red.
- CLAUDE.md 14.1 states the rule ("What a child is wired with, it cannot pass on"), with its amendment in
  `docs/constitution-history.md`; the register's CAP-L12, the README and `docs/limitations.md` item 30 say what it
  proves and what it does not.

**Not covered:** exclusion. The theorem is provenance: a GRANT holder may hand an endpoint to anyone it can reach,
and every task holds its own endpoint with GRANT. The kernel's half of the spawn step (it installs only the
endpoints the request's peers resolve to) is assumed, not modelled.

## Other ways the gap could have been closed

The operator asked whether the kernel change was the only way, and kept it after this. What the code allows:

1. **The supervisor narrows before it installs.** Not possible as the kernel stands: `SpawnImage` looks each
   install up with `current_task_lookup_cap(slot, Rights::GRANT)` (`syscall/dispatch.rs`), so a SEND-only copy
   the supervisor derived is refused. Allowing it is itself a kernel change (relaxing that check), and a smaller
   one would still copy rights as held, so the supervisor would have to remember to derive every time.
2. **The supervisor stops installing and lets the kernel name-wire.** Possible today with no kernel change:
   `spawn_wired` calls `spawn_mapped` instead, and the kernel's existing name-wiring already narrows to SEND.
   Its cost is the direction of `docs/naming-design.md`: Phases 0b to 3c moved wiring onto the supervisor's map so
   that boot and restart do not depend on the kernel resolving names, and this reverses them for the ten wired
   rows. It also leaves the hole open for any future spawner that installs a capability it holds.
3. **Every wired service promises never to re-grant.** Not a fix: nothing enforces it (26.4, 26.9).

Choosing 2 would have meant reverting `narrow_installed` and the model's `InstallCopy`, which would have put the install case
back to "kept as held". The proofs would then have needed `spawn_wired` to install nothing, which the gate would have checked.

