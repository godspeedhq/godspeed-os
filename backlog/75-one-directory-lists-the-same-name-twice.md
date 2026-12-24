# 75. One directory lists the same name twice

**Status: OPEN (2026-12-24): the cause found is fixed, and its card made no new pair, but the stick has three entries
named `system` whose age is not known.** Seen twice on the Pi 2's USB stick, 2026-10-06 and 2026-12-24. The cause below produces exactly that listing. That it is what happened on that stick is likely and
not shown.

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
- **`drives check` does not notice two entries of one name.** It walks the tree by blocks, and never compares names.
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
