# 254. An installed driver has nowhere to keep a setting

**Status: OPEN - built 2026-12-31 and seen in QEMU (`osdev test kinds`); not yet seen on the X201.**

The volume survives a restart: `audio-driver` is built in and writes `/system/services/audio-driver/settings`. The margin, the rotation and the mirroring of a
display do not (`backlog/fixed/252`), nor does its brightness. `ironlake-display` is a package, and a package has nowhere to write but the whole disk: asking for `fs` gives it every file,
the trust record among them (CLAUDE.md 14.1). A screen's driver is not to be trusted with that for the sake of three numbers.

## One file, as a capability

A file is already a capability (CLAUDE.md 7.10), and the supervisor already installs capabilities in what it starts.

1. A contract says `settings = true`. Install names it: "keeps its own settings", and there is no wider question to ask.
2. At each start `fs` gives the package a capability to read and write `/system/services/<publisher>/<name>/settings`, and nothing else. No send
   capability to `fs`, and no other path can be named with it.
3. `gs` has the two calls a program needs: read my settings, and write them. The size is bounded.
4. `godspeed uninstall` says that the file is there and keeps it, as it keeps a package's data today.

It adds no system call and no kernel responsibility.

**How it gets there.** The supervisor cannot install a file's capability: the kernel takes the right to pass it on from whoever receives one (CLAUDE.md 7.10). So it is done as a
USB host gives a driver its device. The supervisor starts the package, sends `fs` the path with a capability to the new program, and `fs` sends it the file. A random number that
the supervisor gives to both goes with it, so that no other program can pass a file of its own off as the settings. With no random number there is no file, and nothing is saved.

## When the disk is not there

Decided 2026-12-31, for every setting (`backlog/255`): a driver works all the same, with its defaults, and does not save. It reads its file when it next starts and `fs` answers.

- **`fs` started again.** The capability to the file dies with it, and the supervisor has the new `fs` give the file once more. The program goes on with what it holds.
- **Boot order does not matter.** The file comes as a message, so a program starts at once with its defaults and is given it when `fs` answers. The supervisor asks up to 15 times,
  about two seconds apart, never waits in between, and then says that it gave up.
- **A change made before the file came** is newer than what the file says. The program keeps it, and adds the rest from the file.

## What it does not do

- The file is written in place, one block of it. Power lost in the middle of a write leaves it damaged: the program then has its defaults, and the next write mends it.
- What `fs` sends is not confirmed. A program that is not receiving, with a full queue, does not get its file until it is next started.

Open: whether this is the first step of the folder capabilities of `docs/filesystem-layout.md` 8, or is replaced by them.
