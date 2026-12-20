#!/usr/bin/env python3
"""Every arch must provide every `arch::imp` member the NEUTRAL kernel actually calls.

WHY. `arch_boundary_check.py` enforces the boundary in one direction: neutral code may only reach
hardware through `arch::imp`. This enforces the other direction - that each arch actually ANSWERS
that seam.

The gap was real and it cost a rotted port. `kernel/src/arch/riscv64/` sat in the tree accumulating
35 compile errors, every one a seam member the neutral kernel had grown since the stub was written.
The compiler would have said so instantly - but nothing ever built that target, so the errors were
latent rather than loud. Same shape as a test that only runs when named: a rule enforced on one build
path is enforced on none.

Compiling every arch would also catch it, and costs minutes per target plus a toolchain for each.
This costs a grep, needs no toolchain, and can therefore run on every build path - which is the
property that actually decides whether a check protects anything.

THE SEAM IS DEFINED BY USE, not by a list somebody maintains. A list would drift from the code it
describes, which is the failure being fixed. So the members are discovered by scanning the neutral
kernel for what it calls, and any arch missing one is named.

WHAT "ANSWERS" MEANS, so a pass is not read as more than it is: a member counts as present when a
`pub fn/const/static/struct/enum/type/mod` of that name, or a `pub use` naming it, appears ANYWHERE in
the arch's directory. It does not prove the item is reachable as `arch::imp::NAME`, nor that it has the
signature the neutral kernel calls; the compiler is the only check of that. An arch dir with no
`mod.rs` is not examined, and the SCAFFOLDS below are reported every run but never fail it.

Exit 0 when every port (every arch not in SCAFFOLDS) answers the seam, 1 otherwise, 2 when the
self-test of the scan itself fails (run every time, before the real scan is believed).
"""

import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
KSRC = os.path.join(ROOT, "kernel", "src")
ARCHES = os.path.join(KSRC, "arch")

# A call under `#[cfg(target_arch = "...")]` is required only of THAT arch. Ignoring this produced
# three false alarms on aarch64 and arm - both of which compile - and a check with false alarms gets
# switched off, which is worse than no check at all (the lesson `site_check.py` records).
CFG_ARCH = re.compile(r'#\[cfg\([^\]]*target_arch\s*=\s*"[^"]+"[^\]]*\)\]')
NEWLINE = chr(10)


# SCAFFOLDS, not ports. These exist to prove the seam generalises to a fourth and fifth ISA; nothing
# builds them and no board is targeted, so they are reported as drift-to-be-expected rather than
# failing the check. Removing a name from here is how a scaffold BECOMES a port - a deliberate act,
# the same shape as pinning a feature in COMMANDMENTS.baseline.toml.
#
# `riscv64` was on this list and has come off it: it now compiles and boots under QEMU `virt`, so it
# is held to the seam like any other port.
SCAFFOLDS = {
    "riscv32":     "no board targeted; rv32 is a size study, not a port",
    "loongarch64": "no toolchain target installed, no hardware",
    "s390x":       "no toolchain target installed, no hardware",
}


def arch_dirs():
    """An arch dir with no `mod.rs` is not yet a port."""
    out = []
    for n in sorted(os.listdir(ARCHES)):
        d = os.path.join(ARCHES, n)
        if os.path.isdir(d) and os.path.exists(os.path.join(d, "mod.rs")):
            out.append(n)
    return out


def read(p):
    try:
        with open(p, encoding="utf-8", errors="ignore") as f:
            return f.read()
    except OSError:
        return ""


def neutral_files():
    """Everything under kernel/src EXCEPT kernel/src/arch - the layers held to the boundary."""
    for base, dirs, files in os.walk(KSRC):
        if os.path.abspath(base).startswith(os.path.abspath(ARCHES)):
            continue
        dirs[:] = [d for d in dirs if os.path.join(base, d) != ARCHES]
        for f in files:
            if f.endswith(".rs"):
                yield os.path.join(base, f)


