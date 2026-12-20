#!/usr/bin/env python3
"""Reconcile each real service's `.toml` contract against its spawn config (audit T1).

The kernel is `no_std` and cannot parse TOML at spawn. What a service actually gets is its row in the
supervisor's spawn table (`IMAGES` in `services/supervisor/src/main.rs`) - since step C every service
but the supervisor lives there - or, for the supervisor alone, the kernel's `service_config`
(`kernel/src/task/mod.rs`). This reads the kernel arm first and falls back to the IMAGES row; several
messages below still say "kernel" for a value read from the supervisor. `services/*/contracts/`
are reconciled against `service_config`/`IMAGES`, and since 2026-10-10 `examples/*/contracts/` against their spawn rows too (backlog/fixed/80 T8). The human-facing `.toml` contract is a SECOND declaration - and the two drifted (audit M6: a
contract that mis-stated the driver's authority; T1 found events/supervisor memory + supervisor peers
diverged too). Commandment III: what RUNS cannot differ from what is DECLARED.

This check makes drift impossible for the services that HAVE a contract: it parses each `.toml` and the
kernel `service_config` for that name and fails CI on any mismatch of the reconcilable fields -
`memory.limit` <-> `memory_limit`, `placement.core` <-> `preferred_core`, `ipc_send` <-> `send_peers`,
the device class (`hw_device` / `hw_pci_*`), and `resource_mint`. The core compared is the x86 one
where a row is arch-conditional; peers are compared as the union over every arch branch.
Structural fields (elf, probe_mode, has_recv_endpoint) are kernel-only and not reconciled. Test/probe
fixtures have no `.toml` (single source, the kernel) and are not checked.

IT DOES NOT RECONCILE AUTHORITY, and that is worth saying here so nobody reads this file and concludes
the contract is fully checked. The privilege keys mapped in `[kernel.contract_privileges]` of
`COMMANDMENTS.baseline.toml` (`service_control`, `resource_mint`, `pci_cfg`, `cpu_clock`, `power_off`) are
reconciled by `IV-contract-authority` in `scripts/commandments.py`, against the grant set that
`VII-service-grants` reads (the supervisor's spawn rows plus the kernel's by-name table) rather than against
`service_config`. Every other schema key is listed in `[kernel.contract_not_reconciled]` with the reason.
`spawn` is NOT reconciled: it is a dead key and SPAWN cannot be declared (backlog/90 E2). Until 2026-09-14
nothing reconciled any of them, and a contract could claim an authority nothing granted.

A second check, `check_print_authority`, runs only when the reconcile passes: a crate that prints
through `godspeed::io` must declare `log_write`, and a `console_push` declaration must be used.

Exit: 0 if every contract matches its spawn config and the print check passes, 1 otherwise.
"""

import re
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).parent.parent
KERNEL_CFG = REPO_ROOT / "kernel" / "src" / "task" / "mod.rs"
SERVICES   = REPO_ROOT / "services"

# Every service that ships a contract, derived from the tree (audit U13): a NEW service that adds a
# `contracts/<name>.toml` is reconciled automatically - it cannot ship a contract that silently
# disagrees with the kernel just because a hand-list forgot it. (Test/probe fixtures deliberately have
# no `.toml`, so they are not in this set.)
CONTRACTED = sorted(d.name for d in SERVICES.iterdir()
                    if (d / "contracts" / f"{d.name}.toml").exists())

# THE EXAMPLES' CONTRACTS TOO, since 2026-10-10 (backlog/fixed/80 T8). They are what a newcomer copies, and
# seven of fifteen disagreed with the spawn row that actually grants them - memory limits, a pinned core
# no row requested, a peer no row wired - while this file reconciled `services/` alone. An example's
# directory name is not its service name (`examples/00-hello` is `hello`), so the contract's own `name`
# is the key.
EXAMPLES = REPO_ROOT / "examples"


def example_contracts():
    """[(service name, contract path)] for every `examples/*/contracts/*.toml`."""
    out = []
    for toml in sorted(EXAMPLES.glob("*/contracts/*.toml")):
        m = re.search(r'(?m)^name\s*=\s*"([^"]+)"', toml.read_text(encoding="utf-8"))
        out.append((m.group(1) if m else toml.stem, toml))
    return out


