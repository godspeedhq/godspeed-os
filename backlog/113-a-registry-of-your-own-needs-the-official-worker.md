# 113. A package registry of your own cannot be kept without the official registry's Worker

**Status: OPEN (2026-12-12),** step 1 (the guide) on `feat/registry-address`.

## What is wrong

A Godspeed machine already reads a registry as plain files: it sends HTTPS `GET`s for the files under
`trust/`, `index/` and `packages/` and checks every one against the registry's signed metadata
(`services/godspeed-pm/src/chain.rs`). Any server that answers those requests can be a registry, whatever
stores the files: a web server, Azure Blob Storage, S3, a NAS. Trust comes from the signatures, not from the
host, so a storage backend never has to be trusted.

What cannot be done today is **produce and keep** that tree anywhere but the official registry:

1. **The snapshot and the timestamp are signed only by the official Worker.** The godspeed-registry README:
   "The Worker signs snapshot and timestamp with its one online key: the snapshot rebuilt from the bucket's
   actual index files after each publish, the timestamp valid a day and re-signed every six hours by a cron."
   The offline tool beside it (godspeed-registry's tools/trust) writes and signs root and namespaces only.
2. **The timestamp expires after a day** (godspeed-cli's docs/trust-metadata.md, section 1), and a machine
   refuses an expired one. A tree copied onto any storage goes stale within a day unless something re-signs it.
3. **The package index is written by the Worker** when a publish is finalised. Nothing else turns a signed
   `.gsp` into `index/<publisher>/<name>.toml` and the files under `packages/`.

So "use your own storage" works today only as a **mirror** of an existing registry, copied again at least
once a day, and served under that registry's pin.

## Ruled out

**SFTP, SMB, NFS or a storage provider's API inside the OS.** Each would be a second network protocol in the
package manager (an SSH client with its own key exchange and host keys; an SMB client; a provider's request
signing), more code an attacker can reach, for no gain in trust: the signatures already make the transport
irrelevant. HTTPS already reaches every one of those backends, so nothing pulls them in (CLAUDE.md 26.2), and
they would be a second way to do one thing. They belong on the publisher's side, as the tool that uploads the
tree (`azcopy`, `aws s3 sync`, `rsync`, SFTP), which the OS never sees.

A machine with no network already has its answer: `godspeed fetch ... offline` writes one `.gsp`, and
`godspeed install <file>.gsp` installs it (`utilities/61_godspeed.md`).

## Next

1. **The guide** (`docs/self-hosted-registry.md`): what a registry is, what the server must do, how a machine
   is pointed at it, how to mirror one today, and what is not built.
2. **In godspeed-cli:** build and sign a registry tree into a local folder from signed `.gsp` files (the
   index, the snapshot, the timestamp), with the snapshot and timestamp keys held by the operator; and a
   `refresh` that re-signs the timestamp, run by whatever scheduler the operator has.
3. **A QEMU test** that serves that folder from a plain local file server (no proxy, no Worker) and searches,
   fetches and installs from it, under the folder's own root.