def strip_arch_gated(text):
    """Drop what a `#[cfg(target_arch = ...)]` attribute guards: the braced item that follows, or the
    rest of the statement when it guards a single expression."""
    out, i = [], 0
    for m in CFG_ARCH.finditer(text):
        if m.start() < i:
            continue                      # already inside a region an earlier gate swallowed
        out.append(text[i:m.start()])
        j = m.end()
        while j < len(text) and text[j].isspace():
            j += 1
        brace = text.find("{", j)
        semi = text.find(";", j)
        nl = text.find(NEWLINE, j)
        candidates = [c for c in (brace, semi, nl) if c != -1]
        if not candidates:
            i = len(text)
            continue
        first = min(candidates)
        if first == brace:
            depth, k = 0, brace
            while k < len(text):
                if text[k] == "{":
                    depth += 1
                elif text[k] == "}":
                    depth -= 1
                    if depth == 0:
                        k += 1
                        break
                k += 1
            i = k
        else:
            i = first + 1
    out.append(text[i:])
    return "".join(out)


IDENT = r"[A-Za-z_][A-Za-z0-9_]*"
LINE_COMMENT = re.compile(r"//[^\n]*")


def scan(text, top, moded):
    """Every seam member one neutral file names, in the four forms the kernel writes:

    - a path, `arch::imp::NAME` or `arch::imp::MOD::NAME`, any case (`BootInfo`, `ELF_MACHINE`);
    - a use list, `use crate::arch::imp::{a, B}` or `use crate::arch::imp::MOD::{a, B}`;
    - a module alias, `use crate::arch::imp::MOD;` and then `MOD::NAME` in the same file.

    Before 2026-12-11 only the first form in lower case was read, so `BootInfo`, `ELF_MACHINE`,
    `CONSOLE_READ_WAITER` and every member brought in by a use list were not held to the seam
    (`backlog/90` E2). Comments are dropped first: a name a comment cites is not a call."""
    text = LINE_COMMENT.sub("", strip_arch_gated(text))

    def add(mod, name):
        if name in ("self", "super", "crate", "*"):
            if mod is not None:
                top.add(mod)
            return
        if mod is None:
            top.add(name)
        else:
            moded.setdefault(mod, set()).add(name)

    for m in re.finditer(r"arch::imp::(?:(%s)::)?\{([^}]*)\}" % IDENT, text):
        mod = m.group(1)
        for item in m.group(2).split(","):
            item = item.strip().split(" as ")[0].strip()
            if item:
                add(mod, item)
    for m in re.finditer(r"arch::imp::(%s)(?:::(%s))?" % (IDENT, IDENT), text):
        add(m.group(1) if m.group(2) else None, m.group(2) or m.group(1))
    for m in re.finditer(r"use\s+(?:crate::)?arch::imp::([a-z_][a-z0-9_]*)\s*;", text):
        mod = m.group(1)
        for u in re.finditer(r"(?<![A-Za-z0-9_:])%s::(%s)" % (re.escape(mod), IDENT), text):
            add(mod, u.group(1))


def wanted():
    """The seam members the neutral kernel names, excluding anything reached only under a
    `target_arch` gate."""
    top, moded = set(), {}
    for f in neutral_files():
        scan(read(f), top, moded)
    # A name used BOTH ways (`imp::pci` alone and `imp::pci::init`) is a module, not a member.
    top -= set(moded)
    return top, moded


def arch_text(arch):
    """An arch's whole source - members may live in submodules the arch re-exports."""
    d = os.path.join(ARCHES, arch)
    out = []
    for base, _, files in os.walk(d):
        for f in files:
            if f.endswith(".rs"):
                out.append(read(os.path.join(base, f)))
    return NEWLINE.join(out)


def defines(text, name):
    """Is `name` defined as a public item, or brought in by a re-export?"""
    if re.search(r"pub\s+(?:unsafe\s+)?(?:extern\s+\"[^\"]*\"\s+)?(?:fn|const|static|struct|enum|type|mod)\s+%s\b"
                 % re.escape(name), text):
        return True
    for m in re.finditer(r"pub\s+use\s+[^;]+;", text):
        if re.search(r"\b%s\b" % re.escape(name), m.group(0)):
            return True
    return False


