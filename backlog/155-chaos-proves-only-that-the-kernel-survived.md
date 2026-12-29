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
- [x] B. Stuck services (4). `tests/stuck/run.py`, on the VisionFive 2: fifteen stand-ins (`time`, `net-stack`, `nic-driver`,
  `fs` and `block-driver`, each deaf, mute or wrong, `fs` also late). No command hung, each said which service did not
  answer, and each service worked again within about 3 s of being put back. `date` alone was wrong: it blamed the board
  for having no clock. It now says the clock service did not answer.
- [x] C. A bad network (6). Passing in QEMU and on the VisionFive (`backlog/fixed/161`).
- [ ] D. A full machine (7).

## What it found

**It asked for a service back that nobody restarts (2026-12-27, fixed).** On one hart a run said FAIL for `copier`, a helper
the shell starts for one background job; one was left from `selfcheck`, and a kill ends it for good. `chaos` now asks the
supervisor, before the storm, which services it restarts, and judges those. On the VisionFive 2, with a `copier`
left running on purpose: 15 of 15 back, PASS.

**`fs` said a file was not there when it could not look (2026-12-27, fixed).** The first `verify` run, in QEMU, seed 4242,
was a FAIL: two files held an older write than any that could have been there. A delete had died with `fs`; the work then
asked whether the file was there, was told it was not, and renamed the new one into its place, which `fs` rightly refused.

`walk`, which finds a path, turned "a directory block could not be read" into "no such name". `backlog/fixed/75` had
closed that for the lookup inside it, and so for whatever creates a name; `stat`, `read`, `dir` and the rest still came
through `walk`. Any program that trusts a "not found" could act on it. `walk` and `walk_parent` now carry the failure, the
request is refused with its reason, and `read` says `storage unavailable`. A file whose seal could not be read is
given no writable capability. `osdev test fs-lostlookup` holds it, and the same seed passes.

**`fs` wrote over the journal it still needed (2026-12-27, fixed).** Found by reading, on the way to the wrong answer below. A
commit goes to the journal, then to its place on the disk. When the driver died between the two, `fs` kept the volume
mounted, and the next commit reused the journal, which held the only whole copy of the first. In QEMU that left a
directory that failed its CRC and its files gone. Now nothing is committed until the first is finished: `fs` re-mounts
before the next request and replays it. A mount that could not read the journal is held to the same rule.
`osdev test fs-lostlookup` holds the first; without the fix three of its checks fail. The mount that cannot read the
journal has no test yet.

**On the VisionFive 2** (cable, keyboard, stick and USB WiFi dongle in, the dongle chosen; a fetch over HTTP running too):

| Rounds | Files checked | Wrong | Verdict |
|---|---|---|---|
| 25 | 26 | 0 | FAIL: `wifi-usb` not back; one endpoint more than before |
| 100 | 468 | 0 | FAIL: `wifi-usb` not back; the work never heard that the storm was over |
| 60 | 40 | 0 | PASS |
| 100 | 25 | 1 | FAIL: `wifi-usb` not back; one file "older than it could be" |

- **One core stopped, and the kernel panicked** (three times, 2026-12-27). Found and fixed: `backlog/fixed/158`.
- **A file held two writes** (2026-12-27). A USB driver that died took pieces of the file with it: `backlog/fixed/159`.
- **7090 pages that did not come back were `chaos`'s own.** Its last request for a `mem-pressure` waited with a supervisor
  that had just been killed, which started it two seconds after `chaos` had tidied up.
- **The endpoint was not a leak.** A service started late in a boot gets no reply mailbox (`backlog/not_required/74`) and may get one
  when it is restarted. The check now allows one for each service.
- **The unheard word was `verify`'s fault.** `chaos` said it once, and a program with no reply mailbox can lose a message
  while it waits for an answer. It is now said until the work answers.
- **The wrong answer was `verify`'s.** The disk was away for 90 seconds, longer than the work asks for. It took "nobody
  answered" about a delete as "deleted", and later called the old file, still there, wrong. A question without an answer
  now stays open, and is settled before the file is touched again.
- **The dongle was real.** Killed in the middle of its bring-up it stops answering until a reboot: `backlog/160`.

## The Pi 2 (2026-12-28)

At `088a164a` and `d808ad9b`, cable, keyboard, stick and dongle in, `pace 1000` (`dwc2` alone at 1500):

| Storm | Files checked | Wrong | Verdict |
|---|---|---|---|
| `dwc2`, 60 rounds | 22 | 0 | PASS |
| all services, 30 rounds | 13 | 0 | PASS |
| all services, 30 rounds, on a fresh boot | 17 | 0 | FAIL: `wifi-usb` not back (`backlog/160`) |
| the same again, straight after | 16 | 0 | PASS |

No panic in any. Memory came back in each. The endpoints rose from 29 to 31 to 33 and no further: at 33 the kernel gives out no more
reply mailboxes, so this is the late-started services getting theirs, not a leak.

Three more at `4eba2b80`: 8, 14 and 23 files checked, none wrong, all PASS, no panic. **The last PASS missed a dead dongle:** the
services were counted as the storm ended, and `wifi-usb` was stopped later, while the files were being checked.
