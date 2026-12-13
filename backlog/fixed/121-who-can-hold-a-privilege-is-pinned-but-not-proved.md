# 121. Who can hold a privilege is pinned, but not proved

**Status: FIXED (2026-12-13).** Asked for by the operator the same day, after asking whether the commandment
enforcers could be proved in Lean.

## What is wrong

Two layers each hold half of one answer, and nothing joins them.

- **MISCIS-Lean** proves how authority moves in the kernel: every capability has an origin (`provenance_step`),
  rights never widen (CAP-L2), a privilege reaches a child with READ or WRITE and never GRANT (`privRight`), and the
  supervisor holds what it delegates as GRANT-only (`SupEntry`). It lets ANY holder of IMAGE_SPAWN name ANY
  privilege it holds with GRANT: which ones a service gets is the supervisor's choice, and the model cannot know it.
- **Commandment VII** (`VII-service-grants`, `scripts/commandments.py`) pins that choice: every privilege each spawn
  row may name, exactly, in `COMMANDMENTS.baseline.toml` [kernel.service_grants].

So "who can ever power the machine off?" or "can `godspeed-pm` ever `Kill`?" has an answer only a reader can work
out, from a proof about steps and a table of rows. Nothing states it, and nothing would notice a change that
breaks it.

## What is ruled out

Proving the enforcers themselves. Each check is a Python scan of Rust as text, and says what it does not prove.
A Lean proof would need the check re-implemented in Lean, a semantics of Rust source to state what "correct"
means, and a proof the two agree, and would show only that the text scan is a faithful text scan, the weak part
of the check. The risk the enforcers carry is a check that goes dead, and `commandments_redteam.py` already
breaks every one of them on every build.

## The plan

Join the pin to the proof, for privileges, where the answer is exact (no child can pass one on):

1. Generate `MISCIS/GrantTable.lean` (one `Row` per spawn row, and each row's privileges) from the baseline, with
   a gate in the build that fails when the two differ. The gate also holds what the join rests on and VII does not
   read: the supervisor sets a spawn's privileges in three places only (a row's `privs`, the probe table, an
   installed package's 0), every console flag is a pinned row's, and the baseline's delegatable list is the
   model's.
2. In the model, record each task's spawn row as a ghost and restrict a spawn to its row's privileges, and prove
   every such step is a kernel `Step`.
3. Prove a usable privilege capability never carries GRANT and so never moves, hence its holder's row pins it;
   and from the table: only the shell powers off or reboots, who holds SERVICE_CONTROL and PACKAGE_CONTROL,
   `godspeed-pm` can never `Kill`, who reads the keyboard.

Send peers are a separate and larger step: an endpoint capability moves when it carries GRANT, so who can reach a
service needs a take-grant reachability analysis, not this.

## Done

- **`scripts/grant_table_check.py`**, in `osdev`'s `EXTRA_CHECKS`: generates
  `verification/miscis-lean/MISCIS/GrantTable.lean` from [kernel.service_grants] (35 rows: the 34 spawn rows VII
  pins and `installed`), with `--write` to regenerate. It fails if the committed file differs, if the supervisor
  sets a spawn's `privileges` anywhere but a row's `privs`, the probe table's `privileges_of` and an installed
  package's `0`, if `SPAWN_FLAG_REQ_CONSOLE` appears in `main.rs` more often than rows pin it or in `installed.rs`
  more than once, if the baseline's `kernel-delegatable` is not the model's `delegatable`, or if a row names a
  privilege the model does not define. Six mutants, one per failure, run every time.
- **`MISCIS/Grants.lean`:** `GState` (the capability state and a ghost row per task), `GStep` (`other`, which may
  bring no task to life; `spawn`, from a row and naming only its privileges; `supervisor`), `GReach`. `gstep_step`
  proves each is a kernel `Step`, so `greach_reachable` puts every such state among the kernel's.
- **`MISCIS/Proofs/Grants.lean`:** `PrivHeld` holds in every reachable state (`privHeld_reach`): a usable privilege
  (READ or WRITE) carries no GRANT (`usable_never_granted`) and its holder is the supervisor with one of its own, or
  a task whose row pins it (`holder_row`). From the table: `only_shell_powers_off`, `only_shell_reboots`,
  `service_control_holders` (the supervisor, shell, chaos, control, probes), `package_control_holders` (godspeed-pm,
  probes), `godspeed_pm_cannot_kill`, `keyboard_readers` (shell, chaos, observe-live, installed apps).
- **`Tests/Grants.lean`:** a reachable run in which the supervisor, holding POWER_OFF only to pass on, spawns the
  shell from its row and the shell holds it with WRITE (so the theorems are not about an empty set); a spawn from
  `observe`'s row cannot name POWER_OFF; a forged state where an `observe` task holds it breaks `PrivHeld` and is
  unreachable.
- **Shown to bite:** with `observe` given REBOOT in the generated table, `only_shell_reboots` no longer proves. A
  widened pin is a red proof, so the change has to restate the theorem, in the commit that widens it.
- MISCIS-Lean's check: 278 audited theorems (from 265), no axiom beyond the accepted three. The register's CAP-L11,
  the README, and CLAUDE.md 5's script list say what it is and what it is not.

**Not covered**, as planned: send peers, device classes, and capabilities moved at runtime with GRANT. Whether a
pinned grant is deserved remains review. The one assumption about the supervisor, that a spawn names only its row's
privileges, is read in its source by the gate and VII, not proved.

