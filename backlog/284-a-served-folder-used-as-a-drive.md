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

- **The code proves which machine answers, and not who asks.** Anybody on the network can fetch what is served, with or without `secure`. `drives connect` says so when it connects.
- **`http://` is taken and said to be unchecked**, as `download` does.
- **A machine that goes away is said at once**, and no command waits for it without `[q]`. What was read before is not shown as if it were still there.
- A name from the other machine is shown with its control bytes made harmless, and one with `..` or `/` in it is refused: the other machine is not trusted.

## What others may do: `readonly`, `writeonly`, `readwrite`

One word after the folder, decided 2027-01-01. They are built in this order.

| Mode | What the others can do |
|---|---|
| `readonly` | list and read. This is what it does when nothing is said, as today |
| `writeonly` | put files there, and see nothing: a place to drop things |
| `readwrite` | all of it, deleting too |

<!-- doc-command-ok: a design, nothing of it is built -->
```
gsh> serve secure /inbox writeonly max 2GiB for 2h
serving  /inbox   writeonly   max 2 GiB   for 2h   encrypted
  others can drop files here, and cannot see what is in it
TIME      FROM          FILE         STATE      SIZE       TOTAL
14:02:11  192.0.2.22    beach.jpg    received   3.1 MiB    3.1 MiB of 2 GiB
14:05:40  192.0.2.31    film.mkv     refused    2.4 GiB    only 1.9 GiB left
```

- **`max <size>` is for everything written in that one share**, all machines together. Without it: half of what is free, said when it starts. With `readonly` it is refused, since nothing comes in.
- A file's room is set aside when it begins, so two at once cannot pass the limit. One whose size was not said is stopped at the limit, and what came of it is deleted.
- A full share goes on and refuses files. It does not end.
- **The limit and what is left are shown only on the machine that shares.** The others are told that there is no room for their file, with no number in the message or in the answer. Somebody who tries many
  sizes can work it out roughly, which is accepted.
- **`writeonly` never replaces a file.** When the name is taken both are kept, and the new one is saved as `beach-2.jpg`. The sender is not told: a refusal would say that the name is there.
- **`readwrite` needs a password and `secure`.** The code will not do: `download` works it out from the certificate, which everybody who connects is sent. So a second secret is made when it starts and shown
  there, to be passed on by hand.

## Coming back after a restart

Decided: it is tried again with the address and the code that were saved, and is connected only if the code still matches. Otherwise it is said, and nothing is connected. `serve secure` makes a new key each
time it starts, so this is for the machine that connects being restarted, not the one that serves.

**When the other machine goes while somebody is on it**, they are put back at `gsh>`, and the command that found it out does nothing. Run on this machine's own disk instead, `delete old.txt` would delete
another file. The rest of a `;` line is not run either.

## Finding machines, and other servers

- **Both ways:** a search says who is serving, and an address can always be typed. To be found is not to be trusted, and the code is still asked for.
- **A server that is not GodspeedOS may be connected to**, if it can list a folder. Ordinary web servers have no standard way to. WebDAV (RFC 4918) is one. If `serve` used it too, its list for a program would
  be that, and other systems might open the folder as a drive. To be looked into first: how much of it that takes, and which systems accept a certificate they do not know.
