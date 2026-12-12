# Running a package registry of your own

**Status: current for reading a registry; producing one is not built yet (`backlog/113`).**

A Godspeed machine installs software from a **registry**, and the registry it starts with is the official
one. This note is for anyone who wants the same thing on storage of their own: a company mirror, a private
set of packages, a machine that should not depend on the official service being up.

The short version: **a registry is a folder of signed files served over HTTPS.** What stores the folder is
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
  site, and it must end in `/`. Plain `http://` is refused.
- **TLS 1.3, with an ECDSA certificate** (P-256 or P-384). The client offers `TLS_AES_128_GCM_SHA256` with
  X25519 only. **RSA is not supported**: a server whose certificate chain is RSA cannot be reached. Let's
  Encrypt issues ECDSA certificates.
- **The chain must end at a certificate authority the machine trusts**: a DER file in the `tls-roots` folder,
  which holds ISRG Root X2 alone at first (`utilities/61_godspeed.md` 3). Another authority, or your own, is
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
maintain and defend, and HTTPS already reaches every one of them (`backlog/113`, "Ruled out"). For a machine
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
gsh> godspeed registry add mine https://packages.example.org/ sha256:<the 64 hex digits>
gsh> godspeed registry use mine
gsh> godspeed search hello
```

`registry add` shows the root and asks before trusting it. If the registry moves, `godspeed registry move
mine <new address>` keeps its name and root, so what was installed from it keeps updating
(`utilities/61_godspeed.md`).

## 5. What works today: a mirror

A copy of an existing registry's files is a registry, under **that registry's pin**: the signatures are the
original registry's, so the machine trusts it exactly as much. Copy every file under `trust/`, `index/` and
`packages/`, byte for byte, and serve them.

**Copy again at least once a day.** The timestamp expires a day after it is signed, and a machine refuses an
expired one. The official registry re-signs its timestamp every six hours, so a mirror copied daily is
always current.

## 6. What is not built yet

**A registry with a root of your own.** Root and namespaces can be made and signed offline with
godspeed-registry's trust tool (tools/trust: `keygen`, `root`, `namespaces`, `sign`, `verify`). But today
only the official registry's Worker writes the package indexes and signs the snapshot and the timestamp, so
nothing else can publish into a tree or keep its timestamp fresh. The work is recorded in `backlog/113`: a
CLI command that builds and signs the tree into a folder from signed `.gsp` files, a `refresh` that re-signs
the timestamp on a schedule of your choosing, and a test that installs from such a folder served by a plain
file server.
