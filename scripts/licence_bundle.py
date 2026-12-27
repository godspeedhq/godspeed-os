#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Write the licence bundle that must travel with a GodspeedOS image.

    py scripts/licence_bundle.py [--out DIR] [--strict]

WHY. An image is a binary distribution of several works under several licences: the GPL-2.0-only kernel and
supervisor, Apache-2.0 and `MIT OR Apache-2.0` services and libraries, third-party crates under MIT, BSD and
ISC terms that each require their notice in a binary distribution, Limine's BSD-2-Clause bootloader on x86,
the Noto glyphs' OFL, and vendor firmware. None of those obligations is met by the image alone, and nothing
used to put the notices beside it (`audits/2026-12-12-licensing-audit.md`, section 7 step 6).

WHAT IT WRITES into DIR (default `build/licences`):

  NOTICE, THIRD-PARTY-NOTICES.md      the project's own two notices, as committed
  LICENSES/                           every licence text the repository uses, as committed
  CRATES.md                           each third-party crate linked into the OS, its licence, and the licence
                                      and notice files from its own source, verbatim
  limine-COPYING                      Limine's terms, from `tools/limine/` (x86 images carry Limine)
  SOURCE.md                           the commit this bundle describes, and how its corresponding source is
                                      offered (GPL-2.0 section 3)

It never fails a build that is not a release: a missing piece is printed loudly as NOT RELEASABLE. With
`--strict` (the release workflow) a missing piece, or a tree with uncommitted changes, exits 1.
"""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# Host-only members: built for the machine that builds, never part of an image.
HOST_ONLY = {"osdev"}
NOTICE_NAMES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "AUTHORS")


def run(cmd):
    out = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True)
    if out.returncode != 0:
        raise SystemExit("licence_bundle: `%s` failed:\n%s" % (" ".join(cmd), out.stderr[-2000:]))
    return out.stdout


def image_crates(meta):
    """Every third-party crate in the normal-dependency closure of the workspace members an image carries."""
    pkgs = {p["id"]: p for p in meta["packages"]}
    members = set(meta["workspace_members"])
    graph = {n["id"]: [d["pkg"] for d in n["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
             for n in meta["resolve"]["nodes"]}
    roots = [i for i in members if pkgs[i]["name"] not in HOST_ONLY]
    seen, stack = set(), list(roots)
    while stack:
        i = stack.pop()
        if i in seen:
            continue
        seen.add(i)
        stack.extend(graph.get(i, ()))
    return sorted((pkgs[i] for i in seen if i not in members), key=lambda p: (p["name"], p["version"]))


# A crate that ships no licence file, and the crate from the same repository and author whose file is its own too.
SAME_NOTICE = {"sunset-sshwire-derive": "sunset"}


def crate_notices(pkg):
    d = os.path.dirname(pkg["manifest_path"])
    found = []
    for name in sorted(os.listdir(d)):
        if name.upper().startswith(NOTICE_NAMES) and os.path.isfile(os.path.join(d, name)):
            found.append((name, open(os.path.join(d, name), encoding="utf-8", errors="replace").read()))
    # A crate taken from a git repository often keeps its licence at the repository's root, not its own.
    up = d
    while not found and (pkg.get("source") or "").startswith("git+") and os.path.dirname(up) != up:
        up = os.path.dirname(up)
        if os.path.isfile(os.path.join(up, "Cargo.lock")) or os.path.isdir(os.path.join(up, ".git")):
            for name in sorted(os.listdir(up)):
                if name.upper().startswith(NOTICE_NAMES) and os.path.isfile(os.path.join(up, name)):
                    found.append(("../" + name, open(os.path.join(up, name), encoding="utf-8", errors="replace").read()))
            break
    if pkg.get("license_file"):
        p = os.path.join(d, pkg["license_file"])
        if os.path.isfile(p) and pkg["license_file"] not in [n for n, _ in found]:
            found.append((pkg["license_file"], open(p, encoding="utf-8", errors="replace").read()))
    return found


def main():
    args = sys.argv[1:]
    strict = "--strict" in args
    out = os.path.join(ROOT, "build", "licences")
    if "--out" in args:
        out = os.path.abspath(args[args.index("--out") + 1])
    problems = []

    if os.path.isdir(out):
        shutil.rmtree(out)
    os.makedirs(out)
    for f in ("NOTICE", "THIRD-PARTY-NOTICES.md"):
        shutil.copy(os.path.join(ROOT, f), out)
    shutil.copytree(os.path.join(ROOT, "LICENSES"), os.path.join(out, "LICENSES"))

    # `--locked`: the lock file decides every crate, and one not downloaded yet is fetched (spdx_check.py says why).
    meta = json.loads(run(["cargo", "metadata", "--format-version", "1", "--locked"]))
    lines = ["# Third-party crates linked into GodspeedOS images", "",
             "Each crate's licence as it declares it, then the licence and notice files from its own source.", ""]
    for p in image_crates(meta):
        lines.append("## %s %s - `%s`" % (p["name"], p["version"], p.get("license") or "NO LICENCE FIELD"))
        lines.append("")
        notices = crate_notices(p)
        if not notices and p["name"] in SAME_NOTICE:
            other = next((q for q in image_crates(meta) if q["name"] == SAME_NOTICE[p["name"]]
                          and q.get("repository") == p.get("repository") and q.get("license") == p.get("license")), None)
            notices = [("%s, from %s" % (n, other["name"]), t) for n, t in crate_notices(other)] if other else []
        if not notices:
            problems.append("crate %s %s ships no licence file in its source; its notice must be found "
                            "by hand" % (p["name"], p["version"]))
            lines.append("(no licence file in the crate's source)")
        for name, text in notices:
            lines += ["`%s`:" % name, "", "```text", text.rstrip("\n"), "```", ""]
    with open(os.path.join(out, "CRATES.md"), "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")

    limine = os.path.join(ROOT, "tools", "limine")
    copying = next((os.path.join(limine, n) for n in ("COPYING", "LICENSE", "LICENSE.md")
                    if os.path.isfile(os.path.join(limine, n))), None)
    if copying:
        shutil.copy(copying, os.path.join(out, "limine-COPYING"))
    else:
        problems.append("tools/limine/ holds no COPYING: an x86 image carries Limine, and its BSD-2-Clause "
                        "notice must travel with it (THIRD-PARTY-NOTICES.md 1)")

    commit = run(["git", "rev-parse", "HEAD"]).strip()
    dirty = bool(run(["git", "status", "--porcelain", "--untracked-files=no"]).strip())
    if dirty:
        problems.append("the working tree has uncommitted changes, so no commit is this image's source")
    with open(os.path.join(out, "SOURCE.md"), "w", encoding="utf-8", newline="\n") as f:
        f.write("# Corresponding source\n\n"
                "This bundle describes images built from GodspeedOS commit `%s`%s.\n\n"
                "The kernel and the supervisor are GPL-2.0-only. Whoever distributes an image must also make "
                "the complete corresponding source available as GPL-2.0 section 3 requires; the project's own "
                "releases do so by publishing the source archive of that commit beside the images, in the same "
                "release. Everything else in an image is under the licences listed in `NOTICE`, "
                "`THIRD-PARTY-NOTICES.md` and `CRATES.md`.\n" % (commit, " (WITH UNCOMMITTED CHANGES)" if dirty else ""))

    print("licence_bundle: wrote %s (%d third-party crates)" % (os.path.relpath(out, ROOT), len(image_crates(meta))))
    for p in problems:
        print("licence_bundle: NOT RELEASABLE: " + p)
    return 1 if (strict and problems) else 0


if __name__ == "__main__":
    sys.exit(main())
