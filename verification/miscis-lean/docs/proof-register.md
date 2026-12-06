# Proof register

One row per proof obligation of the discovery report (section 11), where each is stated in full with why it
matters, what it assumes and what could break it. Two statuses, kept apart:

- **Proof:** Not modelled / Modelled / Proof pending / **Machine-checked** (about the model) / Counterexample.
- **Correspondence** (does the model match the Rust): Pending / **Source-reviewed** (each definition names the code
  it models and was read against it) / Established (no row can be today; no tool checks it).

Source revision: GodspeedOS `d30c6dc71c0e17f1bb402e8183de9e25c834bdfe`. Assumptions: `assumptions.md` (A1-A13).
Registry: `verification/invariants/registry.md` rows CAP-001, CAP-002 cite these.

## Capabilities (C)

| ID | Constitution / Commandment | Statement | Lean | Proof | Correspondence | Limits |
|---|---|---|---|---|---|---|
| CAP-L1 | 3.1, 3.3, 7.3 / VII | every capability has a recorded origin | `only_supervisor_holds_image_spawn` (IMAGE_SPAWN only) | Machine-checked **for IMAGE_SPAWN**; general form pending | Source-reviewed | the general theorem (every authority traces to a mint rule or a GRANT holder) is not yet stated |
| CAP-L2 | 7.3 | rights never widen on copy, transfer, mint | `derive_sub`, `narrowRecv_sub`, `resourceMint_sub` | Machine-checked | Source-reviewed | about the rights each step computes; spawn installs copy unchanged (by definition in the model) |
| CAP-L3 | 7.5 | a stale capability authorises nothing | `stale_never_valid`, `ended_never_valid` | Machine-checked | Source-reviewed | A1, A9, A10 |
| CAP-L4 | 7.5, D25 | id reuse restores nothing | `stale_never_valid` (with `EpBelow`, `gen_mono_star`) | Machine-checked | Source-reviewed | as CAP-L3 |
| CAP-L5 | 7.5 (the by-holdings gate) | ids 1-19 fixed forever | `stable_fixed` | Machine-checked | Source-reviewed | also means a privilege cannot be revoked (discovery 12, item 9) |
| CAP-L6 | 7.4 | SEND names an endpoint | - | Not modelled | Pending | needs IPC |
| CAP-L7 | 14.1 | spawn does not escalate privileges | `PrivsOK` in `Step.spawn`; consequence in `only_supervisor_holds_image_spawn` | Modelled; general theorem pending | Source-reviewed | send peers named at spawn are not checked against the spawner (discovery 12) |
| CAP-L8 | 8.2 | a ONCE capability carries one message | `Step.spendOnce`, `derive` refuses ONCE | Modelled; theorem pending | Source-reviewed | the QueueFull-then-death case awaits a ruling (discovery 12, item 20) |
| CAP-L9 | 7.6, 8.5 | a moved capability is in one place | `Step.transfer` removes then installs | Modelled; theorem pending | Source-reviewed | A2 |

## Supervisor and lifecycle

| ID | Statement | Lean | Proof | Correspondence |
|---|---|---|---|---|
| SUP-L1 | at most one live supervisor; same authority after respawn | `at_most_one_supervisor`; `SupEntry` | Machine-checked (uniqueness); authority equality modelled | Source-reviewed |
| LIF-L1 | a failed spawn leaves no trace | `refuse` (a refused spawn changes nothing) | Modelled at the capability level | Pending |
| LIF-L2 | death reclaims everything | `killState` (capability part) | Modelled at the capability level | Source-reviewed |
| LIF-L3 | spawn decoding is total (no panic) | - | **Counterexample in the code**: the 65-128 byte name panic (discovery 12, item 1) | - |

## Not yet modelled

MEM-L1 to MEM-L7, IPC-L1 to IPC-L6, SCH-L1 to SCH-L4, INT-L1 to INT-L3, SMP-L1, SMP-L2, AUX-1, BND-L1: Not
modelled. Their statements are in the discovery report, section 11.

## Invariant parts (supporting)

`CapGen`, `EpBelow`, `StableFixed`, `DirAlive`, `OwnerDeleg`, `EpIsEndpoint`, `ImageSpawnSup`, `OneSup`: each
proved to hold in every reachable state (`inv_reachable`). They are lemmas for the rows above, not obligations of
their own; `EpBelow` is the mathematical form of the D25 fix.