# A field an example's contract cannot state truly, by name and with the reason - the same shape as
# `service_embed_check.ARCH_EXEMPT`. An exemption is a sentence somebody wrote, never a silence.
EXAMPLE_EXEMPT = {
    ("greet", "send"): "two spawn modes, one contract: as a PIPE STAGE (the example's whole lesson) the "
                       "shell delegates its one peer at spawn and the contract rightly names none; its "
                       "supervisor row wires `pong` only so the shell's `spawnwired` self-check can prove "
                       "an installed peer cap",
}


def parse_toml(path: Path) -> dict:
    """Extract the reconcilable fields from a service .toml (small, fixed shape - no toml dep needed)."""
    text = path.read_text(encoding="utf-8")
    # Strip comments so a `# ... ipc_send ...` note never reads as a declaration.
    text = "\n".join(line.split("#", 1)[0] for line in text.splitlines())

    limit = None
    m = re.search(r'limit\s*=\s*"(\d+)\s*MiB"', text)
    if m:
        limit = int(m.group(1)) * 1024 * 1024

    # `core = N` REQUIRES the core, `prefer_core = N` prefers it (CLAUDE.md 9.2). Both are read, and which one:
    # a spawn row must carry SPAWN_FLAG_CORE_STRICT exactly when its contract requires its core.
    core, strict = None, False
    m = re.search(r'(?m)^\s*(prefer_core|core)\s*=\s*(\d+)', text)
    if m:
        core, strict = int(m.group(2)), m.group(1) == "core"

    send = []
    m = re.search(r'ipc_send\s*=\s*\[([^\]]*)\]', text)
    if m:
        send = [s.strip().strip('"') for s in m.group(1).split(",") if s.strip()]

    # A driver may name its device by PCI CLASS CODE (step D1) instead of by a kernel-taught name.
    # Normalised to the same shape so one comparison covers both forms while both exist.
    m = re.search(r'hw_pci_class\s*=\s*"([0-9a-fA-F]+)"', text)
    if m:
        bar = re.search(r'hw_pci_bar\s*=\s*(?:(\d+)|"(auto)")', text)
        # An interrupt is authority, so whether the driver gets one is part of what is reconciled:
        # a contract that stopped declaring `hw_pci_irq` while the spawn row still asked for a vector
        # would be a driver holding authority its contract does not admit to.
        irq = re.search(r'hw_pci_irq\s*=\s*true', text)
        return_pci = "pci:%s:%s:%s" % (m.group(1).lower().lstrip("0") or "0",
                                       (bar.group(1) or bar.group(2)) if bar else "0",
                                       "irq" if irq else "noirq")
    else:
        return_pci = None

    hw_device = None
    m = re.search(r'hw_device\s*=\s*"(\w+)"', text)
    if m:
        hw_device = m.group(1)

    resource_mint = bool(re.search(r'resource_mint\s*=\s*true', text))

    return {"limit": limit, "core": core, "strict": strict, "send": send,
            "hw_device": return_pci or hw_device, "resource_mint": resource_mint}


def parse_service_hw(source: str) -> dict:
    """Map each name -> (hw_device str|None, resource_mint bool) from the kernel `service_hw` match."""
    m = re.search(r'fn service_hw\(name: &str\)\s*->\s*\(HwClass, bool\)\s*\{(.*?)\n\}', source, re.DOTALL)
    if not m:
        return {}
    body = m.group(1)
    # Every HwClass the kernel can return must appear here. A missing entry silently maps to None and
    # then reports "contract says X, kernel says None" - blaming the contract for the parser's gap.
    # `Dwc2` was missing, which is how a service written this session looked like a contract error.
    cls = {"Ahci": "ahci", "Nic": "nic", "Xhci": "xhci", "Ehci": "ehci", "Dwc2": "dwc2",
           "Framebuffer": "framebuffer", "None": None}
    out: dict = {}
    for arm in re.finditer(r'((?:"[^"]+"\s*\|?\s*)+)=>\s*\(\s*HwClass::(\w+)\s*,\s*(true|false)\s*\)', body):
        names = re.findall(r'"([^"]+)"', arm.group(1))
        hw = cls.get(arm.group(2))
        mint = arm.group(3) == "true"
        for nm in names:
            out[nm] = (hw, mint)
    return out


def kernel_core_consts(source: str) -> dict:
    """`pub const XHCI_CORE: u32 = 2;` -> {"XHCI_CORE": 2}.

    `preferred_core` is often a NAMED constant rather than a literal, and a parser that reads only
    digits reports `None` for it - which then looks like the contract disagreeing with the kernel when
    in fact the two agree and the reader cannot see it. Resolve the names instead of blaming the file.
    """
    return {m.group(1): int(m.group(2))
            for m in re.finditer(r"pub const ([A-Z_]+_CORE): u32 = (\d+);", source)}


