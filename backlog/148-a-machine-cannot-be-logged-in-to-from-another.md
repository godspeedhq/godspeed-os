# 148. A machine cannot be logged in to from another: `remote`, over SSH

**Status: OPEN (2026-12-26).** The library is tried and chosen (2026-12-27, below): an ordinary `ssh` client logs in by key.
`remote` itself is not built.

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

## The trial (2026-12-27): `sunset` is the one

A trial shell, never merged, answered `serve 22` with one login by key and a line of text, and no shell behind it. OpenSSH 10.3
on a PC was the client.

| | VisionFive 2 | QEMU, x86-64 |
|---|---|---|
| The trusted key | logged in, 5 of 5 | logged in |
| Another key | refused | refused |
| No key | refused | not tried |
| A login, start to finish | 89 to 109 ms, under 5 ms of it computing | 173 ms, 78 ms of it computing |

What was agreed: ML-KEM-768 with X25519 (post-quantum), Ed25519 for both keys, ChaCha20-Poly1305. The post-quantum half costs
about 1 ms on the VisionFive, and without it OpenSSH warns at every login, so it stays on.

**The questions it had to answer:**

- **Vector registers on x86: none.** The whole shell holds no vector or AES instruction. The newer crates need their own
  switches in `.cargo/config.toml`: `aes_backend`, `poly1305_backend` and `sha2_backend` set to `soft`, and
  `chacha20_force_soft`. Built without them, as a control, the same scan found thousands.
- **Audit: none found.** `sunset` has a `fuzz` folder and no entry in the RustSec database. The entries for the crates it uses
  that were looked up are all fixed in the versions it takes.
- **Licences: all permitted.** One gap: `sunset-sshwire-derive` 0.3.0 (0BSD) ships no licence file, so `licence_bundle.py`
  refuses a release until its notice is supplied by hand.
- **Size: 143 to 194 KiB of code**, by port: x86-64 144, riscv64 154, aarch64 155, 32-bit ARM 194.
- **Stack: about 50 KiB** at the deepest, by adding the largest frames (the session with its two 4 KiB buffers, then ML-KEM's
  20 KiB). A service has 256 KiB.

Not run on the Pi 2, the Pi 4 or a real x86 machine. It builds for all of them.

## What the trial says about the design

- **A service of its own, not part of the shell.** With `sunset` in it the Pis' shell passes the 1 MiB a live replacement may
  be.
- **Randomness needs one small call.** The library asks for random bytes with no context to ask through. A pool in a global is
  refused by Commandment VI, rightly. `gs` needs a call that takes no context; the source is ungated already. The hook is
  then safe code (`getrandom`'s `extern_impl`, a nightly feature).
- **`gs` cannot say that the other end has gone.** `Conn::recv` answers 0 both for "nothing yet" and for "closed", so a refused
  client held the server for its whole 30 seconds. To be fixed first.
- **The machine's own key** is made once and kept, or a client warns of a changed machine at every login.

## Ed25519 only, and it says so (decided 2026-12-27)

`sunset`'s RSA needs Rust's standard library, so RSA keys are not supported, and nothing pretends otherwise.

- Adding a key of another kind is refused by name, with the command that makes the right one: `ssh-keygen -t ed25519`.
- `remote on` says that it takes Ed25519 keys.
- **The machine cannot report that somebody offered RSA.** The client is told what the server takes and never sends the key. What
  it can say is that the client offered no Ed25519 key.

## The next step

`Conn::recv` first, then the second session's design: where its input and output go, on its own.
