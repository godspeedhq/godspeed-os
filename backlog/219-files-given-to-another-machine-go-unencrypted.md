# 219. Files given to another machine go unencrypted

**Status: OPEN - recorded 2026-12-30, an idea agreed in outline, after 218.** `backlog/218` gives a file or a folder to
the machines on the same network over plain http, and says so on the screen. Somebody able to watch the network can read it.

## The shape

The word `secure` after the command's own, and nothing else to type: no certificate file, no key, no setup.

- One key and one certificate are made in memory when it starts and kept until it ends: by `q`, by `jobs quit`, or when
  the `for` time is up. Every file and every machine in between gets the same ones, so the code on the screen does not
  change, and going to the background does not end them. A new start makes new ones.
- Neither is ever on the disk. The service overwrites the key as it ends, and the kernel clears a dead program's memory
  before another gets it.
- TLS 1.3 agrees a new secret for each connection, so traffic recorded today cannot be read later with the key.
- It needs the hardware's random numbers, as `remote on` does, and refuses without them.

## What it shows

The command is 218's with one word more: `secure`, then the file or folder, then `for 2h` if wanted. The person is told nothing about
certificates and asked nothing. The first thing on the screen is how to fetch it, each line ready to copy. One file, for two hours:

```text
serving  big.mkv   2.1 GiB   for 2h   encrypted
  from GodspeedOS     download https://192.0.2.10:8443/big.mkv code 7KQ4-M2XD
  from a browser      https://192.0.2.10:8443/big.mkv
                      it warns that it does not know this machine: choose to go on
  from a terminal     curl -k -O https://192.0.2.10:8443/big.mkv
  only download with the code checks that it is this machine that answers
  nobody can read it on the way, but anybody on this network can fetch it
  [q] quit   [b] background

14:02:11  192.0.2.22  big.mkv   sending  38%   812 MiB / 2.1 GiB   17.2 MiB/s   1m 18s left
```

A folder:

```text
serving  /films   14 files in 3 folders   for 2h   encrypted
  from a browser      https://192.0.2.10:8443/
                      it warns that it does not know this machine: choose to go on
  from GodspeedOS     download https://192.0.2.10:8443/<file> code 7KQ4-M2XD
  from a terminal     curl -k -O https://192.0.2.10:8443/<file>
  only download with the code checks that it is this machine that answers
  nobody can read it on the way, but anybody on this network can fetch it
  [q] quit   [b] background
```

When the two hours are up:

```text
served  2 files, 714.4 MiB, to 2 machines, in 2h   the key is gone, and the code no longer works
```

On the other GodspeedOS machine, the right code and then a wrong one:

```text
checked  the code matches: this is the machine you were given
```

```text
refused  the code does not match: this is NOT the machine you were given, and nothing was fetched
```

## How the other machine knows it is this one

Nobody has seen the certificate before, so its fingerprint is on the screen as a short code:

- **`download` takes the code** and refuses a certificate that does not match it. The screen shows the whole command, code
  included. This also lets it fetch from an address, which it does over plain http only today.
- **The code is eight characters** (40 bits), in two groups of four. It is not a plain cut of the fingerprint: somebody could then make
  certificates until one matched. It is taken after tens of thousands of rounds of hashing, which this machine does once, `download` once, and a
  guesser for every guess, with only as long as one `serve` runs to do it in. How many rounds is set by what the slowest board
  does in about a second. Four or six characters would need a password-based key exchange, which is more security code.
- **curl is given `-k`,** which goes on without knowing the machine, as passing the browser's warning does. The file is encrypted on
  the way and the sender is not checked, and the screen says so. curl can check: `--pinnedpubkey` with the key's SHA-256, tried
  2026-12-30 on curl 8.13 and 8.21 for Windows (the right key fetches, a wrong one stops with error 90). That line is over a hundred
  characters, which nobody types, so it is not shown until somebody writing a script asks for it.
- `download` has no such word today: `code` is new, with this.
- **A browser shows its warning page.** The fingerprint can be compared with the screen and the warning passed. Not
  compared, it keeps a listener out and not somebody pretending to be this machine. The screen says that.

It says who is sending, not who is asking: anybody on the network can still fetch the file.

## What it costs

- `lib/tls` is a client only. The answering half of the handshake, signing with ECDSA P-256 and writing a certificate are
  new security code, to be held to published test vectors and to other people's clients, as the client half was.
- Every byte is encrypted, so it is slower, most of all on the small boards. To be measured.

## Left out

A certificate of one's own, which is what would end the browser's warning. Nobody has asked for it.
