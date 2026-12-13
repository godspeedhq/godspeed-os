#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""The pinned grant table, as MISCIS-Lean reads it.

Commandment VII (`scripts/commandments.py`, `VII-service-grants`) pins, per spawn row, every privilege the supervisor
hands a service: `[kernel.service_grants]` in `COMMANDMENTS.baseline.toml`, exact in both directions. MISCIS-Lean
proves that a usable privilege capability never moves from the task it was minted in (`MISCIS/Grants.lean`). Joined,
the two say WHO can ever hold a privilege: only a task spawned from a row that pins it. This file is the join.

`verification/miscis-lean/MISCIS/GrantTable.lean` is GENERATED from the baseline: one `Row` per spawn row, and each
row's privileges (`priv:X`, and `flag:REQ_CONSOLE` as CONSOLE_READ, the keyboard). This check regenerates it in
memory and fails if the committed file differs; `--write` rewrites it. It also holds the three facts the join rests
on that VII does not read:

  sources       the supervisor sets a spawn's privilege word in exactly three places - a row's `privs`, the probe
                table's `privileges_of`, and an installed package's 0 - so VII's rows, the probe table and the
                `installed` row are every source there is.
  console       every SPAWN_FLAG_REQ_CONSOLE in the supervisor's main.rs is a pinned row's, and installed.rs sets
                it in one place (an app whose grant names the console).
  delegatable   the baseline's `kernel-delegatable` is the model's `delegatable` list, and every privilege a row
                names is a constant the model defines.

Runs its own mutants every time: a widened row, an extra privilege source, a changed installed word, a stray
console flag and a drifted delegatable list must each fail.

  DOES NOT establish: that a pinned grant is deserved (review), or anything about send peers, device classes or
  capabilities moved at runtime with GRANT (endpoint and delegated caps): the theorems are about privileges only.
"""
import os
import re
import sys
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = "COMMANDMENTS.baseline.toml"
TABLE = "verification/miscis-lean/MISCIS/GrantTable.lean"
BASIC = "verification/miscis-lean/MISCIS/Basic.lean"
SUP = "services/supervisor/src/main.rs"
INST = "services/supervisor/src/installed.rs"
# Rows of [kernel.service_grants] that are not spawn rows: the kernel's own grants to the supervisor (the model's
# `SupEntry`) and the ceiling on every row (`SUPERVISOR_DELEGATABLE`).
NOT_ROWS = {"supervisor", "kernel-delegatable"}
# Tokens that carry no privilege. Anything else in a spawn row is refused, loud: a token this cannot read might be
# authority the table leaves out.
NO_PRIVILEGE = ("peer:", "hw:", "flag:PEERS_GRANT", "flag:HANDOVER")


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def decomment(src):
    return re.sub(r"//[^\n]*", "", src)


def ctor(name):
    return name.replace("-", "_")


def build(files):
    """Return (lean_text, errors) from the files' contents (a dict rel -> text)."""
    errs = []
    pins = tomllib.loads(files[BASELINE]).get("kernel", {}).get("service_grants", {})
    basic = files[BASIC]
    lean_ids = set(re.findall(r"(?m)^def\s+([A-Z_]+)\s*:\s*ResId\s*:=", basic))

    rows = {}
    for name in sorted(pins):
        if name in NOT_ROWS:
            continue
        privs = set()
        for tok in pins[name]:
            if tok.startswith("priv:"):
                privs.add(tok[5:])
            elif tok == "flag:REQ_CONSOLE":
                privs.add("CONSOLE_READ")
            elif not tok.startswith(NO_PRIVILEGE):
                errs.append(f"'{name}' pins {tok}, which this check cannot read as privilege or not")
        rows[name] = privs
    if "installed" in rows:
        errs.append("a pinned row is named 'installed', the name this check gives installed packages")
    rows["installed"] = {"CONSOLE_READ"}
    for name, privs in rows.items():
        for p in sorted(privs - lean_ids):
            errs.append(f"'{name}' is granted {p}, which MISCIS/Basic.lean does not define as a ResId")

    # sources: the three privilege words, and nothing else
    sup, inst = decomment(files[SUP]), decomment(files[INST])
    got = sorted(re.sub(r"\s+", "", m) for m in re.findall(r"\.privileges\s*=\s*([^;]+);", sup))
    if got != sorted(["privs", "probes::privileges_of(name)"]):
        errs.append(f"main.rs sets a spawn's privileges from {got}, not exactly a row's `privs` and the probe "
                    f"table's `privileges_of`: a new source is one VII may not read")
    got = [re.sub(r"\s+", "", m) for m in re.findall(r"\.privileges\s*=\s*([^;]+);", inst)]
    if got != ["0"]:
        errs.append(f"installed.rs sets a package's privileges to {got}, not one `0`: the `installed` row would "
                    f"no longer be what a package holds")
    # console: main.rs's flags are the pinned rows'; installed.rs sets it once
    pinned_console = sum(1 for n, toks in pins.items() if n not in NOT_ROWS and n != "probe-table"
                         and "flag:REQ_CONSOLE" in toks)
    n_sup = len(re.findall(r"\bSPAWN_FLAG_REQ_CONSOLE\b", sup))
    if n_sup != pinned_console:
        errs.append(f"main.rs names SPAWN_FLAG_REQ_CONSOLE {n_sup} times but {pinned_console} rows pin it: a "
                    f"console grant outside a row is one VII cannot see")
    n_inst = len(re.findall(r"flags\s*\|=\s*SPAWN_FLAG_REQ_CONSOLE\b", inst))
    if n_inst != 1:
        errs.append(f"installed.rs sets SPAWN_FLAG_REQ_CONSOLE in {n_inst} places, not the one for an app")
    # delegatable: the baseline's ceiling is the model's
    m = re.search(r"def delegatable\s*:\s*List ResId\s*:=\s*\[([^\]]*)\]", basic)
    model = set(re.findall(r"[A-Z_]+", m.group(1))) if m else None
    ceiling = {t[5:] for t in pins.get("kernel-delegatable", []) if t.startswith("priv:")}
    if model != ceiling:
        errs.append(f"the baseline's kernel-delegatable {sorted(ceiling)} is not MISCIS/Basic.lean's delegatable "
                    f"{sorted(model) if model is not None else 'unreadable'}")

    out = ["/-",
           "  MISCIS/GrantTable.lean - GENERATED by `py scripts/grant_table_check.py --write` from",
           "  COMMANDMENTS.baseline.toml [kernel.service_grants]. Do not edit: the build compares this file with the",
           "  baseline and fails on any difference.",
           "",
           "  One `Row` per spawn row Commandment VII pins, and `installed` for an installed package (no privilege;",
           "  the keyboard for an app whose grant names the console). `pinned` is each row's privileges: `priv:X`,",
           "  and `flag:REQ_CONSOLE` as CONSOLE_READ. MISCIS/Grants.lean proves what a run may make of them.",
           "-/",
           "import MISCIS.Basic",
           "",
           "namespace MISCIS",
           "",
           "/-- A spawn row of the supervisor's (its IMAGES and BUILTIN tables, the probe table), or an installed package. -/",
           "inductive Row where"]
    out += [f"  | {ctor(n)}" for n in sorted(rows)]
    out += ["  deriving DecidableEq, Repr",
            "",
            "/-- The privileges a row pins. -/",
            "def pinned : Row → List ResId"]
    for n in sorted(rows):
        out.append(f"  | .{ctor(n)} => [{', '.join(sorted(rows[n]))}]")
    out += ["", "end MISCIS", ""]
    return "\n".join(out), errs


