"""A doc that names a FUNCTION must name one that exists.

`scripts/doc_refs.py` checks that a doc pointing at a PATH names a file that exists. Nothing checked
the other half, and a RENAME is exactly when it breaks - silently, because the prose still reads
perfectly well. Four were found by hand in one audit:

  * `utilities/16_dir.md` named `cmd_ls` and `build_ls_table`, renamed when `ls` became `dir`.
  * `docs/records.md` named `render_table`/`render_json`/`render_yaml`; they are `to_grid`/`to_json`/
    `to_yaml`.
  * four `utilities/*.md` named `is_filter_builtin` in `stage_filter`/`stage_sink`, a pipe dispatch
    replaced by the unified `pipe_run`/`pipe_transform`.
  * `CLAUDE.md` cited `arch/arm/dwc2.rs`, a file DELETED by an amendment in the same document -
    invisible to `doc_refs.py` because the path is written relative to `kernel/src/`.

WHY A BASELINE RATHER THAN AN ALLOWLIST. Plenty of backticked SCREAMING_CASE is legitimately not our
code: `NO_HZ`, `SCI_EN`, `CONFIG_MODULE_SIG`, `LLVM_PROFILE_FILE`, `workflow_dispatch`. Others name a
PROPOSAL the doc is explicitly discussing (`send_remote` in the cluster appendix, `first_byte` in the
trace design notes). A hand-kept allowlist of those would rot exactly like the counts this repo keeps
having to re-take. A baseline ratchets instead: whatever is accepted today is recorded, anything NEW
fails, and the file may shrink freely. Same shape as `SHARED-SURFACE.baseline.txt`.

WHAT IS SCANNED, so a pass is not read as wider: the docs in DOC_DIRS and DOC_FILES below only - not
`services/*/README.md`, `examples/**`, `kernel/README.md`, `website/src/`, `GETTING_STARTED.md` or
`CONTRIBUTING.md`. A name RESOLVES if it occurs as a WHOLE IDENTIFIER anywhere in the source text,
comments and Python included. (Until 2026-10-10 a SUBSTRING was enough, so a dead name contained in a
longer live one passed; the 22 names that passed only that way are recorded in the baseline as
SUBSTRING-ONLY debt, backlog/fixed/80 T8.) With no baseline file the checker FAILS; `--write-baseline`
creates one deliberately.

NOT SCANNED: `audits/` and `milestones/`. Those are append-only EVIDENCE and dated history (CLAUDE.md
§5) - a symbol that existed when the audit ran is CORRECT there, and rewriting it would falsify the
record. Same reason `backlog/fixed/29` keeps the serial capture it quotes verbatim.

A RECURRING CASE, recorded so the next person does not re-argue it from scratch: a CLOSED backlog
entry's post-mortem names the code it deleted, and naming it is the point - `backlog/fixed/37` explains a
bug by listing the five functions removed to fix it. That is the same "dated history" argument the
paragraph above makes for `audits/`, and it will happen again every time a removal is written up.
It is baselined per-symbol for now rather than exempting closed entries wholesale, because the
exemption would silently stop checking eleven existing files to make one new one pass. If this
keeps recurring, generalise it THEN, on the evidence of several cases rather than the first.
"""
import io
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = os.path.join(ROOT, "scripts", "DOC-SYMBOLS.baseline.txt")

# `scripts/` is SOURCE here too. Docs legitimately name the checkers - "gated by
# `help_philosophy_problems`" is exactly the kind of cross-reference this gate should be validating,
# not refusing. Scanning only Rust made a correct reference look like a stale one, which is the
# false positive that gets a checker ignored.
# `stdlib/rust/src` was MISSING here until 2026-09-23, so this gate never saw the standard
# library at all: every symbol `docs/stdlib-design.md` named was checked against a source set
# that excluded the crate the document is about. A checker that silently covers nothing is
# worse than no checker, because its silence reads as a pass.
# `lib/wifi/src` (2026-10-02): the radios' shared crate. When its modules moved out of `services/`,
# four names `docs/wifi.md` cites stopped resolving - which is this list doing its job, late.
# `lib` as a whole (2026-12-12, backlog/112): only `lib/wifi/src` was listed, so a constant of the TLS client
# (`lib/tls/src/client.rs`) that `utilities/61_godspeed.md` names read as stale. Every crate beside `gs` is
# code a doc may name; `target` inside each is skipped below.
# `tests/kani/src` and `tests/host-ipc/tests` hold the harnesses and scenarios the invariant registry cites by
# name, so they are code a doc may name (backlog/90).
# `verification/miscis-lean` (2026-12-06): the Lean model's theorems, which the registry and its own docs cite by
# name (`stale_never_valid`); its `.lean` files are source like the rest. Its build output (`.lake`) is skipped.
SRC_DIRS = ["kernel/src", "services", "sdk/rust/src", "lib", "stdlib/rust/src", "osdev/src",
            "examples", "scripts", "tests/kani/src", "tests/host-ipc/tests", "verification/miscis-lean"]
# `verification` holds the invariant registry, the authoritative list of what is checked: a name in it that
# stops resolving is a row that has stopped being true.
DOC_DIRS = ["docs", "utilities", "backlog", "verification"]
DOC_FILES = ["CLAUDE.md", "COMMANDMENTS.md", "README.md", "osdev/README.md"]

