# Licensing audit, 2026-12-12: the split licensing model

**Status: applied locally on `feat/v1-groundwork`, 2026-12-12, not published.** The operator chose the
model on 2026-12-12 (section 3 records their four decisions). Every tree whose provenance was established
was relicensed; the trees with unresolved provenance kept their licence, and the register of what blocks
them is `audits/2026-12-12-driver-provenance.md`. The exception is a DRAFT and is not in force. The items in
section 8 wait for specialist legal review. This document is not legal advice.

Each finding is marked:

- **VERIFIED** - read from the repository, its lock file or its git history on 2026-12-12.
- **ASSUMED** - believed true but not checked, with the reason.
- **RECOMMENDED** - a proposal, not a fact.

---

## 1. Where the repository stands today

**VERIFIED.** A split model already exists. It is recorded in `docs/licensing.md` (shown on the site as
`website/src/design/licensing.md`) and checked by `scripts/spdx_check.py`:

| Today | Licence | Licence text |
|-------|---------|--------------|
| Kernel, supervisor, all system services, all drivers, `osdev`, tests, scripts | GPL-2.0-only | `LICENSE` |
| `sdk/rust`, `stdlib/rust`, `lib/usb`, `lib/churn`, `lib/supcmd`, `examples/` | Apache-2.0 | `sdk/LICENSE` |
| `lib/wifi`, `lib/tls`, `lib/audio` | GPL-2.0-only | `LICENSE` |
| `nonfree/*` | each vendor's own terms | `nonfree/<part>/LICENCE` |

- **SPDX tags.** 467 tracked files carry one: 384 `GPL-2.0-only`, 81 `Apache-2.0`, and 2 tags with no
  identifier after the colon. `spdx_check.py` checks only `.rs` files. Untagged: 441 Markdown files,
  86 TOML, 80 Lean, 38 Python, 17 `.gsh` scripts, and assorted data, linker scripts and images.
- **Cargo metadata.** Of 57 crates, one declares a `license` field (`lib/tls`, `GPL-2.0-only`). The other
  56 declare nothing, so a crate copied out of this repository carries no machine-readable licence.
- **`NOTICE`** already contains a Linux-style statement that services using the syscall, capability and
  IPC boundary are not derived works. It is prose in a notice, not a licence exception with a stable
  name, and it does not cover embedding (finding F4).

**Authorship (VERIFIED from git).** Every commit has one human author, the copyright holder, under two
addresses. The 7 commits GitHub committed are web merges of the holder's own branches (PRs 3, 5 and 6
came from branches of the same repository). Most commits carry `Co-Authored-By` trailers naming
Claude models. **No third-party human contribution was found**, so no contributor's consent is needed
to relicense. Section 8, item L1 covers what AI co-authorship means for the copyleft itself.

**Earlier releases.** v0.1 to v0.32 were published under the terms above. A relicence applies to future
versions only; anyone may keep using an earlier release under the licence it shipped with.

---

## 2. Findings

### F1. The GPL supervisor links Apache-2.0-only crates. VERIFIED, and it already exists today

`services/supervisor/Cargo.toml` links `godspeed-sdk`, `godspeed` (stdlib), `godspeed-usb` and
`godspeed-supcmd`, all Apache-2.0-only. So does every GPL service, because they all link the SDK or `gs`.
The FSF's position is that Apache-2.0 is not compatible with GPL-2.0, because of its patent-termination
and indemnity terms. `docs/licensing.md` section 5 already acknowledges that, but says the SDK is "never
code pulled into the GPL-2.0-only" side. For the kernel that is true; for the supervisor it is not.

The holder can combine their own code however they like. The problem is downstream: someone who
redistributes the supervisor binary has to satisfy GPL-2.0 for the whole binary, and arguably cannot.
Under the proposed model the problem becomes permanent rather than incidental, because the supervisor
stays GPL by design.

**RECOMMENDED:** license every crate linked into the supervisor as `MIT OR Apache-2.0`. A recipient may
then take it under MIT, which is GPL-2.0-compatible, while Apache-2.0's patent grant stays available to
everyone else. This is the Rust ecosystem's convention, and every third-party crate in the supervisor
already offers MIT or BSD (section 4).

