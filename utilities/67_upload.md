# Utility: `upload` - a file from here, sent to a web server

**Status:** Built 2026-12-22 (`backlog/fixed/140`), QEMU-verified (`osdev test upload`) and carded on the Pi 4 over plain
`http://`, by cable and by WiFi. An `https://` upload is carded on the Pi 2, by cable (2026-12-24): 1 MiB, and
the server's SHA-256 matched.

    upload <file> to <link>
    upload <file> to <link> post

Send one file from this machine's disk to a web server, over `https://` or plain `http://`. The file is the body
of one `PUT` to the link, which is what a plain file server takes; `post` sends it as the body of a `POST`
instead (`application/octet-stream`, not a form). `<file>` is relative to the current folder, or absolute.

`download`'s other half (`65_download.md`): the same checks, the same roots, the same progress line.

## What it checks, and what it says it did not

- **`https://`** is checked as `download` checks it: TLS 1.3, the certificate chain to a root in
  `/system/services/godspeed/roots/`, and the server's name. A link that fails a check is sent nothing.
- **`http://`** is sent, and the answer says `NOT checked`: anyone between here and the server could read the
  file or change it.
- **A host that is an IP address** is that address, with no name lookup, as for `download`: `http://` only, since
  a certificate is checked against a name.

## The answer

- **A 2xx is the server taking the file.** Its status is shown (`HTTP 201`, `HTTP 204`, ...).
- **A redirect is not followed.** A body sent to one place and then again to another is two uploads, so the
  answer names the status and where the server pointed, and the operator uploads to that link if they mean to.
- **Anything else** is the server's status, said: `the server answered HTTP 403 - it did not take the file`.

## While it runs

The same progress as `download`: the percentage, the size so far of the whole, the speed so far, about how long
is left, and `[q] quit`, with the bar under them. The file is read from the disk as the connection takes it, a
piece at a time, so a file of any size is sent in the same memory. The bound is `timeout-secs`
(`godspeed config`) with NOTHING moving, never a total.

## Output

A card when it is done:

| key | value | note |
|---|---|---|
| `sent` | the file | its size |
| `to` | the link | `as PUT` or `as POST` |
| `via` | `cable`, `wifi`, or `not said` | the link the connection opened over, as `net-stack` said when it connected, so nobody types `net` to know; the cable always wins, and a switch ends the transfer |
| `checked` | `https`, or `NOT checked` | what that means |
| `answer` | `HTTP <status>` | the server took it |
| `speed` | KiB/s or MiB/s | the bytes and the time, the connection included |
| `disk` | ms | the time spent reading the file, and how many reads, of the whole: the disk's share of the speed |

## What it does not do, recorded rather than hidden

- **No resume and no retry.** HTTP has no common way to continue an upload; that needs the server's own
  protocol (tus, S3-style multipart). A broken upload starts again from the beginning when it is run again.
- **The server's answer body is not shown**, only its status.
- **One file, as a raw body.** No `multipart/form-data`, so a server that takes only a browser form's upload
  refuses it with its status.
- **Not a pipe.** It is an action; its value is the server's answer.

## A server to send to

`scripts/upload_server.py` on a PC on the same network takes a `PUT` or a `POST` to any path, saves nothing
unless asked (`--save <folder>`), and prints what arrived with its SHA-256, so the bytes can be checked
against the file's (`--tls <certificate> <key>` serves `https://`):

    py scripts/upload_server.py                 # port 8081, every address of this PC
    upload notes.txt to http://<that PC>:8081/notes.txt

## Where it runs

In the package manager's program (`services/godspeed-pm/src/upload.rs`), beside `download`, which already holds
what it needs and no more: the disk, the network, the clock and the trusted roots. It sends through the same
connection code as `net speed`'s upload (`services/godspeed-pm/src/conn.rs`).
