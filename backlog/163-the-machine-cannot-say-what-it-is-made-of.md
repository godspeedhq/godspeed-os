# 163: the machine cannot say what it is made of, or under which licences

**Status: OPEN (2026-12-27).** Nothing built. To be done after the SSH trial (`backlog/148`).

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

## To decide

- **Where the full texts live.** The crates' licence texts alone are over 500 KB (56 crates on 2026-12-27), so they are not
  built into the shell. Either they stay in the release's folder and `about sbom <name>` shows the notice, or they go on
  `/system`.
- **Installed packages:** whether they are listed too, and whether a package must state its own components.
- **A standard file beside the release** for other people's tools: SPDX or CycloneDX.