def selftest():
    """Run on every invocation: each form `scan` reads, and the definitions `defines` accepts, on
    fixed text. A scan that stopped reading one of them would shrink the seam quietly - the count would
    fall and every port would still pass - so it fails here instead, before the real run is believed."""
    cases = [
        ("crate::arch::imp::halt();", "halt", None),
        ("crate::arch::imp::CONSOLE_READ_WAITER.store(1, R);", "CONSOLE_READ_WAITER", None),
        ("fn f(p: *const arch::imp::BootInfo) {}", "BootInfo", None),
        ("use crate::arch::imp::{read_user_bytes, ELF_CLASS as C};", "ELF_CLASS", None),
        ("use crate::arch::imp::page_tables::{map_in_active_tables, PageFlags};", "PageFlags", "page_tables"),
        ("use crate::arch::imp::pci;" + NEWLINE + "let x = pci::xhci();", "xhci", "pci"),
        ("crate::arch::imp::context_switch::switch_context(a, b);", "switch_context", "context_switch"),
    ]
    bad = []
    for text, name, mod in cases:
        top, moded = set(), {}
        scan(text, top, moded)
        if name not in (top if mod is None else moded.get(mod, set())):
            bad.append("scan missed `%s` in: %s" % (name, text.replace(NEWLINE, " ")))
    top, moded = set(), {}
    scan("//! cites `arch::imp::NOT_A_MEMBER`" + NEWLINE, top, moded)
    if "NOT_A_MEMBER" in top:
        bad.append("scan took a name a comment cites")
    for decl in ("pub fn x()", "pub unsafe fn x()", 'pub unsafe extern "C" fn x()', "pub static x: u8",
                 "pub use a::x;"):
        if not defines(decl, "x"):
            bad.append("defines refused: %s" % decl)
    if defines("fn x()", "x") or defines("pub fn xy()", "x"):
        bad.append("defines accepted a private or different item")
    return bad


def main():
    bad = selftest()
    if bad:
        print("arch seam: SELF-TEST FAILED - the scan would not see the whole seam:")
        for b in bad:
            print("  " + b)
        return 2
    top, moded = wanted()
    arches = arch_dirs()
    problems = []

    scaffold_gaps = {}
    for arch in arches:
        text = arch_text(arch)
        sink = scaffold_gaps.setdefault(arch, []) if arch in SCAFFOLDS else problems
        for name in sorted(top):
            if not defines(text, name):
                sink.append("%s: missing `arch::imp::%s`" % (arch, name))
        for mod, members in sorted(moded.items()):
            if not defines(text, mod):
                sink.append("%s: missing module `arch::imp::%s`" % (arch, mod))
                continue
            for name in sorted(members):
                if not defines(text, name):
                    sink.append("%s: missing `arch::imp::%s::%s`" % (arch, mod, name))

    total = len(top) + sum(len(v) for v in moded.values())
    ports = [a for a in arches if a not in SCAFFOLDS]

    if not problems:
        print("arch seam: all %d port(s) answer every one of the %d `arch::imp` members the neutral "
              "kernel calls" % (len(ports), total))
        print("  ports:     %s" % ", ".join(ports))
        for a, gaps in sorted(scaffold_gaps.items()):
            if gaps:
                # Said out loud, every run. A scaffold that is quietly behind is how `riscv64` reached
                # 35 compile errors without anyone knowing.
                print("  scaffold:  %-12s %d member(s) behind - %s" % (a, len(gaps), SCAFFOLDS[a]))
        return 0

    print("arch seam: %d member(s) missing - an arch that does not answer the seam cannot compile,"
          % len(problems))
    print("and will not be noticed until somebody builds that target." + NEWLINE)
    for p in problems:
        print("  %s" % p)
    print(NEWLINE + "Add a body (a stub is fine, and honest) to the arch named, or - if the member is")
    print("genuinely x86-only - stop calling it from the neutral layers.")
    return 1


if __name__ == "__main__":
    sys.exit(main())