def check(files):
    text, errs = build(files)
    if files.get(TABLE) != text:
        errs.append(f"{TABLE} is not what the baseline generates: run `py scripts/grant_table_check.py --write` "
                    f"and rebuild MISCIS-Lean (a widened row may break a theorem in MISCIS/Proofs/Grants.lean, "
                    f"which is the point)")
    return errs


def mutants(files):
    def sub(rel, a, b):
        f = dict(files)
        assert a in f[rel], (rel, a)
        f[rel] = f[rel].replace(a, b, 1)
        return f
    return [
        ("a widened row", sub(BASELINE, '"observe" = ["priv:INTROSPECT"]', '"observe" = ["priv:INTROSPECT", "priv:REBOOT"]')),
        ("a fourth privilege source", sub(SUP, "req.privileges   = privs;", "req.privileges   = privs | 1;")),
        ("an installed package given a privilege", sub(INST, "req.privileges = 0;", "req.privileges = 4;")),
        ("a console flag outside a row", dict(files, **{SUP: files[SUP] + "\nfn f() { let _ = SPAWN_FLAG_REQ_CONSOLE; }\n"})),
        ("a drifted delegatable list", sub(BASIC, "PCI_CFG, CPU_CLOCK, POWER_OFF, PACKAGE_CONTROL]", "PCI_CFG, CPU_CLOCK, POWER_OFF]")),
        ("an unreadable token", sub(BASELINE, '"observe" = ["priv:INTROSPECT"]', '"observe" = ["priv-unread:x", "priv:INTROSPECT"]')),
    ]


def main():
    files = {}
    for rel in (BASELINE, BASIC, SUP, INST, TABLE):
        p = os.path.join(ROOT, rel)
        files[rel] = read(rel) if os.path.exists(p) else None
    if "--write" in sys.argv:
        text, errs = build(files)
        if errs:
            print("grant table: not written:\n  " + "\n  ".join(errs))
            return 1
        with open(os.path.join(ROOT, TABLE), "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
        print(f"grant table: wrote {TABLE}")
        return 0
    errs = check(files)
    if errs:
        print("grant table: FAIL\n  " + "\n  ".join(errs))
        return 1
    missed = [n for n, f in mutants(files) if not check(f)]
    if missed:
        print("grant table: the check missed its own mutants: " + ", ".join(missed))
        return 1
    rows = len(re.findall(r"(?m)^  \| ", files[TABLE])) // 2
    print(f"grant table: MISCIS-Lean's {rows} rows are the baseline's pinned privileges, from the only three sources "
          f"the supervisor has, and each of {len(mutants(files))} mutants fails")
    return 0


if __name__ == "__main__":
    sys.exit(main())
