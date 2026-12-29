# 140. There is no `upload` utility: a file on this machine cannot be sent to a web server

**Status: CLOSED (2026-12-22), carded on the Pi 4.** Opened on the operator's word: "there's no "upload"
utility (new backlog, create an upload utility)", and built on "a quick win, create the upload utility please and
we can move that to fixed when done". What was decided is under **Built**, and each card under its own heading.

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

## Built (2026-12-22)

`upload <file> to <link> [post]`, spec `utilities/67_upload.md`, in `services/godspeed-pm/src/upload.rs`. The
four questions were settled as follows (my choices, made to get it built; each is easy to change):

1. **`PUT` by default, `POST` by the word `post`.** Both send the file as a raw `application/octet-stream` body.
   `multipart/form-data` is not built: a server that only takes a browser form refuses it, with its status.
2. **A 2xx is success**, and the card shows its status. A redirect is reported with where it pointed and is not
   followed. Neither `201`'s `Location` nor the body's first line is shown, only the status: the smallest honest
   answer, and the spec says so.
3. **No resume**, in the spec under what it does not do.
4. **The test** is `osdev test upload`, against the new `scripts/upload_server.py` (also the server for a PC on
   the operator's network). 11 checks pass: PUT and POST each deliver every byte with a matching SHA-256 (1 MiB
   plus 1234 bytes, a pattern rather than zeroes); a 403 is named and shows no success card; a missing file, a
   non-http link and a bad command are each refused. **Not checked by the suite:** `q` mid-upload. The harness
   cannot press a key at the right moment, so that is the card's to show.

**One sender of a body, not two.** `net speed`'s two kinds of connection (plain and TLS, the `Http` trait) moved
from `speed.rs` to `services/godspeed-pm/src/conn.rs`, and `post` takes its method. So `upload` and `net speed`'s
upload send a body by the same code. `osdev test net-speed` still passes, 16 of 16.

**No new authority.** `godspeed-pm` already holds `fs` (download writes files), the network, the clock and the
roots; its contract is unchanged.

**A security review of the test server** (`eac72cf5`): with `--save`, a name that is not plain letters, digits,
`.`, `_` and `-` is refused, which rules out a drive, folder or device name. The file is made exclusively and
published by a link, so nothing is replaced. A path is printed with escapes, and an early refusal closes its
connection.

## The first card (Pi 4, `bee4bd57`, image `03bb748e...`, 2026-12-22 12:03)

Every upload was taken, plain http to `scripts/upload_server.py` on the PC (`build/serial_output.log`):

| link | file | answer | upload | download of the same file, same link |
|---|---|---|---|---|
| radio | `/t.txt`, 5 B | HTTP 201 | - | - |
| radio | `/big.bin`, 9.5 MiB | HTTP 201 | 245 KiB/s, 39 s | 1.7 MiB/s |
| cable | `/t.txt` | HTTP 201 | - | - |
| cable | `/big.bin` | HTTP 201 | 404 KiB/s, 24 s | 2.0 MiB/s |

The cable switch at 12:09:52 was followed as backlog/fixed/139 built it, and the next upload went over the cable.
**Not run:** `q` part way.

**404 KiB/s on a cable that carried `net speed`'s upload at 1.7 MiB/s** (backlog/fixed/139) is this utility's,
because `net speed` sends zeroes and reads no disk. The connection asks `fill` for 4 KiB and `read_at` gives at
most `IO_CHUNK`, 3556 bytes. So every piece took two reads, and every read after the first started off the
disk's 508-byte blocks. **Fix (built):** `fill` hands out pieces from a staging buffer of one `IO_CHUNK`,
refilled by one whole, aligned `read_at`: one read per 3556 bytes, every one aligned. `osdev test upload` still
passes 11 of 11 with the digests matching. QEMU's rate did not move (0.2 MiB/s before and after, its network the
bound there), so only the card can say what it bought.

## The second card (Pi 4, `80c3cf13`, image `0c8668dc...`, 2026-12-22 12:35)

Again every upload was taken, HTTP 201. The staging buffer bought little:

| link | upload, before | upload, after | download, same boot |
|---|---|---|---|
| cable | 404 KiB/s | 459 KiB/s, then 404 KiB/s | 2.2 and 2.8 MiB/s |
| radio | 245 KiB/s | 327 KiB/s | 1.4 MiB/s |

**Not run again:** `q` part way. (At boot `block-driver` was restarted to be given the USB disk, and `fs` said
storage was unavailable for half a second and then recovered. That is the Pi 4's usual order and loud,
not this change.)

