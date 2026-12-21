# 103. The licence does not follow the architecture: one copyleft over services that are separate programs

**Status: FIXED (2026-12-12),** `e57daea0` to `cf76dcc9` on `feat/v1-groundwork`, local and not pushed: the
operator reviews the whole diff before anything is published. Opened and closed at the operator's request to
track the split licensing model decided that day. What is still owed is not this item's: it is listed under
"What remains", each part where it is tracked. Evidence and reasoning: `audits/2026-12-12-licensing-audit.md`.

## The problem

Until now the whole operating system, services, drivers and tools included, was GPL-2.0-only, and only the
SDK, `gs`, three libraries and the examples were Apache-2.0. That put copyleft on programs the architecture
already makes separate (each service is its own address space, reached only by IPC), and it hid real
conflicts the old gate could not see:

- the GPL-2.0-only supervisor links Apache-2.0-only crates (`lib/supcmd`, `lib/usb`, `lib/churn`, the SDK)
  and compiles in four files and every contract across the boundary, a combination the FSF considers
  incompatible (audit F1, F2);
- the old `scripts/spdx_check.py` read only `.rs` files and knew two licences, so contracts, the banner,
  the Lean proofs, Markdown and the DTB had no recorded licence at all;
- no image carried the notices its third-party contents require (Limine, Noto's OFL, crate licences);
- several drivers hold material derived from GPL Linux and vendor code, recorded nowhere (audit F5).

## The model to reach

GPL-2.0-only for the kernel, the supervisor and their verification; `MIT OR Apache-2.0` for the SDK, `gs`,
the libraries and the public interfaces; Apache-2.0 for everything else, except trees whose provenance is
unresolved, which keep their licence. A syscall/IPC exception drafted, marked DRAFT and not in force.

## Next steps

1. Licence texts in `LICENSES/`, `REUSE.toml`, and a gate that holds the split (`scripts/spdx_check.py`).
2. Retag every tree and every crate's `license` field.
3. `NOTICE`, `THIRD-PARTY-NOTICES.md`, `docs/licensing.md` with its FAQ, the draft exception,
   `CONTRIBUTING.md`.
4. A licence bundle beside every image, and the source archive with every release.
5. A provenance register for the trees that cannot move yet.
6. The existing build and test suites, to show no behaviour changed.

## Post-mortem

**What was done**, one commit each:

| Commit | Change |
|--------|--------|
| `e57daea0` | The SDK, `gs`, every `lib/*`, the contracts, the banner and the four `#[path]` files become `MIT OR Apache-2.0`; each library carries `LICENSE-MIT` and `LICENSE-APACHE`, replacing `sdk/LICENSE` |
| `5089d3c7` | Every cleared service, driver, tool, example and document becomes Apache-2.0; the GPL crates' `license` fields say so (166 files, tags and fields only) |
| `026adc2b` | `LICENSES/`, `REUSE.toml`, and `scripts/spdx_check.py` rewritten to hold the split over every tracked file, with a planted defect per rule |
| `f1203010` | `NOTICE`, `THIRD-PARTY-NOTICES.md`, `docs/licensing.md` with its FAQ, the DRAFT exception, `CONTRIBUTING.md` (inbound equals outbound, DCO) |
| `ec1bcf24` | `scripts/licence_bundle.py`, run by every `scripts/board.py` build and, strictly, by the release workflow with the source archive |
| `cf76dcc9` | The licensing audit and the provenance register |

**How it was shown not to change behaviour.** Only licence tags, `license` fields, licence texts, notices,
documentation and tooling changed; no line of code a binary executes. `osdev build` passed every gate and
the host test suites, and `osdev test identity` passed 24 of 24 in QEMU.

**What the gate found that nobody had seen.** On its first run, the new check found two combinations the old
one could not see: the GPL supervisor compiled in Apache-2.0 contracts by `include_str!`, and both the GPL
kernel and the Apache-2.0 shell embedded the same banner. Making the shared interfaces dual-licensed fixed
both. Twice the build caught the new work itself: once for an unindexed document, and once for a TOML reader
that does not exist on the repository's Python floor.

**What was deliberately not done.**

- `services/dwc2`, `services/wifi-usb` and `services/wifi-driver` keep GPL-2.0-only: each holds material
  derived from GPL code (`audits/2026-12-12-driver-provenance.md` section 1). Nothing was rewritten.
- `services/godspeed-pm` kept GPL-2.0-only here, until its `godspeed-package` pin moved to the revision
  licensed `Apache-2.0 OR MIT`. That was done on 2026-12-20, and it is Apache-2.0 now (`backlog/fixed/138`).
- The exception stays a DRAFT, in force nowhere and named by no file.
- No commit was signed off on the operator's behalf: the DCO line certifies a person's own statement.

**What remains**, tracked where it lives:

- The provenance items and their order of work: `audits/2026-12-12-driver-provenance.md` section 4.
- The twelve legal review items: `audits/2026-12-12-licensing-audit.md` section 8.
- The kernel's provenance items, which matter to certification too: `backlog/104`, MC-2.6.
