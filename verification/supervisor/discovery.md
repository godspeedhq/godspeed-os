# The supervisor's policy: discovery report

**Status:** discovery only (2026-12-13). Nothing is modelled or proved yet. This report says what there is to prove,
where in the code each decision is made, and what would have to change first.

## 1. Why the supervisor, and why separately

MISCIS-Lean proves what the kernel lets any task do. The kernel already bounds the supervisor: it alone holds
`IMAGE_SPAWN`, and `SpawnImage` refuses any privilege the caller does not hold itself (CLAUDE.md 13.6, 14.1). So
"nothing the supervisor starts has more authority than the supervisor" is a kernel fact, and it is proved there.

What the kernel cannot say is what the supervisor CHOOSES to do inside that bound, and every service's authority
passes through those choices. A supervisor that gave a package the `supervisor` peer, or started a second copy of
a running service, would break no kernel theorem. The MISCIS discovery report says so in its section 5: "that the
supervisor's reconciliation is correct (userspace)" is outside what the kernel model may claim.

This layer is that missing part: the supervisor's policy, stated as properties of pure functions and checked
against the real code. It is not part of MISCIS, which stays the six kernel responsibilities, and its obligations
are numbered `SV-*` so they cannot be confused with MISCIS's `SUP-L1`.

**In scope:** what is granted, under which name, from which bytes, how often, and to whom the supervisor listens.
**Out of scope, trusted and stated as such:** the signature and hash mathematics (`godspeed-package`), the
filesystem's answers, TOML parsing, the kernel itself (proved separately), and liveness (that a restart succeeds).

## 2. Where the decisions are

The supervisor is two files, `services/supervisor/src/main.rs` and `services/supervisor/src/installed.rs`, plus the
package checks it compiles in by `#[path]` from `services/godspeed-pm/src/check.rs`.

| Decision | Where | Pure today? |
|---|---|---|
| A built-in's row: privileges, peers, memory, core, device | `IMAGES`, `BUILTIN` read through `from_contract`, `SYSTEM_ONLY`, `UNCONFINED`, `BOARD_PLACED` | **Mostly.** `from_contract` takes only the contract text and the tables |
| A built-in's spawn request | `spawn_by_image` | **No.** It builds the request and calls the kernel in one function, and asks `hw-enumerator` for the device's address on the way |
| An installed package's grant | `Installed::run_as` | **No.** About 200 lines that read the grant file, check it against the contract, stand a built-in driver down, and spawn |
| Which services are watched | `is_watched`, from `MANAGED` | **Yes** |
| Restart of a built-in after a death | `handle_message`, `respawn_managed`, `respawn_retry` | **No.** Liveness is read from the kernel's task table inside the decision |
| Restart of an installed package | `Installed::on_death` | **Partly.** The count and the exit rule are plain fields; the liveness check and the respawn are calls |
| Reconcile after a dropped notice | `reconcile` | **No**, but small: the decision is one condition over four facts |
| Reconcile after the supervisor's own respawn | `converge`, and `Installed::start` adopting a running package | **No** |
| Live handover | `Installed::hand_over` | **No** |
| Who may give the supervisor a command | `handle_command` | **There is no such decision** (finding F1) |

## 3. The obligations

Each is a property the code is meant to have, with the section of CLAUDE.md that states it.

**SV-1 A package gets no privilege** (14.1 item 1). Every spawn request built for an installed package carries a
privilege word of zero. Today: `req.privileges = 0` in `run_as`, after every branch.

**SV-2 A package's peers are within what was signed and approved** (14.1 item 1). Each peer is either named by both
the grant file and the signed contract, or is the shell running a utility, or is the USB host serving the package's
own device. Never `supervisor`. Today: the loop over the grant lines in `run_as`.

**SV-3 A package's name never equals a built-in's** (14.1 item 2). A package runs as `publisher/name`; no row in
`IMAGES` or `BUILTIN` contains a `/`. Today this holds by the shape of the names, and nothing checks it.

**SV-4 The bytes spawned are the bytes checked** (14.1). The image handed to `SpawnImage` is the buffer the package
check wrote while it hashed. In the model, "verified" is a precondition of spawning, and the hash function is
trusted. Today: `check::package` fills `Region`, and `run_as` spawns `region.bytes()[..checked.size]`.

**SV-5 A built-in gets exactly its row** (13.6). A built-in's privilege word is its row's, and a system-only
privilege appears only for a name `SYSTEM_ONLY` records; an unconfined device only for a name `UNCONFINED` records.
Today: `from_contract`, which already refuses both.

