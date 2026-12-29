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
                table's `privileges_of`, and an installed package's 0, or CONSOLE_PUSH
                for the keyboard controller's driver whose grant names `typing` (CLAUDE.md 14.1) - so VII's rows, the probe table and the
                `installed` row are every source there is.
  console       every SPAWN_FLAG_REQ_CONSOLE in the supervisor's main.rs is a pinned row's, and installed.rs sets
                it in one place (an app whose grant names the console).
  delegatable   the baseline's `kernel-delegatable` is the model's `delegatable` list, and every privilege a row
                names is a constant the model defines.

It also generates each row's SEND PEERS (backlog/fixed/122): `peerNames` (its `peer:` pins, as numbered names),
`peersGrant` (a row whose peer capabilities carry GRANT) and `peerAny` (a row whose peers are chosen per spawn, never
`supervisor`: the probe table, an installed package). MISCIS/Peers.lean proves who can send to whom from them, and
rests on these facts about the supervisor, held here:

  wired         every peer list `spawn_wired` and `ensure_wired` are given in source is a subset of that row's
                pins; any other list is one of three known ones (the SPAWN command's caller peers, a USB driver's
                contract peers, `ensure_wired` passing its own on).
  caller peers  the SPAWN command refuses a caller's `supervisor` peer, and installed.rs refuses a package's.
  probe peers   no probe row names `supervisor`, and the PEERS_GRANT flag is set in one place, from
                `probes::peers_grant_of`, whose one name is a probe's.
  requests      the supervisor sends exactly three spawn requests: a row's (`use_peers`), a probe's, a package's.

Runs its own mutants every time: a widened row, an extra privilege source, a changed installed word, a stray
console flag, a drifted delegatable list, a wired peer the row does not pin, a lost `supervisor` refusal, a second
PEERS_GRANT and a fourth spawn request must each fail.

  DOES NOT establish: that a pinned grant is deserved (review), or anything about send peers, device classes or
  capabilities moved at runtime with GRANT (endpoint and delegated caps): the theorems are about privileges only.
