# 149. A fix to one built-in service needs a whole new image and a card swap

**Status: OPEN (2026-12-26): a design with its command agreed, nothing built.**

## What is true today

The supervisor holds every built-in service's image (its `IMAGES` table, compiled into `kernel.bin`), so a one-line fix
to `net-stack` is a new image, a card moved to the PC and back, and a boot. The board can already do the rest: it can
`download` a file and `run` a script, and `scripts/board_console.py` drives it from the PC over serial.

Installing a package is not the way, and that is deliberate (CLAUDE.md 14.1). An installed package runs as
`publisher/name`, which no built-in can hold, and is given no privilege. So it cannot stand in for `fs` or
`net-stack`, and relaxing either rule for this would weaken it for every package.

## The command

    restart net-stack with net-stack.gsp     stop it, and start it from this file
    restart net-stack                        restart it, still from the file
    restart net-stack with built-in          back to the image's own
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
5. **Clients reacquire by name**, as after any restart (14.3). A driver is a cold restart (`backlog/91`).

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

## Proposed, and to be confirmed before building

- **Size.** An installed image may be 1 MiB (`IMAGE_MAX`). The shell is over it on three ports (1.7 MiB on the
  VisionFive, 1.1 MiB on the Pi 2 and Pi 4), and `godspeed-pm` on the VisionFive. Leave those out at first.
- **One service at a time.** The supervisor's memory is asked for once and not given back, so the number is fixed.
- **The supervisor's own death.** Its replacement adopts the running service and has lost the bytes, so the next
  restart of it is the built-in, and the log says so.
- **The law.** It is a change to what the supervisor does with images, so it is an amendment to CLAUDE.md 14.1, agreed
  before it is built.

Still open: a `.gsp` today carries the registry's chain of trust (`docs/developer-services-design.md` 15.1), and a
build a minute old is in no registry. What one signed by a developer's own key carries in its place is to be designed.

## The next step

Settle what is above, then build it for one service with no device and no disk behind it (`time`), in QEMU: replace
it, see `status` say so, kill it and see the new bytes come back, give it a build that crashes and see the built-in
return, and reboot to the built-in. Then `block-driver`, the case that shows the image is truly held in memory.
