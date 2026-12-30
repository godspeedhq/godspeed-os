"""Inject a real violation for each currently-GREEN check, run the real checker, restore - in COPIES.

Since 2026-12-04 (backlog/90 E7) it never touches the tree it is run from. It copies the tree - every tracked
file and every untracked one git does not ignore, as they stand on disk, so uncommitted work is probed too -
into temporary folders, one per worker, and each worker injects, checks and restores inside its own copy and
takes every Kth case. The tree is only read. So it is safe beside anything else reading the tree, safe to
interrupt (a planted violation can be left only in a temporary folder), and safe to run in parallel with
itself - which it now does. Until then it planted into the working tree and was kept off every build path for
exactly that reason, and it went five weeks reporting two dead probes nobody saw.

The self-test corpus proves the check FUNCTIONS fire on synthetic input. This proves they fire against
the real tree, through the real file-reading path - a different claim, and the gap between them has
already hidden a bug once (a pin vanished into a TOML sub-table while every probe kept passing, because
the probes handed in explicit pins and never read the file).

Only the green checks are exercised. When this was written three checks were failing against real code
(I-kernel-spawns, I-responsibilities, II-chaos-exclusions) and so were validated by reality. (Note
2026-10-09: all three pass now and have no CASES row here except II, which has its own block below; the
case labels "52nd syscall", "23rd query" and "14th authority" are the counts of that time, not today's.)

It GATES THE BUILD since 2026-12-04: it is in `osdev`'s `EXTRA_CHECKS` (about 35 s, measured, for 36 cases and
6 Commandment II cases in four copies). Its EXIT CODE is its verdict since 2026-10-10 (backlog/fixed/80 T8): a
MISSED or ANCHOR? row, a WRONG Commandment II case, a worker that dies or a case that did not run, or a copy
that did not restore to its baseline exits 1.
"""
import contextlib, functools, io, json, os, re, shutil, subprocess, sys, tempfile, traceback
from concurrent.futures import ThreadPoolExecutor

ANSI = re.compile(chr(27) + r'\[[0-9;]*m')

# THE TREE THIS SCRIPT IS IN. This was the literal path of one machine's checkout, so running the copy
# in any other checkout - a worktree, a contributor's clone - INJECTED VIOLATIONS INTO THAT ONE, a tree
# the caller was not looking at, and on any other machine it did not run at all (backlog/fixed/80 T8).
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
os.chdir(ROOT)

def run_apart():
    """The checker as a build runs it: a process of its own."""
    p = subprocess.run([sys.executable, "scripts/commandments.py"], capture_output=True, text=True)
    return ANSI.sub('', p.stdout + p.stderr)

@functools.lru_cache(None)
def checker():
    """This tree's own `commandments.py`, with the three functions that take a file's TEXT remembering their
    answers. Every file is still found and read again on each run; a changed one is new text, so it is worked
    out again. A process for each of some 56 runs scanned the whole tree every time, for one changed file."""
    import commandments
    for name in ("matching_lines", "compile_time_and_test_lines", "_module_level_consts"):
        setattr(commandments, name, functools.lru_cache(None)(getattr(commandments, name)))
    return commandments

def run():
    said = io.StringIO()
    argv, sys.argv = sys.argv, ["scripts/commandments.py"]
    try:
        with contextlib.redirect_stdout(said), contextlib.redirect_stderr(said):
            try:
                checker().main()
            except SystemExit:
                pass
            except Exception:
                traceback.print_exc()
    finally:
        sys.argv = argv
    return ANSI.sub('', said.getvalue())

# Exact bytes of every file this run has touched, captured the FIRST time it is written.
#
# Restore used to be `git checkout -- <paths>`, which reverts to HEAD - and therefore silently DESTROYS
# any uncommitted work in a file an injection happens to touch. It did exactly that: a run mid-session
# threw away the console-service changes to `task/mod.rs` and `syscall/dispatch.rs` along with four
# `COMMANDMENTS.baseline.toml` edits, and the only symptom was the summary line disagreeing with the
# baseline. A tool that mutates the tree to measure it must put back what WAS there, not what git thinks
# should be there.
_ORIGINAL = {}