def parse_kernel(name: str, source: str) -> dict | None:
    """Extract memory_limit/preferred_core/send_peers from the kernel `service_config` arm for `name`."""
    # The arm: `"name" => Some(("name", ServiceConfig { ... })),`  - grab up to the closing `})),`.
    m = re.search(
        r'"' + re.escape(name) + r'"\s*=>\s*Some\(\(\s*"' + re.escape(name) + r'"\s*,\s*ServiceConfig\s*\{(.*?)\}\)\)',
        source, re.DOTALL)
    if not m:
        return None
    body = m.group(1)

    limit = None
    lm = re.search(r'memory_limit:\s*(\d+)\s*\*\s*1024\s*\*\s*1024', body)
    if lm:
        limit = int(lm.group(1)) * 1024 * 1024

    core = None
    # `preferred_core` may be arch-conditional: `if cfg!(target_arch = "arm") { 0 } else { 1 }`. This
    # check runs on the host (x86) and the .toml states the x86-intended core, so take the `else` (x86)
    # value; a plain `preferred_core: N` is captured as-is. The ARM core is arch-specific (noted in the
    # service's .toml where it differs) and not reconciled here.
    cm_cfg = re.search(r'preferred_core:\s*if cfg!\([^)]*\)\s*\{\s*\d+\s*\}\s*else\s*\{\s*(\d+)\s*\}', body)
    if cm_cfg:
        core = int(cm_cfg.group(1))
    else:
        cm = re.search(r'preferred_core:\s*(\d+)', body)
        if cm:
            core = int(cm.group(1))
        else:
            # A NAMED constant (`preferred_core: XHCI_CORE`). Reading only digits reported None here,
            # which then looks like the contract disagreeing with the kernel when the two actually
            # agree - the parser's gap, presented as the file's fault.
            cn = re.search(r'preferred_core:\s*([A-Z_]+_CORE)', body)
            if cn:
                core = kernel_core_consts(source).get(cn.group(1))

    send = []
    sm = re.search(r'send_peers:\s*&\[([^\]]*)\]', body)
    if sm:
        send = [s.strip().strip('"') for s in sm.group(1).split(",") if s.strip()]

    return {"limit": limit, "core": core, "send": send}



# Step C (docs/service-ownership.md): a service's config moves from the kernel's `service_config` to
# the SUPERVISOR's `IMAGES` table as its image moves. The contract is still the source of truth; this
# reconciles it against wherever the config actually LIVES, so a service moving out of the kernel does
# not quietly escape the check. The table deliberately carries the same fields the kernel row did.
SUPERVISOR_MAIN = SERVICES / "supervisor" / "src" / "main.rs"

def _core_of(expr: str, src: str = ""):
    """A `preferred_core` expression as an int, or None for `u32::MAX` (no preference).

    `src` is the file the expression came from, so ONE level of named-constant indirection resolves -
    `board::SHELL_CORE` becomes the `const SHELL_CORE: u32 = ...` it names. Same treatment, for the
    same reason, as the peer column below: the spawn table is data for this checker as well as for
    the program, so a row that stops spelling its core inline takes the parser with it. Without this
    the three placements that moved into `mod board` read as `None` and reported a mismatch against
    contracts that were correct.

    Deliberately one level and no more. A constant naming another constant does not resolve and
    fails visibly as a mismatch, rather than quietly reading 0.
    """
    if "u32::MAX" in expr:
        return None
    named = re.match(r'(?:[A-Za-z_][A-Za-z_0-9]*::)*([A-Z][A-Z_0-9]*)\s*$', expr.strip())
    if named and src:
        cm = re.search(r'const\s+' + re.escape(named.group(1)) + r'\s*:\s*u32\s*=\s*(.*?);', src,
                       re.DOTALL)
        if not cm:
            return None
        expr = cm.group(1).strip()
    m = re.search(r'if cfg!\([^)]*\)\s*\{\s*\d+\s*\}\s*else\s*\{\s*(\d+)\s*\}', expr)
    if m:
        return int(m.group(1))
    m = re.search(r'(\d+)', expr)
    return int(m.group(1)) if m else None

