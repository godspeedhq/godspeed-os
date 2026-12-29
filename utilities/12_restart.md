# Utility: `restart`

**Utility:** `restart` - restart a service
**Status:** Built. As-built reference.
**Shape:** shell built-in (see `0_conventions.md` §2).

> Part of the shell's **service-control trio** with `spawn` (`10_spawn.md`) and
> `kill` (`11_kill.md`). `restart` = `kill` then `spawn`.

---

## 1. Purpose

`restart` stops a service and starts it again - the v1 update/recovery mechanism
(live code update is permanently rejected, §2.5/§16). A restarted service may come
back on a **different core**: identity is stable, location is not (§11, §14.2).

## 2. Invocation

| Command | Meaning |
|---|---|
| `restart <name>` | Kill `<name>` then spawn it again (placement re-evaluated). |
| `restart <name> <core>` | Restart and place it on the given core (dev-mode override). |
| `restart <a>,<b>,...` | Restart each (comma list, no spaces, at most 16), each placed per its own contract; a core argument is ignored for a list. |
| `restart` (no name) | Prints `usage: restart <name> [core]`. |
| `restart <name> with <file>.gsp` | **Development image only (2.1).** Start `<name>` from this file, until the next boot or a plain `restart <name>`. |

### 2.1 Trying a fix without a new image

A development image can restart a built-in service from a file, so a fix is tried in a minute and not a card swap
(CLAUDE.md 14.1). A release image has neither the key nor the command.

**Once, on the PC.** Make a key used for nothing else, with the `godspeed` command pointed at a folder of its own
(PowerShell, where `APPDATA` is the folder it reads its key from):

    $was = $env:APPDATA; $env:APPDATA = "$was\godspeed-development"
    godspeed key generate
    $env:APPDATA = $was

Then build the image with its public half, and boot it: `py scripts/board.py visionfive --development`.

**Each time.** On the PC, `osdev service-file time --board visionfive` builds the service, signs it, and writes
`build/services/visionfive/time.gsp`. On the board, `download` it and restart from it:

    download http://<pc>:8083/time.gsp
    restart time with time.gsp

**What to expect:**

- Everything is checked before the running service is stopped: the signature, that the file is a build of this service
  for this machine, that its contract is the built-in's line for line, and the image's size and digest.
- What is typed is what runs: a plain `restart time` goes back to the image's own.
- The service keeps the file through a `kill` and a crash. `status` and `version` say `REPLACED: time`.
- Three deaths of its own, each within a minute of starting, and the built-in comes back by itself. A build that HANGS
  does not die and is not noticed: a plain `restart` goes back, or a reboot.
- A service the supervisor does not watch (one started for a single command, such as `ask`) has no such fall back.
- A reboot always starts the image's own services.
- The shell can be replaced from inside itself; a new prompt follows.
- `fs` and `block-driver` can be replaced, with a warning: a fault in one can damage the disk, and nothing here mends
  that.
- The kernel, the supervisor and `godspeed-pm` (which has no contract to match) need a new image, and so does any
  change to a service's contract.

## 3. Behaviour & guards

- **Placement is re-evaluated from scratch** (§9.2): a contract-specified core
  re-applies (and may fail with `PlacementInvalid` if unavailable); otherwise a
  fresh round-robin core is chosen. The previous core is **not** remembered - so a
  service can transparently move cores across a restart.
- The optional `<core>` argument is the supervisor's `placement_override` (§14.4),
  exposed for dev-mode use; it is subject to the same strict placement rules. The
  shell does not check for a dev mode, and a `<core>` that is not a number is
  ignored (the restart proceeds unplaced).
- The shell's `restart` is the SDK's `ServiceContext::restart`: one command to the
  supervisor, which kills the service and starts it again before it does anything else.
  A service that was not running is simply started. The death is recorded as the
  supervisor's kill, since the supervisor is what made it. Results print `restarted: <name>` or
  `restart failed: <name>` (an `Err`).
- **Same guards as `kill`** (it is the kill half): requires `SERVICE_CONTROL`.
  There is NO trusted-root refusal, and the shell refuses only `supervisor`,
  `shell` and the `observe` variants - `xhci` and `ehci` pass straight through. See `11_kill.md` §3, corrected
  2026-09-26; this said the trusted root was refused and that xhci/ehci were
  guarded, and neither is true.
- **Client recovery is the client's job** (§14.3): a client of the restarted
  service sees `EndpointDead` / `CapRevoked` on its next call and must reacquire by name
  through the kernel name directory (`AcquireSendCap`) - the `registry` service was
  retired in naming Phase 4. The kernel does not rebind for it.

## 4. Capabilities

- **`SERVICE_CONTROL`** (WRITE) for the kill half and **`SPAWN`** (WRITE) for the
  spawn half - both held by the shell.
- **Console output** for the result / error line.

## 5. Non-goals

- **No live/in-place update.** Restart-with-new-binary (2.1 is one) is the only update path
  (§2.5). `restart` does not patch a running service.

## 6. Conformance

Conforms: own `restart help` / `restart version` (with a real example, per `0_conventions.md`); listed by the shell's
top-level `help` under **Services** as `restart <name>[,name,...] [core]`. See
`0_conventions.md` §3.