def _snapshot(p):
    if p not in _ORIGINAL:
        _ORIGINAL[p] = io.open(p, encoding="utf-8", newline="").read()

def edit(path, old, new):
    p = os.path.join(ROOT, path)
    s = io.open(p, encoding="utf-8").read()
    assert old in s, "anchor not found in %s" % path
    _snapshot(p)
    io.open(p, "w", encoding="utf-8").write(s.replace(old, new, 1))

def strand_pin(key):
    """Move a plain [kernel] key below every sub-table, where TOML silently swallows it."""
    import re as _re
    p = os.path.join(ROOT, "COMMANDMENTS.baseline.toml")
    s = io.open(p, encoding="utf-8").read()
    m = _re.search(r"(?m)^" + key + r" = \[[^\]]*\]" + chr(10), s)
    assert m, "pin %s not found" % key
    _snapshot(p)
    s = s.replace(m.group(0), "")
    i = s.index(chr(10) + "# ---")
    io.open(p, "w", encoding="utf-8").write(s[:i] + chr(10) + m.group(0) + s[i:])


def baseline_list(key):
    """A list of integers the Commandments baseline pins, as it stands in the tree."""
    s = io.open(os.path.join(ROOT, "COMMANDMENTS.baseline.toml"), encoding="utf-8").read()
    m = re.search(r"(?m)^" + key + r" = \[([^\]]*)\]", s)
    assert m, "pin %s not found in COMMANDMENTS.baseline.toml" % key
    return [int(x) for x in m.group(1).split(",") if x.strip()]

def unused_query():
    """An InspectKernel query number no arm answers: one past the highest the baseline pins."""
    return max(baseline_list("introspect_queries")) + 1

def ungate_a_gated_query():
    """Add a GATED query to the ungated list in dispatch.rs, whatever that list holds today."""
    p = "kernel/src/syscall/dispatch.rs"
    s = io.open(os.path.join(ROOT, p), encoding="utf-8").read()
    m = re.search(r"matches!\(query_id, [0-9 |]+\)", s)
    assert m, "the ungated query list (matches!(query_id, ...)) not found in %s" % p
    gated = sorted(set(baseline_list("introspect_queries")) - set(baseline_list("introspect_ungated")))
    assert gated, "the baseline pins no gated query"
    edit(p, m.group(0), m.group(0)[:-1] + " | %d)" % gated[-1])

def create(path, text):
    io.open(os.path.join(ROOT, path), "w", encoding="utf-8").write(text)

def restore(paths, created=()):
    for c in created:
        f = os.path.join(ROOT, c)
        if os.path.exists(f):
            os.remove(f)
    # Restore from the SNAPSHOT, never from git - see `_ORIGINAL`. Anything this run did not touch is
    # left exactly alone, so a dirty working tree survives a red-team run intact.
    for path in paths:
        p = os.path.join(ROOT, path)
        if p in _ORIGINAL:
            io.open(p, "w", encoding="utf-8", newline="").write(_ORIGINAL.pop(p))


def violations(out):
    """The SET of violation detail lines. Counting alone misses a SWAP - one violation replaced by
    another leaves the count unchanged, and that is precisely what an unreadable exclusion set does:
    the escape it could no longer see disappears, and a 'cannot verify' takes its place."""
    return set(l.strip() for l in out.split(chr(10))
               if l.startswith("    ") and l.strip() and not l.strip().startswith("Commandment"))

