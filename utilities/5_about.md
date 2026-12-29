# Utility: `about`

**Utility:** `about` - system identity and credits
**Status:** Built. As-built reference.
**Shape:** shell built-in (see `0_conventions.md` §2).

---

## 1. Purpose

`about` answers **what is this system?** - a one-shot identity card: what the OS is,
which build, how many cores it is running on, and who made it. `about sbom` answers **what
is it made of?** - a software bill of materials: every component of the running image, and
under which licence. `about machine` answers **how is this machine?** - its battery, charger,
lid, fan and temperatures, where a driver knows them.

## 2. Invocation

| Command | Meaning |
|---|---|
| `about` | Print the identity block and return. |
| `about machine` | Power, lid and cooling, temperature. `N/A` where nothing here can tell. Records in a pipe. |
| `about sbom` | One row a component: name, version, licence, kind. Records in a pipe. |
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

`about machine`, on a ThinkPad X201 with its two drivers installed:

```
gsh> about machine
power
  battery             100%, full
  voltage             12.49 V
  charger             connected
lid and cooling
  lid                 open
  fan                 3568 rpm
temperature
  processor           50 C
  processor core      47.1 C
  processor package   52.0 C
  chipset             59.0 C

gsh> about machine | where name=battery | select value
100%, full
```

Seven rows are always there: battery, voltage, charger, lid, fan, processor and chipset. One that no driver
told is `N/A`, which is an answer: a desktop has no lid. A driver may add rows of its own. A driver that is
there and could not tell is a failure: it is named, with its reason, and the command fails. In a pipe the
rows are `part name value from`, `from` being the driver.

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

`about machine` knows no driver by name. The supervisor says which installed packages declare
`machine_facts = true` in their contract, and each that runs is asked, for at most 2 seconds, up to four of
them (`gs::driver::machine`). Nothing is kept between two runs. The drivers built into the image are not
asked: none of them knows any of this today.

## 5. Capabilities

- **`INTROSPECT`** (READ) - for the core count (query 8); the shell holds it.
- **Console output** to print the block.

## 6. Non-goals

- **Not the full licence texts.** They are over 500 KB. They are in the release's licence bundle,
  beside `sbom.spdx.json`, the same list for other tools; the machine shows the notice.
- **Not what was installed since.** Packages are `godspeed list installed`
  (`61_godspeed.md`): the image is one thing, and what the operator added to it another.
- **Not a test image's extra programs.** An image built for a test suite also holds probes,
  which are not listed.
- **No version/build metadata sprawl** in bare `about`: it is an identity card. Per-utility versions are reported by each utility's own `version`
  (`0_conventions.md` §1 rule 5), not aggregated here.

## 7. Conformance

Conforms: own `about help` / `about version` (with a real example, per `0_conventions.md`); listed by the shell's top-level
`help` under **System**. See `0_conventions.md` §3.
