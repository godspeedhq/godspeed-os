# 75. One directory lists the same name twice

**Status: FIXED (2026-12-24).** The cause found is fixed, `drives check` reports duplicate names, and both are carded on
the Pi 2. Seen twice on the Pi 2's USB stick, 2026-10-06 and 2026-12-24. The cause below produces exactly that listing. That it is what happened on that stick is likely and
not shown.

**The T630's disk had it too (2026-12-28):** four entries named `system` in `/`, the spares empty, the dated two from 2026-10-23
and 2026-10-25, before the fix. The way out below cleared the three spares, and `drives check` then said the filesystem is
consistent.

## The cause found (2026-12-24)

`fs` looks a name up before it makes an entry (`dir_find`, `services/fs/src/main.rs`), and a directory block that could
not be read gave the same answer as a name that is not there. The write then added a new entry, and its own read of the
same block, a moment later, worked. The transaction committed, because nothing in it had failed. One lost read is all it
takes, and the Pi's USB sticks do lose one and answer the next (`td_read` in the same file records it on hardware).

`osdev test fs-lostlookup` loses that one read under each operation. Before the fix, `dir` listed `flaky.txt` four times
and `flakydir` twice, from `write`, `mkdir`, `rename` and `move`. Two things were worse than the listing:

- each operation said it had worked;
- `read` returned the OLD content, because a lookup finds the first entry and the new one was second.

**Fixed:** the lookup now returns an error for "could not look", which the compiler makes every caller handle, and the
write is refused with nothing changed.

**Checked in QEMU (2026-12-24):** `fs-lostlookup` 3 passed and 5 failed before the fix, 8 and 0 after. All 34 storage
suites pass, 33 in one run and `fs-lyingflush` run again alone, because the host's linker failed before it started. The
shell suite 275 and 0 (4 skipped), identity 25 and 0, file-cap 19 and 0.

**What it does not cover:**

- **A stick that has the entries already keeps them.** `delete <name>` removes the first, which is the one `read` shows;
  the other then answers to the name. Nothing is lost until the second `delete`.
- **`drives check` did not notice two entries of one name.** It does now (below).
- **A read that fails while only LOOKING still says "not found"** (`stat`, `read`, `delete`). It changes nothing, and it
  names the wrong reason.
- **A drive that answers with an OLD copy of the block**, checksum and all, would still look like a free name.

## The card (Pi 2, 2026-12-24, image built from `ccc8e009`)

**`/` lists `system` three times**, two with no date and one of 2026-12-11, before this run's writes and after. The
card had been run once before, on the same image, with its log lost, so an entry made by that first run is not ruled
out: a folder made before the clock is set has no date. What is inside each of the three would date it, and nothing on
the board can look: a path always leads to the first. The files listed twice in October are gone.

- Ten rounds of `write` over a name, `rename` and `move` onto one just freed, `mkdir` once: one entry of each name.
- `chaos max-carnage all-services 20`: 144 kills, and `fs` lost block reads in it (`block read failed`, six times).
  After it `/` had the same entries as before and the test folder one of each name. No new pair.
- **`drives check` said `ok - filesystem is consistent` both times**, with three entries named `system` in `/`. It should report
  such a tree.

**On such a stick `delete` is not the way out for a folder in use.** It removes the FIRST entry, which is the one every
lookup finds: here `/system`, with the settings, the packages and the keys the machine is using.

## What the three `system` entries are (the stick read on a PC, 2026-12-24)

The first is the one in use, with every service's files. **The other two are empty**, so nothing is split between them.
One is dated 2026-12-11 14:22. The other has no date, and what is on the disk around it says it is no newer than the
first: a new entry takes the first free slot, and it sits in the slot BEFORE the dated one, so that slot was taken on
2026-12-11; and new files take the lowest free block, and files written on 2026-12-12 and 2026-12-22 went past its
block. Something else could have held both and been deleted since, so this is strong and not proof. Both would then be
older than the fix.

## `drives check` reports duplicate names (2026-12-24)

It counts the entries that share a name with an earlier one in their folder, logs each by its path (the first 16),
names the first on the screen, and does not call the volume consistent, so a script's `assert ok drives check` fails.
It removes nothing: which to keep is not a question the tree can answer.

