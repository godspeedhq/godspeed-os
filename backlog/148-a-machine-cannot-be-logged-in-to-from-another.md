# 148. A machine cannot be logged in to from another: `remote`, over SSH

**Status: OPEN (2026-12-26).** The library is tried and chosen (2026-12-27, below): an ordinary `ssh` client logs in by key.
`remote` is built and logs in on the VisionFive 2, the Pi 2 and the T630 (2026-12-28), in test images only. The Pi 4 is owed.

## What is missing

The shell is reached by the machine's own keyboard and its serial line, and no other way. `serve` answers a TCP
connection and echoes what it is sent (`utilities/49_serve.md`); it starts no shell.

## The direction

- **A utility named `remote`**: `remote on` says the address to connect to, `remote off` ends it.
- **SSH, not a protocol of our own**, so any computer connects with the `ssh` it already has.
- **Keys before users.** Logging in needs to know who is asking, not accounts: a list of trusted public keys, as
  `godspeed trust` keeps for publishers. Until there are users a trusted key is the one operator. With users
  (`docs/filesystem-layout.md` 9), a key belongs to one and its session is given that user's capabilities.

Rules it starts with:

1. Off until someone at the machine turns it on.
2. Never without encryption, and never without a key. No passwords.
3. A remote session is given what the local shell is given, until there are users (decided 2026-12-27; it was to be given less).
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

Run on the Pi 2 and the T630 since (below). Not run on the Pi 4.

## What the trial says about the design

- **A service of its own, not part of the shell.** With `sunset` in it the Pis' shell passes the 1 MiB a live replacement may
  be.