def _supervisor_row(name: str):
    """The text of the supervisor's `IMAGES` row for `name`, or None.

    Split on row boundaries rather than matching a regex across one: a row spans several lines once it
    carries privileges, and a single-line pattern silently matches nothing - which is how a check stops
    checking without anyone noticing.
    """
    try:
        src = SUPERVISOR_MAIN.read_text(encoding="utf-8")
    except OSError:
        return None
    needle = '"' + name + '"' + ","
    for row in src.split('\n' + "    ("):
        if row.startswith(needle) and "_ELF" in row:
            # Cut at the end of the TABLE as well as at the next row. The last row of `IMAGES` otherwise
            # runs on through the code below it, and took a `hwclass::pci(..)` from there as its own device
            # class - found when `wifi-usb`, which has none, became the last row (2026-10-05). The same
            # boundary bug was in `commandments.py`'s grant parser, fixed the same day.
            end = row.find("\n];")
            return row if end == -1 else row[:end]
    return None


def _supervisor_grants_resource_mint(name: str) -> bool:
    """Does the supervisor's IMAGES row for `name` request the RESOURCE_MINT privilege?

    RESOURCE_MINT follows the config out of the kernel (step C): a moved service carries it as a
    privilege BIT in the supervisor's table rather than as `service_hw`'s second element.
    """
    row = _supervisor_row(name)
    return row is not None and "privbits::RESOURCE_MINT" in row


def _supervisor_hw_device(name: str):
    """The device CLASS the supervisor's IMAGES row asks for, as the .toml spells it, or None.

    A moved driver names its hardware by class ordinal (`hwclass::AHCI`) because the kernel resolves
    the actual MMIO/DMA/BDF from its own PCI scan - the supervisor may not name addresses. The .toml
    still says `hw_device = "ahci"`, so the check reconciles the two by name, and a driver that moves
    house does not thereby escape having its contract checked.
    """
    row = _supervisor_row(name)
    if row is None:
        return None
    # The PCI form: `hwclass::pci(0x01_06_01, 5, false)` - normalised to "pci:<class>:<bar>" so it
    # compares against the contract's `hw_pci_class` / `hw_pci_bar` without either side needing a
    # table of names. A checker that had to know that 0x010601 means "ahci" would be the very
    # kernel-side device knowledge step D1 removes, one layer up.
    # The BAR is either a literal index or the symbolic `BAR_AUTO` ("the first mapped memory BAR",
    # which is what lets one driver cover devices that disagree about where their registers live).
    m = re.search(r"hwclass::pci(_irq)?\(\s*0x([0-9a-fA-F_]+)\s*,\s*"
                  r"(?:(\d+)|(?:[\w:]*BAR_AUTO))", row)
    if m:
        return "pci:%s:%s:%s" % (m.group(2).replace("_", "").lower().lstrip("0") or "0",
                                 m.group(3) if m.group(3) is not None else "auto",
                                 "irq" if m.group(1) else "noirq")

    m = re.search(r"hwclass::(\w+)", row)
    if not m or m.group(1) == "NONE":
        return None
    return m.group(1).lower()


