# The GodspeedOS System Interface Exception (DRAFT)

> **Status: DRAFT. NOT IN FORCE.** This text is proposed and awaits specialist legal review
> (`audits/2026-12-12-licensing-audit.md` section 8, L2, L3, L5, L7). It is not part of any licence, no
> file in the repository is licensed under it, and no `SPDX-License-Identifier` names it. Until the
> copyright holder adopts it, the GNU General Public License, version 2 only, alone governs the kernel and
> the supervisor. Do not rely on this text.

## Why it exists

The kernel and the supervisor are GPL-2.0-only, and everything that runs on them is meant to be free of
that copyleft (`docs/licensing.md` 2). On a microkernel the line is structural: a service is a separate
program in its own address space, and it reaches the kernel only by system calls and the supervisor only
by IPC. The copyright holder does not regard such a program as a work based on the kernel, the same
position Linux states in its syscall note.

Two things make a written exception worth having anyway:

1. **The statement should have a stable name and text**, not live in prose that can drift, so that a
   company's lawyer can cite it.
2. **The supervisor's binary contains other programs.** Every service's image is built into it (with
   `include_bytes!`) so that the supervisor can load it. An OEM's own build would embed its proprietary
   drivers in the same way. That is one file holding a GPL program and many others, which is exactly
   where the "mere aggregation" argument is weakest (audit F4). Paragraph 2 below grants it explicitly.

## The proposed text

> **GodspeedOS System Interface Exception, version 1.0 (DRAFT)**
>
> This exception is an additional permission from the copyright holders of the GodspeedOS kernel (MISCIS)
> and supervisor, which are licensed under the GNU General Public License, version 2 only. It applies only
> to code whose copyright those holders own and have placed under this exception.
>
> **1. Normal use.** A program that uses the kernel or the supervisor only through the System Interface is,
> in the copyright holders' view, normal use of the system and not a work based on the kernel or the
> supervisor. The System Interface is:
>
> (a) the kernel's system calls, entered by the user-mode trap instruction;
> (b) messages exchanged over IPC endpoints, including the supervisor's documented message formats;
> (c) capabilities obtained, held, transferred, invoked or revoked through (a) or (b);
> (d) the service contract, package and image formats the supervisor reads; and
> (e) the GodspeedOS SDK and the other libraries the project publishes under a permissive licence for
> using (a) to (d).
>
> **2. Distribution together.** As an additional permission, you may distribute the kernel or the
> supervisor, or a work based on either, together with programs that meet paragraph 1, including an image
> of such a program, or of device firmware, built into the kernel's or the supervisor's binary or boot
> image so that it can be loaded into its own address space or device. Doing so does not make those
> programs or that firmware subject to the GPL.
>
> **3. What this exception does not cover.** It does not apply to code that runs in the kernel's privileged
> mode, to code linked into the kernel or the supervisor other than as an image under paragraph 2, or to
> any modification of the kernel or the supervisor themselves. Those remain under the GPL, version 2 only.
>
> **4. Your versions.** If you modify the kernel or the supervisor, you may extend this exception to your
> version, but you are not obliged to. If you do not wish to, delete this exception from your version.

## What it can and cannot do

- **Paragraph 1 is a statement of interpretation, not a guarantee.** Whether a program is a derived work
  is decided by copyright law, not by the licensor. The statement binds those who make it, and it is
  useful evidence of the boundary they intend; it is not a ruling. Linux's syscall note has the same
  standing.
- **Paragraph 2 is a real permission**, because the copyright holder grants it. It can only cover code the
  holder owns, or code contributed under the same terms (`CONTRIBUTING.md`, Licence).
- **It cannot cover what the holder does not own.** Code in the kernel or the supervisor that is
  third-party or derived from third-party work stays under its own terms, whatever this exception says:
  - the crates the kernel and the supervisor link (all MIT, BSD or ISC options; listed in each image's
    licence bundle);
  - `kernel/src/arch/riscv64/display.rs`, whose HDMI PHY sequence and display controller register list
    were transcribed from StarFive's GPL-2.0 vendor driver (audit, kernel provenance D1, D2);
  - the Noto Sans Mono glyphs (SIL OFL 1.1).
  None of these concerns a program that uses the System Interface; they are listed so the exception is
  never read as covering them.
- **GPL-2.0 has no clause for additional permissions** the way GPL-3.0 section 7 does. Exceptions of this
  kind (Linux's syscall note, the GNU Classpath exception) work in practice; the exact wording is for the
  legal review.
- **SPDX.** Once adopted, a file under it would be tagged
  `GPL-2.0-only WITH LicenseRef-Godspeed-System-Interface-Exception`. REUSE accepts that form; some SPDX 2.3
  tools warn on a `LicenseRef` after `WITH` (SPDX 3.0 has `AdditionRef` for it), and crates.io accepts only
  listed exceptions, so the crates would use `license-file` instead.

## Adopting it

Adoption is the copyright holder's decision, after review. It would mean: moving the final text to
`LICENSES/LicenseRef-Godspeed-System-Interface-Exception.txt`, retagging the kernel and supervisor files and
their two `Cargo.toml` files, updating `scripts/spdx_check.py`'s `POLICY`, and recording the date here and
in `docs/licensing.md`.
