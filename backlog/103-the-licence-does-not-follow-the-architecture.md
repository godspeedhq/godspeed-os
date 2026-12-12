# 103. The licence does not follow the architecture: one copyleft over services that are separate programs

**Status: OPEN (2026-12-12).** Opened at the operator's request to track the split licensing model,
decided on 2026-12-12. Evidence and reasoning: `audits/2026-12-12-licensing-audit.md`.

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