**Measured, not guessed: the card now has a `disk` row**, the time spent in `read_at` and how many reads, of
the whole. In QEMU (`osdev test upload`) it reads **2977 ms of 5144 ms, 296 reads, about 10 ms each**: the file,
not the network, is most of the time there.

**What it points at, to be confirmed by the card's `disk` row:** `fs`'s `read_at`
(`services/fs/src/main.rs`) walks the path and then reads its data **one 512-byte block per block-driver
request**, so about 8 round trips per 3556 bytes, each a USB mass-storage command on the Pi 4. `fs` already has
`block_read_run` (one request for up to `READ_RUN_MAX`, 7, blocks), used only by the bitmap rebuild. That is where
the same lesson was learned on the Pi 2 on 2026-10-27, when single-block round trips were most of a `check`. A
`read_at` that reads its contiguous stretch with one run would make 2 requests per chunk where it makes 8. That
is a change to `fs`, which every reader on every board goes through, so it waits for the card's number.

## The third card (Pi 4, `897d21ea`, image `90098a17...`, 2026-12-22 13:11)

- **The `disk` row confirmed it:** by cable, 470 KiB/s, and **15,331 ms of 20,761 ms in `read_at`**, 2813 reads at
  5.5 ms each. The other 5.4 s carried 10 MB, about 1.8 MiB/s, which is what the cable carries.
- **`q` works.** At 14% `godspeed-pm` ended and the prompt came back. `fs` then said once that its reply to the
  gone reader failed, which is loud and correct.

**Fix (`2210686b`):** `fs`'s `read_at` reads each stretch of consecutive data blocks with `block_read_run` (up to
7 per request), checks every block's CRC (`data_crc_ok`, shared with `data_read`), and reads a run that did not
arrive whole block by block. In QEMU the disk's share fell from 2977 ms to 1034 ms for the same 296 reads.
`fs-corrupt` passes 14 of 14 (a bad block is still refused), `fs-frag` 11 of 11, `fs-large` 1 of 1, and
`osdev test upload` 12 of 12. Run later the same day, all passing: `fs-window`, `fs-restart`,
`file-cap`, `fs-scrub`, `fs-ioretry`, `fs-cache`, `fs-twoclient`, and `download` (14 of 14, with its `via` row).
`files` passes 269 of 270, every file check among them, once the scripts it types were quoted (`477eb0d7`: the
prompt has run gsh itself since `1e5ac149`). The one failure is not this change's: after a storm that killed
`hw-enumerator` while the supervisor was starting `block-driver`, the driver was started with no PCI device and
nothing gave it one later, so storage stayed down. It passed in the run before; the supervisor code is
`ea2a18f4`'s (2026-12-14, in v0.33.0). Put to the operator, not fixed here.

**On the operator's word, a `via` row on `upload`'s and `download`'s cards** ("what it used (wifi or ethernet
cable) ... That way, I don't need to be typing net to make sure"). net-stack already asks `nic-driver` which link
carries the frames on every connect, so the connect answer now passes it on (`[1, via]`).
`gs::net::Stream::link()` is new (`aa40ba3f`), and no authority was added. `osdev test upload` checks it
says `cable` on QEMU's e1000, and `osdev test net-speed` still passes 16 of 16.

## The fourth card (Pi 4, image `2b7a021b...`, 2026-12-22 16:38): done

| run | `via` | speed | `disk` |
|---|---|---|---|
| upload 9.5 MiB | cable | 926 KiB/s (470 before) | 5343 of 10543 ms (15331 of 20761 before) |
| upload 9.5 MiB, cable pulled | wifi | 626 KiB/s (327 before) | 5110 of 15577 ms |
| download 9.5 MiB | wifi | 1.2 MiB/s | - |
| download 9.5 MiB, cable back in | cable | 2.1 MiB/s | - |

- **A disk read costs 1.9 ms where it cost 5.4**, for the same 2813 reads. Uploads run at twice the speed.
- **`via` was right each time**, with the cable out and back in.
- Both uploads were answered HTTP 201, which `scripts/upload_server.py` sends only once the whole body has arrived.

## What is not shown

- **An `https://` upload on a card: shown since, on the Pi 2 by cable (2026-12-24).** 1 MiB, answered HTTP 201, the
  server's SHA-256 the file's; before its root was trusted the same server was refused and sent nothing. 272 KiB/s, half
  of it reading the stick. In QEMU since 2026-12-23 (`osdev test upload`): PUT and POST arrive whole over
  TLS 1.3 with matching SHA-256s, and a server whose certificate reaches no trusted root, or is for another name, is
  sent nothing.
- **The digest on this entry's cards.** The SHA-256 match is QEMU's; the server's own lines were not kept from them.
- **The disk is still half of a cable upload**: one `read_at` at a time, each waited for.