CASES = [
    ("I-syscalls", "a 52nd syscall",
     lambda: edit("kernel/src/syscall/dispatch.rs",
                  "    FireIrq                = 51,",
                  "    FireIrq                = 51,\n    SecretBackdoor         = 52,"),
     ["kernel/src/syscall/dispatch.rs"], []),

    ("I-introspect", "a 23rd InspectKernel query",
     lambda: edit("kernel/src/syscall/dispatch.rs",
                  "        21 => match crate::arch::imp::com2_try_read_byte() { Some(b) => b as i64, None => -1 },",
                  "        21 => match crate::arch::imp::com2_try_read_byte() { Some(b) => b as i64, None => -1 },\n        22 => 0xdead,"),
     ["kernel/src/syscall/dispatch.rs"], []),

    ("I-authorities", "a 14th kernel authority",
     lambda: edit("kernel/src/capability/mod.rs",
                  "pub const GPIO_DEVICE_RESOURCE: ResourceId = ResourceId(11);",
                  "pub const GPIO_DEVICE_RESOURCE: ResourceId = ResourceId(11);\n"
                  "pub const BACKDOOR_RESOURCE: ResourceId = ResourceId(14);"),
     ["kernel/src/capability/mod.rs"], []),

    ("I-kernel-deps", "a new ring-0 crate",
     lambda: edit("kernel/Cargo.toml", "[dependencies]",
                  '[dependencies]\nserde = "1"'),
     ["kernel/Cargo.toml"], []),

    ("I-features", "a new kernel feature",
     lambda: edit("kernel/Cargo.toml", "arm-supervisor = []",
                  "arm-supervisor = []\nsneaky-mode = []"),
     ["kernel/Cargo.toml"], []),

    ("I-arch-drivers (undeclared)", "a new arch file with no declared role",
     lambda: create("kernel/src/arch/x86_64/nvme.rs", "// a storage driver\n"),
     [], ["kernel/src/arch/x86_64/nvme.rs"]),

    ("I-arch-drivers (declared)", "an arch file HONESTLY declared a storage driver",
     lambda: (create("kernel/src/arch/x86_64/nvme.rs", "// a storage driver\n"),
              edit("COMMANDMENTS.baseline.toml", "[kernel.arch_roles]",
                   '[kernel.arch_roles]\n"x86_64/nvme.rs" = "storage-driver"')),
     ["COMMANDMENTS.baseline.toml"], ["kernel/src/arch/x86_64/nvme.rs"]),

    # ANCHOR REPAIRED 2026-09-04. This probe was INERT from the step-D merge until now: it anchored
    # on the `nic-driver` catalogue entry, and step D deleted the kernel's per-service
    # catalogue (222 entries -> 1). A probe whose anchor is gone injects NOTHING, so the check it
    # exists to exercise was never run - and it reported CAUGHT for a violation never introduced.
    # v0.13.0 shipped with this guard testing nothing. Re-anchored on the ONE surviving entry,
    # `supervisor`, the kernel's single direct spawn (11.1). If that is ever renamed or removed
    # the probe reports ANCHOR? rather than silently passing - which is how this was caught.
    ("I-service-table", "a 2nd service config in the kernel",
     lambda: edit("kernel/src/task/mod.rs", '        "supervisor" => Some(("supervisor"',
                  '        "ghostsvc" => Some(("ghostsvc", ServiceConfig { }));\n'
                  '        "supervisor" => Some(("supervisor"'),
     ["kernel/src/task/mod.rs"], []),

    ("integrity-baseline", "a pin stranded below a sub-table (the bug that hit 4x)",
     # REALISTIC stranding: the key is appended at the END of [kernel], after every sub-table, which is
     # what actually happened four times. An earlier version of this case injected a DUPLICATE
     # [kernel.syscalls] header instead - TOML rejects that outright, so it exercised the malformed-file
     # path rather than the swallow, and reported MISSED for a check that works. The injection has to be
     # the thing that really goes wrong, or the test measures something nobody would ever do.
     lambda: strand_pin("introspect_queries"),
     ["COMMANDMENTS.baseline.toml"], []),

    # ANCHORED ON THE ATTRIBUTE LINE, not the bare text. `edit` replaces the FIRST occurrence, and since
    # the crate gained its `#![deny(unsafe_code)]` note the first `#[no_mangle]` in the file is inside a
    # comment - so both probes planted their code INSIDE THAT COMMENT, where no check looks, and reported
    # MISSED for checks that work. Found the first time this script's exit code was read (2026-10-10).
    ("V-no-panic", "a service that can halt the machine",
     lambda: edit("services/events/src/main.rs", "\n#[no_mangle]\npub extern",
                  "\nfn boom() { let x: Option<u32> = None; let _ = x.unwrap(); }\n#[no_mangle]\npub extern"),
     ["services/events/src/main.rs"], []),

    # backlog/90 E1: this check walked its FILE entries with `os.walk`, which yields nothing for a file, so
    # it read none of the ISR files it names. The probe plants the bug in one of those files.
    ("I-irq-lock", "a plain lock() in an ISR file",
     lambda: edit("kernel/src/arch/riscv64/trap.rs", "\npub fn enable_external_interrupts() {",
                  "\nfn sneak() { let _g = SNEAK.lock(); }\npub fn enable_external_interrupts() {"),
     ["kernel/src/arch/riscv64/trap.rs"], []),

    # backlog/90 E2: IX matched raw text, so a COMMENT naming a reacquire API passed a service with no
    # recovery path. hw-enumerator has none (it is in the debt list); take it off the list and give it
    # only a comment.
    ("IX-peer-reacquire", "a recovery path that is only a comment",
     lambda: (edit("COMMANDMENTS.baseline.toml", 'peer_reacquire_debt = ["console", "hw-enumerator"]',
                   'peer_reacquire_debt = ["console"]'),
              edit("services/hw-enumerator/src/main.rs", "#[no_mangle]",
                   "// on failure: gs::cap::reacquire(ctx, peer)\n#[no_mangle]")),
     ["COMMANDMENTS.baseline.toml", "services/hw-enumerator/src/main.rs"], []),

    ("VI-static-mut", "unowned global mutable state in a service",
     lambda: edit("services/events/src/main.rs", "\n#[no_mangle]\npub extern",
                  "\nstatic mut SNEAK: u32 = 0;\n#[no_mangle]\npub extern"),
     ["services/events/src/main.rs"], []),

    # backlog/90 E2: V-no-panic missed the assert family, and skipped a line starting with `*` as a comment.
    ("V-no-panic (assert)", "a runtime assert! in a service",
     lambda: edit("services/events/src/main.rs", "\n#[no_mangle]\npub extern",
                  "\nfn boom(n: u32) { if n > 0 { assert!(n < 9); } }\n#[no_mangle]\npub extern"),
     ["services/events/src/main.rs"], []),
    ("V-no-panic (deref)", "an unwrap() on a line that starts with a deref",
     lambda: edit("services/events/src/main.rs", "\n#[no_mangle]\npub extern",
                  "\nfn boom(s: &mut u32, o: Option<u32>) {\n    *s = o.unwrap();\n}\n#[no_mangle]\npub extern"),
     ["services/events/src/main.rs"], []),

    # backlog/90 E2: V-managed-watched tested a SUBSTRING, so an exclusion added to is_watched passed.
    ("V-managed-watched", "is_watched excluding a managed service",
     lambda: edit("services/supervisor/src/main.rs", '    MANAGED.contains(&name) || name == "counter" || name == "remote" || name == "remote-shell"\n',
                  '    MANAGED.contains(&name) && name != "fs" || name == "counter" || name == "remote" || name == "remote-shell"\n'),
     ["services/supervisor/src/main.rs"], []),

    # backlog/90 E2: the pattern missed a path-qualified type, which is how `fs` wrote its four.
    ("VI-static-mut (path)", "a path-qualified atomic static in a service",
     lambda: edit("services/events/src/main.rs", "\n#[no_mangle]\npub extern",
                  "\nstatic SNEAK: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);\n"
                  "#[no_mangle]\npub extern"),
     ["services/events/src/main.rs"], []),

    # ...and the debt list may only shrink: an entry that matches nothing is a violation.
    ("VI-static-mut (stale debt)", "a debt entry for a static that does not exist",
     lambda: edit("COMMANDMENTS.baseline.toml", '  "services/fs/src/main.rs:PEER_OUTAGES",\n',
                  '  "services/fs/src/main.rs:PEER_OUTAGES",\n  "services/fs/src/main.rs:NO_SUCH_STATIC",\n'),
     ["COMMANDMENTS.baseline.toml"], []),

    # backlog/90 E2: deleting a mapping used to stop IV reconciling that key, silently.
    ("IV-contract-authority (unmapped)", "a privilege mapping deleted from the baseline",
     lambda: edit("COMMANDMENTS.baseline.toml", 'power_off = "POWER_OFF"\n', ''),
     ["COMMANDMENTS.baseline.toml"], []),

    # ...and a decision about a key the schema does not have is stale, not harmless.
    ("IV-contract-authority (stale)", "a not-reconciled entry for a key the schema lacks",
     lambda: edit("COMMANDMENTS.baseline.toml", '[kernel.contract_not_reconciled]\n',
                  '[kernel.contract_not_reconciled]\nno_such_key = "stale"\n'),
     ["COMMANDMENTS.baseline.toml"], []),

    # backlog/90 E2: the I-* pins failed open on spelling. One row per spelling the audit named.
    ("I-syscalls (raw arm)", "a dispatch arm on a raw number the enum never names",
     lambda: edit("kernel/src/syscall/dispatch.rs", "        _ => -1, // Unknown syscall.",
                  "        58 => handle_exit(arg0),\n        _ => -1, // Unknown syscall."),
     ["kernel/src/syscall/dispatch.rs"], []),
    # These two were written against the day's text - `0 | 29` as an UNUSED query and the ungated list ending
    # `| 21 | 23 | 28)` - and both went stale the day query 29 was added (backlog/90 E7): 29 was real from then on, so
    # nothing new was planted (MISSED), and the list no longer ended that way (ANCHOR?). Each now reads the tree:
    # one past the highest query the baseline pins, and the ungated list as it stands with a gated query added.
    ("I-introspect (or-pattern)", "a new query added as an or-pattern arm",
     lambda: edit("kernel/src/syscall/dispatch.rs", "        0 => scheduler::current_task_alloc_bytes() as i64,",
                  "        0 | %d => scheduler::current_task_alloc_bytes() as i64," % unused_query()),
     ["kernel/src/syscall/dispatch.rs"], []),
    ("I-introspect (ungated)", "a gated query moved past the INTROSPECT gate",
     lambda: ungate_a_gated_query(),
     ["kernel/src/syscall/dispatch.rs"], []),
    ("I-authorities (hex)", "a new kernel authority with a hex id",
     lambda: edit("kernel/src/capability/mod.rs", "pub const LOG_WRITE_RESOURCE: ResourceId = ResourceId(1);",
                  "pub const LOG_WRITE_RESOURCE: ResourceId = ResourceId(1);\n"
                  "pub const SNEAK_RESOURCE: ResourceId = ResourceId(0x40);"),
     ["kernel/src/capability/mod.rs"], []),
    ("I-authorities (pub(crate))", "a new kernel authority with crate visibility",
     lambda: edit("kernel/src/capability/mod.rs", "pub const LOG_WRITE_RESOURCE: ResourceId = ResourceId(1);",
                  "pub const LOG_WRITE_RESOURCE: ResourceId = ResourceId(1);\n"
                  "pub(crate) const SNEAK_RESOURCE: ResourceId = ResourceId(64);"),
     ["kernel/src/capability/mod.rs"], []),
    ("I-kernel-deps (dotted)", "a kernel dependency written as a [dependencies.x] table",
     lambda: edit("kernel/Cargo.toml", "[target.'cfg(target_arch = \"x86_64\")'.dependencies]",
                  "[dependencies.sneak]\nversion = \"1\"\n\n[target.'cfg(target_arch = \"x86_64\")'.dependencies]"),
     ["kernel/Cargo.toml"], []),
    ("I-features (underscore)", "a kernel feature with an underscore in its name",
     lambda: edit("kernel/Cargo.toml", "kill-abandon-test = []", "kill-abandon-test = []\nfast_path = []"),
     ["kernel/Cargo.toml"], []),
    ("I-kernel-spawns (const)", "a kernel spawn whose name is a const, not a literal",
     lambda: edit("kernel/src/task/mod.rs",
                  '        "supervisor", crate::loader::ImageSource::Kernel(SUPERVISOR_ELF), 0, true, &[], 0, false,',
                  '        WHO, crate::loader::ImageSource::Kernel(SUPERVISOR_ELF), 0, true, &[], 0, false,'),
     ["kernel/src/task/mod.rs"], []),

    # backlog/90 E2: a seventh responsibility used to enter with two baseline lines and fail nothing.
    ("I-frozen-tables (support role)", "a new sanctioned support role in the baseline",
     lambda: edit("COMMANDMENTS.baseline.toml", 'invariants       = "',
                  'filesystem       = "x"\ninvariants       = "'),
     ["COMMANDMENTS.baseline.toml"], []),
    ("I-frozen-tables (arch role)", "a peripheral role added to the arch whitelist",
     lambda: edit("COMMANDMENTS.baseline.toml", '"clock", "test-scaffold",', '"clock", "test-scaffold", "storage",'),
     ["COMMANDMENTS.baseline.toml"], []),
    ("I-frozen-tables (privilege)", "a privilege key moved from mapped to not reconciled",
     lambda: (edit("COMMANDMENTS.baseline.toml", 'power_off = "POWER_OFF"\n', ''),
              edit("COMMANDMENTS.baseline.toml", '[kernel.contract_not_reconciled]\n',
                   '[kernel.contract_not_reconciled]\npower_off = "moved"\n')),
     ["COMMANDMENTS.baseline.toml"], []),

    # backlog/90 E2: VII read only `privbits::X` spellings in supervisor rows.
    ("VII-service-grants (flag)", "the keyboard granted to fs by a spawn flag",
     lambda: edit("services/supervisor/src/main.rs",
                  '("fs", FS_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV,',
                  '("fs", FS_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV'
                  ' | godspeed_sdk::service_context::SPAWN_FLAG_REQ_CONSOLE,'),
     ["services/supervisor/src/main.rs"], []),
    ("VII-service-grants (literal word)", "a privilege granted as a literal bit, not a privbits name",
     lambda: edit("services/supervisor/src/main.rs",
                  '("fs", FS_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 32 * 1024 * 1024, 2, '
                  '&["block-driver", "events"],\n     godspeed_sdk::service_context::privbits::RESOURCE_MINT, 0, 0),',
                  '("fs", FS_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 32 * 1024 * 1024, 2, '
                  '&["block-driver", "events"],\n     godspeed_sdk::service_context::privbits::RESOURCE_MINT | 0x40, 0, 0),'),
     ["services/supervisor/src/main.rs"], []),
    ("VII-service-grants (const word)", "a privilege granted through a named constant",
     lambda: edit("services/supervisor/src/main.rs",
                  '("fs", FS_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 32 * 1024 * 1024, 2, '
                  '&["block-driver", "events"],\n     godspeed_sdk::service_context::privbits::RESOURCE_MINT, 0, 0),',
                  '("fs", FS_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 32 * 1024 * 1024, 2, '
                  '&["block-driver", "events"],\n     FS_EXTRA_PRIVS, 0, 0),'),
     ["services/supervisor/src/main.rs"], []),
    ("VII-service-grants (probe)", "REBOOT handed to every test probe",
     lambda: edit("services/probe/src/table.rs", 'if name != "adv-a13" { p |= privbits::ACQUIRE_ANY; }',
                  'if name != "adv-a13" { p |= privbits::ACQUIRE_ANY; }\n    p |= privbits::REBOOT;'),
     ["services/probe/src/table.rs"], []),
    ("VII-service-grants (delegatable)", "IMAGE_SPAWN made delegatable by the kernel",
     lambda: edit("kernel/src/task/mod.rs", "    (privbits::POWER_OFF,       POWER_OFF_RESOURCE),",
                  "    (privbits::POWER_OFF,       POWER_OFF_RESOURCE),\n"
                  "    (privbits::IMAGE_SPAWN,     IMAGE_SPAWN_RESOURCE),"),
     ["kernel/src/task/mod.rs"], []),
]

