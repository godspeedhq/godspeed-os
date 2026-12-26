# 148. A machine cannot be logged in to from another: `remote`, over SSH

**Status: OPEN (2026-12-26): a direction, nothing built.** For after v1. Its first step is the trial below.

## What is missing

The shell is reached by the machine's own keyboard and its serial line, and no other way. `serve` answers a TCP
connection and echoes what it is sent (`utilities/49_serve.md`); it starts no shell.

## The direction

- **A utility named `remote`** (`serve` is taken): `remote on` says the address to connect to, `remote off` ends it.
- **SSH, not a protocol of our own**, so any computer connects with the `ssh` it already has.
- **Keys before users.** Logging in needs to know who is asking, not accounts: a list of trusted public keys, as
  `godspeed trust` keeps for publishers. Until there are users a trusted key is the one operator. With users
  (`docs/filesystem-layout.md` 9), a key belongs to one and its session is given that user's capabilities.

Rules it starts with:

1. Off until someone at the machine turns it on.
2. Never without encryption, and never without a key. No passwords.
3. A remote session is given less than the local one: no disk erase, shutdown or reboot unless granted.
4. The local screen says when somebody is connected.

## What it needs

| Piece | Today |
|---|---|
| Accepting a connection | There: `Net::listen` in `gs`, carded with `serve` on the T630 |
| A second terminal session | **Not there, and the hardest part.** The kernel has one console input ring with one reader (`docs/console-service.md` 5a), so a second shell needs its input and output to be capabilities to something else: here, the connection |
| Encryption, and proof of who is who | `lib/tls` is a client, never a server |
| Trusted keys | The pattern exists, for packages |

## The library to try first: `sunset`

Read on crates.io and in its README on 2026-12-26, none of it built or run here. Version 0.6.0, 0BSD, a client and a
server. The core is `no_std` with no allocator (CLAUDE.md 26.6.1) and forbids `unsafe`; login by public key,
ed25519 included; about 13 KB of memory for each session, by its author's figure for a Pico W.

Looked at and not chosen: `zssh` 0.5.0 (MIT), a small embedded server, is the fallback and was not read further.
`russh` 0.67.1 (Apache-2.0) is the general-purpose library; that it needs an async runtime and a heap is expected,
not checked.

**Not known, and to be answered by the trial:**

- **Whether its ciphers stay off the vector registers.** The x86 kernel does not save them across a context switch, so
  `.cargo/config.toml` forces portable code for `lib/tls`'s crates. `sunset` takes newer major versions of several,
  and ChaCha20 and Poly1305 besides, so each needs its own answer.
- **Whether it has been audited.**
- **The licences of what it brings**: 19 crates it always needs, before theirs. `scripts/licence_bundle.py` decides.
- **The image size and the stack it needs** on each port.

## The next step

A trial that decides whether `sunset` is the one: build it for all four ports, then accept one login by key in QEMU
from an ordinary `ssh` client, with no shell behind it. The second session is designed after that, on its own.
