#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""The section 22 tests, mapped to the MISCIS-Lean theorems that prove their claims (backlog/fixed/123).

`verification/miscis-lean/docs/test-map.md` has one row per test: its ID, its claim, a status (`proved`, `partly`
or `outside`), the theorems, and what is not covered or why the claim is outside the model. This check holds it:

  complete      every test ID in CLAUDE.md 22 (Tests 1 to 15 with their A and B halves, P, F, S, B, A and C) and
                every `id:` in `osdev/src/validator.rs` has exactly one row, and no row names a test that is in
                neither. A brutal variant in validator.rs (`spec_ref` "Brutal Adv BA4") is covered by its base
                test's row (A4); a brutal identity test (T11) needs a row of its own.
  audited       every theorem a row names is printed by `verification/miscis-lean/Audit.lean`, so it is built,
                checked, and rests on no axiom beyond the accepted three.
  honest        a `proved` or `partly` row names at least one theorem; an `outside` row names none and says why.

Runs its own mutants every time: a dropped row, a duplicated row, a row for no test, a `proved` row with no
theorem, an unaudited theorem, an `outside` row naming a theorem, an unknown status, a new validator test, a new
CLAUDE.md test, a brutal variant with no base row, and a theorem dropped from the audit must each fail.

  DOES NOT establish: that a row's theorems state the test's claim. That is read by a person, and the theorem
  statements are written to be read (each names the test it answers where it was written for one).
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MAP = "verification/miscis-lean/docs/test-map.md"
AUDIT = "verification/miscis-lean/Audit.lean"
VALIDATOR = "osdev/src/validator.rs"
CONST = "CLAUDE.md"

STATUSES = {"proved", "partly", "outside"}
# A brutal variant's spec_ref category, and the prefix of its base test.
BRUTAL = {"Property": "P", "Adv": "A", "Chaos": "C", "Fuzz": "F", "Stress": "S", "Perf": "B"}


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def section22(text):
    """CLAUDE.md section 22, up to section 23."""
    m = re.search(r"(?ms)^## 22\. .*?(?=^## 23\. )", text)
    return m.group(0) if m else None


def constitution_ids(text):
    """Test IDs CLAUDE.md 22 defines, or None if the section cannot be read."""
    sec = section22(text)
    if sec is None:
        return None
    ids = set(re.findall(r"(?m)^\| ([PFSBAC]\d+)\s+\|", sec))
    halves = re.findall(r"(?m)^#### (\d+)\.([A-Z]) ", sec)
    with_halves = {n for n, _ in halves}
    ids |= {n + h for n, h in halves}
    for n in re.findall(r"(?m)^### Test (\d+):", sec):
        if n not in with_halves:
            ids.add(n)
    return ids


def validator_ids(text):
    """(required IDs, errors): each validator test's own ID, or its base test's for a brutal variant."""
    errs = []
    entries = re.findall(r'id: "([^"]+)",\s*name: "[^"]*",\s*spec_ref: "([^"]*)"', text)
    if len(entries) != len(re.findall(r'\bid: "', text)):
        errs.append(f"{VALIDATOR}: an `id:` entry is not in the form `id: \"..\", name: \"..\", spec_ref: \"..\"`; "
                    "the check cannot read it")
    ids = set()
    for tid, ref in entries:
        m = re.search(r"Brutal (\w+) B[A-Z]?(\d+)", ref)
        if m and m.group(1) in BRUTAL:
            ids.add(BRUTAL[m.group(1)] + m.group(2))
        else:
            ids.add(tid)
    return ids, errs


def audited(text):
    names = set()
    for n in re.findall(r"(?m)^#print axioms (\S+)", text):
        names.add(n[len("MISCIS."):] if n.startswith("MISCIS.") else n)
    return names


def map_rows(text):
    """(rows, errors): each table row as (id, status, theorems, note)."""
    rows, errs = [], []
    for line in text.splitlines():
        if not line.startswith("| ") or line.startswith("| Test |") or line.startswith("|---"):
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) != 5:
            errs.append(f"{MAP}: a row does not have five cells: {line[:80]}")
            continue
        tid, _claim, status, lean, note = cells
        rows.append((tid, status, re.findall(r"`([^`]+)`", lean), note, lean))
    return rows, errs


