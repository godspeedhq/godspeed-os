# Utility: `download` - a file from a web server, saved here

**Status:** Built 2026-10-18, QEMU-verified (`osdev test download`). No hardware card yet.

    download <link>
    download <link> to <file>
    download <link> code <code>
    download serial <bytes> to <file> [unpack <bytes>]

Fetch one file over `https://` or plain `http://` and save it to this machine's disk. With no `to`, it is saved
in the current folder, named from the link's last part (`https://example.com/a/file.zip` becomes `file.zip`); a
link that ends in `/` is saved as `index.html`. `to <file>` names it instead, relative to the current folder or
absolute.

## What it checks, and what it says it did not

- **`https://`** is checked as everything on this machine is: TLS 1.3, the certificate chain to a root in
  `/system/services/godspeed/roots/` (the same roots `godspeed` uses - one trust store, not two), and the
  server's name. A link that fails a check is not downloaded, and the answer says which check failed.
- **`http://`** is taken, and the answer says `NOT checked`: nothing proves the bytes are the ones the server
  sent, and anyone between here and there could have changed them.
- **A host that is an IP address** (`http://192.168.4.40:8000/file`) is that address: no name server is asked
  (since 2026-10-24; a resolver answers "no such name" for one, so such a link used to fail). An `https://` link
  by address is refused before anything is sent, unless it comes with a code: the certificate is checked against a DNS name, and there is none.
- **`code <code>`** is for another GodspeedOS machine's `serve secure` (`utilities/71_serve.md`), whose screen shows the whole command. That code
  takes the place of the roots and the name: the key in the certificate must have it, and must have signed this connection. Nothing is fetched from a
  machine that does not match. Small letters will do, and the dash is optional. It needs no clock, and follows no redirect. The code goes only with
  `https://`.
- **Redirects** are followed, up to five. A link that began `https://` and is redirected to `http://` is
  refused: a link that looked checked never quietly becomes one that is not. Typing the `http://` link yourself
  is the way to take it.

## The file

Written as `<file>.partial` and renamed only when its last byte is in, so a file at `<file>` is always a whole
one. A download that fails deletes its partial. One that is ended with `q` leaves it, and the next download to
the same file deletes it first. An existing file is never replaced: delete it, or name another with `to`.

## While it runs

The same progress as `godspeed fetch`: one line of words - the percentage, the size so far of the whole
(`2.0 / 9.5 MiB`), the speed so far (`KiB/s` or `MiB/s`, the units the sizes use), about how long is left
(`about 45 s left`, `2 min 5 s`, `1 h 3 min`; `done in ...` at the end) and `[q] quit` - and the bar on its own
line under them, as wide as the console. Nothing ends a download that keeps arriving: the bound is
`timeout-secs` (`godspeed config`) with NOTHING moving, never a total.

## With no network: `download serial`

A machine whose network chip has no driver cannot fetch the driver. It can take a file over its serial console, from
the PC at the other end:

    py scripts/board_console.py put driver-0.1.0.gsp

That counts the bytes, types `download serial <bytes> to /users/default/driver-0.1.0.gsp` and sends the file (`--to` names another
place). Both ends show a bar. The machine is told the size first because that is how it knows how far along it is and when it has the whole file.
Every way that script reaches a machine carries it: a cable, or Intel AMT over the network.

The file goes as lines of text, `<offset> <base64> <crc32>`, 96 bytes of it in each. The machine answers each with how much
it has, `+4896 of 44441`. The script sends eight lines ahead of the answers, since one answer can take 0.15 s, and `--ahead 1` waits for
each. A line that arrives damaged is not answered, and one that comes after a gap is answered with where the gap begins, so the script goes
back to it. The file is `<file>.partial` until its last byte is on the disk, and `q`, or
30 seconds of silence, leaves nothing. Lines still on their way then are dropped, not run at the prompt. The checksums find damage on the wire; who made the file is another question,
which a package's signature answers.

**Packed on the way.** The script packs the file first (DEFLATE, the packing inside `gzip`) when that makes it smaller, and adds
`unpack <bytes>`, its real size. A driver package is about two fifths of its size packed. The machine keeps what comes in the
`.partial`, then unpacks it through 11 KiB of memory whatever the size, and keeps the result only if it is exactly the size that was
said. A repeat may reach back 4 KiB (`zlib`'s window bits 12); a file packed to reach further is refused.

A machine that a program types at by itself needs nothing from this repository: the lines are all there is to it.

## Output

A card when it is done:

| key | value | note |
|---|---|---|
| `saved` | the file | its size |
| `from` | the link it came from | `as typed`, or how many redirects from the one typed |
| `via` | `cable`, `wifi`, or `not said` | the link the connection opened over, as `net-stack` said when it connected, so nobody types `net` to know; the cable always wins, and a switch ends the transfer |
| `checked` | `https`, `the code matches`, or `NOT checked` | what that means |
| `speed` | KiB/s or MiB/s | the bytes and the time, the connection included |
| `time` | where the time went: `network`, `decrypt`, `disk` and `screen`, in ms | how many reads of `net-stack` it took, and how many found nothing yet, with the time they waited (a read that finds nothing yields and asks again, and parks for a tick once 2 ms of that has found nothing, so the count is of reads, not of pauses). `https://` only; the network and decrypt figures include the handshake, and the name lookup, the connect and the sends are in none |

## What it does not do, recorded rather than hidden

- **A server must say how large the file is** (`Content-Length`). `fs` sizes a file before it is written and has
  no append, so a page built as it is sent, with no length, is refused with that reason. Static files nearly
  always say.
- **Certificates must be ECDSA** (P-256 or P-384), which is all this machine's TLS checks. Many sites still use
  RSA certificates, and a download from one is refused, saying so. RSA is a change to the TLS library.
- **No resume and no retry yet.** A download that breaks starts again from the beginning when it is run again.
  A connection does not survive the machine's address changing - pulling the cable when the radio is on another
  network, for one - on any system; resuming is what will make that cheap, and it is the next step.
- **HTTP and HTTPS only:** no FTP and no other protocol (agreed 2026-10-18).
- **Not a pipe.** It is an action; its value is the file. `read` the file to pipe it.

## Where it runs

In the package manager's program (`services/godspeed-pm/src/download.rs`), which already holds what it needs and
no more: the network, the disk, the clock and the trusted roots. It touches nothing of the package store and is
given no authority the package manager did not already have. `wget` and `curl` answer `try download`.
