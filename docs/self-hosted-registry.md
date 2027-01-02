# Running a package registry of your own

**Status: current (`backlog/fixed/113`).**

A Godspeed machine installs software from a **registry**, and the registry it starts with is the official
one. This note is for anyone who wants the same thing on storage of their own: a company mirror, a private
set of packages, a machine that should not depend on the official service being up.

The short version: **a registry is a folder of signed files served over HTTPS** (or plain HTTP in a lab, section 4). What stores the folder is
your choice. The machine checks every file against signatures before it keeps anything, so it never has to
trust the storage, the network or the server.

## 1. What a registry is

The files, under the registry's address (the same paths a `.gsp` file carries,
`docs/developer-services-design.md` 15.1):

```text
trust/root/1.toml   trust/root/1.sig      every root version, kept
trust/namespaces.toml  trust/namespaces.sig
trust/snapshot.toml    trust/snapshot.sig
trust/timestamp.toml   trust/timestamp.sig
index/<publisher>/<name>.toml             one per package: every release and its manifest's digest
packages/<publisher>/<name>/<version>/    manifest.toml, manifest.sig, contract.toml, one <arch>.elf each
```

Who signs what (the format is godspeed-cli's docs/trust-metadata.md):

| document | signed by | says |
|---|---|---|
| root | the root keys, held offline | which keys hold every other role |
| namespaces | the namespaces keys, offline | each publisher's keys: active, retired or revoked |
| snapshot | the snapshot key, online | the digest of every package index, and of namespaces |
| timestamp | the timestamp key, online | the current snapshot; **valid for one day** |
| a release | its publisher's key | the manifest, which names every file by size and digest |

A machine checks, in order: the root chain from root 1, the timestamp, the snapshot it names, namespaces,
the package's index, the manifest, the publisher's signature, and every file. Only then is anything kept.

## 2. What the server must do

These are the rules of this machine's client, `services/godspeed-pm`:

- **The address is `https://host[:port][/path/]`.** The host must be a DNS name, not an IP address, because
  TLS checks the certificate against it. A path is allowed, so a registry can live in a folder of a larger
  site, and it must end in `/`. A lab registry may be plain `http://`, whose host may also be an IPv4
  address (section 4); the TLS rules in the next two points are for `https://` alone.
- **TLS 1.3, with an ECDSA certificate** (P-256 or P-384). The client offers `TLS_AES_128_GCM_SHA256` with
  X25519 only. **RSA is not supported**: a server whose certificate chain is RSA cannot be reached. Let's
  Encrypt issues ECDSA certificates.
- **The chain must end at a certificate authority the machine trusts**: a DER file in the `tls-roots` folder,
  which holds ISRG Root X2 and GTS Root R4 at first (`utilities/61_godspeed.md` 3). Another authority, or your own, is
  one more file there.
- **Each file is answered `200`, with its exact bytes and a `Content-Length`.** The snapshot is sized by its
  length before it arrives. `404` is the answer for a root version that does not exist yet: that is how a
  machine learns it already has the newest root. Any other status fails the read, and a **redirect is not
  followed** for registry files, so serve them at the address itself.
- **Never change a byte.** Signatures cover the exact bytes. A server, a copy tool or a Git checkout that
  rewrites line endings (LF to CRLF) or re-encodes text breaks every signature it touches.

`godspeed check <https-url>` reaches one page through every step (name, connection, certificate, HTTP) and
says which one fails. Run it against your registry's address first.

## 3. Where the files can live

Anything that serves a folder over HTTPS by the rules above: a web server (nginx, Caddy), or object storage
with a static website in front of it (Azure Blob Storage, Amazon S3, Google Cloud Storage), under a domain
of your own so you choose the certificate. Upload the folder with whatever that storage already uses:
`azcopy`, `aws s3 sync`, `rsync`, SFTP. The machine never sees how the files got there, so none of those is
part of the OS.

The machine has no SFTP, SMB or storage-provider client, deliberately: each would be a second protocol to
maintain and defend, and HTTPS already reaches every one of them (`backlog/fixed/113`, "Ruled out"). For a machine
with no network at all, carry a package as one file: `godspeed fetch <name> offline` on a machine that can
reach a registry, then `godspeed install <file>.gsp` on the one that cannot.

## 4. Pointing a machine at it

A registry is known by a name, an address and a **pin**: the SHA-256 of its first root, the file 1.toml under
trust/root, exactly as served. Compute it on the machine that holds the files:

```text
sha256sum trust/root/1.toml
```

Then, on the Godspeed machine:

```text
gsh> godspeed check https://packages.example.org/
gsh> edit /system/services/godspeed/config
gsh> godspeed registry
gsh> godspeed search hello
```

In the settings file add the line `registry mine https://packages.example.org/ sha256:<the 64 hex digits>`.
The package manager only reads that file, and `godspeed registry` names any problem in it by its line. Every
registry in the file is searched, so `godspeed search hello` now lists yours beside the official one, with a
column saying which; a package both offer is refused, naming both, until you say which: `godspeed fetch
<publisher/name> from mine`, or `#` in front of the one you do not mean (`utilities/61_godspeed.md` 2). Once
fetched, a package is only ever asked of, upgraded from and given its requirements by the registry it came
from. If the registry moves, change the address on its line: its name and root stay, so what was installed
from it keeps updating (`utilities/61_godspeed.md`).

**In a lab, plain HTTP is enough.** A folder served by any web server with no certificate, even by address
(`http://192.168.4.40:8000/`), is a registry: the signatures are checked exactly as over TLS, so nothing it
did not sign is believed. What is fetched can be seen on the network, and every command says so.

## 5. A mirror of an existing registry

A copy of an existing registry's files is a registry, under **that registry's pin**: the signatures are the
original registry's, so the machine trusts it exactly as much. Copy every file under `trust/`, `index/` and
`packages/`, byte for byte, and serve them.

**Copy again at least once a day.** The timestamp expires a day after it is signed, and a machine refuses an
expired one. The official registry re-signs its timestamp every six hours, so a mirror copied daily is
always current.

## 6. A registry with a root of your own

godspeed-registry's trust tool (its tools/trust, run with `cargo run -p godspeed-trust --`) makes and keeps
the whole folder, doing for it what the official registry's Worker does:

```text
godspeed-trust keygen keys/root.key        (and keys/namespaces.key, keys/online.key)
godspeed-trust root --dir reg/trust --expires 2030-01-01T00:00:00Z --role root=1:<root key>
    --role namespaces=1:<namespaces key> --role snapshot=1:<online key> --role timestamp=1:<online key>
godspeed-trust sign reg/trust/root/1.toml --key keys/root.key
godspeed-trust namespaces --dir reg/trust add <publisher> <the publisher's public key>
godspeed-trust sign reg/trust/namespaces.toml --key keys/namespaces.key
godspeed-trust publish --registry reg --key keys/online.key <name>-<version>.gsp
godspeed-trust refresh --registry reg --key keys/online.key
```

- **Keys.** The root and namespaces keys decide who may publish; keep them offline. The online key signs the
  snapshot and the timestamp, so it sits wherever `refresh` runs.
- **Publishing.** A publisher makes a package file with `godspeed package --local` and signs it with the key
  the namespaces list for them. `publish` checks every file against the manifest and the signature against
  the namespaces, refuses to change a version already published, writes the files and the index, and
  re-signs.
- **Keeping it fresh.** Run `refresh` at least once a day from any scheduler (cron, a cloud function, a CI
  job), then upload the folder. It re-signs only what changed or is near expiry.
- **The pin** is the SHA-256 of root 1, the file 1.toml under reg/trust/root (section 4).

`osdev test self-hosted-registry` does all of this from nothing: it makes the keys, the root and the
namespaces, publishes a package file, serves the folder from a plain file server, and has a machine refuse it
under a wrong pin, then search, fetch, install and run from it under the right one.

## 7. Systems, for `os upgrade`

A registry may also hold GodspeedOS itself, beside its packages. For each kind of machine there is one folder with two things in it:

```text
system/x86_64/latest                     one line, the newest version: 0.36.0+a1b2c3d4
system/x86_64/0.36.0-a1b2c3d4.gsp        that version's file, with a - for the +
```

`osdev system-file` signs a built system and, with `--registry <folder>`, puts both there (`utilities/74_os.md`). The folder needs no keys and no trust files for this: a folder with only `system/` in it is enough to
upgrade from. The pin in the machine's settings is then not used, but the line still needs one.

**What protects the machine** is the signature in the file, by the system key. It is not the registry's root, and no registry has that key, so a mirror or a server that somebody else took over cannot make a machine run
anything. `latest` is not signed. Whoever runs the server can therefore leave it at an old version, and the machine is not told that there is a newer one. It refuses an older one than it runs unless it is asked for.

`osdev test os` upgrades from such a folder, and is offered an older one, one with another version in it, and one signed by a wrong key.
