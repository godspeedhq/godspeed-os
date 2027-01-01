# Utility: `about`

**Utility:** `about` - system identity and credits
**Status:** Built. As-built reference.
**Shape:** shell built-in (see `0_conventions.md` §2).

---

## 1. Purpose

`about` answers **what is this system?** - a one-shot identity card: what the OS is,
which build, how many cores it is running on, and who made it. `about sbom` answers **what
is it made of?** - a software bill of materials: every component of the running image, every
package installed on it, and under which licence. How the machine is doing (battery, fan, disk) is `hardware status`
(`58_hardware.md` 2a).

## 2. Invocation

| Command | Meaning |
|---|---|
| `about` | Print the identity block and return. |
| `about sbom` | One row a component, the installed packages last: name, version, licence, kind. Records in a pipe. |
| `about sbom <name>` | The components of that name, each with its copyright notice. |

## 3. Output

```
gsh> about
GodspeedOS: a capability-based microkernel
  Small enough to understand. Rigorous enough to trust.
  Version 0.22.0 x86_64 (f7a6946a)
  Running on 4 core(s).
  Copyright (C) 2026 Bankole Ogundero and the GodspeedOS contributors.
```

ASCII only - the framebuffer console's font is ASCII, so no em-dashes or other
non-ASCII glyphs (an unsupported codepoint renders as `?` on the TV - visible, never silently dropped).

`about sbom` prints a grid and a count (the values here are an example):

```
gsh> about sbom | where licence contains GPL
name         version  licence       kind
kernel       0.34.0   GPL-2.0-only  kernel
supervisor   0.1.0    GPL-2.0-only  service

gsh> about sbom aes
aes 0.8.4
  kind     crate
  licence  MIT OR Apache-2.0
  notice   Copyright (c) 2018 Artyom Pavlov
```

A component is of one **kind**: `kernel`; `service`; `library` (Godspeed's own, linked into
services); `crate` (somebody else's, linked in); `build` (a crate that ran in the compiler and
is not itself in the image); `font`; `firmware` (a vendor's program for a device,
`docs/licensing.md` 5a); `bootloader` (x86 only). Two versions of one crate are two rows. A
version nobody states is empty.

## 4. Data source

Static identity text; the same version, architecture and build SHA `version` prints
(`43_version.md` §4); and `inspect_core_count()` (`InspectKernel` query 8) for the
core count.

`about sbom` reads a table built into the shell, `services/shell/sbom.txt`, which
`scripts/sbom.py --write` makes from three places: the crates the lock file resolves for each
architecture, the services the supervisor embeds, and `nonfree/`. It reads the crates' licences
and notices with the same functions that make a release's licence bundle
(`scripts/licence_bundle.py`), and every build fails if the table is not what the tree would
make. The shell's build keeps only its own architecture's rows, and those of `remote` only in an
image that holds it.

The installed packages are `godspeed list installed` (`61_godspeed.md`), whose `kind` and `licence` come from each signed manifest.
When it does not answer (no disk), the image's components are still listed and the console says what is missing.

## 5. Capabilities

- **`INTROSPECT`** (READ) - for the core count (query 8); the shell holds it.
- **Console output** to print the block.

## 6. Non-goals

- **Not the full licence texts.** They are over 500 KB. They are in the release's licence bundle,
  beside `sbom.spdx.json`, the same list for other tools; the machine shows the notice.
- **Not what is inside a package.** An installed package is one row, with the licence its manifest
  states; the crates linked into it are not listed, because a package does not say them.
- **Not a test image's extra programs.** An image built for a test suite also holds probes,
  which are not listed.
- **No version/build metadata sprawl** in bare `about`: it is an identity card. Per-utility versions are reported by each utility's own `version`
  (`0_conventions.md` §1 rule 5), not aggregated here.

## 7. Conformance

Conforms: own `about help` / `about version` (with a real example, per `0_conventions.md`); listed by the shell's top-level
`help` under **System**. See `0_conventions.md` §3.
