# 149. A fix to one built-in service needs a whole new image and a card swap

**Status: FIXED (2026-12-27).** QEMU: `osdev test replace`, 38 of 38. VisionFive: below.

## What is true today

The supervisor holds every built-in service's image (its `IMAGES` table, compiled into `kernel.bin`), so a one-line fix
to `net-stack` is a new image, a card moved to the PC and back, and a boot. The board can already do the rest: it can
`download` a file and `run` a script, and `scripts/board_console.py` drives it from the PC over serial.

Installing a package is not the way, and that is deliberate (CLAUDE.md 14.1). An installed package runs as
`publisher/name`, which no built-in can hold, and is given no privilege. So it cannot stand in for `fs` or
`net-stack`, and relaxing either rule for this would weaken it for every package.

## The command

    restart net-stack with net-stack.gsp     stop it, and start it from this file
    restart net-stack                        restart it from the image's own
    kill net-stack                           it comes back, still from the file
    (a reboot)                               always back to the image's own

`restart` and not `spawn`: `spawn` refuses a service that is running, and this nearly always replaces one that is.
A `.gsp` and not a bare ELF: it already carries a signature, digests and the architecture, so a damaged download or a
file for another board is refused.

## The design

**The supervisor restarts a built-in from bytes it is handed, in place of the bytes it was built with.** The service's
row (privileges, peers, memory, core, device) stays the built-in's. Only the image changes.

1. **The PC serves** the service as a `.gsp`, and the board fetches it with `download`.
2. **`godspeed-pm` unpacks and checks it**, as it does for a package; the supervisor reads no `.gsp` itself.
3. **The supervisor reads the image whole into its own memory and checks it there, before it stops anything.**
4. **It restarts the service from that memory**, then and at every later death.
5. **Clients reacquire by name**, as after any restart (14.3). A driver is a cold restart (`backlog/not_required/91`).

**So `fs`, `block-driver` and the USB host can be replaced too**, though the file is on the disk they serve: by the
time one is stopped, the supervisor needs the disk for nothing. The built-in it would fall back to is in memory also.

Its rules:

- **In memory only.** A reboot brings back the image's own service, so a bad build cannot lock anyone out.
- **It falls back by itself.** After a few deaths in a row the supervisor starts the built-in again, and says so.
- **It is always visible.** `status` and `version` say which services are replaced, so a result from a patched machine
  is never taken for the image's.
- **What the file's contract asks for grants nothing.** It must match the built-in's; one that differs is refused,
  saying that the change needs an image.
- **It is not a package to install.** `godspeed install` refuses one, and `restart ... with` refuses an ordinary one.
- **Signed, by a key trusted for this.** Whoever may use it can run code with a system service's privileges, so a key
  trusted for packages is not, by that alone, trusted here.
- **Not in a release image.** So an image is still tested whole before it is released, and this is only for finding
  the fix.

**A warning the command gives for `fs` and `block-driver`:** a fault in one can damage the disk, and a fall back or a
reboot does not mend that. Try them on a stick with nothing on it that matters.

## What still needs an image

- The kernel, and the supervisor, which never leaves `kernel.bin` (`docs/service-ownership.md` 6).
- A change to a service's contract or spawn row: its privileges, peers, memory, core or device.
- A change to a message both ends must agree on, unless every end is replaced together.

## How far it reaches

- **Every built-in but the supervisor, the shell included.** An installed image may be 1 MiB (`IMAGE_MAX`). The shell
  as built is over it on three ports, and most of that is symbols the board never uses: without them it is 0.82 to
  0.92 MiB on all four, and `godspeed-pm` 0.56 to 0.74 MiB. So the file is made without them.
- **Several at once.** Memory the supervisor asks for is not given back, so each service has one place, asked for the
  first time it is replaced and used again for each later build of it. Iterating on one service costs one place.
- **The supervisor's own death.** Its replacement adopts the running service and has lost the bytes. It reads the file
  from the disk again and checks it again, as a restart of a package does. If it cannot, the next restart is the
  built-in, and the log says so. A boot never does this: it always starts the image's own.
- **The law.** CLAUDE.md 14.1 allows it since 2026-12-27.

## The key

Each developer makes their own pair, for this alone. The public half is built into a test image and into no release image; the private half
stays on the developer's PC, outside the repository. No key in use for the registry or for packages is used for this.
The file needs no registry documents: a `.gsp` without them is already a form the machine reads, for a key its
operator trusts (`docs/developer-services-design.md` 15).

## What was built

`utilities/12_restart.md` 2.1 says how to use it. The parts: `osdev service-file` builds, packs and signs one service;
`scripts/board.py --development` builds the image, and refuses an ordinary image that carries the command;
`godspeed-pm` unpacks the file under `/system/services/godspeed/replace/`; `services/supervisor/src/replace.rs` checks
it, holds it and falls back.

`osdev test replace` signs with a key of its own and replaces `time`, `block-driver` and the shell with their own
binaries, one string changed, so the log says whose bytes run. It covers what is refused (another key, another
contract, a damaged file, another service's file, the supervisor, an install), a kill, a restart, the supervisor's own
death, a build that crashes, and a reboot.

**Where it differs from the design above:**

- `godspeed-pm` has no contract, so there is nothing to match and it cannot be replaced.
- A service nobody watches (one started for a single command) has no fall back, since the supervisor hears of no death.
- A build that hangs without dying is not noticed: the operator puts the built-in back, or reboots.
- A first supervisor that dies before `fs` has answered leaves the last boot's list for its successor, which cannot
  tell it from this boot's.

## On the VisionFive (2026-12-27, image `45216fe4`)

Driven over serial, each file fetched from the PC with `download`:

- `time`: replaced; came back from the file after a kill, and after the supervisor was killed and had read it again.
- `events` from `time`'s file: refused.
- `block-driver`: replaced on the USB disk it serves, and came back after a kill. `fs` reacquired it and a file read
  back. Then the image's own was put back, by a separate form of the command that has since been removed: a plain
  `restart` does it now, which was simpler, and
  has run on the board too (`537c8e7a`): `time` and the shell each went back with it.
- The shell (843 KiB): replaced from inside itself.
- `version` and `status` named each one that was replaced.
- A reboot started the image's own services, and a supervisor killed after it found nothing left to read.
- No kernel panic.

**Not tried on a board:** a build that crashes, and the other refusals. QEMU covers them. The files held the same code
as the image, so what proves the file's bytes run is the QEMU test, where one string differs. The T630, the Wyse and
the Pis have not run it.