### F2. Source shared by `#[path]` across the boundary. VERIFIED

`services/supervisor/src/main.rs` compiles four files from other crates into the supervisor:

- `services/probe/src/table.rs`
- `services/godspeed-pm/src/toml_lines.rs`
- `services/godspeed-pm/src/meta.rs`
- `services/godspeed-pm/src/check.rs`

If `godspeed-pm` and `probe` become Apache-2.0, these four files become Apache code inside the GPL
supervisor, which is F1 again at file level. **RECOMMENDED:** tag these four files
`MIT OR Apache-2.0`, and teach the checker that any file reached by a `#[path]` from a GPL crate must be
GPL-compatible.

Two other cross-crate includes are harmless, because both sides end up permissive:
`lib/usb/src/hid.rs` includes `sdk/rust/src/console_signal.rs`, and `services/shell` includes
`services/ask/src/know.rs`.

### F3. `godspeed-package` is GPL-2.0-only, in another repository. VERIFIED

Both the supervisor and `godspeed-pm` link `godspeed-package`, taken from `godspeedhq/godspeed-cli` at
rev `6bc893ac`, and its `Cargo.toml` and `LICENSE` say GPL-2.0-only. If `godspeed-pm` becomes Apache-2.0,
its binary still links a GPL library, so the binary as distributed is GPL-bound.

**Found since:** `godspeed-cli`'s later rev `9afe4ed` already licenses `godspeed-package` as
`Apache-2.0 OR MIT`. Moving the pin is a dependency change, so it waits for the operator's approval.
**APPLIED:** `godspeed-pm` stays GPL-2.0-only until then. The supervisor links the same crate, which is
GPL-compatible either way. `lib/tls`, which `godspeed-pm` links, was made `MIT OR Apache-2.0` so that it
can be linked by a GPL crate.
**APPLIED 2026-12-20** (`backlog/fixed/138`, the operator's approval): both pins moved to `9afe4ed`, and
`godspeed-pm` is Apache-2.0.

### F4. The supervisor embeds every service's image. VERIFIED. LEGAL REVIEW

`services/supervisor/src/main.rs` builds each service's ELF and contract into the supervisor binary with
`include_bytes!` and `include_str!`. The kernel embeds the supervisor in the same way
(`kernel/src/task/mod.rs`, `SUPERVISOR_ELF`). So once services are Apache-2.0, one GPL file contains many
Apache programs. The same would be true of a company's proprietary driver, built into its own image.

These are independent programs that run in their own address spaces and talk to the supervisor only by
IPC, so the strong reading is "mere aggregation". But they ship inside one ELF, not side by side on a
medium, and that is exactly the case where an aggregation argument is weakest.

**RECOMMENDED:** the exception (section 5) grants permission for this case explicitly instead of
relying on the aggregation argument. Its wording needs legal review (item L3).

### F5. Some drivers are derived from GPL Linux code. VERIFIED for one, suspected for others

- `services/wifi-usb/src/rtl_tables.rs` says of itself that its tables were "taken mechanically from
  Linux's `rtl8xxxu`", which is GPL-2.0, by script. Its neighbour `rtl_power.rs` says "the arithmetic is
  Linux's to the byte".
- `services/dwc2/src/net.rs`: "Ported from `smsc95xx_mac_update_fullduplex`" (Linux, GPL-2.0-or-later).
- `lib/wifi/src/data.rs`: "written from the vendor driver's `rwnx_rxdataind_aicwf`" (AICSemi's Linux
  driver, GPL).
- References to Linux, u-boot or vendor drivers, counted per tree: `wifi-driver` 56/4/52, `wifi-usb`
  45/0/17, `dwc2` 49/2/3, `nic-driver` 34/3/1, `audio-driver` 18/0/0, `lib/wifi` 16/0/3. Most read as
  "Linux does X, so the silicon needs X" (§26.14). That is a fact about the device and is not
  copyrightable. A mechanically extracted table, or a line-by-line port, may well be copyrightable.

**Reviewed 2026-12-12** (`audits/2026-12-12-driver-provenance.md` has every item). `lib/wifi` is clean:
its only borrowed text is a few attributed lines of OpenBSD net80211 (BSD/ISC) in comments, so no split was
needed and `shell`, `ask` and `xhci` were relicensed. `dwc2`, `wifi-usb` and `wifi-driver` each hold GPL
material (a ported function, mechanically extracted tables, verbatim quotes) and kept GPL-2.0-only. The
original recommendation, kept for the record: the project's licence cannot change the terms of code derived
from GPL code. **RECOMMENDED:** keep
`wifi-usb`, `dwc2`, `wifi-driver` and `lib/wifi` GPL-2.0-only until each has had a provenance review
(item L4). `lib/wifi` blocks the most: `shell`, `ask`, `xhci` and `dwc2` all link it, so none of those
can become Apache-2.0 while it stays GPL. The OpenBSD `bwfm` references are ISC-licensed and
unproblematic, and Linux's `brcmfmac` is itself ISC.

### F6. Vendor firmware inside an image. VERIFIED. LEGAL REVIEW

`services/wifi-driver/src/aic_fw.rs` builds `nonfree/aic8800d80/fw_patch_table_8800d80_u02.bin` into the
driver (`aic_wire.rs` includes it too, in a test only), and through F4 into the GPL supervisor. That blob's licence is unstated (`docs/licensing.md`
5a). The model doesn't make this worse, but it is the one place where unknown terms sit inside a GPL
file. **RECOMMENDED:** record it, and cover firmware explicitly in the exception's embedding paragraph
(item L5).