# Anything that looks like a Rust item: snake_case or SCREAMING_CASE, with at least one underscore.
# One word alone is far too often prose ("`dir`", "`sealed`") to be worth the noise.
TOKEN = re.compile(r"`([a-z][a-z0-9]*(?:_[a-z0-9]+)+|[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+)`")


def read(p):
    try:
        return io.open(p, encoding="utf-8", errors="replace").read()
    except OSError:
        return ""


def source_text():
    """(the raw text of every .rs, .py and .lean file under SRC_DIRS, comments included; the file count)."""
    files = []
    for d in SRC_DIRS:
        for dirpath, _, names in os.walk(os.path.join(ROOT, d)):
            if "target" in dirpath.split(os.sep) or ".lake" in dirpath.split(os.sep):
                continue
            files.extend(os.path.join(dirpath, n) for n in names
                         if n.endswith(".rs") or n.endswith(".py") or n.endswith(".lean"))
    return "\n".join(read(f) for f in files), len(files)


def docs():
    out = list(DOC_FILES)
    for d in DOC_DIRS:
        p = os.path.join(ROOT, d)
        if not os.path.isdir(p):
            continue
        for dirpath, _, names in os.walk(p):
            for n in names:
                if n.endswith(".md"):
                    out.append(os.path.relpath(os.path.join(dirpath, n), ROOT).replace("\\", "/"))
    return sorted(out)


def unknown():
    """{token: [docs that name it]} for tokens that appear NOWHERE in the source AS A WHOLE NAME."""
    text, nfiles = source_text()
    # WHOLE IDENTIFIERS, not substrings. This asked `tok not in text`, so a doc naming `STAT_FILE`
    # resolved against `OP_STAT_FILE` and `read_file` against `fs_read_file_streaming`: a dead or
    # wrong name contained in a longer live one passed (backlog/fixed/80 T8). `comment_symbol_check.py`
    # removed the same weakness from itself on 2026-10-05.
    names = set(re.findall(r"[A-Za-z_][A-Za-z0-9_]*", text))
    found = {}
    for rel in docs():
        s = read(os.path.join(ROOT, rel))
        for m in TOKEN.finditer(s):
            tok = m.group(1)
            # Present anywhere in the source - as a definition, a call, or a comment - is enough.
            # This is a DANGLING-reference check, not a "is it public API" check, and being stricter
            # would report every private helper a doc legitimately mentions.
            if tok not in names:
                found.setdefault(tok, set()).add(rel)
    return {k: sorted(v) for k, v in found.items()}, nfiles


def load_baseline():
    if not os.path.exists(BASELINE):
        return None
    out = set()
    for line in io.open(BASELINE, encoding="utf-8"):
        line = line.split("#", 1)[0].strip()
        if line:
            out.add(line)
    return out


def main():
    found, nfiles = unknown()
    base = load_baseline()
    if base is None:
        # A MISSING BASELINE IS A FAILURE. This wrote one and exited 0, so deleting the file made
        # every unknown name pass that run and baselined them all for the next (backlog/fixed/80 T8).
        # Writing one is now a deliberate act: `--write-baseline`.
        if "--write-baseline" in sys.argv:
            write_baseline(found)
            return 0
        print("doc symbols: no baseline at %s. Refusing to pass: without it every unknown name is"
              % os.path.relpath(BASELINE, ROOT))
        print("unchecked. Restore it from git, or - only for a new repository - create it with")
        print("`py scripts/doc_symbols_check.py --write-baseline` and READ what it baselined.")
        return 1

    new = sorted(k for k in found if k not in base)
    gone = sorted(k for k in base if k not in found)

    if new:
        print("DOC SYMBOL CHECK FAILED: %d backticked name(s) in current-tense docs match nothing"
              " in the source.\n" % len(new))
        for t in new:
            print("  %-34s %s" % (t, ", ".join(found[t])[:100]))
        print("\nA doc that names a function must name one that exists. Either the name is stale -"
              "\nsomething was renamed and the prose was not - or it is a deliberate mention of an"
              "\nexternal symbol or a proposal, in which case add it to"
              "\n  %s" % os.path.relpath(BASELINE, ROOT))
        print("with a reason on the line. The baseline may shrink freely; it may not grow silently.")
        return 1

    if gone:
        print("doc symbols: %d baseline entr(y/ies) no longer needed - the ratchet can tighten:"
              % len(gone))
        for t in gone:
            print("    %s" % t)
        print("  (remove them from %s)" % os.path.relpath(BASELINE, ROOT))

    print("doc symbols: every backticked name in %d current-tense docs resolves in the source "
          "(%d source files, %d baselined exceptions)" % (len(docs()), nfiles, len(base)))
    return 0


def write_baseline(found):
    lines = [
        "# Backticked names in current-tense docs that match nothing in the source.",
        "#",
        "# Generated by scripts/doc_symbols_check.py, which refuses any NEW entry. Each of these is",
        "# one of: an EXTERNAL symbol (Linux, LLVM, ACPI, GitHub Actions), or a PROPOSAL the doc is",
        "# explicitly discussing and has not built. Neither is a dangling reference.",
        "#",
        "# This file may SHRINK freely - the checker says so when it can. It may not grow without",
        "# somebody deciding the new entry is one of those two things.",
        "",
    ]
    for t in sorted(found):
        lines.append("%-34s # %s" % (t, ", ".join(found[t])[:90]))
    io.open(BASELINE, "w", encoding="utf-8", newline="").write("\n".join(lines) + "\n")
    print("doc symbols: baselined %d entries" % len(found))


if __name__ == "__main__":
    sys.exit(main())