def parse_supervisor_images(name: str):
    """The supervisor's IMAGES row for `name`, in the same shape `parse_kernel` returns, or None."""
    try:
        src = SUPERVISOR_MAIN.read_text(encoding="utf-8")
    except OSError:
        return None
    # ("name", NAME_ELF, flags, mem, core, &[peers])
    # Tolerant of columns being APPENDED to the tuple (privileges was added after peers): match up to
    # the peer list and ignore whatever follows. A parser that silently stops matching when a table
    # grows is the failure this check exists to prevent - it did fail loudly, which is why this is here.
    m = re.search(r'\(\s*"' + re.escape(name) + r'"\s*,\s*[A-Z0-9_]+_ELF\s*,\s*([^,]+),\s*([^,]+),'
                  r'\s*([^,]+),\s*(.{0,200})', src, re.DOTALL)
    if not m:
        return None
    mem_expr, core_expr = m.group(2).strip(), m.group(3).strip()
    # The peer list is either a plain `&[...]` or an ARCH-CONDITIONAL one, which can be three-way:
    #   `if cfg!(arm) { &["dwc2"] } else if cfg!(aarch64) { &["xhci"] } else { &[] }`
    # Compare against the UNION of the branches, because a TOML contract has no notion of an arch and
    # the honest thing for it to state is every peer this service may send to on the ports it runs on.
    #
    # Taking one branch was tried and is wrong: on the host it read the arm arm, so `block-driver`'s
    # contract could only ever agree with ONE of its three ports and the other two went unchecked.
    # The union costs a little precision - a contract satisfied by the union does not prove each
    # branch is individually right - but that is the same trade the contract already documents for an
    # unconditional declaration, and it is strictly more coverage than checking one arch and ignoring
    # the rest.
    # Bound the scan to THIS row's peer expression. `tail` is a fixed window of following text, so a
    # blind union over it swallowed the NEXT row's peers - `events` (no peers) read as `asker`'s
    # `["reply-server"]` and failed a check it should pass. Match the expression shape instead:
    # either a plain `&[...]`, or a complete `if cfg!(..) { &[..] } [else if ..] [else { &[..] }]`.
    tail = m.group(4).lstrip()
    # A NAMED BOARD FACT rather than an inline expression (`block-driver`'s storage peers were one until 2026-12-06).
    #
    # The table's peer column is read here as TEXT, so the moment a row stopped spelling its peers
    # inline and referred to a constant instead, this parser stopped finding the row at all - both
    # `block-driver` and `nic-driver` reported "no config found" and the build was REFUSED. That is a
    # real coupling worth naming: the spawn table is data for the enforcement layer as well as for the
    # program, so making it less repetitive costs a parser change first.
    #
    # Resolving one level of indirection is enough and is deliberately not more: substitute the
    # constant's right-hand side and let the existing branch-union logic below do its job unchanged.
    # A constant that referred to another constant would not resolve, and would fail LOUDLY as "no
    # config found" rather than silently reading an empty peer set.
    path = re.match(r'(?:[A-Za-z_][A-Za-z_0-9]*::)*([A-Z][A-Z_0-9]*)\s*,', tail)
    if path:
        cm = re.search(r'const\s+' + re.escape(path.group(1)) + r'\s*:\s*&\[&str\]\s*=\s*(.*?);',
                       src, re.DOTALL)
        if not cm:
            return None
        tail = cm.group(1).strip()
    chain = re.match(
        r'if\s+cfg!\([^)]*\)\s*\{[^}]*\}'
        r'(?:\s*else\s+if\s+cfg!\([^)]*\)\s*\{[^}]*\})*'
        r'(?:\s*else\s*\{[^}]*\})?', tail)
    scope = chain.group(0) if chain else (re.match(r'&\[[^\]]*\]', tail).group(0)
                                          if re.match(r'&\[[^\]]*\]', tail) else None)
    if scope is None:
        return None
    lists = re.findall(r'&\[([^\]]*)\]', scope)
    if not lists:
        return None
    peers_raw = ",".join(lists)
    lm  = re.search(r'(\d+)\s*\*\s*1024\s*\*\s*1024', mem_expr)
    return {
        "limit": int(lm.group(1)) * 1024 * 1024 if lm else None,
        # Same arch-conditional handling as `parse_kernel`: `if cfg!(target_arch = "arm") { 1 } else
        # { 0 }` takes the ELSE (x86) branch, because this check runs on the host and the .toml states
        # the x86-intended core. Without it the shell's row raised a ValueError rather than reporting a
        # mismatch - a checker that CRASHES is worse than one that fails, since it reports nothing at all.
        "core":  _core_of(core_expr, src),
        # STRICT when the row's flags carry SPAWN_FLAG_CORE_STRICT: the row requires its core (CLAUDE.md 9.2).
        "strict": "SPAWN_FLAG_CORE_STRICT" in m.group(1),
        # DEDUPED, because the comment above says UNION and a union is a set. Concatenating the
        # branches was indistinguishable from a union until a peer appeared in MORE THAN ONE branch -
        # `events` is the first, since every port traces - and then `block-driver` read as
        # ['dwc2','events','events','events','xhci'] and failed against a contract that was correct.
        # The multiplicity carried no information: a peer granted twice is granted once.
        "send":  sorted(set(re.findall(r'"([^"]+)"', peers_raw))),
    }



