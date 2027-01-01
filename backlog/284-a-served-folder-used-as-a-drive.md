# 284. A folder served by another GodspeedOS machine, used as a drive

**Status: OPEN.** Designed 2027-01-01, nothing built. After the steps of `backlog/282` and the first of `os install` (`backlog/150`), since it needs the same code for more than one drive.

`serve` gives a folder to the machines on the same network, at an address. Another GodspeedOS machine can fetch one file from it with `download`, by its whole address. It should be able to look through
the folder and read from it as from any drive.

## What it would look like

A design, not something that runs today. On the machine with the files:

<!-- doc-command-ok: a design, nothing of it is built -->
```
gsh> serve secure /photos
  from GodspeedOS     drives connect https://192.0.2.10:8443 code 7KQ4-M2XD
```

On the other:

<!-- doc-command-ok: a design, nothing of it is built -->
```
gsh> drives connect https://192.0.2.10:8443 code 7KQ4-M2XD as t630
t630 is connected, read only
gsh> cd t630:
gsh:t630> dir
gsh:t630> copy march/beach.jpg /users/default/beach.jpg
gsh:t630> drives disconnect t630
```

- **The address is the one `serve` prints**, `http://` or `https://`. No new kind of address: it is a machine on a network, which is what `//` means (`docs/drives.md` 3).
- **`as <name>`** names it, as it labels a drive for `drives flash`. Without it: `remote`, and the next `remote2`, as `usb` and `usb2`.
- After that it is a drive: a number and a row in `drives`, a path `t630:march/beach.jpg`, and the prompt `gsh:t630>`.
- It can never be the drive in use, and `drives flash`, `reset`, `check` and the others that change a drive refuse it.

## How

- A package that answers the questions `fs` answers, for these paths, as `godspeed/disc` does for a disc. `gs::fs::served_by` learns where to send them. It holds `net-stack` and no disk.
- `serve` needs two things it does not have:
  - **A list for a program.** Its page is made for people, and lists some 200 names and says how many it left out.
  - **Part of a file.** `read` and `copy` ask for a piece at a time, so a request has to say which piece.
- `serve` answers one request after another, so somebody else's `dir` waits behind a long copy. Asking a piece at a time makes that wait short.

## What has to hold

- **Read only to begin with.** `serve` answers `GET` and `HEAD` and nothing else. Writing to another machine needs to know who is asking, which is a login (`remote`, `utilities/68_remote.md`).
- **The code proves which machine answers, and not who asks.** Anybody on the network can fetch what is served, with or without `secure`. `drives connect` says so when it connects.
- **`http://` is taken and said to be unchecked**, as `download` does.
- **A machine that goes away is said at once**, and no command waits for it without `[q]`. What was read before is not shown as if it were still there.
- A name from the other machine is shown with its control bytes made harmless, and one with `..` or `/` in it is refused: the other machine is not trusted.

## Not decided

- Whether a connection is there again after a restart. `serve secure` makes a new key each time it starts, so the code would no longer match.
- Whether machines find one another, or the address is always typed.
- Whether a machine that is not GodspeedOS can be connected to. An ordinary web server has no list that a program can rely on.
