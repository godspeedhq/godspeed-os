# 138. `godspeed-pm` stays GPL-2.0-only for one dependency pin

**Status: OPEN (2026-12-20).** Opened at the operator's request for v0.33.0: "Put this in a backlog, do and move
it to fixed".

## What it is

The split licensing (`backlog/fixed/103`) made every service and driver Apache-2.0 except three drivers under
provenance review and `services/godspeed-pm`. `godspeed-pm` was held back for one reason only, recorded in
`audits/2026-12-12-licensing-audit.md` F3: it links `godspeed-package` from `godspeedhq/godspeed-cli`, pinned at
rev `6bc893ac`, and that crate's `Cargo.toml` and `LICENSE` say GPL-2.0-only there. An Apache-2.0 binary that
links a GPL-2.0-only library is still GPL-bound as distributed. The audit's component matrix lists Apache-2.0 as
its target, and the provenance register raises nothing against its own code
(`audits/2026-12-12-driver-provenance.md`: "Not a provenance problem").

## Evidence

`godspeed-cli`'s later rev `9afe4ed` (2026-10-26, its pull request #14, on `main`) licenses `godspeed-package`
`Apache-2.0 OR MIT`. Between `6bc893ac` and `9afe4ed` the crate's diff is the licence and nothing that runs:

- `Cargo.toml`: `license = "GPL-2.0-only"` to `"Apache-2.0 OR MIT"`;
- `LICENSE-APACHE` and `LICENSE-MIT` added;
- an `SPDX-License-Identifier: Apache-2.0 OR MIT` line on each of its thirteen source files;
- two doc comments reworded (`lib.rs`, `manifest.rs`).

So moving the pin changes no behaviour of installing, verifying or upgrading a package.

## What is ruled out

- Anything else GPL in `godspeed-pm`'s dependencies: it links `gs`, `lib/supcmd` and `lib/tls`, all
  `MIT OR Apache-2.0`.
- The supervisor: it links the same crate and stays GPL-2.0-only by design, which either licence of the crate
  allows. Its pin moves too, so the image carries one copy of the crate, not two.

## Next step

Move both pins to `9afe4ed`; relicense `services/godspeed-pm` Apache-2.0 everywhere it is recorded (its
`Cargo.toml`, its files' SPDX headers, `REUSE.toml`, `POLICY` in `scripts/spdx_check.py`, `NOTICE`,
`docs/licensing.md`), keeping its three `#[path]` files `MIT OR Apache-2.0` because the supervisor compiles
them in; build, and run the `godspeed` suite, which installs, upgrades and removes packages through it.