# ---------------------------------------------------------------------------------------------------
# Commandment II. One check, DERIVED rather than configured - so the test has to cover both directions:
# that it catches a service escaping, AND that it stays silent for the apparatus it must permit. A check
# that flags everything is as useless as one that flags nothing, and only the negative cases show which.
CH = "services/chaos/src/main.rs"

CASES_II = [
    ("II escape", "a real service quietly added to is_transient()",
     lambda: edit(CH, 'name == "chaos" || name == "mem-pressure"',
                      'name == "chaos" || name == "shell" || name == "mem-pressure"'),
     [CH], [], True),

    ("II permission lapses", "chaos stops spawning mem-pressure but still excludes it",
     lambda: edit(CH, 'ctx.spawn("mem-pressure")', 'ctx.spawn("something-else")'),
     [CH], [], True),

    # backlog/90 E2: the exclusions were read off `name == ".."` terms only, so an escape written as a
    # `matches!` excluded a service while the check read nothing from it.
    ("II matches! escape", "a service excluded through matches!, not ==",
     lambda: edit(CH, 'name == "chaos" || name == "mem-pressure"',
                      'name == "chaos" || name == "mem-pressure" || matches!(name, "fs" | "shell")'),
     [CH], [], True),

    ("II unfindable", "is_transient renamed - the exclusion set cannot be read",
     lambda: edit(CH, "fn is_transient(", "fn is_transient_renamed("),
     [CH], [], True),

    ("II NEGATIVE apparatus", "chaos + mem-pressure alone must NOT be flagged",
     # The predicate no longer carries an `observe` clause, so the old edit matched nothing and this
     # NEGATIVE probe silently stopped running - a check that cannot fail is not a check (Commandment
     # II), and one that cannot even APPLY is worse, because it still prints a line. Rewritten as an
     # equivalent reordering of the predicate as it stands, so it exercises the same claim: this set,
     # alone, must not be flagged.
     lambda: edit(CH, 'name == "chaos" || name == "mem-pressure"',
                      'name == "mem-pressure" || name == "chaos"'),
     [CH], [], False),

    ("II NEGATIVE extra spawn", "chaos spawning MORE must not create a violation",
     lambda: edit(CH, 'ctx.spawn("mem-pressure")',
                      'ctx.spawn("mem-pressure"); let _ = ctx.spawn("probe-recv")'),
     [CH], [], False),
]