def check_print_authority() -> list:
    """Printing is declared truthfully: by `log_write`, and never by `console_push`.

    The one code-to-contract pairing that needs no judgement (13.4 keeps its general disclaimer -
    nothing here can decide whether arbitrary code needs an arbitrary capability). Two halves:

    1. A crate that prints through `godspeed::io` declares `log_write = true`. The kernel's
       `ConsoleWrite` checks LOG_WRITE and nothing else (`kernel/src/syscall/dispatch.rs`,
       `handle_console_write`). Every task is minted it in slot 0, so the print WORKS either way - this
       half is about the contract being the honest statement of what the program does (13.6, 26.9).
    2. A crate that declares `console_push = true` really pushes console input (`console_push(`). That
       authority puts bytes in the keyboard ring the shell reads as typed commands (6.4, SEC-2), so a
       declaration nothing uses is an over-grant waiting to be honoured, not a harmless extra line.

    THIS CHECK SAID THE OPPOSITE UNTIL 2026-10-09. It required `console_push` of every printer, on the
    strength of a Stranger Test conclusion drawn from documentation and never run. The kernel code
    above refutes it, and so does `build/tests/examples_serial.log`: `stdlib-hello` (privilege word 0,
    no CONSOLE_PUSH) printing its `io::report` and `io::println` lines. It fired, falsely, on the four
    drivers that print a notice the day they moved onto `gs` - `net-stack` among them, whose own comment
    refuses keystroke authority for the SEC-2 reason. Recorded here, in `stdlib/rust/src/io.rs`, and in
    `docs/stranger-test.md`; the rule changed with the evidence, as 21 requires.
    """
    import re
    problems = []
    roots = [REPO_ROOT / "services", REPO_ROOT / "examples"]
    for root in roots:
        if not root.is_dir():
            continue
        for crate in sorted(p for p in root.iterdir() if p.is_dir()):
            srcs = list((crate / "src").rglob("*.rs")) if (crate / "src").is_dir() else []
            if not srcs:
                continue
            tomls = list((crate / "contracts").glob("*.toml")) if (crate / "contracts").is_dir() else []
            if not tomls:
                continue
            raw = "\n".join(p.read_text(encoding="utf-8", errors="replace") for p in srcs)
            text = "\n".join(l.split("//", 1)[0] for l in raw.split("\n"))
            decl = "\n".join(p.read_text(encoding="utf-8", errors="replace") for p in tomls)
            live = "\n".join(l.split("#", 1)[0] for l in decl.split("\n"))
            # `godspeed::io::print*` reached either by full path or through an alias import.
            prints = re.search(r"\bio::(println|print|println_fmt|print_fmt|report)\s*\(", text)
            uses_stdlib_io = prints and re.search(r"use\s+godspeed\b", text)
            if uses_stdlib_io and not re.search(r"^\s*log_write\s*=\s*true", live, re.M):
                problems.append(
                    "%s prints through `godspeed::io` but its contract does not declare "
                    "`log_write = true` - the capability the kernel checks before it prints" % crate.name)
            # A push is the SDK's `console_push(` or the standard library's `input::push(` over it - the one way a
            # driver is written (`gs::driver::input`). Until 2026-12-06 only the first counted, so the three USB
            # hosts, which push through `gs`, could not declare the authority they hold (backlog/90 E2).
            if re.search(r"^\s*console_push\s*=\s*true", live, re.M) and not re.search(r"\b(console_push|input::push)\s*\(", text):
                problems.append(
                    "%s declares `console_push = true` and never pushes console input - that is the "
                    "authority to TYPE COMMANDS (SEC-2), not to print; printing needs `log_write`" % crate.name)
    return problems

# BUILT-IN DRIVERS THROUGH THE CONTRIBUTOR'S DOOR (2026-12-04, `docs/driver-library.md`). A driver in the
# supervisor's `BUILTIN` table has NO row: the supervisor embeds its contract and reads it at spawn with the same
# reader as an installed package's (`services/godspeed-pm/src/check.rs`, `contract`). There is nothing to
# reconcile, because there is one declaration. What CAN go wrong is a key that reader does not know: it is
# ignored at spawn, so the contract would claim something the driver is never given. That is the drift this file
# exists to stop, so it is refused here instead.
CHECK_RS = SERVICES / "godspeed-pm" / "src" / "check.rs"

# Keys a built-in's contract may carry that the reader does not act on, each with why that is not a claim of
# authority. Anything else it does not read fails.
BUILTIN_UNREAD = {
    ("capabilities", "log_write"): "every task holds it: the kernel mints it in slot 0 of every capability table",
    ("resources.memory", "request"): "a sizing note, not a grant: the limit is what is enforced",
}


