<!-- SPDX-License-Identifier: Apache-2.0 -->
# `godspeed` - the native package manager

Implementation shape: **a foreground program for one command** (`services/godspeed-pm`), started by the
shell, handed the command line, read back as one record table, and ended by the shell before the next
prompt, as `ask` is. Nothing of it stays running and nothing restarts it. The design, and everything it
does not do yet, is `docs/developer-services-design.md` section 10.

The command typed is `godspeed`. `godspeed-pm` is only the program's name, because the standard library's
crate is already called `godspeed`; it appears in `status` while a command runs and nowhere else.

## Status, as built and honest (2026-10-17)

Built: the registries, the settings, the registry check, and (2026-10-17, branch `feat/packages`) **search,
info, fetch, list and remove**, every answer verified on this machine against the registry's signed
metadata by the shared package crate's own checks (the CLI repository's `godspeed-package`). And (the same day)
**install, upgrade and uninstall** for a SERVICE: the supervisor checks the fetched copy from the disk again and
starts it, now and at every boot, with the send peers the operator approved and no privilege (section 4b; design 12).
And a `utility` package - a program that does one job and ends - installed the same way and run by its name
(section 4c). `osdev test godspeed` runs every
command against a real disk and the real registry over verified TLS through QEMU's user network, fetching
`godspeed/hello` (its registry checks are skipped, not passed, when the machine running the test is
offline). Packages are QEMU-verified only, x86; no hardware card yet. On hardware: `godspeed check` verified the registry and got `HTTP/1.1 200 OK` on all five
boards - the HP T630 and the Dell Wyse 5070 on 2026-10-16, and the Raspberry Pi 2, the Raspberry Pi 4 and
the VisionFive 2 Lite on 2026-10-17, each with its own hardware random source (RDRAND on the PCs, the Pis'
RNG and RNG200, the JH7110's TRNG). Since 2026-12-31 the numbers come from the `random` service, which also works where the processor makes none
(`docs/random-numbers.md`).

## 1. The command

```
godspeed search <word> [from <n>]                  the packages the registries vouch for whose name holds the word, 40 a page
godspeed info <publisher/name>[@version]           its versions, then what it is: description, licence, release, what it ships and requests, who signed it
godspeed fetch <publisher/name>[@version]          verify a package end to end and fetch it here - fetched, not installed
godspeed fetch <publisher/name>[@version] offline  and write it here as one file, <name>-<version>.gsp, for a machine with no network
godspeed fetch <publisher/name>[@version] from <registry>  from that registry alone, even when another offers the name too
godspeed inspect <publisher/name>[@version]        every check installing makes, this machine's binary included - nothing kept
godspeed inspect <file>.gsp                        the same for a package file, with no network
godspeed list available [from <n>]                 every package each registry offers, 40 a page
godspeed list fetched                              the packages fetched here, with their sizes
godspeed list installed                            the packages installed, and whether each is running
godspeed list updates                              each fetched package against the registry it came from
godspeed verify [<publisher/name>[@version]]       check fetched copies again from the disk alone
godspeed remove <publisher/name>[@version]         delete a fetched copy, one version or every one
godspeed trust                                     what this machine has accepted from each registry, and the publishers' keys
godspeed trust reset <registry> [yes]              forget it, so the next command meets it again from root 1; asks [y/N]
godspeed trust add <publisher> <key> [yes]         trust a key yourself, for an unpublished package file; asks [y/N]
godspeed trust remove <publisher> <key>            stop trusting it: what it signed no longer starts
godspeed install <publisher/name>[,...] [yes]      start fetched packages, now and at every boot; asks [y/N] for each
godspeed install <publisher/name> grant <p>,...    the same with the peers named, and no question
godspeed install <file>.gsp [yes] [accept-old]     a package file, with no network (4d)
godspeed plan <publisher/name>[@version]           what installing it takes: what it requires, in the order to install (4f)
godspeed resolve <publisher/name> <range> [from <registry>]  the newest release in a range, such as ^1.2.0 (4f)
godspeed upgrade <publisher/name>[,...] | all [yes] fetch the newest release of what is installed and install it; asks
godspeed uninstall <publisher/name>[,...] [yes]    stop them, and no longer start them at boot; asks [y/N] for each
godspeed uninstall <publisher/name>[,...] purge [yes]  and delete every fetched version too; asks [y/N], naming both
godspeed cleanup [yes]                             delete every fetched copy nothing uses, and interrupted fetches; asks [y/N]
godspeed registry                                  the registries this machine searches, and every problem in the file
godspeed config [<key>]                            the plain settings, or one, and where each came from
godspeed config edit                               the settings file in the editor, then checked by its lines
godspeed check                                     reach every registry (verified TLS, unless plain http), one row per step
godspeed help                                      what each does
godspeed version
```

A bare `godspeed` prints its usage and fails (rule 1). Every command reads the settings file first, so an
edit takes effect at the next command; there is nothing to reload.

**It needs a filesystem.** The settings, what is fetched and what is installed are all kept on the disk, so on
a machine where `drives flash` has not been run every command answers "no filesystem - run `drives flash`
first" and does nothing else. The image's registry address is there all along, in the image; the settings
file is written from it once there is a disk to write it to.

## 2. Registries

**Every registry the file names is searched**, unless a `#` turns it off (backlog/fixed/115). `search` and `list
available` list what each offers; `info`, `fetch`, `inspect`, `list versions` and `resolve` find the one
registry that publishes a package and use it. **A package two registries offer is refused, never picked**: the
command names both, and the operator says which, with `from <registry>` on the command or a `#` in front of the
one not meant. So there is no priority between registries, and nothing chooses between two packages of one name
behind the operator's back. With one registry in the file nothing is asked first: it is that one.

**A package fetched here is asked of the registry it came from, and no other** (backlog/fixed/117). `info`,
`fetch`, `upgrade` and the rest go to that registry even when another offers the same name, and are refused,
saying why, when its line is turned off or gone; `fetch ... from` another registry is refused too. What a
package REQUIRES comes from the registry the package came from as well (4f). A package of the same name on
another registry, signed by another key, never takes the place of one fetched here.

A registry is three things, kept together on one line of the file:

- a **name** - what commands and fetched packages call it: 1 to 32 lower-case letters, digits and hyphens;
- an **address** - `https://` and a DNS name, which TLS checks the certificate against; or plain `http://`,
  by a DNS name or an IPv4 address (below);
- a **signing root** - `sha256:` and 64 hex digits, the root its metadata must be signed by. Each registry
  has its own, so one registry is never trusted with another's root, and a key one registry vouches for
  signs nothing fetched from another. It is checked on first contact with the registry: root 1 must have this SHA-256
  (section 4a, step 1).

**The file is the operator's.** The package manager writes it once, on first start, and from then on only
reads it (backlog/fixed/114), so a power cut during a command can never leave it half written, and nothing but the
operator changes it: `godspeed config edit` opens it in the editor and checks every line when the editor closes. Every change below takes effect at
the next command, with nothing to restart. There is no limit on how many registries the file names: it is read a
line at a time.

| to | change the file | what follows |
|---|---|---|
| add a registry | add its line, `registry <name> <address> <pin>` | searched from the next command on. On first contact its root 1 must have the pinned SHA-256, or nothing from it is believed |
| turn one off for a while | put `#` in front of its line | not searched. What was fetched from it is not looked for elsewhere: asking about or upgrading it is refused, naming the line, until the `#` comes off |
| take one away | delete its line | the same, for good. What is installed from it keeps starting, since every start is checked against the trust record kept on this machine, not against the file |
| move one | change the address on its line | its name and root stay, so what was accepted from it and what was fetched from it carry over (below) |
| reach one without TLS | give it an `http://` address | allowed, with a warning on every command (below) |
| take a name two offer | nothing: add `from <registry>` to `fetch` or `resolve` | that registry alone is asked. Or put `#` in front of the other |
| go back to what the image ships | delete every `registry` line | a file that names no registry uses the image's. Turning every one off with `#` is a problem instead, never the image's put in their place |

A line that does not check - a name used twice, an address that is neither `https://` nor `http://`, a pin
that is not `sha256:` and 64 hex digits - stops every command, naming its line, until it is mended (section 3).

**Plain `http://` is allowed, with a warning.** A lab's or a test's server may have no certificate and no
name, so a registry's address may be `http://` by a DNS name or an IPv4 address
(`http://192.168.4.40:8000/`). What makes a registry trustworthy is its signatures, not TLS: every document
is still checked against the pinned root, and nothing unsigned is believed. What plain HTTP loses is privacy
(what is fetched can be seen on the network) and the certainty of reaching the server at all, which the
signed timestamp's one-day expiry bounds. Every command that uses a plain registry says so in its `status`
row. The registries shipped in the image are always `https://`, and a registry with no signing root is never
accepted.

**A fetched package remembers the registry it came from** (in its `origin`), and `list updates` and
`upgrade` ask there. Otherwise adding a registry would quietly change where installed packages update from,
and a package with the same name on another registry, signed by another key, could replace one. **A package
file** names its registry by the root it carries: it is checked against the registry whose pin is the SHA-256
of its root 1, and refused, saying so, when no registry here has it. If that registry has been taken out of the file, the command says so
rather than trying another.

**A registry that moves keeps its name and root.** Changing the address on its line changes nothing else,
so what this machine has accepted from it (its trust record, kept under its name) carries over, and the
packages fetched from it, which remember it by name, update from the new address. Nothing served at the new
address is believed unless the registry's own root signs it, so a move can lose access to packages but cannot
let another registry's packages in. Taking a registry out and adding it under a new name would instead leave
every package fetched from it naming a registry this machine no longer knows.

**The registries a new machine knows** are a file built into the image, not code:
`services/godspeed-pm/default-config`. A machine already set up keeps the address its own file names; when a
shipped registry moves, the operator changes that line. Nothing moves a machine on its own.

**Running a registry of your own.** A registry is static files served over HTTPS, in the layout a package
file carries (`docs/developer-services-design.md` 15.1), signed by a root whose SHA-256 is the pin on its
line here. What reaches it is this machine's TLS client (`lib/tls`), which asks for TLS 1.3 with
`TLS_AES_128_GCM_SHA256` and X25519 and verifies ECDSA signatures only (P-256 and P-384): **RSA is not
supported**, and a server whose certificate chain is RSA cannot be reached. Give the registry an ECDSA
certificate instead; Let's Encrypt issues them, and the official registry's is one. The chain must end at a certificate authority in the `tls-roots`
folder (section 3), which holds ISRG Root X2 (Let's Encrypt) and GTS Root R4 (Google Trust Services) at first; another authority, or your own, is one DER file
added there. `godspeed check <https-url>` reaches one page through every step and says which one fails. The whole guide,
mirroring a registry on storage of your own included, is `docs/self-hosted-registry.md`.

`godspeed registry` is one row per registry: `item` its name, `value` its address, `note` the root it is
signed by; plain http is noted too. Then every problem in the
file, one row each by its line, so a file being edited is checked in one go.

## 3. The settings

`/system/services/godspeed/config`, one entry a line, `#` starting a comment:

```
registry default https://registry.godspeedhq.org sha256:d769...146d
tls-roots /system/services/godspeed/roots/
timeout-secs 30
max-package-mib 64
```

A missing file is written on first start from the image's registries (`services/godspeed-pm/default-config`)
and every default, so the file shows what is in effect, and `godspeed config` says of each plain setting
whether it came from the `file` or is the `default` because the key is absent. That is the only time it is
written. A line is at most 512 characters, an address at most 400.

| key | default | what it is |
|---|---|---|
| `tls-roots` | `/system/services/godspeed/roots/` | the certificate authorities TLS accepts, one DER file each. On first start the folder is given ISRG Root X2 and GTS Root R4, because the registry's certificate may be issued by either authority; a folder that exists is never refilled, so a root removed stays removed |
| `timeout-secs` | 30 | how long a request may go with nothing moving on its connection, 1 to 100: a STALL, not a total, so a large download that keeps arriving is never cut off. Looking the name up and connecting keep their own limits, 10 s and 20 s, so a smaller value does not shorten those |
| `max-package-mib` | 64 | the largest package that will be downloaded, 1 to 4096 |
| `offline-max-age-days` | 30 | how old a package file's registry check may be before installing it asks, 0 to 3650 (4d) |

A registry is not a plain setting: `godspeed config registry` points at `godspeed registry`.

A file with a problem - an unknown key, a key set twice, a value that does not check, two registries of one
name, every registry turned off - is never half used: every command names the first problem by its line and
refuses until it is fixed, and `godspeed registry` names them all. A file that names no registry at all uses
the image's; one whose every registry is turned off is a problem, not the image's registry put in their place.

A setting is changed by changing its line: `godspeed config edit` opens the file in the shell's editor (written
first, from the image's registries and every default, if it is missing) and, when the editor closes, runs
`godspeed registry`, which names every problem by its line (backlog/fixed/120). `edit
/system/services/godspeed/config` opens the same file without the check. `godspeed config` checks the values (a
folder ending in `/`, a number in range).

## 4. `godspeed check`

For each registry in turn, one row per step, stopping at the first that fails and saying why, then on to the
next registry, so one that cannot be reached does not hide the others:

| item | value | note |
|---|---|---|
| `registry` | the registry's address | its name |
| `clock` | the date a certificate is checked against | its source: hardware clock, network time, or a floor from the last boot. No clock, no check: `date sync` first |
| `roots` | how many | the folder they were read from |
| `address` | the registry's IPv4 address | its name |
| `tls` | `verified` | TLS 1.3; the certificate chain reaches a trusted root and names the server |
| `http` | the status line | how many bytes came back |
| `says` | the first line of the registry's answer | |

A failure names the step and the reason in words a person can act on: an expired certificate (or a clock
that is ahead), one not valid yet (or a clock behind), a chain that reaches no trusted root, a certificate
for another name, no random numbers to make a key from (`random status`), no network. TLS is never skipped: there is no `insecure` mode.

**`godspeed check <https-url>`** reads that one page instead of the registry, through every step above, to its
end, and throws it away: `page` replaces `registry`, `says` is left out, and a `speed` row says how fast it came,
`KiB/s` and the bytes and seconds, the handshake included. It is how this machine's download speed is measured
(`osdev test download`). The address may carry a query (`https://host/path?query`); it is still `https://` only.

## 4a. Packages

**What is checked, in order** (`services/godspeed-pm/src/chain.rs` and `packages.rs`, the checks themselves
the shared crate's):

1. **The root.** On first contact, root 1 (the registry's trust/root/1.toml) must have the SHA-256 pinned on the registry's line
   in the settings, and be signed by its own root keys. Every root since must be signed by the one before it
   and by itself. What this machine reached is kept in `/system/services/godspeed/trust/<registry>/`: the
   root, the pin it was reached under, and the newest timestamp and namespaces versions seen.
2. **Timestamp, snapshot, namespaces**, each signed by its role's keys, unexpired, and not older than what
   this machine already accepted (a rollback is refused).
3. **The package's index**, exactly the bytes the snapshot names for it.
4. **The manifest**, by the digest the index names; **its signature**, by a key the signed namespaces vouch
   for the publisher at the release's publication time (a revoked key never; a retired one only for what was
   published before it retired).
5. **The contract and this machine's binary**, each by the digest and size the manifest names. The binary
   is streamed to disk and checked as it arrives; a file that does not match is deleted, never kept.

| command | rows |
|---|---|
| `search`, `list available` | a list, `package latest description`, a page of 40 from `from <n>` (default 0), counted through every registry in the file's order: each package's latest version and description, from its own index and manifest by the verified digests; the count, which are here, the command for the next page and the chain in the status note. With more than one registry a fourth column, `registry`, says where each came from, and the note says every registry's chain was verified (`godspeed trust` shows each). A registry that fails fails the listing, naming it |
| `info` | a CARD (`key value note`): `title` (the release, the latest or not, when and by whom), `about` (its description), `licence`, `built for` (the release, beside this machine's), `ships` (its architectures, and whether this machine's is one), `requests`, `signed` (the key, shortened, and its standing), `versions`; the chain, through the contract, in the status note. Checked as `fetch` checks it |
| `fetch` | progress while it works (the chain's steps, then a bar as the binary downloads), then a CARD: `title` (fetched, or already fetched, and from where; a file of the same version as a copy here, and not the same, takes its place and says so - but a registry's copy refuses it, and an INSTALLED one is replaced only by `install`, which asks), `about` (the folder), `binary` (this machine's architecture and size), `built for`, `requests`, `signed`, `installed no`; the chain, through the binary, in the status note |
| `list fetched` | a list, `package version from size state`, `size` in bytes (a pipe can compare it; the console shows KiB); the count and total in the status note |
| `list installed` | a list, `package version state kind licence` (section 4b); the count in the status note, or, with none, the command that installs one |
| `list updates` | a list, `package have latest status`: newer (with the command that fetches it), up to date, or no longer listed. Each is asked of the registry it came from |
| `verify` | a list, `package version status detail`, `status` `intact` or `DAMAGED`; the count in the status note. A damaged copy fails the command |
| `trust` | a CARD per registry: `title` (its name, and its address), `root` (and its expiry), `timestamp`, `namespaces`, `pin` (and whether it is the configuration's), then a `key <publisher>/` row per key, whole, with its standing |
| `trust reset` | `forgotten`, or `nothing to forget` |
| `remove` | `removed` and the folder |

**`verify` works from the disk alone**: the signature over the manifest, the signing key against the one
recorded when it was fetched, the manifest against its folder, and the contract and the binary against the
manifest's digests and sizes. Whether the registry still vouches for the key needs the network; `list
updates` asks the registry, and a fresh `fetch` checks it again.

**How it looks**, in the style `dir` set: two spaces in, upper-case headers, a footer line. A LIST has
columns that name what it lists; a CARD, about one thing, has a title, a line about it, and the rest aligned
under it; failures and the settings (`config`, `registry`, `check`) are `item value note`. Piped, every
answer is the same records, the column names lower-case.

**A list is its entries and nothing else**, so `count` counts them; what a list's rows do not say about
themselves (the chain it was verified by, why it is empty) is the status row's note, which the console prints
under the table. **An empty list is not a failure**: the console says `0 packages`, the status is `ok`, and
piped, only the status row is left (`where item!=status | count` is then 0). A bare `godspeed search` and a
bare `godspeed list` are usage errors: each says what to add.

**Where a package is fetched to**: `/system/packages/<publisher>/<name>/<version>/`, holding `<arch>.elf` (this
machine's only), `manifest.toml`, `manifest.sig`, `contract.toml` and `origin` (the registry, when, the
architecture and the signing key). A fetch is written beside it as `<version>.partial` and renamed into place
only once every file is verified, so a half-fetched package is never listed. Fetching a version already
fetched leaves it as it is.

**A pin that changed** since this machine first reached a registry is refused - changing it is trusting
another registry - until the operator runs `godspeed trust reset <registry>` (which asks `[y/N]`; it removes
`/system/services/godspeed/trust/<registry>/`), after which the registry is met again from root 1. The
record also keeps the last namespaces document accepted, which is what `godspeed trust` lists the keys from.

**The snapshot is kept on the disk, not in memory**, so the registry's size does not decide whether a command
runs. It names every package (a line each), so it grows with the registry: it is streamed to
`/system/services/godspeed/trust/<registry>/snapshot.toml` as it arrives, sized by its `Content-Length`, hashed on
the way and verified from the digest (a signature covers the digest, not the bytes), each line checked as the
whole document would be, and only then put in place of the one kept. A command whose timestamp names the
snapshot already kept does not download it again - the chain note says `(kept)`. Lookups and listings read it
back a line at a time. A snapshot over 256 MiB (about two and a half million packages), or one that does not
state its size, is refused by name. What is not solved here: a NEW snapshot is still downloaded whole, once per
version, which at a large registry is a lot of bytes - the registry format's to fix (the CLI
repository's backlog, item 2).

**Limits, refused by name, never cut**: an index 8 KiB (about 40 releases), a manifest or a contract 4 KiB, a
binary `max-package-mib`, a snapshot line 320 bytes. They are on the stack, which is 256 KiB for every service and
already carries the TLS session.

**One connection** carries a command's requests, kept alive; a server that closes it part way is asked
again on a fresh one, up to three times, and a command writes its rows only after its last request, so
nothing is said twice.

## 4b. Installing

`godspeed install godspeed/hello` asks one question per package, with everything the package would be given in it:

```
godspeed/hello 0.1.0 asks for nothing (no peers, no privilege) and starts at every boot. Install it? [y/N]:
bankole/notes 0.2.0 asks for: fs, events (no privilege) and starts at every boot. Install it and grant them? [y/N]:
```

The peers are the send peers its contract requests, read from the fetched copy after it is checked from the disk.
`yes` as the last word answers every question, and approves only what the questions name; `grant <peer>,...` (or
`grant none`) gives some of them, for one package, with no question. A comma list installs several, each asked on
its own; one that fails does not stop the rest, and the command fails if any did.

**What happens on yes.** `godspeed-pm` writes the answer to `grant` in the package's folder, adds the package to
`/system/packages/installed`, and asks the supervisor to start it. The supervisor checks the fetched copy again
from the disk, by the same code `godspeed verify` runs, narrows the grant to what the signed contract requests, and
starts the bytes it checked, under the task name `publisher/name`. A start that fails takes the package off the list
again, so the list holds only what runs. At every boot the supervisor starts what the list names, checked the same
way; a package that dies is restarted from the disk up to 5 times a boot and then left down, with a line that says so.

**What it is given:** the approved peers, never `supervisor`, an endpoint if its contract declares `ipc_receive`, its
contract's memory limit up to 64 MiB, and **no privilege**, which is not asked and cannot be granted. There is one
exception, the driver of a built-in keyboard, below.

**A driver** is asked about its device as well (`device`): a PCI device by class, or by class and chip (`hw_pci_id`, one or a list) - its registers, and its interrupt
when the contract asks - or a USB device by vendor and product, reached through its host and started only while it
is attached. One that asks for a DMA arena lists `memory` too and is then asked a SECOND question, because where no
IOMMU confines the device its driver can read and write all of memory:

```
godspeed/kind-driver 0.1.0 asks for: device, memory (no privilege) and starts at every boot, driving that device. Install it and grant them? [y/N]: y
godspeed/kind-driver 0.1.0 also asks for DMA memory: its device reads and writes memory by itself.
Where no IOMMU confines the device - every Raspberry Pi and the VisionFive, an Intel PC, and
any device the kernel leaves unconfined - its driver can then read and write all of this
machine's memory. Grant it DMA memory? [y/N]:
```

**The driver of a PC's built-in keyboard** (`hw_device = "keyboard_controller"`) is the one package that may ask to type
(`console_push`). Its first question lists `typing`, and then it is asked by itself:

```
bankole/x201-keyboard 0.1.0 also asks to type into this machine, as a keyboard does.
Whatever it types is run as if you had typed it, so grant this only to a keyboard driver
you trust.
Let it type? [y/N]:
```

`yes` on the line does not answer that one, so `godspeed upgrade all yes` cannot give the right to type to a release nobody read.

A package of any other kind, or for any other device, that asks to type is refused before any question.

**The driver of a network card** sees everything the machine sends and receives, and so does a package that may send to `nic-driver`. Its first question lists `network`, and then it is asked by itself, and
`yes` does not answer that one either:

```
bankole/mycard 0.1.0 also reaches the network card: it sees everything this machine
sends and receives over it, and could change it. An encrypted connection stays private.
Let it carry the network? [y/N]:
```

A package that is refused here is not installed. One that is let carries the network from then on (`docs/network-card-package.md`).

A device a GodspeedOS driver already drives is taken over: that driver is stopped while the package is installed
and started again when it is uninstalled (`docs/developer-services-design.md` 13.1).

`godspeed upgrade <pkg>` (or `all`) looks up the newest release of each installed package on the registry it came
from, fetches and verifies it, and installs it in the old one's place with the same question, now naming the
version change: a new release may ask for more. One already newest is said to be up to date. `godspeed uninstall`
asks, stops it and takes it off the list; its fetched copy stays, and `godspeed remove` refuses an installed copy.

`list installed` is `package version state kind licence`, the last two from its manifest and `state` being what the supervisor says: `running`, `NOT running`,
or for a utility, how to run it.

## 4c. Utilities

A package of kind `utility` (`godspeed new utility` in the CLI) is installed exactly as a service is - fetched,
checked, asked about once - but it is NOT started at install or at boot. It runs when its name is typed:

```
gsh> hello-utility Bankole
hello, Bankole
gsh> hello-utility Bankole | match Bankole | count
1
```

The shell asks the supervisor to start it, wired to send to the shell and to the peers its grant names; the
supervisor checks the copy from the disk again first, as it does for every start. The rest of the command line
is handed to it as its arguments, and what it writes is shown, or is the stream of a pipe, as any producer's is.
It ends itself with a status (`gs::program`, the `Exit` syscall); the shell says the status when it is not 0,
and the command fails then. A utility is never restarted and runs one at a time. Its name is the package's own
name (`hello-utility`), or the full `publisher/name` when two publishers' utilities share one, which is refused
rather than guessed between. A built-in command of the same name always wins: an installed utility can never
replace `dir`.

## 4d. Package files: installing with no network

A package travels as one file, `<name>-<version>.gsp` (`.gsp` for GodspeedOS Package), made where there is a
network and installed where there is not (`docs/developer-services-design.md` 15):

```
gsh> godspeed fetch godspeed/hello offline          on a machine that can reach the registry
gsh> godspeed install hello-0.3.0.gsp               on one that cannot, after copying it there
```

The developer CLI makes the same file on a workstation (`godspeed fetch godspeed/hello --offline`).

**Trusted through the registry.** The file holds the documents a fetch reads, under the paths the registry
serves them at, and is checked by the same code from the root this machine's image pins. Nothing about what
is checked differs; only "now" does: a file is checked as of the last moment its timestamp was valid, and
records nothing of the registry's view on this machine - except that a NEWER record of the publishers' keys
wins, whichever side has it, so a key this machine knows was revoked refuses the file.

**Its age is the one thing asked.** A file whose check is older than `offline-max-age-days`, or any file while
the clock is not set (the Pis and the VisionFive have no clock chip), is asked about before anything is kept:

```
godspeed/hello 0.3.0 its registry check ran out on 2026-10-19, 59 days ago. A key revoked since then would
not show. Install it anyway? [y/N]
```

`yes` on the line does NOT answer this - a script that says `yes` never accepts the risk by accident - and
`accept-old` does. The acceptance is recorded in the copy's `origin` and shown on its card. A bad signature, a
digest that does not match or a key known revoked is refused, with no question.

**Unpublished packages.** `godspeed package --local` in the CLI makes a file nobody has published: no registry
vouches for its key, so this machine installs it only if its operator trusts that key for that publisher,
once - `godspeed trust add <publisher> <key>`, which asks and says what it means, and which the CLI prints. It
is listed as coming from `(operator)`. Nothing tells this machine if that key leaks: `godspeed trust remove`
withdraws it, and what it signed no longer starts, since the supervisor checks the list at every start.

`godspeed inspect <file>.gsp` checks either kind and keeps nothing.

## 4e. Cleaning up

`godspeed uninstall` keeps the fetched copy, so a reinstall needs no network; `godspeed uninstall <pkg> purge`
deletes it too. What is left over time - copies `uninstall` kept, packages fetched and never installed, older
versions after an upgrade, and what an interrupted fetch left - `godspeed cleanup` lists and, after `[y/N]`,
deletes (`yes` answers it; piped, it only lists). It cleans only the package manager's own store,
`/system/packages/`, and its scratch folder: never the installed version of anything, never a package file
(`.gsp`) wherever it is, since those are the operator's, and never the registries' trust or the settings.

## 4f. Dependencies: a package that needs another

A package may REQUIRE others - a service it talks to, a driver it needs running - in its signed manifest
(`docs/developer-services-design.md` 16). A requirement grants nothing: the peers are still asked about, one
question for all of them. A built-in service (`fs`, `net-stack`) is never required; it comes with the OS.

`godspeed install` of such a package works out what it needs first. A requirement already installed in range is
kept; one fetched in range is planned; one neither is fetched - the newest release in range, found by `godspeed
resolve` - and then planned too. Then it asks once:

**What a package requires comes from the registry the package came from** (backlog/fixed/117), and is fetched
from there even when another registry offers the same name: the publisher of `dep-user` meant the `dep-store`
beside it, not one of that name signed by someone else. A requirement already here that came from another
registry is refused, naming both; `godspeed remove` it, and the install fetches it from the right one. A package
file the operator trusts has no registry behind it, so what it needs comes from the one registry that publishes
it, and a name two registries offer is refused, as for any fetch.

```
gsh> godspeed install godspeed/dep-user
godspeed/dep-user 0.1.0 needs 1 more package:
  godspeed/dep-store           0.1.0     a service  asks for: nothing   (needed by godspeed/dep-user)
  godspeed/dep-user            0.1.0     a service  asks for: godspeed/dep-store
Install all 2 and grant them? (no privilege) [y/N]:
```

On yes they install in that order, the dependency first; one that does not start stops the rest, and what was
installed before it stays installed. `yes` on the command line answers it, as for one package.

**Refused, with nothing installed:** a requirement no release satisfies, or that its registry does not have; one
here from another registry than the package's; one installed outside its range (`godspeed upgrade` it first); two that no one version of a package satisfies; packages that
require each other; a chain of more than 4 packages, the one asked for included, or more than 8 besides it; a requirement that is a
utility or an app, which runs to end rather than to be needed.

**Kept whole afterwards.** `uninstall` refuses a package another installed one requires, naming it. An install
or upgrade that would take a package outside an installed dependent's range is refused, naming both. At every
boot the supervisor starts installed packages in dependency order, whatever order the list is in, and one whose
requirement is not running is not started, with a line saying which.

`godspeed plan <pkg>` shows what an install would take without doing it: one row per package, in the order to
install them, columns `package version kind asks state` - `state` is `install, needed by <pkg>` (fetched and
checked) or `fetch from <registry>, needed by <pkg>` (not here yet, and fetched from that registry, the one the
package came from; its version column is the range, and kind and asks are `-`; a package file's says only
`fetch`), and the package asked for is last, `install`.

## 5. Pipes

`godspeed search`, `info`, `inspect`, `list available | fetched | installed | updates`, `plan`, `resolve`, `verify`, `trust`, `registry`, `config` and `check` are reports, so they pipe as records
(`item`, `value`, `note`), with a last row whose item is `status` and whose value is `ok` or `failed`:

```
godspeed search hello | where package=godspeed/hello
godspeed list available | where package=godspeed/hello | count
godspeed list fetched | where size>1000000
godspeed registry | where item=default
godspeed config | where note=file
godspeed check | where item=tls
```

`godspeed fetch`, `remove`, `install`, `uninstall`, `upgrade`, `trust reset`, `trust add` and `trust remove`
are actions and refuse to start a pipe, with the sentence naming the reports. `godspeed cleanup` piped is its listing alone: nothing is asked, so
nothing is deleted. A package file given to `inspect` in a pipe is named by its full path.

## 6. What it holds

Its supervisor row grants exactly five peers - the shell for its answer, `fs` for its settings, roots,
trust record and fetched packages, `net-stack` for the registry's connection, `time` for the date, and the
supervisor, which starts and stops an installed package for it (`supcmd::INSTALL`, `UNINSTALL`,
`INSTALLED`) - and no privilege of any kind. Pinned in
`COMMANDMENTS.baseline.toml`. The TLS client is `lib/tls`; the connection is `net-stack`'s op 23, a TCP
connection held as a capability (`gs::net::Net::connect`). The `[y/N]` before a root is trusted is asked by
the shell, which holds the console; the package manager is told only what to add.
