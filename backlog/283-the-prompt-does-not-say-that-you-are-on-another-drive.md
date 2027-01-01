# 283. The prompt does not say that you are on another drive

**Status: OPEN.** 2027-01-01. Decided, not built.

`cd HOLIDAY://` goes to another drive, and the prompt stays `gsh> `. Clear the screen, and nothing says that the next `delete` is for the stick. `pwd` answers, but only
somebody who already wonders will ask.

## Decided

The prompt names the drive when you are on one other than the drive in use, and only then:

```
gsh> cd HOLIDAY://photos
HOLIDAY://photos
gsh:HOLIDAY> pwd
HOLIDAY://photos
gsh:HOLIDAY> cd
/users/default
gsh> cd -
HOLIDAY://photos
gsh:HOLIDAY>
```

- **The drive and not the folder.** The folder was in the prompt for a day in October 2026 and was taken out for `pwd` (`docs/filesystem-layout.md` 6). This keeps that.
- It is what was typed to get there: `gsh:disc>` after `cd disc://`, `gsh:HOLIDAY>` after `cd HOLIDAY://`. A long label is cut short.
- A plain `cd` goes home, which is on the drive in use. `cd /` goes to the top of that drive, and `cd -` back to where you were, on any drive.
- **A drive that was unplugged stays in the prompt**, and the next command says that it is gone. You are never moved without being told.
- With no drive in use there is no home. `cd` says so, and names `drives use`.

## To build

1. The prompt, in the one place that prints it. Editing a line draws it again from its width, so the width goes with it.
2. The tools that wait for `gsh>` (`scripts/board_console.py`, `osdev`'s suites, the Pi and RISC-V runners) know the longer one too.
3. Tests: the prompt on a disc, plain `cd`, `cd -`, a long label, and a drive that went away.