- **Randomness needs one small call.** The library asks for random bytes with no context to ask through. A pool in a global is
  refused by Commandment VI, rightly. `gs` needs a call that takes no context; the source is ungated already. The hook is
  then safe code (`getrandom`'s `extern_impl`, a nightly feature).
- **`gs` cannot say that the other end has gone.** `Conn::recv` answers 0 both for "nothing yet" and for "closed", so a refused
  client held the server for its whole 30 seconds. `peer_done`, on both kinds of connection, tells them apart now.
- **The machine's own key** is made once and kept, or a client warns of a changed machine at every login.

## Ed25519 only, and it says so (decided 2026-12-27)

`sunset`'s RSA needs Rust's standard library, so RSA keys are not supported, and nothing pretends otherwise.

- Adding a key of another kind is refused by name, with the command that makes the right one: `ssh-keygen -t ed25519`.
- `remote on` says that it takes Ed25519 keys.
- **The machine cannot report that somebody offered RSA.** The client is told what the server takes and never sends the key. What
  it can say is that the client offered no Ed25519 key.

## The commands (decided 2026-12-27)

| Command | What it does |
|---|---|
| `remote` | on or off, the address, the port, the trusted keys, who is connected |
| `remote on` [`port 2222`] | starts it, on port 22 unless told otherwise, and keeps it on after a reboot |
| `remote off` | stops it, ends the sessions, and keeps it off |
| `remote keys` | the trusted keys: name, fingerprint, when added |
| `remote keys add <key or file>`, `remote keys remove <name>` | adds one, removes one |
| `remote config`, `remote config edit` | the settings, shown or in the editor, as `net speed config` does |

- **Not `ssh`.** That word means connecting out to another machine, and is kept for a client.
- **`remote` is a service**, so the prompt comes back at once. With no trusted key and nobody at the machine to approve one, it
  does not listen.
- **Its files are in `/system/services/remote/`:** the machine's own key, the settings, and the trusted keys, one to a line in
  the form of an OpenSSH `.pub` file. A line that is not an Ed25519 key is refused with its number and the reason.
- **The first key is approved, not typed.** The client connects, the machine shows the key's fingerprint and asks `trust it?
  [y/N]` on its own screen, and the client connects again. It asks only for a few minutes after `remote on`; later an unknown
  key is refused and nobody is asked.

**Recorded limitations (CLAUDE.md 26.7):**

- A remote session has the whole of the shell's authority, so whoever holds a trusted key can erase the disks, shut the machine
  down and trust more keys. The reason is a machine with no serial line, worked on from another. It is to be narrowed when
  there are users.
- Anything that can write to `/system` can add a trusted key, as it can replace the packages' trust record (CLAUDE.md 14.1).

## What it is first for: a laptop with no serial line

Boot Godspeed on it, format its drive, join the WiFi, `remote on`, and do the rest from another machine. What that needs
besides this entry, found by searching the source on 2026-12-27:

- **No driver for a PS/2 or I2C keyboard**, which is what most laptops have built in. A USB keyboard works.
- **No driver for an NVMe drive.** `block-driver` has AHCI, USB storage and the SD card. So the first one is an older laptop with
  a SATA drive, its controller set to AHCI.
- **A new kernel or supervisor cannot be put on from afar** (`backlog/150`). Services can, on a development image.
- **A kernel panic is shown on its screen alone.**

## The second session (agreed 2026-12-27)

Two services: `remote`, which holds the connection and the keys, and `remote-shell`, the shell's own program started under a
second name.

```
the other machine  <- SSH ->  net-stack  <->  remote  <- IPC ->  remote-shell
```

- **No kernel change.** The kernel has one keyboard ring with one reader, and it stays the local shell's. A remote shell never
  touches it: it asks `remote` for keys and hands `remote` its output, as messages.
- **The shell needs one thin layer.** What it prints goes through four functions of `gs::io`, and it reads keys by two calls,
  in 47 places. The layer sends both to the console or to `remote`, chosen once at the start.
- **`remote-shell` asks, `remote` answers.** Every exchange is a request from the shell, so neither side can block the other
  (CLAUDE.md 8.9). To wait for a key it asks with a deadline and asks again. `[q]` is the same question with no wait.
- **`remote` holds no privilege.** The supervisor starts both. The authority of a session is `remote-shell`'s, the same as the
  local shell's. Whoever controls `remote` controls what is typed there, as with a keyboard driver (CLAUDE.md 6.4).
- **`remote-shell` serves one login and ends with it**, and the supervisor starts the next one to wait, so nothing of one session is left for the next. The local shell, and
  the screen, are not involved.
- **One command can be given after the address** (`utilities/68_remote.md`), and its output alone comes back, with no log lines in it. This is what a script
  or an agent needs.

What the first version does not do, each refused by name:

- More than one session at a time.
- `observe`, `chaos` and installed apps, which write to the machine's own screen themselves. That includes `observe now`,
  which an earlier version of this page said would work.
- `ask` and `godspeed`, whose services are wired to answer `shell` and no other.

**Found while building it:**

- The SDK's own waits read the keyboard for `q`, past the layer. They now ask the command's watch for the key.
- Each shell empties its scratch folder at first use, so two shells on one folder would take each other's files. Each has its own.
- The kernel allows six send peers, and `remote-shell` needs `remote` as well, so it is not given `console`, which it does not
  draw on.

- **A caller is not told when `remote` itself dies.** `net-stack` lets a dead program's connection go without a word to the other
  end (`release_unheld` in `services/net-stack/src/tcp.rs`), so the caller's terminal waits until its own side gives up. To be
  settled with SSH, which can ask whether the other end is alive.

To settle: one program used by both shells at the same moment (the second is told it
could not be started).

## The next step

The order, each step tested before the next:

1. The layer in the shell, with nothing else changed: the whole shell suite must pass as before. **Built 2026-12-27**
   (`services/shell/src/term.rs`): 1105 prints and every key read go through it, and `scripts/quit_wait_check.py` refuses one that
   does not.
2. `remote-shell` against a plain test service in place of `remote`, in QEMU. **Built 2026-12-27.**
3. `remote` with `sunset`, one trusted key from a file, then `remote on`, `off`, `keys` and `config`. **Built 2026-12-28**
   (`utilities/68_remote.md`): `osdev test remote-shell` 47 of 47 in QEMU, and the VisionFive below.
4. Approving a key at the screen, and coming back after a reboot. **Built 2026-12-28**, and passed
   in QEMU (62 of 62) and on the VisionFive 2 at `71892474` (21 of 21). The
   question is asked by a command, `remote keys wait <name>`, and not by `remote on` as first agreed: an unknown caller then
   never puts a question over what somebody is typing.

## `remote` on the T630 (2026-12-28)

The image of `7ffd944c` with `remote` in it, booted from the network, by cable: `py scripts/board.py x86 --development --remote`,
a flag the x86 build did not have until now. Approving a key at the screen: 21 of 21. Logging in from OpenSSH: every check
passed, `edit`, a pipe, a stranger refused and a window that changes size among them. After a reboot it was still on and let the
same key in. The key was then removed and `remote` turned off.

| Measured on the T630 | |
|---|---|
| One command, connection to end | 360 to 982 ms, ten times |
| A typed key coming back, on average | 42 ms |
| 29,965 bytes of output | 0.1 s |
| Memory of `remote-shell` | 1,253,376 bytes |
| Memory of `remote` | 491,520 bytes |

## `remote` on the Pi 2 (2026-12-28)

At `0d49442e`, by cable, `py scripts/board.py pi2 --development --remote`. Approving a key at the screen: 21 of 21, as on the
VisionFive. Logging in from OpenSSH: every check passed.

| Measured on the Pi 2 | |
|---|---|
| One command, connection to end | 570 to 910 ms, ten times |
| A typed key coming back, on average | 59 ms |
| 33,290 bytes of output | 0.8 s |
| Memory of `remote-shell`, idle and during a login | 1,191,936 bytes |
| Memory of `remote` | 536,576 bytes |

**Memory is not the limit there; the size of the image is.** The board has about 913 MiB free. But everything in the kernel's
file must end below 0x3ff000 (`kernel/kernel-arm.ld`), the ordinary development image had about 140 KiB left, and `remote` is
260 KiB. It did not link. The supervisor now carries each service's segments packed, without the page gaps a linker leaves in a
file (`osdev/src/trim_elf.rs`), and the image with `remote` is 3,906,880 bytes, about 245 KiB under the limit. `osdev test
identity` passed 25 of 25 and `osdev test remote-shell` 62 of 62 on images packed this way. Since
2027-01-01 the limit is about 7.5 MB and the kernel itself is not counted in it (backlog/fixed/279).

Also found: no Pi image had built since `chaos-work` was added, which neither Pi's build list named.

## `remote` on the VisionFive 2 (2026-12-28)

The image at `53c7034e`, booted from the network, and OpenSSH 10.3 on a PC. Three logins read in the log took 89, 97 and
281 ms from the call to being logged in; a whole one-command `ssh` takes about a second.

- **Works:** a prompt, `status`, 33 KB of the boot record in 0.2 s, a pipe, `edit`, `exit`; a typed key comes back in 53 ms on average.
- **Refused:** a key that is not trusted.
- **After a reboot:** still on, with the same key of its own, and it logs in.
- **Fails: one command with the caller's input closed**, which is how a script runs `ssh`. 11 of 11 printed nothing; with the
  input open, 6 of 6 printed the answer. The QEMU test keeps the input open, so it did not see this.
- **Fails: `ssh` ends with 255** in every case, "closed by remote host".

**Both are `sunset` 0.6.0's**, read in its source. It answers the end of the caller's input with the end of its own output
(in its `channel.rs`), so everything after that is thrown away by the caller, and `channel_done` sends no close.

**Its author has fixed both since, unreleased**: `mkj/sunset` at `5f433a7ab7f44a17cef61fe96c06edee25513e59` (2026-12-07) no longer
sends the end of its output there, and adds a close, a command's result and the caller's window size, at
login and when it changes. That would also end asking the terminal for its size. `remote` is now built with a commit a little before that one (`backlog/fixed/165`).
