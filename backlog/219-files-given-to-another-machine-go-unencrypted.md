# 219. Files given to another machine go unencrypted

**Status: OPEN - built and tried on the T630 and the Pi 2, 2026-12-30. A real browser is still to be tried on it, and the rules below for names and slow readers.** `backlog/218` gives a file or a folder to
the machines on the same network over plain http, and says so on the screen. Somebody able to watch the network can read it.

## The shape

The word `secure` after the command's own, and nothing else to type: no certificate file, no key, no setup.

- One key and one certificate are made in memory when it starts and kept until it ends: by `q`, by `jobs quit`, or when
  the `for` time is up. Every file and every machine in between gets the same ones, so the code on the screen does not
  change, and going to the background does not end them. A new start makes new ones.
- Neither is ever on the disk. The key goes when the service ends: the kernel clears a dead program's memory before another
  program gets it, so nothing that runs can read it. `q` ends the service at once, so it does no clearing of its own.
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
  what is sent is encrypted, but anybody on this network can fetch it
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
  what is sent is encrypted, but anybody on this network can fetch it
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
  guesser for every guess, which could be done beforehand (below). How many rounds is set by what the slowest board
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
- Every byte is encrypted, so it is slower, most of all on the small boards.

## Measured, 2026-12-30

HP T630 to a PC on the same gigabit switch, 10,000,000 bytes, `curl -k`, every copy compared byte for byte:

| | MB/s |
|---|---|
| `serve` | 8.2, 10.3, 10.0, 8.9 |
| `serve secure` | 5.5, 5.8, 5.6, 5.6 |

A key took 1 ms to make, and its code 281 ms (50,000 rounds). The two ends agreed on their keys in 10 to 30 ms, as `server` counts it.
Of some 1,690 ms for a file, 670 were the disk. Without `-k` curl refuses the machine (error 60), and a request with `http://` is told to use `https://`.

**`download` with the code**, the T630 serving and a Raspberry Pi 2 fetching:

| Given | What it did |
|---|---|
| the right code | fetched all 10,000,000 bytes, four times of five; given on to the PC from there, the bytes were the same |
| one letter wrong | "the code does not match: this is NOT the machine you were given, and nothing was fetched" |
| no code | says to give the one the other screen shows |
| `1234` | says what a code looks like |

200 to 212 KiB/s against 224 and 234 in the clear: the Pi's USB disk took 38 of the 46 s, and decrypting under 6. The fifth broke off after
1.7 MiB, which was not this but `backlog/222`.

**The Pi 2 serving** to the PC: 1.2 MB/s in the clear, 0.85 encrypted. Its key took 19 ms and the code 1,048 ms, so 50,000 rounds stays: about
a second on the slowest board.

**The ThinkPad X201 could do neither end** until 2026-12-31: its processor has no hardware random numbers, and `download` refused, saying so (`backlog/fixed/224`).
It does both now, with the T630 at the other end, 8 MiB: 5.0 MiB/s sending and 8.4 fetching, every byte as it was written, and a wrong code refused each way.

## How strong the code is

Another key with a given code takes about 10^12 tries of 50,000 rounds, 1.6 x 10^17 steps of SHA-256. That is out of reach of somebody in the
house, and not of somebody who can pay for it. Whoever does it can answer in the place of the one that is serving, on the same network, and `download` would not know.

The code was first made from the key alone, so that work could be done once, beforehand, and used against any machine. **Since the same day the
address is part of it**, and `download` puts in the one it connects to: work done for one address is no use against another. Two things remain:

- An address many homes use (`192.168.1.10`) may still be worth the work. A longer code is the answer to that: each two letters more make it a
  thousand times harder.
- A machine reached by an address that is not its own, through a router that forwards, shows a code that never matches. `serve` is for one
  network, where that does not happen, and `download` says so when it refuses.

## Three faults in `serve`, found by a review of 218

- **A request by name is refused (421).** A web page can have its own name point at an address on the reader's network, and a browser there would
  have read what is served and handed it over. `serve` prints an address, and only an address is answered.
- **A reader slower than 10 KiB/s is given up.** One request is answered at a time, so one that took a byte now and then kept every other waiting,
  and held `for 10m` open long past its time.
- **`net-stack` drops the callers nobody claimed when a port is closed.** They kept their places, of which there are four, for as long as they liked.

## Left out

A certificate of one's own, which is what would end the browser's warning. Nobody has asked for it.