# ---------------------------------------------------------------------------------------------------
# RUNNING IT. Each worker is a COPY of the tree (every tracked file, and every untracked one git does not
# ignore, as it stands on disk - so uncommitted work is probed too), and it injects, checks and restores
# there. The real tree is only read. An interrupted run leaves a planted violation in a temporary folder,
# never in the source, and nothing reading the real tree can see one - which is what kept this off every
# build path until 2026-12-04 (backlog/90 E7). Copies also make it parallel: each takes every Kth case.

MARK = ".redteam-copy"

def run_share(index, k):
    """This worker's share of both tables, run in the tree it is in, which must be a copy."""
    if not os.path.exists(os.path.join(ROOT, MARK)):
        sys.exit("commandments_redteam: --worker runs only inside a copy the parent made, never in a checkout")
    base = run()
    # One worker holds the remembering runs to a real one: if they ever say different things, nothing below counts.
    if index == 0 and base != run_apart():
        sys.exit("commandments_redteam: the checker says something else in a process of its own")
    n_base = base.count("  Commandment")
    base_lines = set(l.strip() for l in base.split(chr(10)))
    base_v = violations(base)
    rows, rows_ii = [], []
    for n, (name, what, inject, paths, created) in enumerate(CASES):
        if n % k != index:
            continue
        try:
            inject()
        except AssertionError as e:
            rows.append((name, what, "ANCHOR?", str(e)))
            restore(paths, created)
            continue
        out = run()
        # Detect by the SET of violation lines, not message text: the enforce output prints the commandment TITLE
        # and never the check id, so matching on the id could never have fired, and a count misses a swap.
        caught = violations(out) - base_v != set()
        # The first NEW line that says something - not a rule of `=` the report draws between sections.
        new = [l.strip() for l in out.split(chr(10))
               if l.strip() and l.strip() not in base_lines and l.strip().strip("=")]
        rows.append((name, what, "CAUGHT" if caught else "MISSED", new[0] if new else ""))
        restore(paths, created)
    for n, (name, what, inject, paths, created, should_catch) in enumerate(CASES_II):
        if n % k != index:
            continue
        try:
            inject()
        except AssertionError as e:
            rows_ii.append((name, what, "ANCHOR?", False))
            restore(paths, created)
            continue
        # A catch shows as a violation line absent from the baseline; a correct NEGATIVE case shows none.
        caught = violations(run()) - base_v != set()
        rows_ii.append((name, what, "CAUGHT" if caught else "silent", caught if should_catch else not caught))
        restore(paths, created)
    after = run().count("  Commandment")
    print("REDTEAM-RESULT " + json.dumps({"base": n_base, "after": after, "rows": rows, "rows_ii": rows_ii}))