### F7. The kernel's font is OFL-licensed. VERIFIED

The kernel links `noto-sans-mono-bitmap`. The crate is MIT, but its README says the glyphs come from Noto
Sans Mono under the SIL Open Font License, so the kernel's read-only data carries OFL glyphs.
**RECOMMENDED:** ship the OFL notice with every image. The OFL allows bundling with software; whether
that is fully settled inside a GPL-2.0 program is item L6.

### F8. Third-party files in `boot/` have no recorded licence. VERIFIED

`boot/visionfive/dtbs/jh7110s-starfive-visionfive-2-lite.dtb` is compiled from a Linux device tree.
**VERIFIED since:** the board's `.dts` and the JH7110 `.dtsi` files are `GPL-2.0 OR MIT`, copyright StarFive
Technology, Emil Renner Berthing and Hal Feng. **APPLIED:** `REUSE.toml` records the DTB as
`GPL-2.0-only OR MIT` with those holders, and `scripts/spdx_check.py`'s `POLICY` holds it there.

### F9. The Lean proofs have no dependencies. VERIFIED

`verification/miscis-lean/lake-manifest.json` requires no packages, so no Mathlib. Only the Lean
toolchain is used, and it is neither linked nor distributed. GPL-2.0-only applies cleanly, and none of the
80 `.lean` files has a tag yet.

### F10. No mandatory GodspeedHQ infrastructure. VERIFIED, with one default noted

- The kernel and the supervisor contact no network service.
- `godspeed-pm` ships a default registry (`services/godspeed-pm/src/config.rs`, a `workers.dev` host).
  It can be replaced, mirrored or supplemented by `registry` lines, each pinned to the registry's own
  root, and its tests exercise exactly that.
- Package trust is per machine (`/system/services/godspeed/trust/<registry>/`), so an independent
  distribution can run its own registry, keys and trust roots today.
- `services/ask` links the public glossary as a "read more" URL only.

No code change is needed for item 4 of the brief. The documentation should say so.

---

## 3. Component matrix

**The operator's decisions, 2026-12-12:** shared libraries `MIT OR Apache-2.0`; GPL-derived drivers keep
their licence pending provenance review, and nothing is rewritten without approval; implement locally, in
separate commits, with nothing pushed or published; original documentation Apache-2.0, with embedded code
keeping its own licence. "Proposed" below was the proposal; "Applied" is what the working tree now says.
The kernel and the supervisor are plain GPL-2.0-only: the exception is a draft and nothing names it.

