# 163: the machine cannot say what it is made of, or under which licences

**Status: CLOSED (2026-12-28).** Built, and seen on the Pi 2.

A release carries a licence folder (`scripts/licence_bundle.py`, `build/licences`). The machine itself cannot answer: `about`
gives the name, the build and the copyright, and stops there.

## The shape

| Command | Shows |
|---|---|
| `about sbom` | one row for each component: name, version, licence, kind |
| `about sbom <name>` | that component's licence and copyright notice |

- **In `about`, not in `version`.** `version` is one fact on one line, to pipe or compare (`utilities/43_version.md`).
  `about` already carries the credits.
- **It pipes:** `about sbom | where licence contains GPL`.
- **One source.** The build makes the table from what `licence_bundle.py` reads, so the image and the release's folder cannot
  disagree, and a check fails when they do.
- **More than crates:** Godspeed's own parts, the WiFi firmware files, and Limine on x86. Each port lists what its
  own image holds.

## What was decided

- **The full texts stay in the release's folder.** `about sbom <name>` shows the copyright lines from them.
- **Installed packages are not listed.** `godspeed list installed` names those. The image is one thing, and what the operator
  added to it is another. Asking a package to state its own components is not done.
- **SPDX 2.3 beside the release:** `sbom.spdx.json`, in the licence folder.
- **Crates that only ran in the compiler are listed too,** with the kind `build`, because the release's folder carries their
  notices.

## What was built (2026-12-28)

- `scripts/sbom.py` makes `services/shell/sbom.txt`: 151 components over the four architectures. It reads the crates and their
  notices through `licence_bundle.py`, the services from the supervisor's roster, and `nonfree/`. The bootloader's version is
  the one the release workflow pins.
- Every build runs it as a check. Shown to fail: one version changed by hand was named, with the exit code 1.
- The shell keeps its own architecture's rows: x86-64 101, the Pi 2 96, the Pi 4 100, the VisionFive 98. An image that holds
  `remote` adds 44 or 45.
- **The record table was too small.** It held 64 rows, so a pipe would have cut every one of these lists. It holds 160 now.
  `dir` and `find` in a pipe gain the same room, up to the table's 4 KiB of text.

## How it was checked (2026-12-28)

- The shell suite in QEMU: 290 passed, 0 failed, 4 skipped for want of a USB controller; seven of its checks are new. The
  most stack a pipe used was 47%.
- On the Pi 2, an image with `remote` in it: 140 components, 96 and 44, whole in a pipe. The licence filter named the kernel,
  `dwc2`, the supervisor and `wifi-usb`; `limine` was refused, since that board has no such bootloader.