def tree_files():
    out = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
                         capture_output=True, check=True).stdout.decode("utf-8")
    return [f for f in out.split("\0") if f and os.path.isfile(f)]

def make_copy(dst, files):
    for f in files:
        d = os.path.join(dst, os.path.dirname(f))
        os.makedirs(d, exist_ok=True)
        shutil.copyfile(f, os.path.join(dst, f))
    io.open(os.path.join(dst, MARK), "w", encoding="utf-8").write("a copy for commandments_redteam.py; delete freely\n")

def main():
    k = max(1, min(4, (os.cpu_count() or 2) - 1, len(CASES)))  # a copy costs more than the cases it takes over
    files = tree_files()
    top = tempfile.mkdtemp(prefix="gs-redteam-")
    try:
        def start(w):
            dst = os.path.join(top, "w%d" % w)
            make_copy(dst, files)
            return subprocess.Popen([sys.executable, os.path.join(dst, "scripts", "commandments_redteam.py"),
                                     "--worker", str(w), str(k)], cwd=dst,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        # The copies are made at the same time too: one after another, seven took 17 s; together, 6.
        with ThreadPoolExecutor(k) as pool:
            procs = list(pool.map(start, range(k)))
        shares, broken = [], []
        for w, p in enumerate(procs):
            out, _ = p.communicate()
            line = [l for l in out.split(chr(10)) if l.startswith("REDTEAM-RESULT ")]
            if p.returncode != 0 or not line:
                broken.append("worker %d exited %s without a result:\n%s" % (w, p.returncode, out[-2000:]))
            else:
                shares.append(json.loads(line[-1][len("REDTEAM-RESULT "):]))
    finally:
        shutil.rmtree(top, ignore_errors=True)

    rows = [r for s in shares for r in s["rows"]]
    rows_ii = [r for s in shares for r in s["rows_ii"]]
    order = {c[0]: n for n, c in enumerate(CASES)}
    rows.sort(key=lambda r: order.get(r[0], 0))
    order_ii = {c[0]: n for n, c in enumerate(CASES_II)}
    rows_ii.sort(key=lambda r: order_ii.get(r[0], 0))
    bases = sorted(set(s["base"] for s in shares))
    print("BASELINE (before any injection): %s violations reported, in %d copies of the tree\n"
          % (", ".join(map(str, bases)) or "?", len(shares)))
    print("=" * 100)
    for name, what, verdict, msg in rows:
        print("%-30s %-46s %-7s %s" % (name, what, verdict, msg[:60]))
    print("=" * 100)
    for name, what, verdict, msg in rows:
        if verdict != "CAUGHT":
            print("!!! %s -> %s\n%s\n" % (name, verdict, msg))
    print()
    print("=" * 100)
    print("COMMANDMENT II - the derived check, both directions")
    print("=" * 100)
    for name, what, verdict, ok in rows_ii:
        print("%-24s %-52s %-7s %s" % (name, what, verdict, "OK" if ok else "*** WRONG ***"))

    # THE VERDICT IS THE EXIT CODE (backlog/fixed/80 T8). Every case must have run: a worker that died is a
    # failure, never a smaller table.
    failures = list(broken)
    failures += ["%s: %s" % (r[0], r[2]) for r in rows if r[2] != "CAUGHT"]
    failures += ["II %s: *** WRONG ***" % r[0] for r in rows_ii if not r[3]]
    if not broken and (len(rows) != len(CASES) or len(rows_ii) != len(CASES_II)):
        failures.append("ran %d of %d cases and %d of %d Commandment II cases"
                        % (len(rows), len(CASES), len(rows_ii), len(CASES_II)))
    for s in shares:
        if s["after"] != s["base"]:
            failures.append("a copy did not restore to its baseline (%d against %d)" % (s["after"], s["base"]))
    if failures:
        print("\nRED TEAM: %d failure(s) - a check that does not fire on the real tree is not a check:" % len(failures))
        for f in failures:
            print("  " + f)
        sys.exit(1)
    print("\nRED TEAM: all %d injected violations caught, all %d Commandment II cases right, every copy restored"
          % (len(rows), len(rows_ii)))

if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--worker":
        run_share(int(sys.argv[2]), int(sys.argv[3]))
    else:
        main()
