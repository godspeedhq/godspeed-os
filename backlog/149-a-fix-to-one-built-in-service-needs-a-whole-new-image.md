# 149. A fix to one built-in service needs a whole new image and a card swap

**Status: OPEN (2026-12-26): a design, nothing built.** Its name on the command line is not decided.

## What is true today

The supervisor holds every built-in service's image (its `IMAGES` table, compiled into `kernel.bin`), so a one-line fix
to `net-stack` is a new image, a card moved to the PC and back, and a boot. The board can already do the rest: it can
`download` a file and `run` a script, and `scripts/board_console.py` drives it from the PC over serial.

A package is not the way, and that is deliberate (CLAUDE.md 14.1). An installed package runs as `publisher/name`,
which no built-in can hold, and is given no privilege. So it cannot stand in for `fs` or `net-stack`, and relaxing
either rule for this would weaken it for every package.

## The design

**The supervisor restarts a built-in from bytes it is handed, in place of the bytes it was built with.** The service's
row (privileges, peers, memory, core, device) stays the built-in's. Only the image changes.

1. **The PC serves** the service's ELF, built for that board.
2. **The board fetches it** to disk with `download`, and asks the supervisor to replace the service.
3. **The supervisor reads it whole into its own memory, checks it, then restarts the service from that memory.** Read
   first, because the service replaced may be `fs`, `block-driver` or `net-stack`, which it would need to read it.
4. **Clients reacquire by name**, as after any restart (14.3). A driver is a cold restart (`backlog/91`).

Its rules:

- **In memory only.** A reboot brings back the image's own service, so a bad build cannot lock anyone out.
- **It falls back by itself.** After a few deaths in a row the supervisor starts the built-in again, and says so.
- **It is always visible.** `status` and `version` say which services are replaced, so a result from a patched machine
  is never taken for the image's.
- **Signed.** The supervisor takes a file only with a signature by a key this machine trusts, the check it already
  makes for packages. Whoever may use this can run code with a system service's privileges.
- **Not in a release image.** So an image is still tested whole before it is released, and this is only for finding
  the fix.

## What still needs an image

- The kernel, and the supervisor, which never leaves `kernel.bin` (`docs/service-ownership.md` 6).
- A change to a service's contract or spawn row: its privileges, peers, memory, core or device.
- A change to a message both ends must agree on, unless every end is replaced together.

## What is to be settled

- **Size.** An installed image may be 1 MiB (`IMAGE_MAX`). The shell is over it on three ports (1.7 MiB on the
  VisionFive, 1.1 MiB on the Pi 2 and Pi 4), and `godspeed-pm` on the VisionFive.
- **How many at once.** The supervisor's memory is asked for once and not given back, so the number is fixed.
- **The supervisor's own death.** Its replacement adopts the running services and has lost the bytes, so the next
  restart of a replaced service is the built-in. That must be said, or kept across it.
- **Which signature.** A package's manifest carries more than this needs; a key trusted for packages should not, by
  that alone, be trusted for this.
- **The law.** It is a change to what the supervisor does with images, so it is an amendment to CLAUDE.md 14.1.

## The next step

Settle the five above, then build it for one service with no device and no disk behind it (`time`), in QEMU: replace
it, see `status` say so, kill it and see the new bytes come back, give it a build that crashes and see the built-in
return, and reboot to the built-in.
