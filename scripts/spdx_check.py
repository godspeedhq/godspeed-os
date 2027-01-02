#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Every tracked file says which licence it is under, it is the licence of its tree, and no binary mixes two
licences that cannot be mixed.

WHY. `docs/licensing.md` splits the repository: the kernel and the supervisor are GPL-2.0-only, the
libraries the supervisor links are `MIT OR Apache-2.0`, and the rest is Apache-2.0, except the trees a
provenance review has not cleared yet. A file whose terms a reader must guess is a file nobody can safely
reuse, and the guess matters most where the licences meet: Apache-2.0 alone cannot be linked into a
GPL-2.0-only binary, so a crate the supervisor links that loses its MIT option breaks the GPL for everyone
who redistributes the supervisor (`audits/2026-12-12-licensing-audit.md`, F1). Nothing in a compiler
notices that. This does.

WHAT IT CHECKS, on every build (`osdev`'s `EXTRA_CHECKS`):

  1. COVERED. Every tracked file has a licence: an `SPDX-License-Identifier:` in its first lines, or a
     `REUSE.toml` annotation (the REUSE convention, https://reuse.software). The licence texts themselves
     (`LICENSES/`, `LICENSE`, and a library's `LICENSE-*`) are exempt, as REUSE exempts them. A file with both must say the
     same in both.
  2. KNOWN. Every licence named has its text in `LICENSES/`, and every text there is used.
  3. ITS TREE'S. Each file's licence is the one `POLICY` gives its tree, longest prefix first.
  4. CARGO. Every crate's `license` field is its tree's licence, so a crate copied out of this repository
     still says what it is.
  5. NO GPL BINARY LINKS WHAT GPL-2.0 CANNOT CARRY. Every crate in the link closure of every GPL-2.0-only
     crate (the kernel, the supervisor, and any tree not yet relicensed) (normal dependencies, from `cargo metadata`) has a GPL-2.0-compatible option. So does every
     file a GPL crate compiles in by `#[path]` or embeds by `include_str!`/`include_bytes!` from another
     tree. In the other direction, a permissive crate may not compile in or embed a GPL-only file. A whole
     program image built in by `include_bytes!(env!(..))` (the supervisor's services) is not a source include:
     it is the case the System Interface Exception draft exists for (`docs/system-interface-exception.md`).
  6. THIRD-PARTY CRATES. Every crate in the lock file has a licence on `ALLOWED`.
  8. EACH LIBRARY CARRIES ITS TEXTS. A crate under `lib/`, the SDK, `gs` and `examples/` are what people copy
     out on their own, so each holds `LICENSE-MIT` / `LICENSE-APACHE` for its licence, identical to `LICENSES/`.
  7. FIRMWARE. Each `LICENSES/LicenseRef-*-firmware.txt` is byte-identical to the `LICENCE` beside its blob.

THE EXCEPTIONS ARE NAMED, with the reason, and may only shrink (`RECORDED`). Changing a file's licence is the
copyright holder's decision, never a checker's.

THE CHECK CHECKS ITSELF. Before reading the repository it runs each rule against synthetic input with one
defect planted, and fails (exit 2) if any rule misses its defect - a dead check is worse than none.

Exit 0 when everything passes, 1 on a finding, 2 when the self-test fails.
"""
from __future__ import annotations

import fnmatch
import io
import json
import os
import re
import subprocess
import sys

try:
    import tomllib  # Python 3.11 and later
except ImportError:  # the floor is 3.8 (scripts/python_floor_check.py): read REUSE.toml's own small shape
    tomllib = None

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

GPL = "GPL-2.0-only"
APACHE = "Apache-2.0"
DUAL = "MIT OR Apache-2.0"

# The licence of each tree, longest prefix first. A tree not listed is Apache-2.0. `docs/licensing.md` 1 is the
# prose form of this table; keep the two together.
POLICY = [
    # The protected core.
    ("kernel/", GPL),
    ("services/supervisor/", GPL),
    ("verification/", GPL),
    # They compile the kernel's own source files by `#[path]`.
    ("tests/kani/", GPL),
    ("tests/creusot/", GPL),
    ("tests/host-ipc/", GPL),
    # The supervisor links these, so each keeps a GPL-2.0-compatible option (rule 5).
    ("sdk/rust/", DUAL),
    ("stdlib/rust/", DUAL),
    ("lib/bootvol/", DUAL),
    ("lib/supcmd/", DUAL),
    ("lib/usb/", DUAL),
    ("lib/churn/", DUAL),
    ("lib/audio/", DUAL),
    # The GPL WiFi drivers link it; its review found nothing GPL-derived.
    ("lib/wifi/", DUAL),
    # A library like the rest: dual so a GPL binary could link it (rule 5).
    ("lib/tls/", DUAL),
    ("contracts/", DUAL),
    # Every service's contract is the public contract format, and the supervisor compiles each one in as text.
    ("services/*/contracts/", DUAL),
    # The banner: the kernel and the shell both print it.
    ("assets/", DUAL),
    # Files the supervisor compiles in by `#[path]` from crates that are otherwise not its own.
    ("services/probe/src/table.rs", DUAL),
    ("services/godspeed-pm/src/toml_lines.rs", DUAL),
    ("services/godspeed-pm/src/meta.rs", DUAL),
    ("services/godspeed-pm/src/check.rs", DUAL),
    # Its build script includes this one, and so does `osdev`.
    ("osdev/src/trim_elf.rs", DUAL),
    # Not yet cleared, so not relicensed (`audits/2026-12-12-licensing-audit.md` F5).
    ("services/wifi-usb/", GPL),
    ("services/wifi-driver/", GPL),
    ("services/dwc2/", GPL),
    # Compiled from Linux's `GPL-2.0 OR MIT` device tree sources for the board (audit F8).
    ("boot/visionfive/dtbs/", "GPL-2.0-only OR MIT"),
    # Vendor firmware, under each vendor's own terms (`docs/licensing.md` 5a).
    ("nonfree/aic8800d80/", "LicenseRef-AICSemi-AIC8800D80-firmware"),
    ("nonfree/brcm43455/", "LicenseRef-Broadcom-CYW43455-firmware"),
    ("nonfree/rtl8192cu/", "LicenseRef-Realtek-RTL8192CU-firmware"),
]
DEFAULT = APACHE

# Licence texts: REUSE does not ask them to carry a licence of their own.
TEXTS = ("LICENSES/", "LICENSE")
TEXT_FILE = {"MIT": "LICENSE-MIT", "Apache-2.0": "LICENSE-APACHE"}
CARRY_TEXTS = ("lib/", "sdk/rust/", "stdlib/rust/", "examples/")

# Named exceptions to rule 3 or rule 5, each with its reason. The list may only shrink.
RECORDED: dict = {}
HIT: set = set()  # the recorded exceptions this run still needed; one never needed is stale

# Licences a GPL-2.0-only binary may carry, and licences any crate in the lock file may have.
GPL2_COMPATIBLE = {
    "GPL-2.0-only", "GPL-2.0-or-later", "LGPL-2.1-or-later", "MIT", "MIT-0", "BSD-1-Clause", "BSD-2-Clause",
    "BSD-3-Clause", "ISC", "Zlib", "0BSD", "Unlicense", "CC0-1.0", "BSL-1.0", "Unicode-3.0", "Unicode-DFS-2016",
    "Apache-2.0 WITH LLVM-exception",
}
ALLOWED = GPL2_COMPATIBLE | {"Apache-2.0", "MPL-2.0"}

TAG = re.compile(r"SPDX-License-Identifier:\s*([A-Za-z0-9.+\-() ]+?)\s*(?:-->|\*/|$)", re.M)
HEAD_LINES = 12
INCLUDE = re.compile(r'(#\[path\s*=\s*|include_str!\(\s*|include_bytes!\(\s*)"([^"]+)"')


# ---------------------------------------------------------------------------------------------------------
# SPDX expressions: just enough to answer "is there an option made only of these licences?"
# ---------------------------------------------------------------------------------------------------------

def options(expr):
    """The alternatives of an expression, each a set of licences that must ALL be accepted."""
    e = expr.replace("/", " OR ").strip()
    e = re.sub(r"\s+", " ", e)

    def split_top(s, word):
        parts, depth, cur, i = [], 0, "", 0
        while i < len(s):
            c = s[i]
            depth += c == "("
            depth -= c == ")"
            if depth == 0 and s.startswith(" %s " % word, i):
                parts.append(cur)
                cur, i = "", i + len(word) + 2
                continue
            cur += c
            i += 1
        parts.append(cur)
        return [p.strip() for p in parts]

    def strip_parens(s):
        while s.startswith("(") and s.endswith(")"):
            depth, ok = 0, True
            for i, c in enumerate(s):
                depth += c == "("
                depth -= c == ")"
                if depth == 0 and i < len(s) - 1:
                    ok = False
                    break
            if not ok:
                break
            s = s[1:-1].strip()
        return s

    out = []
    for alt in split_top(strip_parens(e), "OR"):
        inner = strip_parens(alt)
        if inner != alt:
            out.extend(options(inner))
            continue
        terms = [strip_parens(t) for t in split_top(alt, "AND")]
        combos = [set()]
        for t in terms:
            sub = options(t) if (" OR " in t or " AND " in t) else [{t}]
            combos = [c | s for c in combos for s in sub]
        out.extend(combos)
    return out


def satisfiable(expr, accepted):
    return any(opt <= accepted for opt in options(expr))


def ids(expr):
    found = set()
    for opt in options(expr):
        for term in opt:
            found.update(p for p in term.split(" WITH ") if p)
    return found


# ---------------------------------------------------------------------------------------------------------
# The rules, as functions of data, so the self-test can feed them a planted defect.
# ---------------------------------------------------------------------------------------------------------

def want(rel, policy=None):
    policy = POLICY if policy is None else policy
    best = None
    for prefix, lic in policy:
        if "*" in prefix:
            hit = glob_re(prefix + "**").match(rel) is not None
        else:
            hit = rel == prefix or (prefix.endswith("/") and rel.startswith(prefix))
        if hit:
            if best is None or len(prefix) > len(best[0]):
                best = (prefix, lic)
    return best[1] if best else DEFAULT


def glob_re(pattern):
    """REUSE.toml globs: `*` stays inside one path segment, `**` crosses them."""
    out, i = "", 0
    while i < len(pattern):
        if pattern.startswith("**", i):
            out += ".*"
            i += 2
        elif pattern[i] == "*":
            out += "[^/]*"
            i += 1
        else:
            out += re.escape(pattern[i])
            i += 1
    return re.compile("^" + out + "$")


def annotation_for(rel, annotations):
    """The last matching REUSE.toml annotation wins, as REUSE specifies."""
    hit = None
    for ann in annotations:
        paths = ann.get("path")
        paths = [paths] if isinstance(paths, str) else paths
        if any(glob_re(p).match(rel) for p in paths):
            hit = ann
    return hit


def check_files(files, heads, annotations, policy=None, recorded=None):
    """Rules 1 and 3, and the inline-against-REUSE.toml agreement."""
    recorded = RECORDED if recorded is None else recorded
    bad, used = [], set()
    for rel in files:
        if rel.startswith(TEXTS[0]) or rel in TEXTS[1:] or os.path.basename(rel).startswith("LICENSE-"):
            continue
        inline = heads.get(rel)
        ann = annotation_for(rel, annotations)
        toml_lic = ann.get("SPDX-License-Identifier") if ann else None
        lic = inline or toml_lic
        if not lic:
            bad.append("%s: no licence - no `SPDX-License-Identifier:` in its first %d lines and no REUSE.toml "
                       "annotation covers it" % (rel, HEAD_LINES))
            continue
        if inline and toml_lic and inline != toml_lic:
            bad.append("%s: tagged `%s` in the file but `%s` in REUSE.toml - say one thing" % (rel, inline, toml_lic))
        used |= ids(lic)
        expected = want(rel, policy)
        if lic != expected and ("tree", rel) in recorded:
            HIT.add(("tree", rel))
        if lic != expected and ("tree", rel) not in recorded:
            bad.append("%s: under `%s`, but its tree is `%s` (docs/licensing.md 1)" % (rel, lic, expected))
    return bad, used


def read_reuse_toml(text):
    """REUSE.toml as this repository writes it: `key = "string"`, `key = ["a", "b"]`, `key = 1`, comments, and
    `[[annotations]]` tables. Used only where `tomllib` is missing; anything else in the file is an error,
    never silently skipped."""
    out, cur = {}, None
    for n, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line == "[[annotations]]":
            cur = {}
            out.setdefault("annotations", []).append(cur)
            continue
        m = re.match(r'^([A-Za-z][A-Za-z0-9_-]*)\s*=\s*(.+)$', line)
        if not m:
            raise SystemExit("spdx: REUSE.toml:%d: not a line this reader knows - %r (use Python 3.11+)" % (n, raw))
        key, val = m.group(1), m.group(2).strip()
        if val.startswith("["):
            items = re.findall(r'"([^"]*)"', val)
            if not val.endswith("]"):
                raise SystemExit("spdx: REUSE.toml:%d: a list must be on one line" % n)
            parsed = items
        elif val.startswith('"') and val.endswith('"'):
            parsed = val[1:-1]
        elif val.isdigit():
            parsed = int(val)
        else:
            raise SystemExit("spdx: REUSE.toml:%d: not a value this reader knows - %r" % (n, val))
        (out if cur is None else cur)[key] = parsed
    return out


def check_stale(recorded, hit):
    """Recorded exceptions may only shrink: one that no longer mismatches must be deleted."""
    return ["%s: a recorded exception that no longer mismatches - delete it from RECORDED (the list may only "
            "shrink)" % (key,) for key in sorted(set(recorded) - set(hit), key=str)]


def check_texts(used, texts):
    bad = []
    for lic in sorted(used):
        if lic not in texts:
            bad.append("LICENSES/%s.txt: missing - `%s` is used but its text is not in LICENSES/" % (lic, lic))
    for lic in sorted(set(texts) - used):
        bad.append("LICENSES/%s.txt: no file is under `%s` - an unused text says something untrue" % (lic, lic))
    return bad


def check_cargo(crates, policy=None):
    """Rule 4. `crates` maps a crate directory to its `license` field (None when absent)."""
    bad = []
    for d, lic in sorted(crates.items()):
        expected = want(d.rstrip("/") + "/Cargo.toml", policy)
        if lic is None:
            bad.append("%s/Cargo.toml: no `license` field - its tree is `%s`" % (d, expected))
        elif lic != expected:
            bad.append("%s/Cargo.toml: `license = \"%s\"`, but its tree is `%s`" % (d, lic, expected))
    return bad


def check_closure(roots, graph, licence_of):
    """Rule 5, link half: every crate a GPL root links has a GPL-2.0-compatible option."""
    bad = []
    for root in roots:
        seen, stack = set(), [root]
        while stack:
            node = stack.pop()
            if node in seen:
                continue
            seen.add(node)
            stack.extend(graph.get(node, ()))
        for node in sorted(seen):
            lic = licence_of.get(node)
            if not lic or not satisfiable(lic, GPL2_COMPATIBLE):
                bad.append("%s links %s, under `%s`, which a GPL-2.0-only binary cannot carry - it needs an "
                           "MIT or BSD option (audits/2026-12-12-licensing-audit.md F1)" % (root, node, lic))
    return bad


def check_includes(edges, lic_of_file, recorded=None):
    """Rule 5, source half. `edges` is (kind, including file, included file)."""
    recorded = RECORDED if recorded is None else recorded
    bad = []
    for kind, src, dst in edges:
        a, b = lic_of_file(src), lic_of_file(dst)
        if a is None or b is None or a == b:
            continue
        # Vendor firmware is a separate program for another processor, carried as data under its own terms
        # (docs/licensing.md 5a); it is never linked, so no licence of ours has to admit it.
        if b.startswith("LicenseRef-") and b.endswith("-firmware"):
            continue
        gpl_side = not satisfiable(a, ALLOWED - {GPL, "GPL-2.0-or-later"})
        if gpl_side:
            ok = satisfiable(b, GPL2_COMPATIBLE)
        else:
            ok = satisfiable(b, ALLOWED - {GPL, "GPL-2.0-or-later", "LGPL-2.1-or-later"})
        if not ok and (kind, src, dst) in recorded:
            HIT.add((kind, src, dst))
        if not ok and (kind, src, dst) not in recorded:
            bad.append("%s (`%s`) %s %s (`%s`): the two licences cannot share one binary" %
                       (src, a, "compiles in" if kind == "path" else "embeds", dst, b))
    return bad


def check_lock(packages):
    """Rule 6. `packages` is (name, version, licence or None)."""
    bad = []
    for name, ver, lic in packages:
        if not lic:
            bad.append("crate %s %s: no `license` field - read its terms and record them before using it" % (name, ver))
        elif not satisfiable(lic, ALLOWED):
            bad.append("crate %s %s: `%s` is not on ALLOWED" % (name, ver, lic))
    return bad


def check_carried(dirs, have, texts):
    """Rule 8. `dirs` maps a directory to its licence; `have` maps a path to its bytes; `texts` maps an id to
    the bytes of `LICENSES/<id>.txt`."""
    bad = []
    for d, lic in sorted(dirs.items()):
        for i in sorted(ids(lic)):
            name = TEXT_FILE.get(i)
            if name is None:
                continue
            got = have.get(d + "/" + name)
            if got is None:
                bad.append("%s/%s: missing - the directory is under `%s` and is copied out on its own" % (d, name, lic))
            elif got != texts.get(i):
                bad.append("%s/%s: differs from LICENSES/%s.txt" % (d, name, i))
    return bad


def check_firmware(pairs):
    """Rule 7. `pairs` is (LICENSES file, its bytes, nonfree LICENCE, its bytes)."""
    return ["%s: differs from %s - the copy must be the vendor's terms exactly" % (a, b)
            for a, abytes, b, bbytes in pairs if abytes != bbytes]


# ---------------------------------------------------------------------------------------------------------
# The self-test: each rule must catch the one defect planted for it.
# ---------------------------------------------------------------------------------------------------------

def selftest():
    misses = []

    def expect(name, findings):
        if not findings:
            misses.append(name)

    # The expression reader itself.
    if not satisfiable("MIT OR Apache-2.0", GPL2_COMPATIBLE) or satisfiable("Apache-2.0", GPL2_COMPATIBLE):
        misses.append("options: MIT OR Apache-2.0 / Apache-2.0")
    if not satisfiable("(MIT OR Apache-2.0) AND Unicode-3.0", GPL2_COMPATIBLE):
        misses.append("options: AND of an OR")
    if satisfiable("MIT AND Apache-2.0", GPL2_COMPATIBLE):
        misses.append("options: AND must need both")

    ann = [{"path": "docs/**", "SPDX-License-Identifier": APACHE}]
    expect("rule 1: an untagged, unannotated file", check_files(["kernel/x.rs"], {}, ann)[0])
    expect("rule 1: inline and REUSE.toml disagree",
           check_files(["docs/a.md"], {"docs/a.md": GPL}, ann, policy=[("docs/", GPL)])[0])
    expect("rule 3: a kernel file under Apache-2.0", check_files(["kernel/x.rs"], {"kernel/x.rs": APACHE}, [])[0])
    expect("rule 3: an SDK file that lost its MIT option",
           check_files(["sdk/rust/src/a.rs"], {"sdk/rust/src/a.rs": APACHE}, [])[0])
    expect("rule 2: a licence with no text", check_texts({"MIT", APACHE}, {APACHE}))
    expect("rule 2: a text no file uses", check_texts({APACHE}, {APACHE, "MIT"}))
    expect("rule 4: a crate with no licence field", check_cargo({"services/fs": None}))
    expect("rule 4: a crate whose field is not its tree's", check_cargo({"services/supervisor": APACHE}))
    expect("rule 5: the supervisor links an Apache-2.0-only crate",
           check_closure(["supervisor"], {"supervisor": ["sdk"]}, {"supervisor": GPL, "sdk": APACHE}))
    expect("rule 5: a transitive Apache-2.0-only crate",
           check_closure(["kernel"], {"kernel": ["a"], "a": ["b"]}, {"kernel": GPL, "a": "MIT", "b": APACHE}))
    lic = {"s.rs": GPL, "pm.rs": APACHE, "o.rs": APACHE, "g.rs": GPL}.get
    expect("rule 5: a GPL crate compiles in an Apache-2.0-only file",
           check_includes([("path", "s.rs", "pm.rs")], lic, recorded={}))
    expect("rule 5: an Apache-2.0 crate embeds a GPL file",
           check_includes([("embed", "o.rs", "g.rs")], lic, recorded={}))
    expect("rule 6: a GPL-3.0 crate in the lock file", check_lock([("x", "1", "GPL-3.0-only")]))
    expect("rule 6: a crate with no licence", check_lock([("x", "1", None)]))
    expect("rule 8: a dual-licensed library without its MIT text",
           check_carried({"lib/x": DUAL}, {"lib/x/LICENSE-APACHE": b"a"}, {"MIT": b"m", "Apache-2.0": b"a"}))
    expect("recorded exceptions may only shrink: a stale one",
           check_stale({("tree", "x.rs"): "why"}, set()))
    expect("rule 8: a library text that drifted",
           check_carried({"lib/x": APACHE}, {"lib/x/LICENSE-APACHE": b"b"}, {"Apache-2.0": b"a"}))
    expect("rule 7: a firmware text that drifted", check_firmware([("L", b"a", "N", b"b")]))

    # And the clean cases must stay clean, or every rule would "catch" everything.
    if check_closure(["supervisor"], {"supervisor": ["sdk"]}, {"supervisor": GPL, "sdk": DUAL}):
        misses.append("rule 5: a dual-licensed SDK must pass")
    if check_includes([("path", "s.rs", "d.rs")], {"s.rs": GPL, "d.rs": DUAL}.get, recorded={}):
        misses.append("rule 5: a GPL crate may compile in a dual-licensed file")
    return misses


# ---------------------------------------------------------------------------------------------------------
# Reading the repository.
# ---------------------------------------------------------------------------------------------------------

def git_files():
    out = subprocess.run(["git", "ls-files"], cwd=ROOT, capture_output=True, text=True)
    if out.returncode != 0 or not out.stdout.strip():
        raise SystemExit("spdx: `git ls-files` failed or listed nothing - refusing to pass a check that read nothing")
    return [p for p in out.stdout.split("\n") if p.strip()]


def inline_tag(path):
    try:
        with open(path, "rb") as f:
            raw = f.read(4096)
    except OSError:
        return None
    if b"\0" in raw:
        return None
    text = raw.decode("utf-8", errors="replace")
    head = "\n".join(text.split("\n")[:HEAD_LINES])
    m = TAG.search(head)
    return m.group(1).strip() if m else None


def cargo_metadata():
    # `--locked`, not `--offline`: the lock file decides every crate and is never changed, and a crate this
    # machine has not downloaded yet (one used only on another platform, on a fresh CI runner) is fetched
    # rather than failing the check. `--offline` failed the v0.33.0 release build on exactly that.
    out = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked"], cwd=ROOT,
                         capture_output=True, text=True)
    if out.returncode != 0:
        raise SystemExit("spdx: `cargo metadata --locked` failed - refusing to pass rules 4-6 unread:\n" + out.stderr[-2000:])
    return json.loads(out.stdout)


def main():
    misses = selftest()
    if misses:
        print("spdx: SELF-TEST FAILED - these rules did not catch the defect planted for them:")
        for m in misses:
            print("  " + m)
        return 2

    files = git_files()
    with open(os.path.join(ROOT, "REUSE.toml"), "rb") as f:
        raw = f.read()
    reuse = tomllib.loads(raw.decode("utf-8")) if tomllib else read_reuse_toml(raw.decode("utf-8"))
    annotations = reuse.get("annotations", [])
    heads = {}
    for rel in files:
        tag = inline_tag(os.path.join(ROOT, rel))
        if tag:
            heads[rel] = tag
    bad, used = check_files(files, heads, annotations)

    texts = {f[:-4] for f in os.listdir(os.path.join(ROOT, "LICENSES")) if f.endswith(".txt")}
    bad += check_texts(used, texts)

    meta = cargo_metadata()
    pkgs = {p["id"]: p for p in meta["packages"]}
    members = set(meta["workspace_members"])
    crates = {}
    for i in members:
        d = os.path.relpath(os.path.dirname(pkgs[i]["manifest_path"]), ROOT).replace("\\", "/")
        crates[d] = pkgs[i].get("license")
    bad += check_cargo(crates)

    graph = {}
    for node in meta["resolve"]["nodes"]:
        graph[node["id"]] = [d["pkg"] for d in node["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    licence_of = {}
    for i, p in pkgs.items():
        if i in members:
            d = os.path.relpath(os.path.dirname(p["manifest_path"]), ROOT).replace("\\", "/")
            licence_of[i] = want(d + "/Cargo.toml")
        else:
            licence_of[i] = p.get("license")
    roots = [i for i in members if not satisfiable(licence_of[i], ALLOWED - {GPL, "GPL-2.0-or-later"})]
    if not {"kernel", "supervisor"} <= {pkgs[i]["name"] for i in roots}:
        bad.append("rule 5: the kernel and the supervisor must both be GPL-2.0-only roots - is POLICY wrong?")
    named = {i: "%s %s" % (pkgs[i]["name"], pkgs[i]["version"]) for i in pkgs}
    bad += [line for line in check_closure(
        [named[r] for r in roots],
        {named[k]: [named[x] for x in v] for k, v in graph.items()},
        {named[k]: v for k, v in licence_of.items()})]

    def lic_of_file(rel):
        if rel.startswith("/") or ".." in rel.split("/") or not os.path.isfile(os.path.join(ROOT, rel)):
            return None
        return heads.get(rel) or (annotation_for(rel, annotations) or {}).get("SPDX-License-Identifier")

    edges = []
    for rel in files:
        if not rel.endswith(".rs"):
            continue
        text = io.open(os.path.join(ROOT, rel), encoding="utf-8", errors="replace").read()
        for m in INCLUDE.finditer(text):
            target = os.path.normpath(os.path.join(os.path.dirname(rel), m.group(2))).replace("\\", "/")
            kind = "path" if m.group(1).startswith("#") else "embed"
            if want(target) != want(rel) or kind == "path":
                edges.append((kind, rel, target))
    bad += check_includes(edges, lic_of_file)

    bad += check_lock([(p["name"], p["version"], p.get("license")) for i, p in pkgs.items() if i not in members])

    carry = {d: want(d + "/Cargo.toml") for d in crates if d.startswith(CARRY_TEXTS[:3])}
    carry["examples"] = want("examples/Cargo.toml")
    have = {}
    for d in carry:
        for name in TEXT_FILE.values():
            path = os.path.join(ROOT, d, name)
            if os.path.isfile(path) and (d + "/" + name) in set(files):
                have[d + "/" + name] = open(path, "rb").read()
    lic_texts = {i: open(os.path.join(ROOT, "LICENSES", i + ".txt"), "rb").read() for i in TEXT_FILE}
    bad += check_carried(carry, have, lic_texts)
    bad += check_stale(RECORDED, HIT)

    pairs = []
    for prefix, lic in POLICY:
        if prefix.startswith("nonfree/"):
            a = os.path.join(ROOT, "LICENSES", lic + ".txt")
            b = os.path.join(ROOT, prefix, "LICENCE")
            pairs.append(("LICENSES/%s.txt" % lic, open(a, "rb").read() if os.path.isfile(a) else b"",
                          prefix + "LICENCE", open(b, "rb").read() if os.path.isfile(b) else None))
    bad += check_firmware(pairs)

    if bad:
        print("spdx: %d finding(s):" % len(bad))
        for b in bad:
            print("  " + b)
        print("\nA source file says `SPDX-License-Identifier: <licence>` in its first lines; anything that cannot carry")
        print("a comment is covered in REUSE.toml. The licence of each tree is POLICY here and docs/licensing.md 1.")
        return 1
    print("spdx: all %d tracked files say their licence, each its tree's; %d crates' `license` fields agree; the "
          "GPL crates link only GPL-2.0-compatible code; %d third-party crates are on ALLOWED "
          "(self-test: every rule caught its planted defect; %d recorded exception(s))"
          % (len(files), len(crates), len(pkgs) - len(members), len(RECORDED)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