| Component | Applied |
|-----------|---------|
| `kernel/`, `services/supervisor`, `verification/`, `tests/kani`, `tests/creusot`, `tests/host-ipc` | GPL-2.0-only |
| `sdk/rust`, `stdlib/rust`, every `lib/*` (including `lib/wifi` and `lib/tls`), `contracts/`, every `services/*/contracts/`, `assets/`, the four `#[path]` files | MIT OR Apache-2.0 |
| `services/dwc2`, `services/wifi-usb`, `services/wifi-driver`, `services/godspeed-pm` | GPL-2.0-only (unchanged; provenance register 1) |
| `boot/visionfive/dtbs/` | GPL-2.0-only OR MIT (upstream's) |
| `nonfree/*` | each vendor's terms |
| everything else: services, drivers, `osdev`, `scripts`, `editors`, `examples`, `docs`, `website`, `utilities`, `boot/` configs, CI | Apache-2.0 |

The proposal as it stood before the decisions:

| Component | Now | Proposed | Blocker / note |
|-----------|-----|----------|----------------|
| `kernel/` (every `arch/<isa>`) | GPL-2.0-only | GPL-2.0-only WITH the exception | - |
| `services/supervisor` | GPL-2.0-only | GPL-2.0-only WITH the exception | F1, F2, F4 |
| `verification/miscis-lean` | GPL-2.0-only (untagged) | GPL-2.0-only | F9 |
| `tests/kani`, `tests/creusot`, `tests/host-ipc` | GPL-2.0-only | GPL-2.0-only | compile kernel source by `#[path]` |
| `sdk/rust`, `stdlib/rust`, `lib/supcmd`, `lib/usb`, `lib/churn` | Apache-2.0 | MIT OR Apache-2.0 | F1 |
| `lib/audio` | GPL-2.0-only | MIT OR Apache-2.0 | linked by the supervisor (F1) |
| `contracts/schema` (public contract format) | GPL-2.0-only | MIT OR Apache-2.0 | public interface |
| 4 files `#[path]`'d into the supervisor | GPL-2.0-only | MIT OR Apache-2.0 | F2 |
| `lib/tls` | GPL-2.0-only | Apache-2.0 | - |
| `lib/wifi` | GPL-2.0-only | Apache-2.0 after review | F5, L4 |
| System services: `events`, `fs`, `block-driver`, `console`, `time`, `net-stack`, `power`, `recorder`, `copier`, `observe`, `control`, `chaos`, `mem-pressure`, `fault-test`, `probe`, `hw-enumerator` | GPL-2.0-only | Apache-2.0 | `block-driver`: quick provenance check |
| `shell`, `ask` | GPL-2.0-only | Apache-2.0 | link `lib/wifi` (F5) |
| Drivers: `xhci`, `ehci`, `nic-driver`, `audio-driver`, `pwm-audio` | GPL-2.0-only | Apache-2.0 after provenance check | L4 (`xhci` also links `lib/wifi`) |
| Drivers: `wifi-usb`, `dwc2`, `wifi-driver` | GPL-2.0-only | stay GPL-2.0-only for now | F5, L4 |
| `godspeed-pm` | GPL-2.0-only | Apache-2.0 | F3 (`godspeed-package`) |
| `osdev`, `scripts/`, `tools/`, CI workflows | GPL-2.0-only | Apache-2.0 | - |
| `examples/` | Apache-2.0 | Apache-2.0 | unchanged |
| `docs/`, `website/`, `utilities/`, top-level `.md` | GPL-2.0-only (untagged) | Apache-2.0 | see section 6, R3 |
| `boot/` configs | GPL-2.0-only | Apache-2.0 | DTB: F8 |
| `nonfree/*` | vendor terms | vendor terms | unchanged |

A GPL-2.0-only driver is not a problem for anyone else's code: it is a separate program, and the
exception covers everything around it. It only means that particular driver's modifications stay open.

---

## 4. Dependency compatibility report

**Third-party crates (VERIFIED from `cargo metadata`, the whole lock file):**

| Closure | Licences | With GPL-2.0-only | With Apache-2.0 |
|---------|----------|-------------------|-----------------|
| Kernel (4 crates: `bitflags`, `limine`, `portable-atomic`, `noto-sans-mono-bitmap`) | MIT or Apache dual, MIT | compatible (take MIT) | compatible |
| Supervisor (24 crates) | MIT/Apache dual, MIT, BSD-3-Clause (dalek, `subtle`), `Unicode-3.0` and MIT/Apache (`unicode-ident`, build-time only) | compatible | compatible |
| `lib/tls` (49 crates) | the above plus ISC (`rustls-webpki`, `untrusted`) | compatible | compatible |
| `osdev` (host only) | adds `Unicode-3.0` (ICU), `sync_wrapper` Apache-2.0, `ryu` Apache-2.0 OR BSL-1.0, `r-efi` (take MIT) | `sync_wrapper` would not be, but `osdev` becomes Apache-2.0 | compatible |

- No third-party GPL, LGPL-only or MPL code is linked anywhere.
- No vendored third-party source was found outside `nonfree/` (binaries) and generated tables (F5).

**Project crates:** the incompatibilities are F1, F2, F3 and F5.

**Bootloader and firmware in release images:**

- Limine is BSD-2-Clause, a separate program.
- The Raspberry Pi boot firmware is ASSUMED to be fetched rather than committed: none is tracked.
- Every release image has to carry these notices (section 7, step 6).

---

## 5. Proposed exception text (DRAFT, LEGAL REVIEW REQUIRED: L2, L3)

> **GodspeedOS System Interface Exception, version 1.0**
>
> This exception is an additional permission from the copyright holders of the GodspeedOS kernel
> (MISCIS) and supervisor, both licensed under the GNU General Public License, version 2 only.
>
> **1. Normal use.** A program that uses the kernel or the supervisor only through the System Interface
> is, in the copyright holders' view, normal use of the system and not a work based on the kernel or
> the supervisor. The System Interface is:
> (a) the kernel's system calls, entered by the user-mode trap instruction;
> (b) messages exchanged over IPC endpoints, including the supervisor's documented message formats;
> (c) capabilities obtained, held, transferred, invoked or revoked through (a) or (b);
> (d) the service contract, package and image formats the supervisor reads; and
> (e) the GodspeedOS SDK and other libraries the project publishes under a permissive licence for using
> (a) to (d).
>
> **2. Distribution together.** As an additional permission, you may distribute the kernel or the
> supervisor, or a work based on either, together with programs that meet paragraph 1, including an
> image of such a program, or of device firmware, embedded in the kernel's or the supervisor's binary
> or boot image so that it can be loaded into its own address space. Doing so does not make those
> programs or that firmware subject to the GPL.
>
> **3. What this exception does not cover.** It does not apply to code that runs in the kernel's
> privileged mode, to code linked into the kernel or the supervisor other than as an embedded image
> under paragraph 2, or to any modification of the kernel or the supervisor themselves. Those remain
> under the GPL, version 2 only.
>
> **4. Your versions.** If you modify the kernel or the supervisor, you may extend this exception to
> your version, but you are not obliged to. If you do not wish to, delete this exception from your
> version.

What it can and cannot do:

- **Paragraph 1 is an interpretation, not a guarantee.** Whether a program is a derived work is decided
  by copyright law, not by the licensor. The statement binds the people who make it, which is useful
  evidence and an estoppel against them. It is not a ruling. Linux's syscall note has the same status.
- **Paragraph 2 is a real permission**, because the copyright holder grants it. It binds only code the
  holder owns or receives under the same terms. That is why contributions must come in under the
  exception too (section 7, step 2).
- **GPL-2.0 has no "additional permissions" clause** the way GPL-3.0 section 7 does. Exceptions of this
  kind (Linux's syscall note, the Classpath exception) work in practice, but the exact wording should be
  checked (L2).
- **SPDX.** The Linux note has its own identifier, `Linux-syscall-note`; ours would not. A custom
  exception is written `GPL-2.0-only WITH LicenseRef-Godspeed-system-interface-exception`. REUSE
  accepts this, but standard SPDX 2.3 tools may warn on a `LicenseRef` after `WITH` (SPDX 3.0 has
  `AdditionRef` for exactly this). Item L7.

---

## 6. GPL version, and where I disagree with the brief

**GPL-2.0-only against the alternatives. RECOMMENDED: keep GPL-2.0-only.**

| | GPL-2.0-only | GPL-2.0-or-later | GPL-3.0 |
|---|---|---|---|
| Apache-2.0 code can be linked in | no (hence F1) | no, unless taken under 3 | yes |
| Explicit patent licence | implied only | implied only | yes |
| Anti-tivoization (installation information for consumer devices) | no | no | yes |
| The holder controls future terms | yes | the FSF decides later versions | yes |

GPL-3.0 would remove F1 without dual licensing. But its installation-information rule applies to
consumer products, and OEMs that lock signed images with their own trust roots are exactly the adopters
the brief wants to welcome. "Or later" gives the FSF a say over future terms. Nothing found here is
material enough to change the default.

**Where I would modify or rebut the brief:**

- **R1. "Apache-2.0" for shared libraries should be "MIT OR Apache-2.0".** Anything linked into the
  supervisor must be GPL-2.0-compatible, and Apache-2.0 alone is not (F1). The brief allows for this
  ("permissive or dual licensing where necessary"); the audit shows where it is necessary.
- **R2. "Userspace drivers are Apache-2.0" cannot hold for every driver today.** Code derived from GPL
  Linux code stays GPL whatever the project decides (F5). Those drivers stay GPL until their provenance
  is reviewed or they are rewritten from datasheets.
- **R3. Documentation under Apache-2.0 works, but CC-BY-4.0 is the usual choice for prose.** I keep
  Apache-2.0 because the brief says so and because the site `{{#include}}`s source code into pages, so a
  single licence is simpler. This is your call.
- **R4. GPL on the Lean proofs is fine, but protects little.** A closed fork of the kernel does not need
  the proofs, and anyone extending the model must then publish their extension under the GPL, which is
  also what most verification projects want. I keep GPL-2.0-only as the brief asks.
- **R5. Copyleft strength depends on authorship (L1).** It deserves to be said in plain words, not
  buried.

---

## 7. Implementation plan

**What was done, 2026-12-12**, against the plan below:

1. `LICENSES/` holds GPL-2.0-only, Apache-2.0 and MIT (unmodified SPDX texts) and the three firmware
   licences (byte copies of `nonfree/*/LICENCE`, checked identical on every build). No OFL or BSD-2 text
   was added: REUSE treats an unused licence text as an error, and those notices live in
   `THIRD-PARTY-NOTICES.md`. The exception is NOT in `LICENSES/`; its draft is
   `docs/system-interface-exception.md`. `sdk/LICENSE` was replaced by `LICENSE-MIT` and `LICENSE-APACHE`
   in each library and `examples/`. `NOTICE` was rewritten.
2. `CONTRIBUTING.md`: inbound equals outbound, no CLA, a DCO sign-off, and a rule on code from elsewhere.
3. SPDX: 236 files retagged and 19 contracts tagged; `REUSE.toml` covers what cannot carry a comment.
4. Every crate's `license` field (56), each matching its tree.
5. `scripts/spdx_check.py` rewritten; it is in `osdev`'s `EXTRA_CHECKS` and the release workflow, and
   self-tests every rule against a planted defect.
6. `scripts/licence_bundle.py`, run at the end of every `scripts/board.py` build and with `--strict` in the
   release workflow, which also publishes the source archive of the released commit. It writes beside the
   image rather than onto its boot partition, so no boot medium's layout changed.
7. `docs/licensing.md` rewritten (the site page includes it), with the FAQ; `README.md`,
   `kernel/src/arch/README.md` and `lib/tls` updated.

The plan as proposed:

1. **Licence texts.** Add `LICENSES/` in the REUSE layout: `GPL-2.0-only.txt`, `Apache-2.0.txt` and
   `MIT.txt`, unmodified from SPDX; `OFL-1.1.txt` and `BSD-2-Clause.txt` for the font and Limine notices;
   and `LicenseRef-Godspeed-system-interface-exception.txt`. Keep `LICENSE` and `sdk/LICENSE` as they
   are, and replace `NOTICE` with a summary of the split.
2. **Contributor terms.** Add a DCO sign-off and an "inbound = outbound" rule to `CONTRIBUTING.md`, so
   that the exception and the dual licences stay grantable as contributors arrive.
3. **SPDX on every file.** Retag source files per section 3, and add tags to Lean, Python, shell, TOML
   and `.gsh` files. Files that cannot carry a comment (JSON, images, `.gsp` fixtures, Markdown with
   front-matter rules) are covered in `REUSE.toml`. Third-party notices are preserved untouched.
4. **Cargo metadata.** Set `license = "..."` in all 57 `Cargo.toml` files; the kernel and supervisor get
   `GPL-2.0-only WITH LicenseRef-...`, which needs `license-file` for crates.io tools (L7).
5. **Automated checks.** Extend `scripts/spdx_check.py` (already in the build), never weaken it. It
   will check:
   - every tracked file is covered, by a tag or by `REUSE.toml`;
   - each file's licence is its tree's;
   - every crate's `license` field matches its files;
   - every crate in the kernel or supervisor link closure, and every file `#[path]`'d into one, is
     GPL-2.0-compatible;
   - every third-party crate in the lock file has a licence on an allow-list.

   Each check runs a mutant against itself, as the other gates do.
6. **Release artefacts.** `board.py` and `osdev image` place `LICENSES/`, `NOTICE` and a third-party
   list (Limine, Noto/OFL, firmware licences, the crate list with versions) on every image's boot
   partition, plus a written offer or URL for the corresponding source of the GPL parts at the exact
   commit.
7. **Documentation.** Rewrite `docs/licensing.md` (and so its site page) for the new model, with the
   FAQ the brief asks for, and update the `docs/licensing.md` table, `NOTICE`, `README.md` and the
   developer guides.

Steps 1 to 7 change no functional code, no invariant and no gate's strictness.

---

## 8. For specialist legal review

- **L1. AI co-authorship.** A large share of the kernel and supervisor was written with an AI
  assistant. Under current US Copyright Office guidance, material generated by AI without sufficient
  human authorship is not protected by copyright, and the GPL can only be enforced on protected
  expression. Where the line falls for this codebase decides how much of the "protected foundation" the
  copyleft can actually protect. This does not block relicensing, since there is no other rights holder,
  but it bears directly on the brief's goal.
- **L2. The exception's wording** (section 5), and whether paragraph 1 should be kept as an
  interpretation or dropped in favour of paragraph 2 alone.
- **L3. Embedded images** (F4): whether paragraph 2 is enough for an OEM that embeds proprietary
  services in its own supervisor build.
- **L4. Driver provenance** (F5): which of `wifi-usb`, `dwc2`, `wifi-driver`, `lib/wifi`, `nic-driver`,
  `audio-driver` and `xhci` contain protectable expression taken from GPL sources, and whether register
  tables count as such.
- **L5. Firmware** of unstated licence built into a GPL binary (F6).
- **L6. The OFL font glyphs** inside the GPL kernel (F7).
- **L7. SPDX and crates.io** handling of a custom exception (`LicenseRef` after `WITH`).
- **L8. Patent position** of GPL-2.0-only for the core, versus offering an explicit patent grant for it
  separately.
- **L10. `cyw43-driver` quotations** (provenance register WD-N1): verbatim C from a driver whose licence
  restricts use, quoted in a GPL file's comments. Whether quotation of that length is permitted, and
  whether the quotes must go now rather than when `wifi-driver` is relicensed.
- **L11. Circle (GPL-3.0-or-later)** cited for the Pi PWM clock sequence in the GPL-2.0-only kernel
  (register K-W2): confirm nothing protectable was taken, since GPL-3.0 code cannot be carried by it.
- **L12. Source offer.** The release workflow now publishes the source archive beside the images
  (GPL-2.0 section 3(a) when they are distributed together). Whether that suffices for downstream
  redistributors, and the wording of `SOURCE.md` in the bundle.
- **L9. Trademark.** None of the brief's freedoms extends to the name "GodspeedOS". If independent
  distributions are welcome, a short trademark policy will matter more to them than any licence term.
  No policy exists today.
