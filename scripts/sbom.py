#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""What a GodspeedOS image is made of: the table behind `about sbom` (utilities/5_about.md).

    py scripts/sbom.py            check that `services/shell/sbom.txt` is what this tree would make (every build)
    py scripts/sbom.py --write    make it

ONE SOURCE. The crates and their notices are read by `licence_bundle.py`'s own functions, which make the folder a
release carries, and the services from the supervisor's own list (`service_embed_check.py`). So the machine and the
release cannot name different things, and a dependency added without this table being made again stops the build.

ONE FILE FOR EVERY PORT. Each line says which architectures' images hold the component, and the shell's build script
keeps this one's:

    name|version|licence|kind|architectures|notice

`+remote` after the architectures marks what only an image built with `--remote` holds. The kinds: `kernel`, `service`,
`library` (Godspeed's own), `crate` (somebody else's, linked in), `build` (a crate that ran in the compiler and is not
itself in the image), `font`, `firmware`, `bootloader`.

What it does not list: the test programs a QEMU image adds, and packages installed on the machine, which
`about sbom` adds from `godspeed list installed`.
"""
import json
import os
import re
import sys
import unicodedata
from concurrent.futures import ThreadPoolExecutor

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import licence_bundle
import service_embed_check

ROOT = licence_bundle.ROOT
OUT = os.path.join(ROOT, "services", "shell", "sbom.txt")
OWN_NOTICE = "Copyright (C) 2026 Bankole Ogundero and the GodspeedOS contributors"

# The supervisor's name for an architecture, and the target its image is built for.
TARGETS = {"x86_64": "x86_64-unknown-none", "arm": "armv7a-none-eabi", "aarch64": "aarch64-unknown-none",
           "riscv64": "riscv64gc-unknown-none-elf"}
# Each directory of `nonfree/`: its licence's identifier, the architectures whose images carry it, and its notice.
FIRMWARE = {
    "rtl8192cu": ("LicenseRef-Realtek-RTL8192CU-firmware", ("x86_64", "arm", "aarch64", "riscv64"),
                  "Copyright (c) 2010, Realtek Semiconductor Corporation"),
    "brcm43455": ("LicenseRef-Broadcom-CYW43455-firmware", ("aarch64",),
                  "Broadcom Corporation, under its software licence agreement"),
    "aic8800d80": ("LicenseRef-AICSemi-AIC8800D80-firmware", ("riscv64",),
                   "AICSemi has published no licence for it (docs/licensing.md 5a)"),
}
KINDS = ("kernel", "service", "library", "crate", "build", "font", "firmware", "bootloader")
NOTICE_MAX = 200


def ascii_line(text):
    """One line the console can draw, and no field separator."""
    text = text.replace("\u00a9", "(c)")
    for dash in (0x2013, 0x2014):
        text = text.replace(chr(dash), "-")
    text = unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode()
    return re.sub(r"\s+", " ", text.replace("|", "/")).strip()


def notice(pkg):
    """The copyright lines of the crate's own licence files, or that it has none."""
    found = []
    for name, text in licence_bundle.crate_notices(pkg):
        for line in text.splitlines():
            line = ascii_line(line.strip(" \t#*/"))
            # A line that states one: `Copyright` or `(c)`, then a year or a name. The licences' own sentences about
            # copyright, and the Apache text's fill-in line, are not notices.
            if (re.match(r"(?i)(copyright\b.*(\(c\)|\d{4}|contributors|authors|developers)|\(c\) .*\d{4})", line)
                    and not re.search(r"(?i)\[yyyy\]|\{yyyy\}|copyright (notice|holder|owner|license|statement|law)", line)
                    and line not in found):
                found.append(line)
    text = "; ".join(found)
    if not text:
        return "its source states no copyright line"
    return text if len(text) <= NOTICE_MAX else text[:NOTICE_MAX - 4].rstrip() + " ..."


