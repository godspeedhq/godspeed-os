# 218. A machine cannot give its files to another

**Status: OPEN - recorded 2026-12-30, agreed in outline, not started.** `download` and `upload` move a file of any
size to and from a web server, but no GodspeedOS machine can be that server: it takes a PC and a Python script.
`net listen` answers connections (the X201 and the Pi 2 each sent the T630 a line and had it back, 2026-12-30), and
only prints and echoes them.

## The command

The word is `serve`, then a file or a folder, then an optional `for` and a time: a film on its own, or the folder of
films `for 2m`. The shell answers that word with a hint to `net listen` today (its name until 2026-12-27), so the hint
goes when the command is built.

- **A file** is given at `http://<this machine>:8000/<its name>`, for `download` or any browser.
- **A folder** is given with everything under it. Its address answers a page listing what is in it, so a browser can
  click through; one file is fetched by its own address.
- **`for <time>`** takes what `net listen` and `wait` take (`30s`, `5m`, `2h`, `1d`, plain seconds). When it is up no
  new request is taken and a file already on its way is finished. Left out, it serves until `q`. `q` stops at once.
- **It can go to the background:** the notice is `[q] quit   [b] background`, as for a copy. `jobs` then lists it with how
  many files went, `foreground` brings it back and `jobs quit` stops it. A job is a program of its own (`copier` is the one there is,
  `utilities/55_background.md`), so this is a service of its own too, holding `fs` and `net-stack` and nothing else, and not code in
  the shell. `background` in front of the command starts it that way.
- `net listen` takes its time without the word today. It should take `for` as well, so the two read alike.

## What it shows

The first thing on the screen is how to fetch it, ready to type. One file, for two minutes:

```text
serving  big.mkv   2.1 GiB   for 2m
  from GodspeedOS     download http://192.0.2.10:8000/big.mkv
  from a browser      http://192.0.2.10:8000/big.mkv
  from a terminal     curl -O http://192.0.2.10:8000/big.mkv
  anybody on this network can read it: plain http, no password
  [q] quit   [b] background

14:02:11  192.0.2.22  big.mkv   sending  38%   812 MiB / 2.1 GiB   17.2 MiB/s   1m 18s left
```

A folder:

```text
serving  /films   14 files in 3 folders   until you quit
  from a browser      http://192.0.2.10:8000/
  from GodspeedOS     download http://192.0.2.10:8000/<file>
  from a terminal     curl -O http://192.0.2.10:8000/<file>
  anybody on this network can read it: plain http, no password
  [q] quit   [b] background

14:05:40  192.0.2.22  /                the list
14:05:52  192.0.2.22  /old/first.mkv   sent      702.4 MiB   17.0 MiB/s   41s
14:06:31  192.0.2.31  /old/last.mkv    stopped   12.0 MiB of 640.1 MiB - the other end closed it
14:06:50  192.0.2.31  /../keys         refused   outside the folder
```

When it ends:

```text
served  2 files, 714.4 MiB, to 2 machines, in 4m 10s   1 stopped early, 1 refused
```

- One line for each request. The line of a file on its way is redrawn in place, and left as it stands when it ends.
- A name with a space or another character a link cannot hold is written the way the link needs it (`%20`), so what is
  shown can be typed as it is.
- With no address yet there is nothing to type, so it says there is no network and does not start.
- `port <number>` picks another port, as `remote on` does. A port in use is said, with that word.
- In the background the lines go to the job, and `foreground` shows them again with the first block.

## Rules

- **Read only.** Only `GET` and `HEAD` are answered. Sending files TO a machine is another command, with a login.
- **Only what was named.** A request with `..`, or any path outside the folder, is refused and shown.
- **`/` and `/system` are refused**, whole or in part, and so is the file of WiFi keys: a slip would hand out the
  keys to everybody on the network.
- **It says who can read it:** anybody on this network, not encrypted, no password.
- Each request is one line on the screen: what was asked for, how much went, how fast.
- It reads a piece at a time, so its memory does not grow with the file.

- **One at a time.** A second one is refused, saying what is being served, as which job, and how to stop it. Several
  things are shared by putting them in one folder.

## What it is for

An easy way to share files on the same network: read only, and timed when asked. It is not a web server for real
load, and it does not grow into one. One request is answered at a time and the next waits its turn.

## Order

1. One file, with `for`, `q` and `b`.
2. A folder, with its listing page.

Left out until somebody needs it: fetching a whole folder in one command, going on with a broken download, answering
`net speed`, several downloads at once.

## Not known yet

- Whether one request at a time is enough for a browser, which opens several connections.
- How fast it is: the disk's reading and the network's sending are both in the path.

## Measured

A 10 MB file from the T630's disk to a computer on a gigabit switch, 2026-12-30, compared byte for byte:

| | MB/s |
|---|---|
| first, on the core `net-stack` is on | 0.34 |
| `net-stack` serves what waits before it sleeps | about 6.2, on any core |
| `fs` and `block-driver` on core 2, away from the network's two | 7.3 to 8.2 |
| `net-stack` looks every 10 ms for two seconds after a frame for this machine | 9.2 to 10.0 |

The X201 gave 11.1 to 16.0 before the last of these. What limits it now is `backlog/221`.

The lines have headers, and `jobs clear` takes the jobs that are over off the list (`utilities/55_background.md`).