def check(files):
    errs = []
    for rel in (MAP, AUDIT, VALIDATOR, CONST):
        if files.get(rel) is None:
            return [f"{rel} is missing"]
    cids = constitution_ids(files[CONST])
    if not cids:
        return [f"{CONST}: section 22 could not be read, so no test ID was found (a failure, never a pass)"]
    vids, verrs = validator_ids(files[VALIDATOR])
    errs += verrs
    if not vids:
        errs.append(f"{VALIDATOR}: no test ID was found")
    want = cids | vids
    rows, rerrs = map_rows(files[MAP])
    errs += rerrs
    audit = audited(files[AUDIT])
    if not audit:
        errs.append(f"{AUDIT}: no `#print axioms` line was found")
    seen = {}
    for tid, status, thms, note, lean in rows:
        seen[tid] = seen.get(tid, 0) + 1
        if status not in STATUSES:
            errs.append(f"{tid}: status `{status}` is not one of proved, partly, outside")
            continue
        if status == "outside":
            if lean.strip():
                errs.append(f"{tid}: an `outside` row names theorems ({lean.strip()})")
            if not note:
                errs.append(f"{tid}: an `outside` row says nothing about why")
        else:
            if not thms:
                errs.append(f"{tid}: a `{status}` row names no theorem")
            for t in thms:
                if t not in audit:
                    errs.append(f"{tid}: `{t}` is not in {AUDIT}'s axiom audit")
    for tid, n in sorted(seen.items()):
        if n > 1:
            errs.append(f"{tid}: {n} rows")
        if tid not in want:
            errs.append(f"{tid}: a row for a test that is in neither CLAUDE.md 22 nor {VALIDATOR}")
    for tid in sorted(want - set(seen)):
        errs.append(f"{tid}: no row in {MAP}")
    return errs


def mutants(files):
    def sub(rel, old, new):
        assert files[rel].count(old) >= 1, (rel, old)
        return dict(files, **{rel: files[rel].replace(old, new, 1)})

    p5 = next(l for l in files[MAP].splitlines() if l.startswith("| P5 |"))
    p2 = next(l for l in files[MAP].splitlines() if l.startswith("| P2 |"))
    return [
        ("a dropped row", sub(MAP, p5 + "\n", "")),
        ("a duplicated row", sub(MAP, p5 + "\n", p5 + "\n" + p5 + "\n")),
        ("a row for no test", sub(MAP, p5 + "\n", p5 + "\n| P99 | nothing | outside | | none |\n")),
        ("a proved row with no theorem", sub(MAP, p2, "| P2 | a generation only goes up | proved | | |")),
        ("an unaudited theorem", sub(MAP, "`gen_mono_star`", "`gen_mono_star_unaudited`")),
        ("an outside row naming a theorem", sub(MAP, "| B1 | same-core IPC latency | outside | |",
                                                "| B1 | same-core IPC latency | outside | `queue_bounded` |")),
        ("an unknown status", sub(MAP, "| P2 | a generation only goes up | proved |",
                                  "| P2 | a generation only goes up | plausible |")),
        ("a new validator test", dict(files, **{VALIDATOR: files[VALIDATOR] +
                                                '\n// id: "P11", name: "new", spec_ref: "§22 P11"\n'})),
        ("a new CLAUDE.md test", sub(CONST, "| P10 |", "| P11 | a new property |\n| P10 |")),
        ("a brutal variant with no base row", dict(files, **{VALIDATOR: files[VALIDATOR] +
                                                             '\n// id: "BA19", name: "new", spec_ref: "§22 Brutal Adv BA19"\n'})),
        ("a theorem dropped from the audit", sub(AUDIT, "#print axioms MISCIS.endpoint_one_owner\n", "")),
    ]


def main():
    files = {}
    for rel in (MAP, AUDIT, VALIDATOR, CONST):
        files[rel] = read(rel) if os.path.exists(os.path.join(ROOT, rel)) else None
    errs = check(files)
    if errs:
        print("test map: FAIL\n  " + "\n  ".join(errs))
        return 1
    missed = [n for n, f in mutants(files) if not check(f)]
    if missed:
        print("test map: the check missed its own mutants: " + ", ".join(missed))
        return 1
    rows, _ = map_rows(files[MAP])
    count = {s: sum(1 for r in rows if r[1] == s) for s in STATUSES}
    print(f"test map: all {len(rows)} section 22 tests have one row ({count['proved']} proved, {count['partly']} "
          f"partly, {count['outside']} outside the model), every named theorem is audited, and each of "
          f"{len(mutants(files))} mutants fails")
    return 0


if __name__ == "__main__":
    sys.exit(main())