def builtin_table() -> dict:
    """{name: contract path the supervisor embeds} for every row of the supervisor's `BUILTIN` table."""
    src = SUPERVISOR_MAIN.read_text(encoding="utf-8")
    t = re.search(r"const BUILTIN:[^=]*=\s*&\[(.*?)\n\];", src, re.S)
    if not t:
        return {}
    out = {}
    for name, rel in re.findall(r'\(\s*"([a-z0-9-]+)"\s*,\s*[A-Z0-9_]+_ELF\s*,\s*include_str!\(\s*"([^"]+)"\s*\)', t.group(1)):
        out[name] = (SUPERVISOR_MAIN.parent / rel).resolve()
    return out


def read_keys() -> set:
    """The (table, key) pairs `check.rs`'s `contract` acts on, read from its match arms."""
    src = CHECK_RS.read_text(encoding="utf-8")
    keys = set()
    for key, table in re.findall(r'Line::Pair\("([a-z_]+)",[^\n]*?if table\s*(?:== "([a-z._]+)"|\.is_empty\(\))', src):
        keys.add((table or "", key))
    return keys


def check_builtin_contract(name: str, path: Path, known: set) -> list:
    """Every key in a built-in's contract is one the supervisor acts on, or one listed in BUILTIN_UNREAD."""
    problems = []
    table = ""
    for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        m = re.match(r"\[\[?([A-Za-z0-9_.-]+)\]?\]$", line)
        if m:
            table = m.group(1)
            continue
        m = re.match(r"([A-Za-z0-9_]+)\s*=", line)
        if not m:
            continue
        key = (table, m.group(1))
        if key in known or key in BUILTIN_UNREAD:
            continue
        where = "%s.%s" % key if table else key[1]
        problems.append(f"  FAIL  {name}: `{where}` (line {n}) - the supervisor reads this driver's contract "
                        f"at spawn and does not read that key, so it grants nothing; remove it, or teach "
                        f"`check.rs` to read it so a contributor's driver can ask for it too")
    return problems


