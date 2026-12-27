# 155: `chaos` proves only that the kernel survived

**Status: OPEN (2026-12-27). Being built on `feat/last-capability`, tested on the VisionFive 2 first.**

## What is missing

`chaos max-carnage all-services` floods and kills about half the live services every 250 ms, on a machine doing nothing
else, and its report proves one thing: the kernel is alive. By its own page (`utilities/38_chaos.md` 5b) it does not say
whether every service came back. After the run of 2026-12-27 (seed 438766547505, `backlog/fixed/154`) that was checked by
hand: `status` compared with itself, the links, the disk, a speed test, `selfcheck`.

Seven things it does not do:

1. **It does not prove recovery.** Nothing uses the services after the storm.
2. **It kills an idle machine.** No file is being written and nothing is being fetched when the kill lands, so nothing
   can be found half done.
3. **It never aims.** The moments that break things are the middle of a file, and a service that has only just come
   back. A 250 ms beat meets them by luck.
4. **It only kills.** A death is visible: the kernel tells every caller. A service that is alive and does not answer is
   the harder case, and nothing makes one.
5. **It does not look for a slow leak.** A run that loses a little each round passes.
6. **The network is always good.** No frame is lost, repeated, delayed or damaged on purpose, and no access point drops
   the radio.
7. **The machine always has room.** Disk, memory and the connection table are never full when the storm starts.

## The rules for doing it

- The kernel gains nothing: no fault-injection call and no query.
- A release image carries no service that misbehaves. Where one is needed (4 and 6) it is a package on the PC, put in
  place of the real service with `restart <service> with <file>.gsp`, which only a development image has (CLAUDE.md 14.1).

## Steps

- [ ] A. `verify`: real work under the storm, aimed kills, a verdict (1, 2, 3 and 5). Built and passing in QEMU
  (`osdev test files`) and on the VisionFive 2; how it judges is `utilities/38_chaos.md` 5c.
- [ ] B. Stuck services (4).
- [ ] C. A bad network (6).
- [ ] D. A full machine (7).

## What it found

**`fs` said a file was not there when it could not look (2026-12-27, fixed).** The first `verify` run, in QEMU, seed 4242,
was a FAIL: two files held an older write than any that could have been there. A delete had died with `fs`; the work then
asked whether the file was there, was told it was not, and renamed the new one into its place, which `fs` rightly refused.

`walk`, which finds a path, turned "a directory block could not be read" into "no such name". `backlog/fixed/75` had
closed that for the lookup inside it, and so for whatever creates a name; `stat`, `read`, `dir` and the rest still came
through `walk`. Any program that trusts a "not found" could act on it. `walk` and `walk_parent` now carry the failure, the
request is refused with its reason, and `read` says `storage unavailable`. A file whose seal could not be read is
given no writable capability. `osdev test fs-lostlookup` holds it, and the same seed passes.

**On the VisionFive 2** (cable, keyboard, stick and USB WiFi dongle in, the dongle chosen; a fetch over HTTP running too):

| Rounds | Files checked | Wrong | Verdict |
|---|---|---|---|
| 25 | 26 | 0 | FAIL: `wifi-usb` not back; one endpoint more than before |
| 100 | 468 | 0 | FAIL: `wifi-usb` not back; the work never heard that the storm was over |
| 60 | 40 | 0 | PASS |

- **The endpoint was not a leak.** A service started late in a boot gets no reply mailbox (`backlog/74`) and may get one
  when it is restarted. The check now allows one for each service.
- **The unheard word was `verify`'s fault.** `chaos` said it once, and a program with no reply mailbox can lose a message
  while it waits for an answer. It is now said until the work answers.
- **The dongle was real.** Killed in the middle of its bring-up it stops answering, as on the Pi 4 (`backlog/fixed/83`), and
  the hub's own power cut did not revive it. A reboot did.