**SV-6 One device, one driver** (14.1 item 6). No two packages hold the same device, and a built-in driver is never
running while a package holds its device. Today: the `device` and `usb_named` checks in `run_as`, and `holds` in
the death path and in `reconcile`.

**SV-7 Restarts are bounded** (6.2, 14.1 item 3, 14.5). A package is restarted at most `RESTARTS_MAX` times a boot
and never after it exits; a built-in restart is retried a bounded number of times and then reported. Today:
`on_death`, `respawn_retry`. See F3 for what "a boot" really covers.

**SV-8 Reconcile never duplicates** (6.2, Test 15). After the supervisor's own respawn it starts only what is not
running, and adopts what is. A name is never started while a live task holds it. Today: `managed_alive`,
`name_alive`, the alive check in `Installed::start`; the kernel's singleton refusal is the backstop.

**SV-9 Handover never leaves more than two** (2.5). The kernel already enforces this; the supervisor's part is
that a failed offer is reported, not hidden. Today: `hand_over`.

**SV-10 The roster is one list** (`services/supervisor/CLAUDE.md`). Every service the
supervisor restarts is one `is_watched` names, and every spawn sets `SPAWN_FLAG_WATCHED` through it. This is
already a gate (`V-managed-watched` in `scripts/commandments.py`), so it needs no proof, only a row in the table.

**SV-11 A command reaches only the authority its sender holds** (3.1, 14.4). Not true today: finding F1.

## 4. Findings

These were found by reading the code for this report. None is fixed here: each needs a decision.

**F1 The supervisor does not ask who sent a command.** `handle_command` acts on `RESTART`, `SPAWN`, `INSTALL`,
`UNINSTALL` and `HANDOVER` for any task holding a send capability to `supervisor`, and reads no badge or privilege
of the sender. Those holders are `shell`, `chaos`, `control`, `ask`, `xhci`, `ehci` and `dwc2` (their contracts'
`ipc_send`). So `ask`, whose contract calls it "READ ONLY, AND THAT IS THE POINT", and each USB
host, which sends only device reports, can have any service restarted (killed by the supervisor's own
`SERVICE_CONTROL`), a package installed or removed, or a built-in started. CLAUDE.md 14.4 says `service_control` is
required and a caller without it is refused; that holds for the kernel's `Kill`, not for this path. The supervisor
is a confused deputy here. A fix has two plausible shapes: the kernel badges a send with a fact about the sender
that the supervisor can check, or the command endpoint is separate from the one device reports arrive on and only
operator tools are given a capability to it.

**F2 A caller's peers replace a row's.** In `spawn_by_image`, peers sent with `SPAWN` or `RESTART` are used instead
of the row's (`use_peers`), not narrowed to them. With F1, any of the holders above can start a built-in with send
capabilities the row never names, up to whatever the kernel grants the supervisor. The comment explains why peers
are supplied (a pipe's producer is given its downstream), but not why they are not checked against the row.

**F3 "Five restarts a boot" is five per supervisor.** An installed package's count lives in the supervisor's memory
(`Installed`), which a supervisor respawn rebuilds from the list on disk with every count at zero. A package that
crashes the machine's supervisor, or merely dies across supervisor restarts, is restarted five more times after
each. Either the code keeps the count somewhere that survives, or CLAUDE.md 14.1 says "per supervisor lifetime".

## 5. How the model would be tied to the code

MISCIS-Lean ties its model to the kernel with `scripts/source_order_check.py`, `scripts/facts_check.py` and the
refinement table. The supervisor is ordinary Rust on `gs`, so the tie can be stronger and simpler:

1. **Pull each decision into a pure function** over plain inputs (the contract, the grant lines, the tables, a
   liveness set) that returns the spawn request or the refusal. `run_as` splits into "decide" and "do"; the same
   for the restart and reconcile paths. This is the refactor, and most of its value comes before any Lean.
2. **Host-test those functions** as `godspeed-pm`'s `config.rs` already is (`scripts/host_test_check.py`).
3. **State the same functions in Lean** and prove `SV-1` to `SV-9` over them.
4. **Run one table of cases through both**, the Lean evaluator and the Rust host test, so a divergence between the
   model and the code fails a check.

## 6. Proposed order

1. Decide F1 and F2. They are the only obligations that fail today, and the fix changes what is modelled.
2. Decide F3 (change the code or the sentence).
3. The refactor of step 5.1 for the grant decisions (`SV-1`, `SV-2`, `SV-5`, `SV-6`), with host tests.
4. Lean for those four, which are pure set and table reasoning and the cheapest proofs here.
5. The restart and reconcile obligations (`SV-7`, `SV-8`), which need a small model of liveness over time.
