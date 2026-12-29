# GodspeedOS Licensing

> **Status: split licensing, 2026-12-12.** A copyleft core and a permissive ecosystem. Each file's
> `SPDX-License-Identifier` (or `REUSE.toml`, for a file that cannot carry one) is what decides; the texts
> are in `LICENSES/`, and `scripts/spdx_check.py` holds the repository to this page on every build. The
> evidence behind every placement is `audits/2026-12-12-licensing-audit.md`.
>
> **This page explains; it is not legal advice.** It says what the licences permit and what the project
> intends, in plain words. Where the two could differ, the licence texts govern, and where a point is
> still with a lawyer, this page says so.

**Strong guarantees at the centre. Maximum freedom at the edges.** Build whatever you want on GodspeedOS,
commercialise it, run your own infrastructure and own your distribution. When you distribute a modified
version of the protected core, keep that core open.

## 1. Which licence covers what

| Component | Licence | Why |
|-----------|---------|-----|
| **The kernel, MISCIS** (`kernel/`, every `arch/<isa>`) | **GPL-2.0-only** | The protected foundation: capability enforcement, memory isolation, scheduling, IPC, interrupts, SMP routing. |
| **The supervisor** (`services/supervisor/`) | **GPL-2.0-only** | Supervisor recovery, service lifecycle and the trusted root. |
| **Their verification** (`verification/`, `tests/kani`, `tests/creusot`, `tests/host-ipc`) | **GPL-2.0-only** | The Lean model of the kernel, and the proofs and host tests that compile the kernel's own files. |
| **The SDK, `gs` and the libraries** (`sdk/rust`, `stdlib/rust`, `lib/*`) | **MIT OR Apache-2.0** | Every program links them. A GPL binary (the supervisor, or a driver still under review) links some of them too, and Apache-2.0 alone cannot be linked into GPL-2.0-only code; the MIT option can. Everyone else may take them under Apache-2.0 and its patent grant. |
| **Public interfaces** (`contracts/`, every service's `contracts/*.toml`, the banner in `assets/`) | **MIT OR Apache-2.0** | The contract format is how any program, from anyone, declares what it needs; the supervisor compiles each contract in. |
| **Four files the supervisor compiles in** (`services/probe/src/table.rs`, `services/godspeed-pm/src/{toml_lines,meta,check}.rs`) | **MIT OR Apache-2.0** | They are compiled into the GPL supervisor by `#[path]`. |
| `osdev/src/trim_elf.rs` | **MIT OR Apache-2.0** | The GPL supervisor's build script and the Apache-2.0 `osdev` both include it. |
| **System services and drivers** (`events`, `fs`, `console`, `shell`, `net-stack`, `block-driver`, `xhci`, `nic-driver`, ...) | **Apache-2.0** | Separate programs over IPC. Permissive, so a company may modify one and keep its changes. |
| **Tools, scripts, examples** (`osdev/`, `scripts/`, `editors/`, `examples/`) | **Apache-2.0** | Build and deployment tooling, and the reference programs people copy to start their own. |
| **Documentation** (`docs/`, `website/`, `utilities/`, top-level `.md`) | **Apache-2.0** | Original prose and public specifications, permissive so that anyone may implement them. Code a page includes keeps its own licence (section 10). |
| **Not yet relicensed:** `services/wifi-usb`, `services/wifi-driver`, `services/dwc2` | **GPL-2.0-only** (unchanged) | Each contains material derived from GPL-licensed Linux or vendor drivers. They stay GPL until each item is reimplemented or cleared (audit, provenance). Being separate programs, they impose nothing on anything else. |
| **Vendor firmware** (`nonfree/*`) | **each vendor's terms** | See 5a. |
| **Third-party work** carried or quoted | **its own terms** | `THIRD-PARTY-NOTICES.md`, and each image's licence bundle (section 7). |

The rest of this page explains why, what that lets you do, and when an obligation applies.

## 2. Why the split

GodspeedOS takes Linux's reciprocity for its core and FreeBSD's freedom for everything else.

- **The core is small and is the system.** The value of GodspeedOS is the coherence of its model:
  explicit authority, bounded behaviour, restartability (CLAUDE.md 26.1). The kernel and the supervisor
  are where that model lives. If you ship an improved capability check, scheduler, IPC path or recovery
  mechanism, the people who receive it get its source and can improve it in turn.
- **Everything else is the frontier.** Drivers, services, applications, distributions and infrastructure
  are where companies and individuals build their own products. A permissive licence there means nobody
  has to ask whether their work can stay theirs.
- **The microkernel makes the line real.** Linux needs a note to say a program using system calls is not a
  derived work, because its drivers live in the kernel. Here every driver and service is a separate program
  in its own address space, so the licence boundary and the architecture's boundary are the same line.

## 3. The boundary is the system interface

A program on GodspeedOS reaches the kernel only through system calls, and the supervisor and other services
only through IPC messages and capabilities. It is never linked into the kernel or the supervisor, and never
shares their memory (CLAUDE.md 3, 10.1).

So the copyright holder's position is that a program which uses the kernel or the supervisor only that way
is **not a work based on them**, and the GPL does not reach it. That covers a program that:

- invokes system calls, holds or passes capabilities, or uses the capability system in any way;
- talks to the supervisor or any service over IPC, or implements a documented service protocol;
- links the SDK, `gs` or a library under `lib/` (they are permissive for exactly this reason);
- runs as a service, driver or application, or is installed as a package.

**What is settled and what is not.** The position above is the project's stated intent. Whether a program
is a derived work is decided by copyright law, not by any licensor, so this is an interpretation and not a
guarantee. To make it citable, and to cover the one place where the line is not physical (the supervisor's
binary contains the images of the services it starts, and an OEM's would contain its own), a formal
additional permission is drafted: the **System Interface Exception** (`docs/system-interface-exception.md`).
**It is a DRAFT under legal review and is not in force.** Until it is adopted, the GPL-2.0-only text alone
governs the kernel and the supervisor.

**What stays copyleft.** The exception, once adopted, would not weaken the core: a modification of the
kernel or the supervisor, code linked into either, and code running in the kernel's privileged mode remain
GPL-2.0-only.

## 4. What companies and individuals may do

Subject to each licence's conditions (keeping notices, and for the core, offering source when you
distribute it), you may:

- **Develop proprietary drivers, services and applications** and distribute them under any licence,
  including closed source. Link the SDK and `gs` under MIT or Apache-2.0; their terms ask you to keep their
  notice, nothing more.
- **Modify Apache-2.0 components** (system services, drivers, tools) **and keep the changes private**, in
  your own products as well. Apache-2.0 asks you to keep its notices and to mark files you changed; it does
  not ask you to publish anything.
- **Use and modify the kernel and supervisor privately** or inside your organisation, with no obligation to
  publish. The GPL's obligations start only when you distribute.
- **Create an independent GodspeedOS distribution**, with your own selection of services, your own builds
  and your own release cycle and update policy.
- **Operate private or public package repositories**, build and sign your own packages, and keep your own
  signing keys and trust roots (section 8).
- **Commercialise products built on GodspeedOS**: sell devices, images, support or services.
- **Operate entirely independently of GodspeedHQ**: nothing in the system requires GodspeedHQ's
  repositories, registration, licensing servers, signing keys or distribution services.

What the licences do not give you: the right to use the GodspeedOS name or marks as if your product were the
project's own (Apache-2.0 section 6 says so explicitly; the GPL is silent and trademark law applies). The
project has no trademark policy yet (audit, L9).

### Writing a proprietary service or driver

1. Start from an example (`examples/`, Apache-2.0) or from nothing; your code is yours under any licence.
2. Depend on `gs` (and, for a driver, `gs::driver`); keep the MIT or Apache-2.0 notice in what you ship.
3. Declare its needs in a contract, and build it as a package (`utilities/61_godspeed.md`); sign it with
   your own key.
4. Install it from your own registry or as a `.gsp` file. Nothing of yours is linked into the kernel or the
   supervisor; the supervisor reads your package from disk and starts it in its own address space.

If you build your proprietary program into your own supervisor image, as the in-tree services are, that is
the case the draft exception's paragraph 2 exists for. Until it is adopted, installing it as a package is
the arrangement with the clearest separation.

## 5. Which GPL, and why

| | GPL-2.0-only (chosen) | GPL-2.0-or-later | GPL-3.0 |
|---|---|---|---|
| Apache-2.0-only code can be linked in | no (hence the dual-licensed libraries) | no, unless taken under 3 | yes |
| Explicit patent licence | implied only | implied only | yes |
| Installation information for consumer devices ("anti-tivoization") | not required | not required | required |
| Who decides future terms | the copyright holder | the FSF may | the copyright holder |

GPL-2.0-only is the kernel licence people already understand, and it does not require an OEM that locks a
device to its own signing keys to hand those keys over, which GPL-3.0 does for consumer products. That keeps
the core welcoming to exactly the adopters the permissive edge is for. "Or later" would give a third party a
say over future terms. Nothing in the audit was material enough to change this.

## 5a. Vendor device firmware, and the `nonfree/` tree

**Decided 2026-09-27.** Some devices are not fixed-function silicon. The Pi 4's CYW43455 radio carries its
own processor with no ROM firmware for the MAC, so it does nothing until a host uploads a vendor binary
into it. Nobody writes that binary - not Linux, not the Pi's own boot firmware, not Windows - and its
licence forbids modifying, reverse engineering, decompiling or disassembling it. There is no source to
read and no permission to study the object, which makes it the one exception to §26.14's method in this
whole project.

**Such firmware IS committed here**, under `nonfree/<part>/`, when its licence permits redistribution:

- `LICENCE` beside it, because the terms require the notice to accompany every copy and a repository is a
  copy;
- `PROVENANCE` - upstream URL, retrieval date, and a **SHA-256 per file**, so anyone can verify the copy
  against upstream without trusting this project;
- `scripts/nonfree_check.py` enforces both on every build. A blob with no licence, or whose digest does not
  match its content, fails the build.

**Where it does NOT permit redistribution**, the blob stays out and `scripts/get_firmware.py` fetches it on
the owner's machine. Two mechanisms for two legal situations, each declared rather than assumed.

**The one exception: `nonfree/aic8800d80/` (2026-10-04, the operator's decision).** The VisionFive 2 Lite's
AICSemi AIC8800D80 radio needs host-uploaded firmware like the CYW43455, and AICSemi has published NO
licence for it that this project could find. It is in a THIRD situation, neither of the two above: not
permitted, not forbidden, simply unstated. The files were committed anyway, on the operator's decision,
from Radxa's packaging repository at the commit whose bytes match - MD5 for MD5 - what the board's own
StarFive image loaded. Its `LICENCE` reproduces the only written term they travel under (Radxa's
repository-wide GPL-3+ stanza, which this project does not read as a grant from AICSemi), names Gentoo's
"freedist" label and StarFive's shipping of the same files, and says plainly that none of these is the
vendor's licence. `nonfree_check.py` accepts it because the check guarantees that terms are PRESENT and
bytes ACCOUNTED FOR, never that the terms permit redistribution - that was always a human reading, and here
the reading is recorded rather than implied. If the vendor's terms appear and forbid redistribution, the
files move to `scripts/get_firmware.py`.

**Why not Linux's model.** Linux keeps blobs in a separate `linux-firmware` repository, but that separation
is Debian's social contract and the DFSG rather than a technical conclusion - a non-linked binary beside
GPL code is mere aggregation, and Linux shipped them in-tree for years. GodspeedOS is not a distribution
with a package manager, and fetch-at-setup was tried and failed three times on one file in an afternoon:
the board name is a symlink, into a sibling directory, to a filename the packaging creates at build time.
Absorbing that fragility once, here, beats pushing it onto every user.

*(Note 2026-10-25: GodspeedOS has had a package manager since v0.29.0 - `godspeed fetch` then
`godspeed install`, or a `.gsp` file. The firmware decision above was made before it and is unchanged:
these blobs are still committed under `nonfree/`, not delivered as packages.)*

The aggregation point matters and is worth stating plainly: the firmware is **data uploaded to a device**,
not code linked into a GPL work. It does not make the OS a derivative of it, nor the reverse.

## 6. When the GPL's obligations apply, and when they do not

**They apply when you distribute** the kernel or the supervisor, or a modified version of either, in source
or binary form, inside an image, a device or a download. Then you must license that part to your recipients
under GPL-2.0-only and give them its complete corresponding source, or a written offer of it valid for three
years (GPL-2.0 section 3).

**They do not apply when:**

- you use, modify or run the kernel or the supervisor privately, or inside your organisation;
- you write, run or distribute programs that use the system interface (section 3);
- you modify or distribute Apache-2.0 or MIT-licensed components (their own, lighter conditions apply).

**What the GPL never requires.** It does not require you to send changes upstream, to publish them on
GitHub or anywhere else, or to offer source to anyone who did not receive the binary from you. Contributing
back is welcome, and a choice.

## 7. How the licences are written down

- **Per file.** Every source file says its licence in an `SPDX-License-Identifier` line. A file that cannot
  carry one (images, JSON, firmware, the Lean files) is covered by `REUSE.toml`, following the REUSE
  convention (https://reuse.software).
- **The texts.** `LICENSES/` holds every licence the repository uses, unmodified: GPL-2.0-only, Apache-2.0,
  MIT, and each vendor's firmware terms (identical copies of `nonfree/*/LICENCE`). `LICENSE` at the root is
  the GPL-2.0 text of the core. Each library (`lib/*`, the SDK, `gs`) and `examples/` also carries
  `LICENSE-MIT` and `LICENSE-APACHE`, so it is unambiguous when copied out on its own.
- **Cargo.** Every crate's `license` field states its licence, so a crate taken out of this repository
  still says what it is.
- **The check.** `scripts/spdx_check.py`, run on every build, fails when a file has no licence or the wrong
  one for its tree, when a crate's field disagrees, when a GPL-2.0-only crate links or compiles in anything
  GPL-2.0 cannot carry, when a third-party crate's licence is not on its allow-list, or when a licence text
  has drifted. It proves each rule against a planted defect every time it runs.
- **Release artefacts.** Every board image's build writes a licence bundle beside it
  (`scripts/licence_bundle.py`, into `build/licences/`): `NOTICE`, `THIRD-PARTY-NOTICES.md`, `LICENSES/`, the
  licence and notice files of every third-party crate linked into the OS, Limine's terms, the commit the
  image was built from, and the components as an SPDX 2.3 document (`sbom.spdx.json`). The release workflow builds it with `--strict`, so a missing notice or a modified
  tree fails the release, and publishes it, and the source archive of the released commit, beside the
  images.
- **The machine itself.** `about sbom` lists every component of the running image with its licence, and
  `about sbom <name>` its copyright notice (`utilities/5_about.md`). `scripts/sbom.py` makes that list and the
  SPDX document from what the bundle reads, and every build checks it.

## 8. Independent distributions and package repositories

Nothing in GodspeedOS depends on infrastructure the project runs.

- **The kernel and the supervisor contact no network service.**
- **Package repositories are configuration.** `godspeed-pm` ships one default registry, and a `registry`
  line in its settings replaces it, mirrors it or adds others, each pinned to that registry's own root of
  trust (`services/godspeed-pm/src/config.rs`). A distribution can run its own registry with its own keys.
- **Trust is per machine.** What a machine trusts is recorded on that machine
  (`/system/services/godspeed/trust/<registry>/`), and a package is verified against the publisher's key
  and the machine's trust record (CLAUDE.md 14.1). There is no central authority to register with.
- **Builds and signing are yours.** Every image is built from this repository with `scripts/board.py`, and
  packages are signed with keys you hold.

## 9. Questions commercial adopters ask

**Can we ship a closed-source driver for our hardware?** Yes. A driver is a userspace service. Write it
against `gs`, and distribute it under any licence (section 4).

**Can we modify `fs`, `net-stack` or another service and not publish the change?** Yes. They are
Apache-2.0: keep the notices, mark the files you changed, and the changes are yours.

**We changed the kernel. Must we publish it?** Only if you distribute it, and then only to the people you
distribute it to: they receive the source of your kernel under GPL-2.0-only. Private and internal use
creates no obligation.

**Does running our proprietary application on a GPL kernel make it GPL?** The project's position is no
(section 3). The formal exception that states it is a draft under legal review.

**Must we contribute our changes back, or put them on GitHub?** No licence here requires that.

**Can we run our own package registry and signing keys?** Yes (section 8).

**Can we sell devices or images built on GodspeedOS?** Yes. If they contain the kernel or the supervisor,
offer their corresponding source with them, and carry the notices in the licence bundle.

**Is a WiFi driver that is still GPL a problem for us?** Not for your code: it is a separate program. If you
modify and distribute that driver, its source goes with it under GPL-2.0-only.

**Why "MIT OR Apache-2.0" for the libraries?** You choose. Apache-2.0 gives you an explicit patent licence;
MIT is what lets a GPL-2.0-only program, like the supervisor, link the same library.

**Does any of this cost money or need permission?** No. There is no commercial licence, no licence server
and no registration.

## 10. Code shown on this site

This site's own pages are Apache-2.0. Where a page shows source code, or links into the repository, that code
keeps the licence its file states: **the kernel's and the supervisor's code is GPL-2.0-only** even when it
appears inside an Apache-2.0 page, the libraries' code is `MIT OR Apache-2.0`, and third-party material keeps
its own terms (`THIRD-PARTY-NOTICES.md`). The API reference generated from the SDK documents `MIT OR
Apache-2.0` code. The licence of every file is in its first lines or in `REUSE.toml`.

## 11. History

- **Until 2026-12-12** the whole OS, services and tools included, was GPL-2.0-only, and the SDK, `gs`,
  `lib/usb`, `lib/churn`, `lib/supcmd` and the examples were Apache-2.0. Releases up to v0.32.0 carry those
  terms, and anyone may keep using them under them.
- **2026-10-25:** two SDK files tagged GPL-2.0-only inside the Apache-2.0 SDK (`trace.rs`, and the `churn`
  module, since `lib/churn`) were relicensed by their author, the copyright holder.
- **2026-12-12:** the split above. The services, drivers, tools and documentation moved to Apache-2.0, and
  the libraries to `MIT OR Apache-2.0`, by the copyright holder, the only human author in the history.
  Trees whose provenance review found GPL-derived material were left as they were.