def licence(pkg):
    return ascii_line((pkg.get("license") or "NONE STATED").replace("/", " OR "))


def closure(meta, roots, through_macros):
    """The packages `roots` link, by the normal dependencies; `through_macros` also follows what runs in the compiler."""
    pkgs = {p["id"]: p for p in meta["packages"]}
    macro = {i for i, p in pkgs.items() if any("proc-macro" in t["kind"] for t in p["targets"])}
    graph = {n["id"]: [d["pkg"] for d in n["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
             for n in meta["resolve"]["nodes"]}
    seen, stack = set(), list(roots)
    while stack:
        i = stack.pop()
        if i in seen or (i in macro and not through_macros):
            continue
        seen.add(i)
        stack.extend(graph.get(i, ()))
    return seen


def one_arch(arch):
    """{(name, version): (licence, kind, notice, only in a remote image)} for one architecture's image."""
    meta = json.loads(licence_bundle.run(["cargo", "metadata", "--format-version", "1", "--locked",
                                          "--filter-platform", TARGETS[arch]]))
    pkgs = {p["id"]: p for p in meta["packages"]}
    members = {pkgs[i]["name"]: i for i in meta["workspace_members"]}
    services = service_embed_check._supervisor_embedded(ROOT, arch) + ["supervisor"]
    missing = [s for s in services if s not in members]
    if missing:
        raise SystemExit("sbom: the supervisor embeds %s, which is no workspace member" % ", ".join(missing))
    ordinary = [members[s] for s in services] + [members["kernel"]]
    everything = ordinary + [members["remote"]]
    base, base_all = closure(meta, ordinary, False), closure(meta, ordinary, True)
    linked, linked_all = closure(meta, everything, False), closure(meta, everything, True)
    # A crate the release's folder does not carry would be a notice nobody ships.
    bundled = {p["id"] for p in licence_bundle.image_crates(meta)}
    rows = {}
    for i in linked_all:
        p = pkgs[i]
        own = i in meta["workspace_members"]
        if not own and i not in bundled:
            raise SystemExit("sbom: %s %s is in the image and not in the licence bundle" % (p["name"], p["version"]))
        if own:
            kind = "kernel" if p["name"] == "kernel" else "service" if i in everything else "library"
        else:
            kind = "crate" if i in linked else "build"
        only_remote = i not in (base if i in linked else base_all)
        rows[(p["name"], p["version"])] = (licence(p), kind, OWN_NOTICE if own else notice(p), only_remote)
    return rows


def limine_version():
    """The release the images are made with, as the release workflow pins it."""
    with open(os.path.join(ROOT, ".github", "workflows", "release.yml"), encoding="utf-8") as f:
        m = re.search(r"^\s*LIMINE_VERSION:\s*v(\S+)", f.read(), re.M)
    if not m:
        raise SystemExit("sbom: .github/workflows/release.yml pins no LIMINE_VERSION")
    return m.group(1)


def components():
    """Every row, in the file's order: (name, version, licence, kind, architectures, only remote, notice)."""
    known = service_embed_check.arches(ROOT)
    if set(known) != set(TARGETS):
        raise SystemExit("sbom: the supervisor builds for %s and this knows %s" % (sorted(known), sorted(TARGETS)))
    arches = list(TARGETS)
    with ThreadPoolExecutor(len(arches)) as pool:
        per = dict(zip(arches, pool.map(one_arch, arches)))
    merged = {}
    for arch in arches:
        for key, (lic, kind, note, remote) in per[arch].items():
            merged.setdefault((key, lic, kind, note, remote), []).append(arch)
    rows = [(k[0], k[1], lic, kind, a, remote, note) for (k, lic, kind, note, remote), a in merged.items()]
    rows.append(("noto-sans-mono", "-", "OFL-1.1", "font", arches, False,
                 "Copyright 2022 The Noto Project Authors"))
    rows.append(("limine", limine_version(), "BSD-2-Clause", "bootloader", ["x86_64"], False,
                 "Copyright (C) 2019-2026 Mintsuki and contributors"))
    here = sorted(d for d in os.listdir(os.path.join(ROOT, "nonfree"))
                  if os.path.isdir(os.path.join(ROOT, "nonfree", d)))
    if here != sorted(FIRMWARE):
        raise SystemExit("sbom: nonfree/ holds %s and FIRMWARE in this script names %s" % (here, sorted(FIRMWARE)))
    for name, (lic, a, note) in FIRMWARE.items():
        if not os.path.isfile(os.path.join(ROOT, "LICENSES", lic + ".txt")):
            raise SystemExit("sbom: no LICENSES/%s.txt" % lic)
        rows.append((name, "-", lic, "firmware", list(a), False, note))
    return sorted(rows, key=lambda r: (KINDS.index(r[3]), r[0], r[1]))


def text(rows):
    out = ["# What each image holds. Made by `py scripts/sbom.py --write`; never edited by hand.",
           "# name|version|licence|kind|architectures|notice"]
    for name, version, lic, kind, arches, remote, note in rows:
        out.append("|".join((name, version, lic, kind, ",".join(arches) + ("+remote" if remote else ""), note)))
    return "\n".join(out) + "\n"


def spdx(rows, commit, created):
    """The same rows as an SPDX 2.3 document, for other people's tools. `licence_bundle.py` writes it."""
    packages, relations, refs = [], [], []
    for n, (name, version, lic, kind, arches, remote, note) in enumerate(rows):
        ident = "SPDXRef-%d-%s" % (n, re.sub(r"[^A-Za-z0-9.-]", "-", name))
        pkg = {"SPDXID": ident, "name": name, "downloadLocation": "NOASSERTION", "filesAnalyzed": False,
               "licenseConcluded": "NOASSERTION", "licenseDeclared": lic, "copyrightText": note,
               "comment": "%s; in images for %s%s" % (kind, ", ".join(arches),
                                                     ", only when built with --remote" if remote else "")}
        if version != "-":
            pkg["versionInfo"] = version
        packages.append(pkg)
        relations.append({"spdxElementId": "SPDXRef-DOCUMENT", "relatedSpdxElement": ident,
                          "relationshipType": "DESCRIBES"})
        if lic.startswith("LicenseRef-"):
            with open(os.path.join(ROOT, "LICENSES", lic + ".txt"), encoding="utf-8") as f:
                refs.append({"licenseId": lic, "extractedText": f.read(), "name": lic[len("LicenseRef-"):]})
    return {"spdxVersion": "SPDX-2.3", "dataLicense": "CC0-1.0", "SPDXID": "SPDXRef-DOCUMENT",
            "name": "GodspeedOS", "documentNamespace": "https://spdx.org/spdxdocs/godspeedos-" + commit,
            "creationInfo": {"created": created, "creators": ["Tool: scripts/sbom.py"]},
            "packages": packages, "relationships": relations, "hasExtractedLicensingInfos": refs}


def main():
    made = text(components())
    if "--write" in sys.argv[1:]:
        with open(OUT, "w", encoding="ascii", newline="\n") as f:
            f.write(made)
        print("sbom: wrote %s (%d components)" % (os.path.relpath(OUT, ROOT), len(made.splitlines()) - 2))
        return 0
    held = open(OUT, encoding="utf-8").read().replace("\r\n", "\n") if os.path.isfile(OUT) else ""
    if held != made:
        have, want = set(held.splitlines()), set(made.splitlines())
        print("sbom: services/shell/sbom.txt is not what this tree holds, so `about sbom` would be wrong.")
        for sign, lines in (("  gone  ", have - want), ("  new   ", want - have)):
            for line in sorted(lines)[:10]:
                print(sign + line[:150])
        print("Make it again with `py scripts/sbom.py --write`, and commit it with the change that moved it.")
        return 1
    print("sbom: %d components, as the images hold them" % (len(made.splitlines()) - 2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