**The way out that loses nothing** is to rename the first, which makes the next one answer to the name. For empty
spares beside a folder in use: rename the first aside, `delete` the name once per spare (a folder that is not empty is
refused), and rename the first back.

**Checked in QEMU:** `osdev test fs-check` gives a disk five duplicates, across two blocks of one folder, two levels
down, and in `/`, and one whose name holds an escape sequence, shown with a `.` for it: 14 passed (the older half 9). On an emulated Pi 2 the card's script cleared two empty spares and kept
the real `/system`, and with a spare that was not empty it kept that under another name.

**The card (Pi 2, 2026-12-24, image built from `cf2a3024`):** the check failed on the stick, counted the two spares and
named `/system`; both were empty and were deleted, the real one kept its five folders, and the second check said
`ok - filesystem is consistent`, two directories and two blocks fewer. No panic and no lost block read.

**Seen there:** each check took 172 and 176 s, about 8 ms for each of 21,500 block reads, most of them one 10 MB file
read a block at a time. The shell waits 180 s for it, and a check typed at the prompt runs as a job on the library's
`SWEEP_SECS`, 120 s, which this stick was past.

## The check and the scrub read files in runs (2026-12-24)

Both now ask for up to seven consecutive blocks in one request. A run that does not arrive whole is read block by
block, so a bad block is still named.

**The card (Pi 2, 2026-12-24, image built from the code of `dee3a631`), the same stick and the same files:**

| | before | after |
|---|---|---|
| `drives check` in a script | 172 and 176 s, 21,500 requests | 11.8 s, 4,175 requests |
| `drives check` typed at the prompt | not run | 11.8 s, 4,175 requests |
| `drives scrub` | not run | 8.1 s, 2,937 requests |

No bad block, no run that had to be read again, no panic. The two limits (180 s and 120 s) are as they were, so a volume
holding far more data can still outlast them.

**The suites on that code:** all 34 storage suites pass, 33 in one run and `fs-unplug` run again alone (it had refused to
start, because the RISC-V kernel it boots had been built for the VisionFive). The shell suite 275 and 0 (4 skipped).

## What was seen

On the R4b card for the USB WiFi dongle (`docs/wifi-usb.md` 10), `dir` at the Pi 2's prompt listed `/` as:

```
  NAME                  TYPE       SIZE  MODIFIED
  wifi.keys             file       72 B  2026-10-05 12:09
  .gsh_history          file       40 B  2026-10-05 11:57
  before_chaos.txt      file   12.0 KiB  unknown
  after_chaos.txt       file   12.0 KiB  unknown
  .gsh_history          file       16 B  unknown
  cutme.txt             file        5 B  2026-09-22 12:06
  clock.last            file       10 B  unknown
  networks.txt          file      826 B  2026-10-02 11:01
  wifi.keys             file       72 B  2026-10-02 18:23
  audio.settings        file       19 B  2026-10-03 22:15
  wifi-soak.gsh         file       60 B  2026-10-04 07:36
  11 entries
```

Two entries named `wifi.keys` and two named `.gsh_history`, each pair with different sizes or dates. A
directory holds one entry per name, so either the directory really holds two, or `dir` is showing one
twice, and the different dates say the first is more likely.

The same stick has been moved between the Pi 2, the Pi 4 and the VisionFive, and written on all three:
`/wifi.keys` by `wifi-driver` on the Pi 4 and the VisionFive, `.gsh_history` by the shell on every board.
`wifi-usb` read `/wifi.keys` on this boot and found one network, so a lookup by name returns ONE of them;
which one was not checked.

## What would tell the cases apart, and is cheap

- `drives check` on that stick: does the checker see two entries with one name, and does it call that
  bad? A checker that passes this tree has a gap of its own.
- `read /wifi.keys` and `read /.gsh_history`: which of each pair a lookup returns.
- Whether a fresh stick, `drives flash`ed and written on one board only, ever shows it - which separates
  "a write path that does not replace by name" from "trees written by different builds disagreeing".

## Why it is recorded and not chased now

It turned up on a WiFi card (`feat/wifi-driver`) whose subject is not the filesystem, and one sighting
with no reproduction is not enough to start changing `fs`. It is written down so the next session on
`fs` starts from it rather than from nothing (26.7).
