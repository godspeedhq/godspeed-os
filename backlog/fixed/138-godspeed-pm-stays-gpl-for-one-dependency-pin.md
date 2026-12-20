# 138. `godspeed-pm` stays GPL-2.0-only for one dependency pin

**Status: FIXED (2026-12-20)**, the same day it was opened, at the operator's request for v0.33.0: "Put this in a
backlog, do and move it to fixed". `godspeed-pm` is Apache-2.0, and both pins are at `9afe4ed`.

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

## The plan it was opened with

Move both pins to `9afe4ed`; relicense `services/godspeed-pm` Apache-2.0 everywhere it is recorded (its
`Cargo.toml`, its files' SPDX headers, `REUSE.toml`, `POLICY` in `scripts/spdx_check.py`, `NOTICE`,
`docs/licensing.md`), keeping its three `#[path]` files `MIT OR Apache-2.0` because the supervisor compiles
them in; build, and run the `godspeed` suite, which installs, upgrades and removes packages through it.

## What was done

- **The pins.** `services/godspeed-pm/Cargo.toml` and `services/supervisor/Cargo.toml` name `9afe4ed01838`;
  `Cargo.lock` changed in that one source line and nothing else.
- **The licence.** `godspeed-pm`'s `Cargo.toml` says `Apache-2.0`, and so do the SPDX headers of its fourteen
  files that said `GPL-2.0-only`. Its three `#[path]` files (`toml_lines.rs`, `meta.rs`, `check.rs`) keep
  `MIT OR Apache-2.0`, because the GPL supervisor compiles them in.
- **Where it was recorded.** `REUSE.toml` and `POLICY` in `scripts/spdx_check.py` no longer list it as a GPL
  tree, so it falls under the default, Apache-2.0. `NOTICE` and `docs/licensing.md` no longer name it as not yet
  relicensed. `lib/tls/Cargo.toml` no longer gives it as the reason that crate is dual-licensed.
  `docs/developer-services-design.md` notes the new pin. The licensing audit, which is append-only, gained one
  dated line under F3.
- **Checked.** `scripts/spdx_check.py`: every tracked file says its tree's licence, the crates' `license`
  fields agree, and the GPL crates (the supervisor among them) link only GPL-2.0-compatible code. `osdev build`
  and the release suites ran after it (v0.33.0's tests).

## What is left

The three drivers under provenance review (`services/dwc2`, `services/wifi-usb`, `services/wifi-driver`) stay
GPL-2.0-only; that work is `audits/2026-12-12-driver-provenance.md` section 4, not this item.