def main() -> int:
    source = KERNEL_CFG.read_text(encoding="utf-8")
    kernel_hw = parse_service_hw(source)
    failures: list[str] = []
    builtin = builtin_table()
    known = read_keys()
    if builtin and not known:
        failures.append(f"  FAIL  cannot read which keys {CHECK_RS.relative_to(REPO_ROOT).as_posix()} acts on - "
                        f"refusing to pass the built-in contracts on a check that read nothing")

    for name in CONTRACTED:
        toml_path = SERVICES / name / "contracts" / f"{name}.toml"
        if not toml_path.exists():
            failures.append(f"  FAIL  {name}: contract not found at {toml_path.relative_to(REPO_ROOT).as_posix()}")
            continue
        if name in builtin:
            if builtin[name] != toml_path.resolve():
                failures.append(f"  FAIL  {name}: the supervisor embeds {builtin[name]} as its contract, "
                                f"not {toml_path.relative_to(REPO_ROOT).as_posix()}")
            failures += check_builtin_contract(name, toml_path, known)
            continue

        t = parse_toml(toml_path)
        k = parse_kernel(name, source)
        if k is None:
            # Not in the kernel: it may have moved to the supervisor (step C). Reconcile there.
            k = parse_supervisor_images(name)
        if k is None:
            failures.append(f"  FAIL  {name}: no config found - neither a `service_config` arm in "
                            f"kernel/src/task/mod.rs nor an `IMAGES` row in services/supervisor")
            continue

        if t["limit"] != k["limit"]:
            failures.append(
                f"  FAIL  {name}: memory limit {t['limit']} (.toml) != {k['limit']} (kernel memory_limit)")
        if t["core"] is not None and t["strict"] != k.get("strict", False):
            failures.append(
                f"  FAIL  {name}: the contract {'REQUIRES' if t['strict'] else 'only PREFERS'} core {t['core']} "
                f"but its spawn row {'carries' if k.get('strict') else 'lacks'} SPAWN_FLAG_CORE_STRICT (CLAUDE.md 9.2)")
        if t["core"] != k["core"]:
            failures.append(
                f"  FAIL  {name}: placement.core {t['core']} (.toml) != preferred_core {k['core']} (kernel)")
        if sorted(t["send"]) != sorted(k["send"]):
            failures.append(
                f"  FAIL  {name}: ipc_send {t['send']} (.toml) != send_peers {k['send']} (kernel)")

        khw, kmint = kernel_hw.get(name, (None, False))
        # RESOURCE_MINT follows the config out of the kernel (step C): a moved service carries it as a
        # privilege BIT in the supervisor's IMAGES row, not as `service_hw`'s second element. Same rule
        # as the rest of this check - reconcile against wherever the config actually lives, so moving a
        # service does not quietly escape it.
        if not kmint and _supervisor_grants_resource_mint(name):
            kmint = True
        # Name the file the value was actually read from. A message that says "kernel service_hw" for
        # a value that came from the supervisor sends the reader to the wrong file to fix it.
        hw_src = "kernel service_hw"
        if khw is None:
            moved = _supervisor_hw_device(name)
            if moved is not None:
                khw, hw_src = moved, "supervisor IMAGES hwclass"
        if t["hw_device"] != khw:
            failures.append(
                f"  FAIL  {name}: hw_device {t['hw_device']!r} (.toml) != {khw!r} ({hw_src})")
        if t["resource_mint"] != kmint:
            failures.append(
                f"  FAIL  {name}: resource_mint {t['resource_mint']} (.toml) != {kmint} (kernel service_hw)")

    examples = example_contracts()
    for name, toml_path in examples:
        rel = toml_path.relative_to(REPO_ROOT).as_posix()
        t = parse_toml(toml_path)
        k = parse_kernel(name, source) or parse_supervisor_images(name)
        if k is None:
            failures.append(f"  FAIL  {name} ({rel}): no spawn row - neither the kernel nor the "
                            f"supervisor's IMAGES table spawns it, so nothing this contract says is granted")
            continue
        for field, tv, kv, what in (("limit", t["limit"], k["limit"], "memory limit"),
                                    ("core", t["core"], k["core"], "placement.core vs the row's core"),
                                    ("strict", t["strict"], k.get("strict", False),
                                     "a required core (`core`) vs SPAWN_FLAG_CORE_STRICT on the row"),
                                    ("send", sorted(t["send"]), sorted(k["send"]), "ipc_send vs the row's peers")):
            if tv != kv and (name, field) not in EXAMPLE_EXEMPT:
                failures.append(f"  FAIL  {name} ({rel}): {what}: {tv} (.toml) != {kv} (spawn row)")

    # ONE CORE OR MANY, THE SAME SYSTEM (backlog/fixed/128, CLAUDE.md 11.3). A contract in this tree that REQUIRES a core
    # other than 0 would leave its service off every machine without that core; core 0 is on every machine. A
    # service that wants a core says `prefer_core`. (An installed package may require one: that is its own choice.)
    for path in sorted(list(SERVICES.glob("*/contracts/*.toml")) + list(EXAMPLES.glob("*/contracts/*.toml"))):
        t = parse_toml(path)
        if t["strict"] and t["core"] not in (None, 0):
            failures.append(f"  FAIL  {path.relative_to(REPO_ROOT).as_posix()}: REQUIRES core {t['core']} - the system "
                            f"must start whole on one core (CLAUDE.md 11.3); say `prefer_core = {t['core']}`")

    if failures:
        print("Contract reconcile - FAILURES (a .toml disagrees with the kernel service_config):")
        for f in failures:
            print(f)
        print()
        print(f"{len(failures)} mismatch(es). The contract is the source of truth (Commandment III / "
              "audit T1): fix the .toml AND kernel/src/task/mod.rs to agree.")
        return 1

    # A DIFFERENT QUESTION from the reconcile above, reported separately. That asks whether the .toml
    # agrees with the kernel's spawn table; this asks whether the CODE needs something the .toml does
    # not declare - a non-guarantee in general (13.4), decidable for this one pairing.
    mute = check_print_authority()
    if mute:
        print("Contract vs CODE - printing must be declared truthfully:")
        print()
        for m in mute:
            print("  %s" % m)
        print()
        print("`godspeed::io` prints through the kernel's ConsoleWrite, gated by LOG_WRITE. `console_push`")
        print("is keystroke injection (SEC-2) and is never the capability for output.")
        return 1

    print(f"Contract reconcile passed - {len(CONTRACTED) - len(builtin)} contracts match their kernel service_config "
          f"(memory limit, placement core, ipc_send), {len(builtin)} built-in driver contract(s) are their own "
          f"grant and use only keys the supervisor reads, and {len(examples)} example contracts their spawn "
          f"rows ({len(EXAMPLE_EXEMPT)} field(s) exempt, each with its reason).")
    print("Contract vs code: every crate that prints through `godspeed::io` declares `log_write`, "
          "and every `console_push` declaration is used.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