"""
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import toml_compat as tomllib  # tomllib on 3.11+, the subset parser below it (README: 3.8)

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = "COMMANDMENTS.baseline.toml"
TABLE = "verification/miscis-lean/MISCIS/GrantTable.lean"
BASIC = "verification/miscis-lean/MISCIS/Basic.lean"
SUP = "services/supervisor/src/main.rs"
INST = "services/supervisor/src/installed.rs"
PROBE = "services/probe/src/table.rs"
# The peer lists `spawn_wired`/`ensure_wired` may be given that are not literals: the SPAWN command's caller peers
# (refused if they name `supervisor`), a USB driver's peers (read from its own contract, so its pins), and
# `ensure_wired` handing its argument to `spawn_wired`.
WIRED_PASSED = {"&peers[..np]", "m.peers()", "peers"}
# The one privilege word an installed package may be given: none, or typing for the keyboard controller's driver.
INSTALLED_WORD = "iftyping{godspeed_sdk::service_context::privbits::CONSOLE_PUSH}else{0}"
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


def calls(src, fn):
    """The argument lists of every call to `fn` in `src`, split at top-level commas, whitespace removed."""
    found = []
    for m in re.finditer(r"\b" + re.escape(fn) + r"\(", src):
        depth, i, args, cur = 1, m.end(), [], ""
        while i < len(src) and depth:
            ch = src[i]
            if ch in "([":
                depth += 1
            elif ch in ")]":
                depth -= 1
            if depth == 1 and ch == ",":
                args.append(cur)
                cur = ""
            elif depth:
                cur += ch
            i += 1
        args.append(cur)
        found.append([re.sub(r"\s+", "", a) for a in args])
    return found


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
    rows["installed"] = {"CONSOLE_READ", "CONSOLE_PUSH"}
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
    if got != [INSTALLED_WORD]:
        errs.append(f"installed.rs sets a package's privileges to {got}, not one `{INSTALLED_WORD}`: the `installed` row would "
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

    # ---- send peers (backlog/fixed/122) ----
    peers = {n: sorted(t[5:] for t in pins[n] if t.startswith("peer:")) for n in rows if n in pins}
    peers["installed"] = []
    grant_rows = {n for n in rows if n in pins and "flag:PEERS_GRANT" in pins[n]}
    # wired: literal peer lists are within the row's pins; any other list is a known one
    wired = [a for fn in ("spawn_wired", "ensure_wired") for a in calls(sup, fn)
             if len(a) == 4 and not a[0].endswith("ServiceContext")]
    for args in wired:
        who, lst = args[2], args[3]
        if lst.startswith('&["') or lst == "&[]":
            if not who.startswith('"'):
                errs.append(f"main.rs wires a literal peer list to a name it does not spell out ({who}): its row cannot be read")
                continue
            row = who.strip('"')
            for p in re.findall(r'"([^"]+)"', lst):
                if p not in peers.get(row, []):
                    errs.append(f"main.rs wires '{row}' with peer '{p}', which its row does not pin: a peer VII cannot see")
        elif lst not in WIRED_PASSED:
            errs.append(f"main.rs wires '{who}' with peers {lst}, a list this check does not know the source of")
    if 'peers[..np].contains(&"supervisor")' not in sup:
        errs.append("main.rs no longer refuses a SPAWN command's `supervisor` peer: a caller could wire a task to it")
    if not re.search(r'if\s+p\s*==\s*"supervisor"\s*\{\s*return\s+Err', inst):
        errs.append("installed.rs no longer refuses a package's `supervisor` peer")
    probe = decomment(files[PROBE])
    for lst in re.findall(r"&\[((?:\s*\"[^\"]*\"\s*,?)+)\]", probe):
        if '"supervisor"' in lst:
            errs.append("a probe row names `supervisor` as a peer, which `peerAny` does not allow")
    sets = re.findall(r"([^\n]*)\bflags\s*\|=\s*[\w:]*SPAWN_FLAG_PEERS_GRANT\b", sup + inst)
    if len(sets) != 1 or "probes::peers_grant_of(name)" not in sets[0]:
        errs.append(f"SPAWN_FLAG_PEERS_GRANT is set in {len(sets)} place(s), not once from `probes::peers_grant_of`")
    pg = re.search(r"fn peers_grant_of\(name: &str\) -> bool \{([^}]*)\}", probe)
    pg_names = re.findall(r'"([^"]+)"', pg.group(1)) if pg else []
    if not pg_names or any(not re.search(r'\("' + re.escape(n) + r'",', probe) for n in pg_names):
        errs.append(f"`peers_grant_of` names {pg_names}, not probes of the probe table")
    reqs = sorted(a[-1] for a in calls(sup + inst, "spawn_image") if len(a) == 3)
    if reqs != sorted(["use_peers", "peers", "&peers[..np]"]):
        errs.append(f"the supervisor sends spawn requests with peers {reqs}, not exactly a row's, a probe's and a "
                    f"package's: a new request is one this check cannot read")
    if grant_rows:
        errs.append(f"rows {sorted(grant_rows)} pin flag:PEERS_GRANT, which only the probe table may carry")
    names = sorted({n for n in rows} | {p for ps in peers.values() for p in ps} | {"supervisor"})
    names.remove("supervisor")
    num = {"supervisor": None}
    num.update({n: i + 1 for i, n in enumerate(names)})

    def nm(n):
        return "Nm." + ctor(n)

    out = ["/-",
           "  MISCIS/GrantTable.lean - GENERATED by `py scripts/grant_table_check.py --write` from",
           "  COMMANDMENTS.baseline.toml [kernel.service_grants]. Do not edit: the build compares this file with the",
           "  baseline and fails on any difference.",
           "",
           "  One `Row` per spawn row Commandment VII pins, and `installed` for an installed package (the keyboard,",
           "  for an app whose grant names the console; typing, for the keyboard controller's driver whose grant names it). `pinned` is each row's privileges: `priv:X`,",
           "  and `flag:REQ_CONSOLE` as CONSOLE_READ. MISCIS/Grants.lean proves what a run may make of them.",
           "",
           "  `peerNames` is each row's `peer:` pins, every name numbered (`Nm`, `supervisor` being SUPERVISOR_NAME);",
           "  `peersGrant` says which rows' peer capabilities carry GRANT, `peerAny` which rows' peers are chosen per",
           "  spawn (never `supervisor`). MISCIS/Peers.lean proves who can send to whom from them.",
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
    out += ["", "/-- Every name a row or a pin uses, numbered. -/",
            "abbrev Nm.supervisor : Name := SUPERVISOR_NAME"]
    out += [f"abbrev {nm(n)} : Name := {num[n]}" for n in names]
    out += ["", "/-- The send peers a row pins. -/", "def peerNames : Row → List Name"]
    for n in sorted(rows):
        out.append(f"  | .{ctor(n)} => [{', '.join(nm(p) for p in peers[n])}]")
    out += ["", "/-- A row whose peer capabilities carry GRANT (`SPAWN_FLAG_PEERS_GRANT`). -/",
            "def peersGrant : Row → Bool",
            "  | .probe_table => true",
            "  | _ => false",
            "",
            "/-- A row whose peers are chosen per spawn, never `supervisor`: a probe's from the probe table, a package's",
            "from its approved grant. -/",
            "def peerAny : Row → Bool",
            "  | .probe_table => true",
            "  | .installed => true",
            "  | _ => false",
            "", "end MISCIS", ""]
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
        ("an installed package given a privilege", sub(INST, "req.privileges = if typing", "req.privileges = if true")),
        ("a console flag outside a row", dict(files, **{SUP: files[SUP] + "\nfn f() { let _ = SPAWN_FLAG_REQ_CONSOLE; }\n"})),
        ("a drifted delegatable list", sub(BASIC, "PCI_CFG, CPU_CLOCK, POWER_OFF, PACKAGE_CONTROL]", "PCI_CFG, CPU_CLOCK, POWER_OFF]")),
        ("an unreadable token", sub(BASELINE, '"observe" = ["priv:INTROSPECT"]', '"observe" = ["priv-unread:x", "priv:INTROSPECT"]')),
        ("a wired peer the row does not pin", sub(SUP, 'spawn_wired(ctx, map, "fs", &["block-driver"])', 'spawn_wired(ctx, map, "fs", &["block-driver", "power"])')),
        ("a lost caller-peer refusal", sub(SUP, 'peers[..np].contains(&"supervisor")', 'peers[..np].contains(&"nobody")')),
        ("a lost package-peer refusal", sub(INST, 'if p == "supervisor" { return Err(', 'if p == "nobody" { return Err(')),
        ("a second PEERS_GRANT", dict(files, **{INST: files[INST] + "\nfn f(req: &mut R) { req.flags |= SPAWN_FLAG_PEERS_GRANT; }\n"})),
        ("a probe peering the supervisor", sub(PROBE, '&["adv-a5-victim"]', '&["adv-a5-victim", "supervisor"]')),
        ("a fourth spawn request", dict(files, **{SUP: files[SUP] + "\nfn f() { ctx.spawn_image(&mut req, &mut b, other); }\n"})),
    ]


def main():
    files = {}
    for rel in (BASELINE, BASIC, SUP, INST, PROBE, TABLE):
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
    rows = len(re.findall(r"(?m)^  \| \w+$", files[TABLE]))
    print(f"grant table: MISCIS-Lean's {rows} rows are the baseline's pinned privileges and send peers, from the only "
          f"sources the supervisor has, and each of {len(mutants(files))} mutants fails")
    return 0


if __name__ == "__main__":
    sys.exit(main())
