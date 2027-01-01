# 283. The prompt does not say that you are on another drive

**Status: CLOSED 2027-01-01.** Built (`services/shell/src/prompt.rs`) and used on the X201, with a CD in its dock:

```
gsh> cd disc://
disc://
gsh:disc> cd
/users/default
gsh> cd WebrootInc://
WebrootInc://
gsh:WebrootInc> cd /
/
gsh>
```

A label of more than 12 characters is cut, with `~` after it. `data://users`, by the label of the drive in use, is `/users`: that drive needs no name. What waits for several drives is in `backlog/282`:
a stick that was unplugged, and no drive in use.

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

## What it took

1. The prompt, in the one place that prints it. Editing a line draws it again from its width, so the width goes with it.
2. The tools that wait for `gsh>` (`scripts/board_console.py`, `osdev`'s suites, the Pi and RISC-V runners) know the longer one too.
3. Tests: on the host, each kind of prompt and a label with control characters in it; in QEMU, `drives` and `files`.
