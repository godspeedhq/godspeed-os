# 140. There is no `upload` utility: a file on this machine cannot be sent to a web server

**Status: OPEN (2026-12-22).** Opened on the operator's word: "there's no "upload" utility (new backlog, create an
upload utility)". Nothing is built yet; this entry is the design to settle first.

## What there is

- **`download`** (`utilities/65_download.md`, `services/godspeed-pm/src/download.rs`) fetches one file over
  `https://` or `http://` and saves it. It is the shape an `upload` would mirror.
- **A POST already exists**, but only inside `net speed`'s upload test: `post` in
  `services/godspeed-pm/src/https.rs` sends `len` bytes, its body written piece by piece by a `fill` callback,
  so a body never has to be held whole. `net speed` fills it with zeroes; nothing sends a file with it.
- **No utility spec, no shell command, no test.** An operator cannot send a file anywhere from the shell.

## What it would be

    upload <file> to <link>

Send one file from this machine's disk to a web server, read from `fs` in `gs::fs::IO_CHUNK` pieces straight
into `post`'s `fill` (no buffering of the file, CLAUDE.md 26.6.1). A card when done, as `download` gives one:
what was sent, where, whether the link was checked (`https`) or `NOT checked` (`http`), the speed, and the
server's answer (its status and the first line of its body).

Where it runs: beside `download` in `godspeed-pm`, which already holds the network, the disk, the clock and the
trusted roots, so it is given no new authority. That is to confirm against its contract before building.

## To settle before building

1. **The method and body.** `PUT <link>` with the file as the body is the plainest, and most simple file servers
   take it; `POST` as `multipart/form-data` is what a browser form sends. One, or both by a word?
2. **What success is.** A 2xx is success; a 3xx on an upload is not followed (a redirected body would be sent
   twice), and is reported. To decide: whether `201 Created`'s `Location` is shown.
3. **Resume.** HTTP has no common way to resume an upload; it needs the server's own protocol (tus, S3-style
   multipart). The first version starts again from the beginning, and the spec says so.
4. **The test.** `osdev test` against a host-side server, as `net speed` uses `speed_server.py`, checking the
   bytes the server received are the file's, a refused upload is named, and a quit with `q` leaves the server
   told nothing more.

**Next step:** the operator's answers to 1 and 2, then the spec `utilities/<NN>_upload.md`, then the build.
