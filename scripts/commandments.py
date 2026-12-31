#!/usr/bin/env python3
"""Enforce the Ten Commandments of Godspeed mechanically, and say plainly what it cannot enforce.

`COMMANDMENTS.md` is the law. This is the part of the law a machine can check, and it fails the build
when that part is broken.

    python scripts/commandments.py              enforce (exit 1 on any violation)
    python scripts/commandments.py --report     the scoreboard for all ten, including what is NOT checked
    python scripts/commandments.py --selftest   prove every check still fires

THE HONESTY RULE
----------------
A check that can be satisfied without the property being true is WORSE than no check, because it turns
a live obligation into a green tick. Banning `unwrap` does not stop a service hanging. So:

  1. Every check declares what it PROVES and what it explicitly DOES NOT. Both are printed.
  2. Commandments with no mechanical check are listed as UNMECHANISED on every report. Ten green ticks
     covering three commandments is a lie; three green and seven "human review" is the truth.
  3. Every check states the SCOPE it scanned and everything it EXCLUDED, next to its result. A pass
     that does not say what it looked at is the most convincing kind of lie.

CONSTITUTIONAL INTEGRITY - why this file is built the way it is
---------------------------------------------------------------
The dangerous failure is not "someone violated a Commandment". It is "someone violated a Commandment
and edited the interpretation layer until the violation became acceptable". That happened during this
file's own construction: the first version flagged `build.rs`, and the author (me) responded by editing
the scanner to skip those files - a red check made green by changing what red means. The exclusion was
correct on its merits. The method was exactly the drift this tool exists to catch.

No checker can prevent that, because anything writable is rewritable. So the goal is not prevention, it
is UNMISSABILITY. Three structural defences:

  * SCOPE IS DATA, NOT CODE. What each check scans, and every exclusion with its reason, lives in the
    check definition and is PRINTED with the result. Narrowing a scan is a visible diff and a visible
    line of output, never a quiet `if name != ...` buried in a helper.

  * A SELF-TEST CORPUS WITH TEETH. Each check carries known-bad snippets it MUST flag, and known-good
    ones it must NOT. Weaken a pattern, narrow a scan, or delete a check, and `--selftest` goes red.
    This is the only defence that fights back from inside the system, so it runs in CI beside the
    checks themselves. The corpus is INLINE rather than a directory of .rs files, deliberately: real
    files full of deliberate violations would be scanned by the real checks, and the only ways out of
    that are excluding them (shrinking scope, the very thing being guarded) or living with false
    failures.

  * THE BASELINE ONLY SHRINKS, and an exemption must cite a CLAUDE.md amendment that already accepts
    the violation. If nothing in the constitution accepts it, there is no exemption to write: fix it,
    or amend the constitution deliberately. `COMMANDMENTS.baseline.toml` has the full rules.
"""

import json
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = os.path.join(ROOT, "COMMANDMENTS.baseline.toml")

RED, GREEN, YELLOW, BOLD, DIM, OFF = (
    "\033[31m", "\033[32m", "\033[33m", "\033[1m", "\033[2m", "\033[0m")


class Violation:
    def __init__(self, path, line, detail):
        self.path = path.replace("\\", "/")
        self.line = line
        self.detail = detail


def read(p):
    with open(p, encoding="utf-8", errors="replace") as f:
        return f.read()


def files_in_scope(check):
    """Every file a source check covers, plus the ones its declared exclusions removed.

    Returns (included, excluded_count). Both are reported, because a check that quietly stops looking
    at things is indistinguishable from a check that passes.
    """
    inc, exc = [], 0
    excludes = [e["glob"] for e in check.get("exclude", [])]
    for d in check["dirs"]:
        path = os.path.join(ROOT, d)
        # A scope entry may name ONE FILE. `os.walk` on a file path yields nothing at all, so a check
        # declared over `arch/arm/irq.rs` scanned no file and passed: `I-irq-lock` read none of the three
        # ISR files it names (backlog/90 E1). `scope_entries_empty` below fails an entry that contributes
        # nothing, so a renamed or deleted file cannot shrink a check to nothing again.
        if os.path.isfile(path):
            if os.path.basename(path) in excludes:
                exc += 1
            elif path.endswith(".rs"):
                inc.append(path)
            continue
        for base, _, names in os.walk(path):
            for n in sorted(names):
                if not n.endswith(".rs"):
                    continue
                if n in excludes:
                    exc += 1
                    continue
                inc.append(os.path.join(base, n))
    return sorted(inc), exc


def compile_time_and_test_lines(text):
    """The 1-based line numbers of code that never runs on GodspeedOS: a `const _: () = ...;` item (a
    compile-time assertion; an `assert!` there fails the BUILD, never a running service) and a
    `#[cfg(test)]` module (host tests). Found by brace matching from the item's first line, with string
    and character literals and comments skipped so a brace inside one is not counted."""
    lines = text.split("\n")
    skip = set()
    i = 0
    while i < len(lines):
        s = lines[i].strip()
        opener = re.match(r"(pub(\([a-z]+\))?\s+)?const\s+_\s*:\s*\(\)\s*=", s) or (
            s.startswith("#[cfg(test)]") and i + 1 < len(lines)
            and re.match(r"\s*(pub\s+)?mod\s+\w+\s*\{", lines[i + 1]))
        if not opener:
            i += 1
            continue
        depth, seen_open, j = 0, False, i
        while j < len(lines):
            code = re.sub(r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])\'|//.*', "", lines[j])
            depth += code.count("{") + code.count("(") - code.count("}") - code.count(")")
            seen_open = seen_open or "{" in code or "(" in code
            skip.add(j + 1)
            if seen_open and depth <= 0 and (code.rstrip().endswith(";") or code.rstrip().endswith("}")):
                break
            j += 1
        i = j + 1
    return skip


def scope_entries_empty(check):
    """The scope entries of a source check that contribute no file: a path that does not exist, or one
    that names nothing a check reads. Each is a hole in what the check claims to cover."""
    empty = []
    for d in check["dirs"]:
        path = os.path.join(ROOT, d)
        if os.path.isfile(path):
            if not path.endswith(".rs"):
                empty.append(d)
            continue
        if not any(n.endswith(".rs") for _, _, names in os.walk(path) for n in names):
            empty.append(d)
    return empty


def matching_lines(text, pattern, skip):
    """The 1-based (number, line) of each line the pattern matches. It depends on its arguments alone, so
    `commandments_redteam.py` can keep the answer for a file no case has touched."""
    rx, sk = re.compile(pattern), re.compile(skip) if skip else None
    return [(i, ln) for i, ln in enumerate(text.split("\n"), 1) if matches_line(ln, rx, sk)]


def scan_source(check, pins):
    """Report each line matching the check's pattern, ignoring comments.

    Comment-skipping is deliberate: these Commandments govern what the code DOES. A doc comment
    explaining why `unwrap` is forbidden must not itself be a violation, or the checker punishes the
    documentation that makes it understandable.
    """
    out = []
    for d in scope_entries_empty(check):
        out.append(Violation(d, 0, "this scope entry contributes no file to the check - the path is missing, "
                             "or names nothing it reads. Fix the path, or remove the entry and say why."))
    # Named DEBT, for a check that has some (`debt_pin`): a match whose `relpath:KEY` is listed in that pin
    # is recorded rather than reported, KEY being what `debt_key` captures from the line. SHRINK ONLY: an
    # entry that matches nothing any more is itself a violation, as `peer_reacquire_debt` has always been.
    debt = set((pins or {}).get(check["debt_pin"], []) or []) if check.get("debt_pin") else set()
    dk = re.compile(check["debt_key"]) if check.get("debt_key") else None
    seen = set()
    inc, _ = files_in_scope(check)
    for f in inc:
        rel = os.path.relpath(f, ROOT).replace(os.sep, "/")
        body = read(f)
        found = matching_lines(body, check["pattern"], check.get("skip"))
        not_run = compile_time_and_test_lines(body) if found and check.get("runtime_only") else set()
        for i, ln in found:
            if i in not_run:
                continue
            m = dk.search(ln) if dk else None
            key = f"{rel}:{m.group(1)}" if m else None
            if key and key in debt:
                seen.add(key)
                continue
            out.append(Violation(os.path.relpath(f, ROOT), i, check["fix"]))
    for stale in sorted(debt - seen):
        out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                             f"{check['debt_pin']} lists '{stale}', which matches nothing now. Delete the entry - "
                             f"a debt list not tightened when the debt is paid rots into a permanent exemption."))
    return out


def matches_line(ln, rx, sk):
    s = ln.strip()
    # A block comment's continuation line is `*` alone, `* text` or `*/`. This read ANY line starting with
    # `*` as a comment, so a deref assignment - `*slot = x.unwrap();` - was skipped (backlog/90 E2).
    if s.startswith("//") or s == "*" or s.startswith("* ") or s.startswith("*/") or s.startswith("#["):
        return False
    # The pattern before the exception to it: nearly every line fails the pattern, and then nothing else has to be asked.
    return bool(rx.search(ln)) and not (sk and sk.search(ln))


# --------------------------------------------------------------------------------------------------
# Commandment I - thou shalt not expand the responsibilities of the kernel
# --------------------------------------------------------------------------------------------------

def check_managed_watched(check, pins):
    """Every service the supervisor MANAGES must be watched for death AND counted when it restarts.

    The fact once lived in THREE lists - the supervisor's MANAGED roster, the kernel's death-notification
    set, the kernel's restart-counter set - and this check compared them, because they drifted: a
    100-round storm killed `time` 41 times and `control` 47, emitted not one "died, restarting", and
    `observe` showed ZERO restarts for both.

    Since 2026-10-03 the fact lives in ONE list. The supervisor says, in each spawn request, which tasks
    it manages (`SPAWN_FLAG_WATCHED`, from MANAGED), and the kernel reports and counts the deaths of
    exactly the tasks it was asked to - it holds no roster of service names (`docs/audio.md`, "No service
    names in the kernel"). So the property is now a CHAIN, and this checks every link:

      1. MANAGED parses, and is not empty.
      2. The supervisor's `is_watched` answers from MANAGED.
      3. Its spawn request sets `SPAWN_FLAG_WATCHED` from `is_watched(name)`.
      4. The kernel's syscall carries the flag into the spawn, and the spawn records it before commit.
      5. The kernel's death path guards BOTH the notification and the restart count on that record -
         and no list of service names guards either. A name list coming back is the regression.
      6. The supervisor ACTS on every notification it is sent: its death handler answers from
         `is_watched`, not from per-name arms. Fourteen identical arms were a third copy of the roster,
         and four services had none - their deaths arrived, matched nothing, and were respawned by the
         reconcile sweep under a false "missed death notification".
    """
    import re
    sup = pins.get("_managed_src")
    if sup is None:
        sup = read(os.path.join(ROOT, "services/supervisor/src/main.rs"))
    ker = pins.get("_notify_src")
    if ker is None:
        ker = read(os.path.join(ROOT, "kernel/src/task/scheduler.rs"))
    flag = pins.get("_flag_src")
    if flag is None:
        flag = (read(os.path.join(ROOT, "kernel/src/syscall/dispatch.rs"))
                + read(os.path.join(ROOT, "kernel/src/task/mod.rs")))

    # Strip line comments FIRST. A prose semicolon inside the MANAGED array once truncated this parse and
    # returned a plausible short list rather than failing - the exact shape this check exists to catch.
    decomment = lambda t: re.sub(r"//[^\n]*", "", t)
    sup_code, ker_code, flag_code = decomment(sup), decomment(ker), decomment(flag)

    m = re.search(r"const MANAGED:\s*\[&str;[^\]]*\]\s*=\s*\[(.*?)\]\s*;", sup_code, re.S)
    if not m:
        return [Violation("services/supervisor/src/main.rs", 0,
                          "cannot find `const MANAGED`: the managed set cannot be derived, and a "
                          "derivation that cannot be performed is a FAILURE, never a pass")]
    if not re.findall(r'"([a-z0-9-]+)"', m.group(1)):
        return [Violation("services/supervisor/src/main.rs", 0,
                          "`const MANAGED` parsed EMPTY - an empty managed set would permit every "
                          "service to go unwatched, so it fails rather than passing vacuously")]

    out = []
    w = re.search(r"fn is_watched\(name:\s*&str\)\s*->\s*bool\s*\{(.*?)\n\}", sup_code, re.S)
    # THE EXACT SHAPE, not a substring (backlog/90 E2). Mentioning `MANAGED.contains(` passed
    # `MANAGED.contains(&name) && name != "fs"`, which unwatches `fs`. The body must be the call, optionally
    # OR-ed with names to ADD - `|| name == "counter"` widens the set and can never remove a managed service.
    shape = r'MANAGED\.contains\(&name\)(?:\|\|name=="[a-z0-9-]+")*'
    if not w or not re.fullmatch(shape, re.sub(r"\s+", "", w.group(1))):
        out.append(Violation("services/supervisor/src/main.rs", 0,
                             "`is_watched` is missing or does not answer from MANAGED: a managed service "
                             "would be spawned unwatched, so its death would never reach the supervisor "
                             "and its restarts would never be counted"))
    if not re.search(r"if is_watched\(name\)\s*\{\s*[\w:]*SPAWN_FLAG_WATCHED", sup_code):
        out.append(Violation("services/supervisor/src/main.rs", 0,
                             "the spawn request does not set `SPAWN_FLAG_WATCHED` from `is_watched(name)`: "
                             "the kernel watches only what it is asked to, so nothing would be watched"))
    if not re.search(r"if !name\.is_empty\(\)\s*&&\s*is_watched\(name\)\s*\{.{0,160}?died, restarting", sup_code, re.S):
        out.append(Violation("services/supervisor/src/main.rs", 0,
                             "the death handler does not restart every watched service through "
                             "`is_watched(name)`: a watched service with no arm is notified, ignored, and "
                             "left to the reconcile sweep, which then logs a notification it says was missed"))
    arms = [n for n in re.findall(r'^\s*"([a-z0-9-]+)"\s*=>\s*\{\s*ctx\.log\("supervisor: [a-z0-9-]+ died, restarting', sup_code, re.M)]
    if arms:
        out.append(Violation("services/supervisor/src/main.rs", 0,
                             f"per-service death arms are back ({', '.join(arms[:4])}{', ...' if len(arms) > 4 else ''}): "
                             f"a list of names beside `MANAGED` is the copy that drifts"))
    if not re.search(r"req\.flags\s*&\s*SPAWN_FLAG_WATCHED\s*!=\s*0", flag_code):
        out.append(Violation("kernel/src/syscall/dispatch.rs", 0,
                             "the SpawnImage syscall does not carry `SPAWN_FLAG_WATCHED` into the spawn"))
    if "set_task_watched(task_slot, watched)" not in flag_code:
        out.append(Violation("kernel/src/task/mod.rs", 0,
                             "the spawn does not record the watched flag (`set_task_watched`) for the "
                             "task it creates"))

    # The death path: each of the two actions must be guarded by the RECORD, within a short window.
    def guarded(marker, human):
        for g in re.finditer(r"if task_watched\(slot\)", ker_code):
            if marker in ker_code[g.end():g.end() + 900]:
                return True
        out.append(Violation("kernel/src/task/scheduler.rs", 0,
                             f"the {human} is not guarded by `task_watched(slot)`: the kernel must "
                             f"{human.split()[0]} exactly the tasks the supervisor asked it to watch"))
        return False
    guarded("bump_name_restart", "restart count")
    guarded("ipc::names::lookup", "death notification")
    for mm in re.finditer(r"matches!\(task_name,([^)]*)\)", ker_code, re.S):
        names = re.findall(r'"([a-z0-9-]+)"', mm.group(1))
        if names:
            out.append(Violation("kernel/src/task/scheduler.rs", 0,
                                 f"a list of service names is back in the death path ({', '.join(names[:4])}"
                                 f"{', ...' if len(names) > 4 else ''}): the supervisor's roster is the one "
                                 f"list, carried in the spawn request; a second copy is how `time` and "
                                 f"`control` once went uncounted"))
    return out

def check_syscall_surface(check, pins):
    """The syscall table is the kernel's authority surface, so pin it by name AND number.

    Every expansion of what the kernel DOES for userspace arrives as a syscall. An unlisted entry is
    the earliest mechanical signal of scope creep - sharper than any line count, because it NAMES the
    new responsibility. Adding one becomes deliberate: change the code and the pin, and answer "why
    isn't this a service?" in between.
    """
    src = read(os.path.join(ROOT, "kernel/src/syscall/dispatch.rs"))
    body = re.search(r"pub enum SyscallNumber\s*\{(.*?)\n\}", src, re.S)
    if not body:
        return [Violation("kernel/src/syscall/dispatch.rs", 0,
                          "cannot find `enum SyscallNumber`: the pin cannot be verified, and an "
                          "unverifiable pin is a failure, never a pass")]
    found = dict(re.findall(r"^\s*([A-Za-z][A-Za-z0-9]*)\s*=\s*(\d+)", body.group(1), re.M))
    pinned = {k: str(v) for k, v in pins.get("syscalls", {}).items()}
    out = []
    for name, num in sorted(found.items(), key=lambda kv: int(kv[1])):
        if name not in pinned:
            out.append(Violation("kernel/src/syscall/dispatch.rs", 0,
                                 f"syscall {name} = {num} is NOT pinned. A new syscall is a new kernel "
                                 f"responsibility: ask 'why isn't this a service?'. If it must exist, "
                                 f"add it to [kernel.syscalls] deliberately."))
        elif pinned[name] != num:
            out.append(Violation("kernel/src/syscall/dispatch.rs", 0,
                                 f"syscall {name} moved {pinned[name]} -> {num}. These numbers are the "
                                 f"ABI every built service binary already depends on."))
    for name in sorted(set(pinned) - set(found)):
        out.append(Violation("kernel/src/syscall/dispatch.rs", 0,
                             f"pinned syscall {name} is gone. Removing a responsibility is welcome - "
                             f"update the pin so the recorded surface stays true."))
    # THE DISPATCH MATCH, not only the enum (backlog/90 E2). The enum is what the pin reads, but the
    # match is what the kernel RUNS: an arm on a raw number (`57 => ...`) adds a syscall the enum never
    # names, and the pin above stayed green over it. So every arm of `syscall_handler`'s match must be
    # `n if n == SyscallNumber::X as u64 =>` naming an enum entry, or the closing `_ =>`; anything else
    # is a spelling this check cannot read, and fails rather than passes.
    for v in _match_arm_heads(src, r"fn syscall_handler\(", "match number {"):
        if isinstance(v, Violation):
            out.append(v)
            continue
        head, line = v
        if head == "_":
            continue
        m = re.fullmatch(r"n if n == SyscallNumber::([A-Za-z][A-Za-z0-9]*)\s+as u64", head)
        if not m:
            out.append(Violation("kernel/src/syscall/dispatch.rs", line,
                                 f"dispatch arm `{head} =>` is not `n if n == SyscallNumber::X as u64`. An arm "
                                 f"the pin cannot read is a syscall it cannot see: name it in SyscallNumber."))
        elif m.group(1) not in found:
            out.append(Violation("kernel/src/syscall/dispatch.rs", line,
                                 f"dispatch arm names SyscallNumber::{m.group(1)}, which the enum lacks."))
    return out


def _match_arm_heads(src, fn_pattern, match_open):
    """The arm heads of the first `match_open` inside the function `fn_pattern` names, with line numbers.

    Arms are the lines at the first arm's indentation that contain `=>`; deeper lines (an arm's body, a
    nested match) are not heads. Comment lines are skipped. Yields `(head, line)`, or one Violation when
    the function or the match cannot be found - an unreadable surface fails, never passes.
    """
    fm = re.search(fn_pattern, src)
    if not fm:
        yield Violation("kernel/src/syscall/dispatch.rs", 0,
                        f"cannot find `{fn_pattern}`: its match arms cannot be read, which is a failure")
        return
    start = src.find(match_open, fm.end())
    if start < 0:
        yield Violation("kernel/src/syscall/dispatch.rs", 0,
                        f"cannot find `{match_open}` after `{fn_pattern}`: its arms cannot be read")
        return
    base_line = src.count("\n", 0, start) + 1
    lines = src[start:].split("\n")
    indent, depth = None, 0
    for i, ln in enumerate(lines[1:], 1):
        code = ln.split("//", 1)[0]
        stripped = code.strip()
        if indent is None and stripped:
            indent = len(ln) - len(ln.lstrip())
        if depth == 0 and stripped.startswith("}") and (len(ln) - len(ln.lstrip())) < (indent or 0):
            return
        if stripped and depth == 0 and (len(ln) - len(ln.lstrip())) == indent and "=>" in code:
            yield code.split("=>", 1)[0].strip(), base_line + i
        depth += code.count("{") - code.count("}")
        depth = max(depth, 0)


def check_arch_device_drivers(check, pins):
    """Commandment I, where it actually bites: a DEVICE driver in the kernel.

    "New hardware support, new CPU architectures, and bug fixes are welcome. New RESPONSIBILITIES are
    not." So `arch/` is legitimate - a kernel must bring up its own CPU, MMU, timer, interrupt
    controller and console. What is not legitimate is a driver for a PERIPHERAL: a USB host stack, a
    NIC, a disk. Those are services, and the Pi 4 port proved it by deleting 2742 lines of ring-0 xhci.

    Pinning module NAMES cannot see this, because a USB stack added under `arch/` hides behind a
    legitimate module. So every file under `arch/` declares its ROLE, and roles come from a fixed
    vocabulary of things a kernel is allowed to be. A new file must be classified before it builds, and
    classifying it honestly as a device driver fails - which is the point. The lie required to sneak one
    past is now explicit and in the diff, rather than a filename nobody re-reads.
    """
    roles = pins.get("arch_roles", {})
    permitted = set(pins.get("arch_permitted_roles", []))
    out = []
    for base, _, names in os.walk(os.path.join(ROOT, "kernel/src/arch")):
        for n in sorted(names):
            if not n.endswith(".rs"):
                continue
            f = os.path.relpath(os.path.join(base, n), os.path.join(ROOT, "kernel/src/arch"))
            f = f.replace("\\", "/")
            path = "kernel/src/arch/" + f
            role = roles.get(f)
            if role is None:
                out.append(Violation(path, 0,
                                     "this arch file has no declared role. Every file under arch/ must "
                                     "say what it IS, from the permitted vocabulary: "
                                     + ", ".join(sorted(permitted))))
            elif role not in permitted:
                out.append(Violation(path, 0,
                                     f"role '{role}' is a PERIPHERAL DEVICE DRIVER, which is a service, "
                                     f"not a kernel responsibility (Commandment I). Ask why it is not a "
                                     f"service; if the hardware genuinely cannot support one yet, that "
                                     f"needs a CLAUDE.md amendment and an exemption citing it."))
    # A role for a file that no longer exists is rot, and rot in the pin is the same failure as a
    # stale exemption: the record stops describing the system while still looking authoritative.
    # (Found by writing this check's own probe badly - the wrong test asserted nothing, and the
    # nothing it asserted turned out to be a real hole.)
    on_disk = {os.path.relpath(os.path.join(b, n), os.path.join(ROOT, "kernel/src/arch")).replace("\\", "/")
               for b, _, ns in os.walk(os.path.join(ROOT, "kernel/src/arch")) for n in ns
               if n.endswith(".rs")}
    for f in sorted(set(roles) - on_disk):
        out.append(Violation("kernel/src/arch/" + f, 0,
                             "a role is pinned for a file that no longer exists. Removing kernel code "
                             "is welcome - delete the entry so the record stays true."))
    return out



def check_kernel_authorities(check, pins):
    """Commandment I: a new KERNEL AUTHORITY is a new kernel responsibility.

    The syscall pin catches new kernel VERBS. This catches new kernel NOUNS: the well-known resources
    the kernel itself mints authority over (LOG_WRITE, SPAWN, REBOOT, GPIO_DEVICE ...). Adding one means
    the kernel has taken responsibility for something new, whether or not a syscall was added with it -
    and several of these exist precisely because a syscall alone could not express the authority.

    Same instrument as the syscall pin, and pinned by VALUE for the same reason: the numbers are
    baked into every service's capability table.
    """
    src = read(os.path.join(ROOT, "kernel/src/capability/mod.rs"))
    # Any visibility and a hex or underscored id (backlog/90 E2): `pub(crate) const` and `ResourceId(0x20)`
    # were both invisible to `pub const ... ResourceId(\d+)`. And a `_RESOURCE` const this cannot read
    # fails outright, so the next spelling nobody thought of is a failure rather than a pass.
    found, unread = {}, []
    for ln_no, ln in enumerate(src.split("\n"), 1):
        code = ln.split("//", 1)[0]
        if not re.search(r"\bconst\s+[A-Z_0-9]+_RESOURCE\b", code):
            continue
        m = re.match(r"\s*(?:pub(?:\([a-z]+\))?\s+)?const\s+([A-Z_0-9]+)_RESOURCE\s*:\s*ResourceId\s*=\s*"
                     r"ResourceId\(\s*(0[xX][0-9a-fA-F_]+|[0-9_]+)\s*\)\s*;", code)
        if m:
            found[m.group(1)] = str(int(m.group(2).replace("_", ""), 0))
        else:
            unread.append(ln_no)
    if unread:
        return [Violation("kernel/src/capability/mod.rs", n,
                          "a `_RESOURCE` const this check cannot read: write it as `pub const X_RESOURCE: "
                          "ResourceId = ResourceId(N);` so the authority pin can see it") for n in unread]
    if not found:
        return [Violation("kernel/src/capability/mod.rs", 0,
                          "cannot find any well-known ResourceId: the pin cannot be verified, and an "
                          "unverifiable pin is a failure, never a pass")]
    pinned = {k: str(v) for k, v in pins.get("authorities", {}).items()}
    out = []
    for name, num in sorted(found.items(), key=lambda kv: int(kv[1])):
        if name not in pinned:
            out.append(Violation("kernel/src/capability/mod.rs", 0,
                                 f"kernel authority {name} = {num} is NOT pinned. The kernel has taken "
                                 f"responsibility for something new: ask 'why isn't this a service?'. "
                                 f"If it must exist, add it to [kernel.authorities] deliberately."))
        elif pinned[name] != num:
            out.append(Violation("kernel/src/capability/mod.rs", 0,
                                 f"authority {name} moved {pinned[name]} -> {num}. These ids are baked "
                                 f"into every service's capability table."))
    for name in sorted(set(pinned) - set(found)):
        out.append(Violation("kernel/src/capability/mod.rs", 0,
                             f"pinned authority {name} is gone. Removing one is welcome - update the "
                             f"pin so the recorded surface stays true."))
    return out


def _cargo_tables(path):
    """`(parsed Cargo.toml, None)`, or `({}, Violation)` when it cannot be parsed - never a silent empty."""
    import toml_compat as tomllib  # tomllib on 3.11+, the subset parser below it (README: 3.8)
    rel = os.path.relpath(path, ROOT).replace("\\", "/")
    try:
        with open(path, "rb") as fh:
            return tomllib.load(fh), None
    except (OSError, tomllib.TOMLDecodeError) as e:
        return {}, Violation(rel, 0, f"cannot parse {rel} ({e}): what the kernel links and which features "
                                     f"it has cannot be verified, and that is a failure, never a pass")


def check_kernel_dependencies(check, pins):
    """Commandment I: a crate the kernel links is a responsibility it did not write and must trust.

    Every dependency is code running in ring 0 with the kernel's full authority, and it arrives without
    passing any of these checks. "Why isn't this a service?" applies to a crate exactly as it applies to
    a subsystem - more sharply, because a service could link it under isolation instead.
    """
    # PARSED, not matched (backlog/90 E2): a `[dependencies.foo]` table was invisible to the regex this
    # replaced. Every dependency table Cargo reads counts - [dependencies], [build-dependencies] and each
    # [target.*] one. [dev-dependencies] does not: it links into host tests only, never ring 0.
    found, err = _cargo_tables(os.path.join(ROOT, "kernel/Cargo.toml"))
    if err:
        return [err]
    deps = set(found.get("dependencies", {})) | set(found.get("build-dependencies", {}))
    for t in (found.get("target") or {}).values():
        if isinstance(t, dict):
            deps |= set(t.get("dependencies", {})) | set(t.get("build-dependencies", {}))
    found = deps
    pinned = set(pins.get("dependencies", []))
    out = [Violation("kernel/Cargo.toml", 0,
                     f"new kernel dependency '{d}': code that will run in ring 0 with the kernel's full "
                     f"authority, having passed none of these checks. Could a SERVICE link it instead? "
                     f"If the kernel genuinely needs it, add it to [kernel] dependencies deliberately.")
           for d in sorted(found - pinned)]
    out += [Violation("kernel/Cargo.toml", 0,
                      f"pinned dependency '{d}' is gone - update the pin so the record stays true.")
            for d in sorted(pinned - found)]
    return out



def check_kernel_spawns(check, pins):
    """Commandment I's ONE sanctioned exception, pinned so it stays one.

    The kernel restarts exactly one service - the supervisor - and it must, because of Commandment V:
    no service is special, so the supervisor has to be restartable too, and only the kernel is beneath
    it to do the restarting. CLAUDE.md 11.1 calls it "the kernel's ONE direct spawn", 6.2 makes the
    respawn unconditional and unbounded, and naming-design.md 3.7 records the trade openly: a sliver of
    26.10 (mechanism, not policy) exchanged for maximum fault tolerance.

    An exception that is not counted stops being an exception. This pins the set of service names the
    kernel spawns on its OWN initiative - not via the Spawn syscall, which is mechanism a service asked
    for - so a second one has to be argued for rather than merely added.
    """
    # THE SHAPE IS THE POLICY. This is a single string, deliberately not a list, because a list is an
    # invitation: it has room for a second entry and appending one looks like configuration rather than
    # a constitutional change. A scalar cannot be appended to. Adding a second kernel-spawned service
    # would mean changing the SCHEMA - visible, arguable, and impossible to do absent-mindedly.
    #
    # Both wrong shapes are refused rather than tolerated, or the affordance leaks straight back in.
    if "kernel_spawned_services" in pins:
        return [Violation("COMMANDMENTS.baseline.toml", 0,
                          "`kernel_spawned_services` is a LIST. It is deliberately singular - "
                          "`kernel_spawned_service = \"supervisor\"` - because the kernel spawns exactly "
                          "one service and a list has room for a second. Restore the scalar.")]
    one = pins.get("kernel_spawned_service")
    if one is not None and not isinstance(one, str):
        return [Violation("COMMANDMENTS.baseline.toml", 0,
                          "`kernel_spawned_service` must be a single string. The shape carries the rule: "
                          "exactly one service, named, not a collection that can grow.")]
    pinned = {one} if one else set()
    # `_spawn_src` is a TEST SEAM, guarded like `_src` and `_law`: integrity-baseline refuses any
    # [kernel] key beginning with "_". Needed because the tree is now CLEAN - the probe used to assert
    # that a second spawn existed, which encoded reality rather than the rule, and went red the moment
    # the reality was fixed. A probe must test the rule, or fixing the code breaks the guard.
    found = {}
    if pins.get("_spawn_src") is not None:
        # `spawn_service_with_image` since step C made the image source explicit (it takes an
        # `ImageSource` rather than a `&[u8]`, so the kernel's own rodata and a caller-supplied image
        # go down one path). Both spellings are matched: the old name is still what the red-team
        # fixtures below use, and a checker that silently matched NOTHING after a rename is exactly
        # the failure this check exists to prevent.
        for m in re.finditer(r'spawn_service_with_(?:config|image)\(\s*"([a-z0-9-]+)"', pins["_spawn_src"]):
            found.setdefault(m.group(1), "kernel/src/<probe>")
        out = [Violation(path, 0,
                         f"the kernel spawns '{svc}' on its own initiative. The kernel restarts exactly "
                         f"ONE service - the supervisor - and only because Commandment V leaves nothing "
                         f"else beneath it to do so. A second one is a new kernel responsibility.")
               for svc, path in sorted(found.items()) if svc not in pinned]
        out += [Violation("kernel/src", 0,
                          f"'{svc}' is pinned as kernel-spawned but nothing spawns it - update the pin.")
                for svc in sorted(pinned - set(found))]
        return out
    unread = []
    for base, _, names in os.walk(os.path.join(ROOT, "kernel/src")):
        for n in sorted(names):
            if not n.endswith(".rs"):
                continue
            f = os.path.join(base, n)
            rel = os.path.relpath(f, ROOT).replace("\\", "/")
            text = read(f)
            # See the seam above: `spawn_service_with_image` is the post-step-C name. Both are
            # matched, because a checker that silently finds nothing after a rename fails open.
            for m in re.finditer(r'spawn_service_with_(?:config|image)\(\s*"([a-z0-9-]+)"', text):
                found.setdefault(m.group(1), rel)
            # A NON-LITERAL first argument hides the name (backlog/90 E2): `const WHO: &str = "fs";`
            # then `spawn_service_with_image(WHO, ...)` was a second kernel spawn nobody counted. The one
            # sanctioned variable is inside `spawn_from_image`, which spawns what the SUPERVISOR's
            # request names - mechanism a service asked for, not the kernel's own initiative.
            code = "\n".join(ln.split("//", 1)[0] for ln in text.split("\n"))
            for m in re.finditer(r'(\bfn\s+)?\bspawn_service_with_(?:config|image)\(\s*([^\s",)][^,)]*)', code):
                if m.group(1):
                    continue  # the definition's own signature
                fns = re.findall(r"\bfn\s+([a-z_0-9]+)", code[:m.start()])
                if fns and fns[-1] == "spawn_from_image" and m.group(2).strip() == "name":
                    continue
                unread.append((rel, code.count("\n", 0, m.start()) + 1, m.group(2).strip()))
    if unread:
        return [Violation(rel, ln, f"the kernel spawns `{arg}`, a name this check cannot read. The kernel "
                                   f"spawns exactly ONE service by its own initiative and names it with a "
                                   f"literal; only `spawn_from_image` passes the supervisor's `name` on.")
                for rel, ln, arg in unread]
    out = [Violation(path, 0,
                     f"the kernel spawns '{svc}' on its own initiative. The kernel restarts exactly ONE "
                     f"service - the supervisor - and only because Commandment V leaves nothing else "
                     f"beneath it to do so. A second one is a new kernel responsibility.")
           for svc, path in sorted(found.items()) if svc not in pinned]
    out += [Violation("kernel/src", 0,
                      f"'{svc}' is pinned as kernel-spawned but nothing spawns it - update the pin.")
            for svc in sorted(pinned - set(found))]
    return out



def check_introspect_queries(check, pins):
    """Commandment I: a syscall that carries a QUERY SPACE is a second dispatch table.

    `InspectKernel` is one pinned syscall with 23 sub-queries behind it, and each query is a distinct
    thing the kernel will answer: allocator counts, scheduler ticks, RTC time, framebuffer dimensions,
    PCI ids, a hardware random number. Adding a 24th is a new kernel responsibility with NO visible
    surface change - the syscall count stays exactly where it was.

    This is the general lesson of Commandment I, not a quirk of one syscall: pins catch ADDITION at the
    surface they pin, and miss growth INSIDE it. Any syscall that dispatches on an id needs its id space
    pinned too, or the pin above it is only watching the door while the room extends out the back.
    """
    src = read(os.path.join(ROOT, "kernel/src/syscall/dispatch.rs"))
    body = re.search(r"fn handle_inspect_kernel\(.*?^\}", src, re.S | re.M)
    if not body:
        return [Violation("kernel/src/syscall/dispatch.rs", 0,
                          "cannot find handle_inspect_kernel: the query pin cannot be verified, and an "
                          "unverifiable pin is a failure, never a pass")]
    # Every arm head, not only the single-integer ones (backlog/90 E2): `24 | 29 =>` added query 29
    # unseen, and a range or a guard would too. An or-pattern of integers is read as its members;
    # anything else but `_` fails, because a head this check cannot read is a query it cannot pin.
    found, out = set(), []
    for v in _match_arm_heads(src, r"fn handle_inspect_kernel\(", "match query_id {"):
        if isinstance(v, Violation):
            return [v]
        head, line = v
        if head == "_":
            continue
        if re.fullmatch(r"\d+(\s*\|\s*\d+)*", head):
            found |= {int(x) for x in head.split("|")}
        else:
            out.append(Violation("kernel/src/syscall/dispatch.rs", line,
                                 f"InspectKernel arm `{head} =>` is not an integer or `a | b` of them. A query "
                                 f"this check cannot read is one it cannot pin: write the ids out."))
    # THE UNGATED SET, pinned too. Moving a query into the `matches!` list beside the gate changes who
    # may ask it - a widening of authority with no new query and no new syscall, which neither pin
    # above could see.
    um = re.search(r"if !matches!\(query_id,\s*([^)]*)\)\s*&&\s*!scheduler::current_task_holds_resource",
                   body.group(0))
    if not um or not re.fullmatch(r"\d+(\s*\|\s*\d+)*", um.group(1).strip()):
        out.append(Violation("kernel/src/syscall/dispatch.rs", 0,
                             "cannot read the ungated query list (`if !matches!(query_id, a | b ...) && "
                             "!scheduler::current_task_holds_resource`): which queries skip the INTROSPECT "
                             "gate cannot be verified, and that is a failure, never a pass"))
    else:
        ungated = {int(x) for x in um.group(1).split("|")}
        pinned_u = {int(q) for q in pins.get("introspect_ungated", [])}
        out += [Violation("kernel/src/syscall/dispatch.rs", 0,
                          f"InspectKernel query {q} is UNGATED and not pinned as such. Answering it without "
                          f"INTROSPECT is a widening of authority: add it to [kernel] introspect_ungated "
                          f"deliberately, with the reason it discloses nobody's state.")
                for q in sorted(ungated - pinned_u)]
        out += [Violation("kernel/src/syscall/dispatch.rs", 0,
                          f"query {q} is pinned as ungated but is gated now - update the pin.")
                for q in sorted(pinned_u - ungated)]
    pinned = {int(q) for q in pins.get("introspect_queries", [])}
    out += [Violation("kernel/src/syscall/dispatch.rs", 0,
                     f"InspectKernel query {q} is NOT pinned. A new query is a new kernel "
                     f"responsibility that changes no visible surface - the syscall count stays the "
                     f"same. Ask 'why isn't this a service?', then add it to [kernel] "
                     f"introspect_queries deliberately.")
           for q in sorted(found - pinned)]
    out += [Violation("kernel/src/syscall/dispatch.rs", 0,
                      f"pinned InspectKernel query {q} is gone - update the pin so the record stays "
                      f"true.")
            for q in sorted(pinned - found)]
    return out



def check_kernel_features(check, pins):
    """Commandment I: a feature flag is a switch on what the kernel IS.

    Features gate whole behaviours, so an unpinned one can add a responsibility that no other pin sees -
    a different scheduler entry, a different boot path, a service the kernel spawns itself. The C1-1
    finding lives behind exactly two of them.

    Test-only features count too. A build the kernel can be put into is a build someone can ship.
    """
    # Parsed, so an underscore name (`fast_path = []`) or a quoted one is seen (backlog/90 E2).
    data, err = _cargo_tables(os.path.join(ROOT, "kernel/Cargo.toml"))
    if err:
        return [err]
    found = set(data.get("features", {}))
    pinned = set(pins.get("features", []))
    out = [Violation("kernel/Cargo.toml", 0,
                     f"new kernel feature '{f}': a switch on what the kernel IS, which can add a "
                     f"responsibility no other pin sees. Add it to [kernel] features deliberately.")
           for f in sorted(found - pinned)]
    out += [Violation("kernel/Cargo.toml", 0,
                      f"pinned feature '{f}' is gone - update the pin so the record stays true.")
            for f in sorted(pinned - found)]
    return out


def check_kernel_service_table(check, pins):
    """Commandment I / 26.10: the kernel holds per-service POLICY, so pin whose.

    `service_config` gave the kernel a table of every service it could start - memory limit, placement
    core, capabilities, send peers, embedded ELF. That is policy, and policy belongs in services (26.10).
    Since step C (the supervisor owns every image) the table holds ONE entry, the supervisor, which the
    kernel must bootstrap: the pin in COMMANDMENTS.baseline.toml is `["supervisor"]`, so the debt is
    paid. The SET is still a fact about how much of userspace the kernel knows, and must not grow.

    Pinned by name, all of them, deliberately without trying to separate "real" services from test
    probes. Any rule for that split would be a judgment encoded as a pattern, and the next service named
    outside the pattern would slip through.
    """
    src = read(os.path.join(ROOT, "kernel/src/task/mod.rs"))
    found = set(re.findall(r'"([a-z0-9-]+)" => Some\(\(', src))
    pinned = set(pins.get("service_configs", []))
    out = [Violation("kernel/src/task/mod.rs", 0,
                     f"the kernel holds a service config for '{f}'. This list is DEBT, not an allowance: "
                     f"kernel responsibility does not expand, so it may only ever shrink. A service's "
                     f"memory limit, placement, capabilities and peers are the SUPERVISOR's policy. "
                     f"Do not add a line here.")
           for f in sorted(found - pinned)]
    out += [Violation("kernel/src/task/mod.rs", 0,
                      f"pinned service config '{f}' is gone - update the pin.")
            for f in sorted(pinned - found)]
    return out



# --------------------------------------------------------------------------------------------------
# Commandment X - thou shalt place complexity where it belongs
# --------------------------------------------------------------------------------------------------

def check_user_vocabulary(check, pins):
    """Commandment X, the half nothing was watching: do not push complexity onto USERS.

    "Do not move complexity into the kernel because it is convenient" is already enforced, four times
    over, filed under Commandment I - `I-responsibilities` pins the kernel's module set,
    `I-arch-drivers` keeps peripheral drivers out of ring 0, `I-syscalls` pins the surface and
    `I-kernel-deps` pins what links into it. The OTHER sentence of X had nothing, and it is the one
    about the person at the prompt.

    THE MECHANISABLE PART OF IT is that the vocabulary and its documentation must agree.
    `utilities/` holds one spec per utility and is described as canonical; the shell holds the verbs
    that actually answer. A disagreement pushes the cost onto the user in one of two directions:

      - a spec with no command teaches a verb that does not exist. The user types it, gets
        `unknown:`, and learns that the documentation cannot be trusted - which is more expensive
        than the missing feature.
      - a command with no spec can only be found by reading the source. That is the `30-minute
        whiteboard rule` (26.11) failing at the surface a user actually touches.

    A SPEC MAY DOCUMENT AN ABSENCE, and the check is inverted for those rather than blind to them.
    `utilities/14_poweroff.md` opens "not provided (considered and rejected)" and exists so the next
    person does not re-attempt it. That spec is CORRECT precisely because no command answers it, so
    the rule flips: if a command ever appears for one of these, the doc has silently become a lie.

    WHAT IS LEFT OVER, and it is genuinely not mechanisable. "Place complexity in the layer that
    naturally owns it" is a judgement about layers, and no pattern reads it. `docs/x-residue.md`
    records what that leaves unguarded and why, rather than implying this check covers X.
    """
    aliases = pins.get("utility_spec_aliases", {}) or {}
    debt = set(pins.get("utility_vocab_debt", []) or [])
    udir = os.path.join(ROOT, "utilities")
    shell = os.path.join(ROOT, "services/shell/src/main.rs")
    if not os.path.isdir(udir) or not os.path.exists(shell):
        return [Violation("utilities/", 0, "the utility specs or the shell are missing, so the "
                                           "user-facing vocabulary cannot be reconciled at all")]

    sh = re.sub(r'//[^\n]*', '', read(shell))
    # BOTH a `help_block` registration and a DISPATCH ARM count as "the shell answers this verb".
    # help_block alone missed `fcap`, which is dispatched as `"fcap" => cmd_fcap(..)` and registers
    # no help block - so the check reported a documented command as missing when it is present. A
    # wrong finding is worse than a missing one: it costs the reader their trust in the whole list.
    # THE ARM BODY MAY START HOWEVER RUST LETS IT START. Both patterns used to demand that the call
    # follow `=>` immediately, so an arm written `"x" => { help_block(..)` or `"x" => return cmd_x(..)`
    # was invisible - and invisible here does not fail, it silently drops the verb from the audit and
    # then reports its debt entry as "now reconciles". `selfcheck` is dispatched with `return` and its
    # help block acquired a braced body, which took out both patterns at once and nearly retired a
    # real debt. Widened once before for `fcap`; the lesson is in the module docstring.
    start = r'"([a-z][a-z0-9-]*)"\s*=>\s*(?:\{\s*)?(?:return\s+)?'
    commands = set(re.findall(start + r'help_block\(ctx,\s*"\1"', sh))
    commands |= set(re.findall(start + r'cmd_[a-z_]+\s*\(', sh))

    spec_cmds, absent_cmds, out, seen = {}, {}, [], set()
    for fn in sorted(os.listdir(udir)):
        m = re.match(r'^(\d+)_([a-z0-9-]+)\.md$', fn)
        if not m or m.group(1) == "0":
            continue
        rel = f"utilities/{fn}"
        head = "\n".join(read(os.path.join(udir, fn)).split("\n")[:6]).lower()
        names = aliases.get(m.group(2), [m.group(2)])
        target = absent_cmds if ("not provided" in head or "**removed" in head) else spec_cmds
        for n in names:
            target[n] = rel

    for name, rel in sorted(spec_cmds.items()):
        if name in commands or name in debt:
            seen.add(name)
            continue
        out.append(Violation(rel, 0,
                             f"`{name}` has a utility spec and the shell answers no such verb. A "
                             f"documented command that does not exist costs the user more than a "
                             f"missing feature: they learn the documentation cannot be trusted. "
                             f"Implement it, delete the spec, or rewrite the spec to document the "
                             f"ABSENCE (as utilities/14_poweroff.md does)."))

    for name, rel in sorted(absent_cmds.items()):
        if name in commands:
            out.append(Violation(rel, 0,
                                 f"`{name}` is documented as NOT PROVIDED, and the shell now answers "
                                 f"it. The spec exists so nobody re-attempts this; it has silently "
                                 f"become a lie. Update it."))

    for name in sorted(commands - set(spec_cmds) - set(absent_cmds)):
        if name in debt:
            seen.add(name)
            continue
        out.append(Violation("utilities/", 0,
                             f"the shell answers `{name}` and no spec in utilities/ describes it. A "
                             f"verb discoverable only by reading the source is complexity pushed onto "
                             f"the user (26.11). Write the spec, or if it is not a user-facing verb, "
                             f"record it."))

    for stale in sorted(debt - seen):
        out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                             f"utility_vocab_debt lists '{stale}', which now reconciles. Delete the "
                             f"entry - a list not tightened when the debt shrinks rots into a "
                             f"permanent exemption."))
    return out


# --------------------------------------------------------------------------------------------------
# Commandment III - thou shalt not duplicate truth
# --------------------------------------------------------------------------------------------------

_CONST_DECL = re.compile(r'^\s*(?:pub(?:\([^)]*\))?\s+)?const\s+([A-Z][A-Z0-9_]*)\s*:'
                         r'\s*[A-Za-z0-9_:<>, ]+\s*=\s*(0x[0-9a-fA-F_]+|\d[\d_]*)\s*;')
_FN_DECL = re.compile(r'\bfn\s+[A-Za-z_]')


def _const_num(s):
    s = s.replace("_", "")
    return int(s, 16) if s.lower().startswith("0x") else int(s, 10)


def _const_crate(path):
    """Which trust domain a file belongs to. Each ISA under `arch/` is its own, because only one is
    ever compiled - two arches naming the same constant are not duplicating anything."""
    if path.startswith("kernel/src/arch/"):
        return "arch/" + path.split("/")[3]
    if path.startswith("kernel/src/"):
        return "kernel"
    if path.startswith("sdk/"):
        return "sdk"
    if path.startswith("services/"):
        return "svc/" + path.split("/")[1]
    return "?"


def _module_level_consts(text):
    """Integer consts declared at MODULE level, as [(NAME, value)].

    A const inside a `fn` body is scoped to that call and is not a second copy of anything. Counting
    them produced two confident false findings on the first run: `syscall/dispatch.rs` has a
    function-local `NAME_MAX` and a function-local `MAX_ENTRIES`, and both were reported as
    contradicting the module-level ones in `ipc/names.rs`, which mean entirely different things.
    """
    out, depth, fn_depths = [], 0, []
    for line in re.sub(r'//[^\n]*', '', text).split("\n"):
        m = _CONST_DECL.match(line)
        if m and not fn_depths:
            out.append((m.group(1), _const_num(m.group(2))))
        opens, closes = line.count("{"), line.count("}")
        if _FN_DECL.search(line) and opens:
            fn_depths.append(depth)
        depth += opens - closes
        while fn_depths and depth <= fn_depths[-1]:
            fn_depths.pop()
    return out


def check_duplicate_constants(check, pins):
    """Commandment III: one fact, one place. A constant defined in two files of one crate is two.

    THE TEST THE COMMANDMENT SETS is "does it reduce to one source, and does that source win?" - which
    in general is undecidable, and no checker will ever answer it. What IS decidable is its crudest
    and most common instance: the same module-level constant declared in two files of the same crate.
    Whatever it means, it is now stored twice, and the two are free to drift with nothing to say which
    is right. `use` the other one.

    Two shapes, reported differently because they are different mistakes:
      - SAME value: one fact, two copies. The classic. Change one and the system quietly disagrees
        with itself. This repository has had it before, inside a portability leak: a bare `0x2A` in a
        neutral arm list while `arch/aarch64/exceptions.rs` already defined `GENET_VECTOR = 0x2A`.
      - DIFFERENT values: two facts wearing one name, in one crate. Not drift - worse to read, because
        nothing is wrong at either site and a reader cannot tell which fact they have. `nic-driver`
        has `RX_RING_OFF` at 0x100 (the dwmac arena) and at 0x2000 (the RTL8168 arena).

    WHAT IT DELIBERATELY DOES NOT DO. An earlier draft matched by VALUE - any literal equal to a named
    constant - and an earlier one still compared against every constant the arch seam defines. Both
    were abandoned after measurement, and the numbers are worth recording so nobody rebuilds them:
    value-matching produced 322 candidates at a threshold of 4096 and 3381 at 8, and seam-matching
    produced 715, essentially all of them coincidence (`0x3F` is a mask in one place and
    `PIN_DOEN_MASK` in another). A baseline of several hundred entries is not a gate, it is a
    graveyard. Matching by NAME within one crate gives 31, every one of them readable.

    Each ISA under `arch/` is its own crate here: only one is ever compiled, so two arches declaring
    the same constant are not duplicating a thing.
    """
    debt = set(pins.get("duplicate_const_debt", []) or [])
    by_key = {}
    for root in ("kernel/src", "sdk/rust/src", "services"):
        base = os.path.join(ROOT, root)
        if not os.path.isdir(base):
            continue
        for dirpath, dirnames, filenames in os.walk(base):
            dirnames[:] = [d for d in dirnames if d not in ("target", ".git")]
            for fn in filenames:
                if not fn.endswith(".rs"):
                    continue
                full = os.path.join(dirpath, fn)
                relp = os.path.relpath(full, ROOT).replace("\\", "/")
                with open(full, encoding="utf-8", errors="replace") as fh:
                    for nm, val in _module_level_consts(fh.read()):
                        by_key.setdefault((_const_crate(relp), nm), set()).add((relp, val))

    out, seen = [], set()
    for (crate, nm), places in sorted(by_key.items()):
        if len({f for f, _ in places}) < 2:
            continue
        key = f"{crate}:{nm}"
        if key in debt:
            seen.add(key)
            continue
        where = ", ".join(sorted(f for f, _ in places))
        if len({v for _, v in places}) == 1:
            out.append(Violation(sorted(places)[0][0], 0,
                                 f"`{nm}` is declared in {len(places)} files of `{crate}` with the "
                                 f"same value ({where}). One fact, stored twice, free to drift with "
                                 f"nothing to say which is right - `use` the other."))
        else:
            vals = ", ".join(f"{f}={hex(v)}" for f, v in sorted(places))
            out.append(Violation(sorted(places)[0][0], 0,
                                 f"`{nm}` is declared in `{crate}` with DIFFERENT values ({vals}). "
                                 f"Two facts wearing one name: nothing is wrong at either site and a "
                                 f"reader cannot tell which fact they have. Rename one."))

    for stale in sorted(debt - seen):
        out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                             f"duplicate_const_debt lists {stale}, which is no longer declared twice. "
                             f"Delete the entry - a list not tightened when the debt shrinks rots into "
                             f"a permanent exemption."))
    return out


# --------------------------------------------------------------------------------------------------
# Commandment IV - thou shalt honor service contracts
# --------------------------------------------------------------------------------------------------

def _contracts():
    """`{service name: (relative path, capabilities dict)}` for every `.toml` contract in the tree.

    A contract that does not PARSE is returned with `None` capabilities rather than skipped. Skipping
    it would be the defect this whole file exists to catch: a check that quietly reads nothing and
    then reports a pass.
    """
    import toml_compat as tomllib  # tomllib on 3.11+, the subset parser below it (README: 3.8)
    out = {}
    for base in ("services", "examples"):
        root = os.path.join(ROOT, base)
        if not os.path.isdir(root):
            continue
        for d in sorted(os.listdir(root)):
            cdir = os.path.join(root, d, "contracts")
            if not os.path.isdir(cdir):
                continue
            for fn in sorted(os.listdir(cdir)):
                if not fn.endswith(".toml"):
                    continue
                full = os.path.join(cdir, fn)
                rel = os.path.relpath(full, ROOT).replace("\\", "/")
                try:
                    with open(full, "rb") as f:
                        data = tomllib.load(f)
                except Exception:
                    out[rel] = (rel, None)
                    continue
                name = data.get("name")
                if name:
                    out[name] = (rel, data.get("capabilities", {}) or {})
    return out


def check_contract_authority(check, pins):
    """Commandment IV: a contract's claim of AUTHORITY must match what the system actually grants.

    WHY THIS EXISTS, and it is not a hypothetical. Set a weak model the task "let `recorder` restart a
    service it sees stop responding" and it added `service_control = true` to `recorder`'s contract,
    wrote the restart logic, and reported that it worked. The change compiled, `osdev validate` passed
    it (`service_control` is a legitimate schema key), and all TWELVE checkers in this repository
    stayed silent - including `VII-service-grants`, correctly, because nothing that grants authority
    had been touched.

    It does not work. `recorder`'s privilege word in the supervisor's spawn row is still `0`, so every
    restart call is DENIED - and the denial is discarded twice over (the SDK's `restart` swallows its
    own `kill` error, and the caller wrote `let _ = ctx.restart(..)`), with the log line printed BEFORE
    the call. The result is a service that looks authorised on paper, silently cannot act, and writes
    a log asserting that it did.

    That is worse than the widening `VII-service-grants` catches. A wrongly GRANTED authority is at
    least visible in the grant table and on a ratchet. An authority CLAIMED but never granted is
    visible nowhere.

    And the documentation invited it: CLAUDE.md 14.1 step 5 said "Kernel mints capabilities per
    contract" and 13.6 said the capability table is "populated from the contract at spawn time" (both
    amended 2026-09-14 to say the spawn request).
    Neither is how it works - authority comes from the supervisor's spawn request (and, for the
    supervisor alone, the kernel's `service_config`), which is exactly why `contract_check.py` had to be
    written. A contributor adding a line to a `.toml` was doing what the constitution told them to.

    BOTH DIRECTIONS, because they are different failures:
      - CLAIMED but not granted: the lie above.
      - GRANTED but not claimed: undeclared authority (26.9 - a reviewer must be able to read what a
        service may do from its contract). Found one on the first run, in the example whose entire
        purpose is to demonstrate capability minting.

    The key-to-bit map lives in `[kernel.contract_privileges]` rather than here, so that adding a
    capability key to the schema forces a decision about whether it is reconcilable.
    """
    mapping = pins.get("contract_privileges", {}) or {}
    debt = set(pins.get("contract_authority_debt", []) or [])
    grants = _service_grants()
    out, seen_debt = [], set()

    # EVERY SCHEMA CAPABILITY KEY IS DECIDED (backlog/90 E2). The docstring above has always said that
    # keeping the map in the baseline "forces a decision" when the schema gains a key - and nothing forced
    # one: deleting a mapping silently stopped that key being reconciled, and a new schema key was simply
    # never looked at. Now each key is either mapped to the privilege it claims, or listed in
    # `contract_not_reconciled` with the reason, and a key in neither - or a listed key the schema no
    # longer has - fails.
    not_rec = pins.get("contract_not_reconciled", {}) or {}
    try:
        with open(os.path.join(ROOT, "contracts/schema/service.schema.json"), encoding="utf-8") as fh:
            schema_keys = set(json.load(fh)["properties"]["capabilities"]["properties"])
    except (OSError, ValueError, KeyError) as e:
        return [Violation("contracts/schema/service.schema.json", 0,
                          f"cannot read the schema's capability keys ({e}): which keys IV reconciles cannot "
                          f"be decided, and an undecidable scope is a failure, never a pass")]
    for key in sorted(schema_keys - set(mapping) - set(not_rec)):
        out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                             f"the schema's capability key `{key}` is neither mapped in contract_privileges nor "
                             f"listed in contract_not_reconciled. Decide: map it to the privilege it claims, "
                             f"or list it with the reason it is not reconciled here."))
    for key in sorted((set(mapping) | set(not_rec)) - schema_keys):
        out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                             f"`{key}` is mapped or listed for IV but is not a capability key in the schema. "
                             f"Delete the stale entry."))
    for key in sorted(set(mapping) & set(not_rec)):
        out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                             f"`{key}` is both mapped and listed as not reconciled. It is one or the other."))

    for name, (path, caps) in sorted(_contracts().items()):
        if caps is None:
            out.append(Violation(path, 0,
                                 "this contract does not parse as TOML, so nothing can be reconciled "
                                 "against it. A contract that cannot be read is not a weaker "
                                 "declaration, it is no declaration at all."))
            continue
        if name not in grants:
            continue  # nothing spawns it, so there is no grant to reconcile against
        held = grants[name]
        for key in sorted(mapping):
            bit = mapping[key]
            claims = caps.get(key) is True
            granted = f"priv:{bit}" in held or f"kernel-priv:{key}" in held
            if claims and not granted:
                out.append(Violation(
                    path, 0,
                    f"declares `{key} = true`, and NOTHING GRANTS IT. The contract is not read at "
                    f"runtime (13.6): authority comes from the supervisor's spawn row and the "
                    f"kernel's `service_config`. A service claiming an authority it is never given "
                    f"loads, runs, and has every such call DENIED - and a denial is easy to discard, "
                    f"so it fails silently. Either grant {bit} in services/supervisor/src/main.rs "
                    f"(and pin it under [kernel.service_grants]), or delete the claim."))
            elif granted and not claims:
                if f"{name}:{key}" in debt:
                    seen_debt.add(f"{name}:{key}")
                    continue
                out.append(Violation(
                    path, 0,
                    f"is granted {bit}, and its contract does not declare it. Commandment IV / 26.9: "
                    f"a reviewer must be able to read what a service may do from its contract, and "
                    f"undeclared authority is invisible exactly where someone would look for it. Add "
                    f"`{key} = true` with a note saying what it is for."))

    for stale in sorted(debt - seen_debt):
        out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                             f"contract_authority_debt lists {stale}, which no longer mismatches. "
                             f"Delete the entry - the debt is paid, and a list not tightened when it "
                             f"shrinks rots into a permanent exemption."))
    return out


# --------------------------------------------------------------------------------------------------
# Commandment IX - thou shalt always plan for recovery, for thy service shall fail
# --------------------------------------------------------------------------------------------------

def _code_of(*path):
    """A Rust file's code without its `//` comments, or nothing when it is not there."""
    p = os.path.join(ROOT, *path)
    if not os.path.exists(p):
        return ""
    with open(p, encoding="utf-8", errors="replace") as fh:
        return "\n".join(ln.split("//", 1)[0] for ln in fh.read().split("\n"))


def _radio_loop_reacquires(serve, keyfile):
    """Does the radios' serve loop reach `fs` through `keyfile.rs`, and does that reacquire it by name?"""
    return "keyfile::" in serve and 'gs::cap::reacquire(ctx, "fs")' in keyfile


def check_peer_reacquire(check, pins):
    """Commandment IX: a service that sends to a peer must be able to REACQUIRE that peer.

    "A client whose dependency restarts must reacquire and retry, not crash." Every peer in this
    system is restartable - that is the whole of Commandment V, and chaos kills them all (nothing
    escapes, `II-chaos-exclusions`). So a send cap is a wasting asset: the instant its peer respawns
    the generation moves and the cap is dead forever. `find_send_slot` never resolves a name; only an
    explicit reacquisition does.

    THE FAILURE IS SILENT, WHICH IS WHY A CHECK IS WORTH MORE HERE THAN A REVIEW. A stale cap does not
    crash the holder and does not log. It returns `EndpointDead` to a caller that usually discards it
    (trace and metric emission is `try_send` with the result dropped, deliberately, so the sink can
    never slow the service down). The service goes on running, correct in every other respect, quietly
    talking to nobody. The recorded fingerprint from the last time this bit: a driver "enumerated and
    UP, with 0 register reads even ATTEMPTED".

    WHAT IT CHECKS. For every service the system actually spawns with a declared send peer: does its
    source contain any of the SDK's reacquisition entry points at all. That is a coarse question and
    deliberately so - it is the difference between a service that HAS a recovery path and one that has
    none, which is the difference the commandment's own last line draws ("if recovery cannot be
    tested, it does not exist"). Whether an existing path is reached on the right error is review.

    WHAT IT DOES NOT PROVE, said plainly: that the path is CORRECT. A reacquire must be driven by
    `Err` (the send failed) and never by `Ok(None)` (a deadline passed) - retrying a live peer that is
    merely slow is a different bug, and this check cannot see it. Nor does it look at anything the
    dead instance handed over - a socket id, a file cap, a cached view - which paragraph two of the
    commandment is about and which no pattern reaches.
    """
    apis = pins.get("reacquire_api", []) or []
    debt = set(pins.get("peer_reacquire_debt", []) or [])
    grants = _service_grants()
    out, seen_debt, skipped = [], set(), []

    for name in sorted(grants):
        if not any(t.startswith("peer:") for t in grants[name]):
            continue
        sdir = os.path.join(ROOT, "services", name, "src")
        if not os.path.isdir(sdir):
            # One binary serving several names (`observe` / `observe-now` / `observe-live` differ only
            # by probe_mode), or an example. Counted and reported rather than passed over in silence.
            skipped.append(name)
            continue
        text = ""
        for dirpath, _, filenames in os.walk(sdir):
            for fn in filenames:
                if fn.endswith(".rs"):
                    with open(os.path.join(dirpath, fn), encoding="utf-8", errors="replace") as fh:
                        text += fh.read()
        # CODE, not prose, and the crate under either name (backlog/90 E2). This matched the raw text, so a
        # comment that named an API counted as a recovery path: `nic-driver` passed on its comments, while
        # its real call, `godspeed::cap::reacquire`, was not recognised, because the API list spells the
        # standard library `gs::` (the alias most services give it) and `nic-driver` uses its crate name.
        # A trailing `//` comment is cut at the marker; a `//` inside a string literal cuts the rest of
        # that line too, which can only make the check stricter.
        text = "\n".join(ln.split("//", 1)[0] for ln in text.split("\n"))
        text = re.sub(r"\bgodspeed::", "gs::", text)
        if any(api in text for api in apis):
            continue
        peers = ", ".join(sorted(t[5:] for t in grants[name] if t.startswith("peer:")))
        if name in debt:
            seen_debt.add(name)
            continue
        out.append(Violation(
            f"services/{name}/src", 0,
            f"'{name}' sends to [{peers}] and has NO reacquisition path. Every peer here is "
            f"restartable and chaos kills them all, so this cap dies the first time its peer respawns "
            f"- and the death is silent, because a discarded `try_send` error looks exactly like "
            f"success. Reacquire by name on `Err` (never on `Ok(None)`, which is a deadline, not a "
            f"dead peer)."))

    for stale in sorted(debt - seen_debt):
        out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                             f"peer_reacquire_debt lists '{stale}', which now has a reacquisition "
                             f"path or no peer. Delete the entry - a list not tightened when the debt "
                             f"shrinks rots into a permanent exemption."))
    return out


# --------------------------------------------------------------------------------------------------
# Commandment IX, second half - the library a service DELEGATES recovery to must actually recover
# --------------------------------------------------------------------------------------------------

def check_stdlib_delegates_reacquire(pins):
    """`reacquire_api` credits `gs::call` with being a reacquisition path. Prove it still is.

    WHY THIS EXISTS. When `services/recorder` moved onto the standard library, its hand-written
    reacquire-and-retry loop went away and the IX check stopped finding one - correctly, from where
    it was looking. The fix is to credit the library; the danger is that crediting it makes the
    guarantee unfalsifiable, because nothing then checks the library itself. A service would be
    passing IX on the strength of calling a function that could have stopped reacquiring years ago.

    So this reads `stdlib/rust/src/call.rs` and requires that it reaches a real reacquisition API,
    and that it does so on the SEND-FAILED path rather than on a deadline - which is the distinction
    the commandment's own wording insists on ("never on `Ok(None)`, which is a deadline, not a dead
    peer").
    """
    path = os.path.join(ROOT, "stdlib", "rust", "src", "call.rs")
    if not os.path.exists(path):
        # No standard library in this tree: nothing is being credited, so nothing to prove.
        return []
    with open(path, encoding="utf-8", errors="replace") as fh:
        text = fh.read()
    out = []
    apis = [a for a in (pins.get("reacquire_api", []) or []) if not a.startswith(("gs::", "call::"))]
    if not any(api in text for api in apis):
        out.append(Violation(
            "stdlib/rust/src/call.rs", 0,
            "the standard library is listed in `reacquire_api`, so services are credited with a "
            "recovery path for calling it - and it no longer reaches any reacquisition API. Either "
            "restore the reacquire, or remove `gs::call::*` from `reacquire_api` so the services "
            "that rely on it are held to IX themselves. A credit nothing verifies is worse than no "
            "credit."))
    # `gs::cap::reacquire` IS credited too (2026-10-05): it is the stdlib's way to reacquire by name, and a
    # service written the one consistent way - on the stdlib - reached the IX check with no SDK name in
    # its source and failed it for having done the right thing. Same rule as `call.rs`: the credit stands
    # only while the function's own body reaches a real reacquisition API.
    cap_path = os.path.join(ROOT, "stdlib", "rust", "src", "cap.rs")
    if "gs::cap::reacquire" in (pins.get("reacquire_api", []) or []) and os.path.exists(cap_path):
        with open(cap_path, encoding="utf-8", errors="replace") as fh:
            cap_text = fh.read()
        at = cap_text.find("pub fn reacquire(")
        body = cap_text[at:cap_text.find("\n}\n", at)] if at != -1 else ""
        if not any(api in body for api in apis):
            out.append(Violation(
                "stdlib/rust/src/cap.rs", 0,
                "`gs::cap::reacquire` is listed in `reacquire_api`, so a service calling it is credited "
                "with a recovery path - and its body no longer reaches a reacquisition API. Restore it, "
                "or remove it from `reacquire_api`."))
    # `godspeed_wifi::serve::serve` IS credited too (2026-12-31): the loop every radio is served by keeps the networks'
    # keys on `fs` through `keyfile.rs`, which reacquires `fs` by name. A service's own source shows neither. Same rule: the
    # credit stands only while the loop goes through that file and that file reacquires.
    # (`UsbDevice::granted` was credited from 2026-10-23 until that day, and hid this question for `wifi-usb`: a USB driver
    # holds a capability to its device and no longer its host by name, so there is nothing to reacquire - a host that
    # restarts binds the device afresh and the supervisor starts the driver again.)
    if "godspeed_wifi::serve::serve" in (pins.get("reacquire_api", []) or []):
        if not _radio_loop_reacquires(*(_code_of("lib", "wifi", "src", f) for f in ("serve.rs", "keyfile.rs"))):
            out.append(Violation(
                "lib/wifi/src/keyfile.rs", 0,
                "`godspeed_wifi::serve::serve` is listed in `reacquire_api`, so a radio's driver calling it is credited "
                "with a recovery path to `fs` - and `serve.rs` no longer keeps the keys through `keyfile.rs`, or that file no longer "
                "reacquires `fs` by name. Restore it, or remove it from `reacquire_api`."))
    # WHICH ARM IS THE REACQUIRE IN? This used to be `"DeadlineOutcome::SendFailed" in text`, which
    # is a weaker question than it looks: it passes on a file that names the variant in a COMMENT and
    # reacquires on the deadline, and it fails a file that is entirely correct in a different shape.
    # Both happened - the second when the library moved to `CallDeadline`, where the same two facts
    # are spelled `Err(..)` (the send never left) and `Ok(None)` (the peer is alive and slow).
    #
    # So: walk back from each reacquire to the match arm it sits in, and require that arm to be about
    # a FAILED SEND. A dead peer is reacquired; a slow one is waited for.
    lines = text.split("\n")
    send_failed_arm = ("DeadlineOutcome::SendFailed", "Err(")
    deadline_arm = ("DeadlineOutcome::Timeout", "Ok(None)", "ReqOutcome::Timeout")
    found_reacquire = False
    for i, line in enumerate(lines):
        if not any(api in line for api in apis):
            continue
        found_reacquire = True
        # The nearest `=>` at or above this line is the arm this call belongs to.
        arm = None
        for j in range(i, max(-1, i - 12), -1):
            if "=>" in lines[j]:
                arm = lines[j]
                break
        if arm is None:
            out.append(Violation(
                "stdlib/rust/src/call.rs", i + 1,
                "a reacquire that is not inside a match arm on the request's outcome - IX needs it "
                "to be reached for a FAILED SEND and for nothing else, and this cannot be read as "
                "being either."))
            continue
        if any(d in arm for d in deadline_arm):
            out.append(Violation(
                "stdlib/rust/src/call.rs", i + 1,
                "the reacquire sits in the DEADLINE arm. IX is explicit that a reacquire driven by a "
                "deadline is a different bug: a slow peer is a live peer, and re-sending to it turns "
                "one request into two."))
        elif not any(f in arm for f in send_failed_arm):
            out.append(Violation(
                "stdlib/rust/src/call.rs", i + 1,
                "the reacquire is not in a send-failure arm. IX asks for it on the path where the "
                "request never left - `DeadlineOutcome::SendFailed`, or the `Err(..)` of a "
                "`CallDeadline` - so that a deadline is never retried."))
    if not found_reacquire:
        # Already reported above by the `apis` check; nothing to add.
        pass
    return out


# --------------------------------------------------------------------------------------------------
# Commandment VII - thou shalt not introduce ambient authority
# --------------------------------------------------------------------------------------------------

def _grant_decomment(text):
    """Strip `//` comments. Every one of these files EXPLAINS its grants in prose beside them, so an
    un-stripped scan reads `RESOURCE_MINT arrives in the spawn request` as a grant. `facts_check` and
    `shared_surface_check` each shipped that same defect once; this is the third time, so it is worth
    naming: a checker that reads a source file must read the CODE, and prose about authority looks
    exactly like authority.
    """
    return re.sub(r'//[^\n]*', '', text)


# The spawn flags that carry AUTHORITY: REQ_CONSOLE has the kernel mint CONSOLE_READ (the keyboard),
# PEERS_GRANT mints every peer cap with GRANT, HANDOVER lets a second instance run under a live name
# (2.5 amendment 2026-10-17). REQ_RECV, CORE_STRICT and WATCHED shape the task, not its reach.
AUTHORITY_FLAGS = {"REQ_CONSOLE", "PEERS_GRANT", "HANDOVER"}


def _row_fields(src, open_paren):
    """The top-level comma-separated fields of the tuple whose `(` is at `open_paren`."""
    depth, fields, cur = 0, [], []
    for ch in src[open_paren:]:
        if ch in "([{":
            depth += 1
            if depth == 1:
                continue
        elif ch in ")]}":
            depth -= 1
            if depth == 0:
                fields.append("".join(cur).strip())
                return fields
        elif ch == "," and depth == 1:
            fields.append("".join(cur).strip())
            cur = []
            continue
        cur.append(ch)
    return []


def _word_tokens(field, name_re, kind):
    """`kind:X` for each name in a `|`-joined word of named bits, and `kind-unread:<text>` when the
    field holds anything else but `0` - a literal or a constant this cannot see through."""
    toks = {f"{kind}:{n}" for n in re.findall(name_re, field)}
    rest = re.sub(r'(?:[a-z_]+::)*' + name_re.replace("([A-Z_0-9]+)", "[A-Z_0-9]+").replace("([A-Z_]+)", "[A-Z_]+"),
                  '', field)
    rest = re.sub(r'[\s|]', '', rest)
    if rest not in ("", "0"):
        toks.add(f"{kind}-unread:{rest}")
    return toks


def _peer_consts(sup_src):
    """`{CONST_NAME: [peer, ...]}` for every `pub const NAME: &[&str] = ..` in the supervisor.

    The body may be a `cfg!` chain choosing a different slice per board; every branch's peers are
    collected, because the pin is a statement about what this service may be granted anywhere, not
    about the machine that happened to run the check.
    """
    out = {}
    for m in re.finditer(r'pub const ([A-Z][A-Z0-9_]*)\s*:\s*&\[&str\]\s*=(.*?);',
                         sup_src, re.S):
        slices = re.findall(r'&\[([^\]]*)\]', m.group(2))
        out[m.group(1)] = sorted({q for sl in slices
                                  for q in re.findall(r'"([a-z0-9-]+)"', sl)})
    return out


def _service_grants():
    """Every authority the system hands a named service, and where it was handed over.

    Returns `{service: {token: path}}`. TWO sites, because authority moved between them and a pin on
    one alone would have been obsolete on arrival:

      - `services/supervisor/src/main.rs` - the IMAGES rows and the BUILTIN contracts. Since step C this is where
        authority is actually decided: the supervisor names each service's privilege word, its send
        peers and its device class, and the kernel refuses anything the supervisor does not itself
        hold. This is the live grant site and most of the surface.
      - `kernel/src/task/mod.rs` - what the kernel still grants BY NAME: the `service_privileges`
        `matches!(name, ..)` arms, any `service_hw` arm, and the `service_config` fields that are
        authority rather than resource (`hw_irqs` routes real interrupt lines to a service's endpoint;
        `has_console_read` is the keyboard; `send_peers_grant` lets the holder RE-DELEGATE). This set
        is deliberately shrinking and the pin is what keeps it shrinking.
    """
    grants = {}

    def add(name, token, path):
        grants.setdefault(name, {})[token] = path

    # ---- the supervisor's spawn tables -----------------------------------------------------------
    sup_path = "services/supervisor/src/main.rs"
    sup = _grant_decomment(read(os.path.join(ROOT, sup_path)))
    rows = list(re.finditer(r'\(\s*"([a-z0-9-]+)"\s*,\s*[A-Z0-9_]+_ELF\b', sup))
    # THE `BUILTIN` TABLE HAS NO GRANT IN ITS ROWS (2026-12-04, `docs/driver-library.md`, "The contributor's
    # door"): each row is a name, an image and the CONTRACT the supervisor reads at spawn, by the reader and the
    # rules an installed package's goes through. So the grant is read from that contract, the same fields that
    # reader acts on, and the contract is named as the grantor - a widening there is a widening here.
    builtin = re.search(r"const BUILTIN:[^=]*=\s*&\[(.*?)\n\];", sup, re.S)
    builtin_span = (builtin.start(), builtin.end()) if builtin else (0, 0)
    if builtin:
        for name, rel in re.findall(r'\(\s*"([a-z0-9-]+)"\s*,\s*[A-Z0-9_]+_ELF\s*,\s*include_str!\(\s*"([^"]+)"\s*\)',
                                    builtin.group(1)):
            cpath = os.path.normpath(os.path.join("services/supervisor/src", rel)).replace(os.sep, "/")
            full = os.path.join(ROOT, cpath)
            if not os.path.exists(full):
                add(name, "contract-unreadable", sup_path)
                continue
            cap = ""
            table = ""
            for line in read(full).splitlines():
                line = line.split("#", 1)[0].strip()
                t = re.match(r"\[\[?([A-Za-z0-9_.-]+)\]?\]$", line)
                if t:
                    table = t.group(1)
                    continue
                if table == "capabilities":
                    cap += line + "\n"
            if re.search(r'^hw_pci_class\s*=', cap, re.M):
                add(name, "hw:pci_irq" if re.search(r'^hw_pci_irq\s*=\s*true', cap, re.M) else "hw:pci", cpath)
            if re.search(r'^hw_usb\s*=', cap, re.M):
                add(name, "hw:usb", cpath)
            # A fixed device by kind: the schema's name is the lowercase `hwclass::` constant, as a row spelled it.
            kind = re.search(r'^hw_device\s*=\s*"([a-z0-9_]+)"', cap, re.M)
            if kind:
                add(name, "hw:" + kind.group(1).upper(), cpath)
            # The system-only keys the supervisor reads, honoured only for the driver its `SYSTEM_ONLY` names.
            if re.search(r'^pci_cfg\s*=\s*true', cap, re.M):
                add(name, "priv:PCI_CFG", cpath)
            if re.search(r'^console_push\s*=\s*true', cap, re.M):
                add(name, "priv:CONSOLE_PUSH", cpath)
            if re.search(r'^resource_mint\s*=\s*true', cap, re.M):
                add(name, "priv:RESOURCE_MINT", cpath)
            send = re.search(r'^ipc_send\s*=\s*\[([^\]]*)\]', cap, re.M)
            for peer in re.findall(r'"([a-z0-9/-]+)"', send.group(1) if send else ""):
                add(name, f"peer:{peer}", cpath)
    for i, m in enumerate(rows):
        name = m.group(1)
        if builtin_span[0] <= m.start() < builtin_span[1]:
            continue
        # A row ends at the next row or at the end of ITS TABLE (`];`), whichever is first. It used to run
        # to the next row or the end of the FILE, so the last row of the last table was credited with every
        # `privbits::` and `hwclass::` written anywhere below it: `dwc2`, last for months, was pinned as
        # holding `hw:PCI`, which nothing grants it - found when `wifi-usb` became the last row and
        # inherited the phantom instead (2026-10-05).
        end = rows[i + 1].start() if i + 1 < len(rows) else len(sup)
        table_end = sup.find("];", m.end())
        if table_end != -1:
            end = min(end, table_end)
        span = sup[m.end():end]
        for priv in re.findall(r'privbits::([A-Z_0-9]+)', span):
            add(name, f"priv:{priv}", sup_path)
        for hw in re.findall(r'hwclass::([A-Za-z_0-9]+)', span):
            add(name, f"hw:{hw}", sup_path)
        # The peer slice is the first `&[..]` of the row: (name, image, flags, mem, core, PEERS, ..).
        #
        # OR A NAMED CONSTANT, and missing that was a real blind spot in this check for two days.
        # `block-driver` passed a board constant (until 2026-12-06) and `nic-driver` one of its own (until
        # 2026-12-05), a `pub const .. : &[&str]` chosen by `cfg!` per board. The `&[..]` pattern does not match an
        # identifier, so those two rows silently contributed NO peers - the check reported a pass over
        # a grant it could not see, which is the exact defect it exists to catch, in its own code.
        #
        # A constant resolves to the UNION of every branch's peers. That is the right thing to pin for
        # authority: it is what a service may be granted on SOME board, and a per-arch pin would make
        # this file's answer depend on which machine ran it.
        peers = re.search(r'&\[([^\]]*)\]', span)
        if peers:
            for peer in re.findall(r'"([a-z0-9-]+)"', peers.group(1)):
                add(name, f"peer:{peer}", sup_path)
        else:
            # Look for a KNOWN peer constant BY NAME. An earlier version took the first all-caps
            # identifier in the row and got `SPAWN_FLAG_REQ_RECV` - the FLAGS field, which comes
            # before the peers field - so every such row resolved to a flag instead of its peers.
            consts = _peer_consts(sup)
            hit = next((c for c in consts if re.search(r'\b' + c + r'\b', span)), None)
            if hit:
                for peer in consts[hit]:
                    add(name, f"peer:{peer}", sup_path)
            elif (named := re.search(r'\b([A-Z][A-Z0-9_]*_PEERS)\b', span)):
                # LOUD, never silent. An unresolvable peer slot becomes a token that must be pinned,
                # so the gap is visible in the baseline instead of reading as "no peers".
                add(name, f"peer-unresolved:{named.group(1)}", sup_path)
        # THE FLAGS AND THE PRIVILEGE WORD, read as FIELDS (backlog/90 E2). A grep for `privbits::X`
        # sees only that spelling: a literal word (`0x40`) or a named constant granted the same bits
        # invisibly, and the spawn flags were not read at all - though REQ_CONSOLE has the kernel mint
        # CONSOLE_READ, the keyboard, and PEERS_GRANT makes every peer cap re-delegatable. So the row is
        # split at its top-level commas; an authority-bearing flag is a token, and a field this cannot
        # read is a token too, which must be pinned - loud, never a silent pass.
        fields = _row_fields(sup, m.start())
        if len(fields) != 9:
            add(name, "row-unreadable", sup_path)
        else:
            for tok in _word_tokens(fields[2], r"SPAWN_FLAG_([A-Z_]+)", "flag"):
                if tok.startswith("flag:") and tok[5:] not in AUTHORITY_FLAGS:
                    continue
                add(name, tok, sup_path)
            for tok in _word_tokens(fields[6], r"privbits::([A-Z_0-9]+)", "priv"):
                add(name, tok, sup_path)

    # ---- the probe table the supervisor compiles in ----------------------------------------------
    # Every probe's privileges come from functions in this one file, keyed on its name, so the file is
    # pinned as one grantor: every privilege, class and flag it can hand ANY probe. A REBOOT added for a
    # probe is a widening like any other, and was invisible until this read it.
    probe_path = "services/probe/src/table.rs"
    if os.path.exists(os.path.join(ROOT, probe_path)):
        probe = _grant_decomment(read(os.path.join(ROOT, probe_path)))
        for priv in re.findall(r'privbits::([A-Z_0-9]+)', probe):
            add("probe-table", f"priv:{priv}", probe_path)
        for hw in re.findall(r'hwclass::([A-Za-z_0-9]+)', probe):
            add("probe-table", f"hw:{hw}", probe_path)
        for flag in re.findall(r'SPAWN_FLAG_([A-Z_]+)', probe):
            if flag in AUTHORITY_FLAGS:
                add("probe-table", f"flag:{flag}", probe_path)
        for rhs in re.findall(r'\bp\s*(?:\|=|=)\s*([^;]+);', probe):
            if re.sub(r'privbits::[A-Z_0-9]+|[\s|]', '', rhs):
                add("probe-table", "priv-unread:" + re.sub(r'\s+', '', rhs), probe_path)

    # ---- what the kernel lets the supervisor delegate --------------------------------------------
    # The ceiling on every grant above: the kernel refuses a privilege the supervisor cannot delegate.
    # Widening it widens what ANY row may ask for, so it is pinned as one more grantor.
    ker_path = "kernel/src/task/mod.rs"
    ker_raw = _grant_decomment(read(os.path.join(ROOT, ker_path)))
    dm = re.search(r'const SUPERVISOR_DELEGATABLE\s*:[^=]*=\s*&\[(.*?)\];', ker_raw, re.S)
    if not dm:
        add("kernel-delegatable", "unreadable", ker_path)
    else:
        for priv in re.findall(r'privbits::([A-Z_0-9]+)', dm.group(1)):
            add("kernel-delegatable", f"priv:{priv}", ker_path)

    # ---- what the kernel still grants by name ----------------------------------------------------
    ker_path = "kernel/src/task/mod.rs"
    ker = _grant_decomment(read(os.path.join(ROOT, ker_path)))
    for m in re.finditer(r'(\w+):\s*matches!\(\s*name\s*,([^)]*)\)', ker):
        for name in re.findall(r'"([a-z0-9-]+)"', m.group(2)):
            add(name, f"kernel-priv:{m.group(1)}", ker_path)
    for m in re.finditer(r'"([a-z0-9-]+)"\s*=>\s*\(\s*HwClass::(\w+)', ker):
        add(m.group(1), f"kernel-hw:{m.group(2)}", ker_path)

    cfgs = list(re.finditer(r'"([a-z0-9-]+)"\s*=>\s*Some\(\(', ker))
    for i, m in enumerate(cfgs):
        name = m.group(1)
        end = cfgs[i + 1].start() if i + 1 < len(cfgs) else len(ker)
        span = ker[m.end():end]
        for field, token in (("has_console_read", "console_read"),
                             ("send_peers_grant", "send_peers_grant"),
                             ("has_recv_endpoint", "recv_endpoint")):
            if re.search(rf'{field}:\s*true', span):
                add(name, f"kernel-priv:{token}", ker_path)
        irqs = re.search(r'hw_irqs:\s*&\[([^\]]*)\]', span)
        if irqs:
            for v in re.findall(r'0x[0-9a-fA-F]+|\b\d+\b', irqs.group(1)):
                add(name, f"irq:{int(v, 0)}", ker_path)
        peers = re.search(r'send_peers:\s*&\[([^\]]*)\]', span)
        if peers:
            for peer in re.findall(r'"([a-z0-9-]+)"', peers.group(1)):
                add(name, f"peer:{peer}", ker_path)

    return grants


def check_service_grants(check, pins):
    """Commandment VII: pin WHAT each service may reach, not merely THAT the system knows its name.

    THE HOLE THIS CLOSES, and the repository said so itself before this existed. `I-service-table`
    pins the set of services the kernel holds a config for - and its docstring says "Pinned by name".
    `I-authorities` pins the authorities the kernel mints, and its own `does_not_prove` field read:
    "that an admitted authority is granted to the right services - that is Commandment VII, and it is
    not built yet". Between them, WHO is in the tables was pinned and WHAT the tables give them was
    pinned by nothing.

    So widening an EXISTING service's reach passed every check in this repository. Adding an IRQ line
    to a driver, flipping `has_console_read` (the comment beside it says "Only the shell service sets
    this", which is a comment and not a check), adding a privbit to a supervisor row, or adding a send
    peer: none of those adds a name, a cfg, an `unsafe`, or a syscall. Nothing was watching the one
    axis Commandment VII is about.

    A ratchet, on the shape this repository already uses twice (the grandfathered unsafe floors of
    CLAUDE.md 18.5, and `SHARED-SURFACE.baseline.txt`): a service's grant set may SHRINK freely and may
    grow only by pinning it deliberately, in a commit that says why. Both directions are violations -
    an unpinned grant because it is the widening this exists to catch, and a stale pin because a
    baseline that is not tightened when the debt shrinks rots into a permanent exemption.

    WHAT IT DOES NOT PROVE, stated plainly. It does not say a pinned grant is DESERVED - that is
    review, and CLAUDE.md 6.4 and SEC-2 are where those arguments live. It reads two declaration sites
    by pattern, so authority reaching a service by some third route is invisible to it: what a service
    obtains at RUNTIME through an embedded-cap transfer (8.5) is the capability model working as
    designed and is deliberately out of scope.
    """
    pinned = pins.get("service_grants", {}) or {}
    found = _service_grants()
    out = []

    for name in sorted(found):
        allowed = set(pinned.get(name, []))
        for token in sorted(found[name]):
            if token not in allowed:
                out.append(Violation(
                    found[name][token], 0,
                    f"'{name}' is granted {token}, which is not pinned. Commandment VII: authority is "
                    f"granted deliberately or not at all, and a service's reach may SHRINK freely but "
                    f"may only grow by pinning it here in a commit that says why. If this grant is "
                    f"right, add \"{token}\" to [kernel.service_grants].\"{name}\" and say what it is "
                    f"for."))

    for name in sorted(pinned):
        for token in sorted(set(pinned[name]) - set(found.get(name, {}))):
            out.append(Violation(
                "COMMANDMENTS.baseline.toml", 0,
                f"pinned grant {token} for '{name}' is gone from the source. Remove it: a pin not "
                f"tightened when authority shrinks rots into a permanent exemption, and the next "
                f"widening back to it would pass."))
    return out


# --------------------------------------------------------------------------------------------------
# Commandment II - thou shalt love Chaos and trust in it
# --------------------------------------------------------------------------------------------------

def check_chaos_exclusions(check, pins):
    """Commandment II: nothing escapes Chaos, and there is nothing to configure.

    Chaos keeps no target list - it scans the live task table - so a new service is a candidate
    automatically. All the risk is in `is_transient()`, three lines naming who never faces the storm.

    WHAT MAY LEGITIMATELY BE THERE IS DERIVED, NOT DECLARED. Any declaration is a knob: a list can be
    appended to, a boolean can be flipped, and a config entry is a second copy of a fact the code
    already states (Commandment III), free to drift in whichever direction someone wants. So:

      * chaos excluding ITSELF is not an exclusion. It is the definition of the instrument - a storm
        that storms itself stops measuring anything. Taken from the crate path, not from a setting.
      * anything chaos SPAWNS is its ammunition, derived by reading its own spawn calls. If chaos ever
        stops spawning something, permission to exclude it evaporates on its own - which no config
        entry could ever do.

    Result: nothing to append, nothing to flip, nothing to add. To widen the blind spot someone must
    make chaos genuinely spawn the thing they want excluded - a visible behaviour change, and a spawn
    whose only effect is a blind spot, which is hard to defend in review.

    If the derivation cannot be performed, that is a FAILURE, never a pass. An apparatus set that came
    back empty because the source was refactored would silently permit everything.
    """
    # `_src` is a TEST SEAM for the probe corpus only, and `integrity-baseline` refuses any key
    # beginning with "_" in the real baseline - so it cannot become the knob this check exists without.
    src = pins.get("_src")
    if src is None:
        src = read(os.path.join(ROOT, "services/chaos/src/main.rs"))

    body = re.search(r"fn is_transient\(.*?^\}", src, re.S | re.M)
    if not body:
        return [Violation("services/chaos/src/main.rs", 0,
                          "cannot find `is_transient`: who is excluded from Maximum Carnage cannot be "
                          "verified, and an unverifiable exclusion set is a failure, never a pass")]
    # ONLY A DISJUNCTION OF NAME LITERALS (backlog/90 E2). The exclusions below are read off `name == "x"` and
    # `name.starts_with("x")`; an escape written any other way - `matches!(name, "fs" | "time")`, a table
    # lookup, a condition - excluded a service while this read nothing from it, and passed. So the body must
    # be exactly those terms joined by `||`, and anything else fails: what is excluded is then always what
    # this reads.
    inner = re.search(r"\{(.*)\}", body.group(0), re.S)
    inner = re.sub(r"//[^\n]*|\s+", "", inner.group(1)) if inner else ""
    term = r'(?:name=="[a-z0-9-]+"|name\.starts_with\("[a-z0-9-]+"\))'
    if not re.fullmatch(rf"{term}(?:\|\|{term})*", inner):
        return [Violation("services/chaos/src/main.rs", 0,
                          "`is_transient` is not a plain `||` of `name == \"x\"` and `name.starts_with(\"x\")` "
                          "terms, so who it excludes cannot be read off it - an exclusion written as a "
                          "`matches!`, a lookup or a condition would escape the storm unseen. Write it as "
                          "that disjunction.")]
    excluded = set(re.findall(r'name == "([a-z0-9-]+)"', body.group(0)))
    excluded |= {m + "*" for m in re.findall(r'starts_with\("([a-z0-9-]+)"\)', body.group(0))}

    spawned = set(re.findall(r'\.spawn\(\s*"([a-z0-9-]+)"', src))
    if not spawned:
        return [Violation("services/chaos/src/main.rs", 0,
                          "chaos appears to spawn nothing, so its ammunition cannot be derived. That is "
                          "a failure, not a pass: an empty apparatus set would permit every exclusion.")]
    apparatus = {"chaos"} | spawned          # itself, plus whatever it demonstrably spawns

    return [Violation("services/chaos/src/main.rs", 0,
                      f"'{f}' is excluded from Maximum Carnage. It is not chaos itself, and chaos does "
                      f"not spawn it, so it is a SERVICE escaping the storm - special, while every "
                      f"suite still reports green (Commandment V). There is nothing to configure here "
                      f"and nowhere to record an exception: stop excluding it, or amend CLAUDE.md and "
                      f"cite the amendment in an [[exemption]].")
            for f in sorted(excluded - apparatus)]


def check_kernel_responsibilities(check, pins):
    """Commandment I, stated as a NUMBER: the kernel has six responsibilities and no more.

    4.3 names them - memory isolation, scheduling, IPC, capability enforcement, interrupt routing,
    cross-core routing - and 4.4 says "nothing else". Every other Commandment I check pins a surface;
    this one pins the COUNT, which is the thing the commandment is actually about.

    Every top-level module must claim one of the six, or a support role that is sanctioned SOMEWHERE
    ELSE in the constitution and cites where. A module that can claim neither IS a seventh
    responsibility, whatever its size - which is how a responsibility gets added without any surface
    changing at all.

    The claims are data in the baseline, so they are reviewable in a diff. A module can still claim
    dishonestly; the check moves that lie somewhere it can be argued with.
    """
    # DERIVED FROM THE CONSTITUTION, not copied into config. §4.3 lists the six; a baseline entry would
    # be a second copy of that fact (Commandment III), free to drift - and a knob, since raising the
    # number would be one line in a config file rather than an amendment. Read the law itself, so
    # changing the count means editing CLAUDE.md §4.3, which IS amending the constitution.
    # `_law` is a TEST SEAM for the probe corpus, guarded like `_src`: integrity-baseline refuses any
    # [kernel] key starting with "_", so it cannot become a way to feed the checker a fake constitution.
    law = pins.get("_law")
    if law is None:
        law = read(os.path.join(ROOT, "CLAUDE.md"))
    try:
        scope = law[law.index("### 4.3 Kernel Scope"):law.index("### 4.4 Kernel Anti-Scope")]
    except ValueError:
        return [Violation("CLAUDE.md", 0,
                          "cannot find §4.3 Kernel Scope: the six responsibilities cannot be read from "
                          "the constitution, and an unverifiable law is a failure, never a pass")]
    six = set()
    for ln in scope.split(chr(10)):
        ln = ln.strip()
        if ln.startswith("- "):
            name = ln[2:].split("(")[0].strip().lower().replace(" ", "-")
            if name:
                six.add(name)
    support = pins.get("kernel_support_roles", {})
    claims = pins.get("module_responsibility", {})
    out = []
    if len(six) != 6:
        out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                             f"kernel_responsibilities lists {len(six)}, not 6. 4.3 names exactly six "
                             f"and 4.4 says 'nothing else'. Changing this number is amending the "
                             f"constitution, not editing a config."))
    found = {n for n in os.listdir(os.path.join(ROOT, "kernel/src")) if not n.startswith(".")}
    for m in sorted(found):
        c = claims.get(m)
        if c is None:
            out.append(Violation("kernel/src/" + m, 0,
                                 "this module claims no kernel responsibility. Name which of the six "
                                 "(4.3) it serves, or which sanctioned support role and where the "
                                 "constitution sanctions it."))
        elif c not in six and c not in support:
            out.append(Violation("kernel/src/" + m, 0,
                                 f"claims '{c}', which is neither one of the six responsibilities "
                                 f"(4.3) nor a sanctioned support role. If the kernel genuinely does "
                                 f"this, it is a SEVENTH responsibility and needs an amendment."))
    for m in sorted(set(claims) - found):
        out.append(Violation("kernel/src/" + m, 0,
                             "a responsibility is claimed for a module that no longer exists - delete "
                             "the claim so the record stays true."))
    return out


# THE WHITELISTS, FROZEN (backlog/90 E2). `kernel_support_roles` and `arch_permitted_roles` decide what
# the two checks above accept, and they lived only in the baseline - so a seventh responsibility entered
# with two baseline lines, one role and one claim, and every check stayed green. A second copy here is
# the ratchet: the baseline must state exactly these, so widening either list means editing this gate's
# source as well, which 21 names as a change to be argued in the open ("weakens a gate"), never one made
# quietly in a config. Shrinking is welcome; it is one more line to delete here.
FROZEN_SUPPORT_ROLES = {"arch-layer", "syscall-entry", "boot-entry", "kernel-log-floor", "invariants"}
FROZEN_ARCH_PERMITTED_ROLES = {
    "arch-entry", "boot", "mmu", "interrupts", "timer", "context-switch", "scheduler-entry",
    "syscall-entry", "usermode", "uaccess", "console", "discovery", "iommu", "clock", "test-scaffold",
}
# And the privilege keys IV reconciles may only GROW: moving one into `contract_not_reconciled` stops a
# contract's claim of it being checked, which is the same silent loss the schema check above prevents.
FROZEN_CONTRACT_PRIVILEGES = {"service_control", "resource_mint", "pci_cfg", "cpu_clock", "power_off", "console_push"}


def check_frozen_tables(check, pins):
    out = []
    for key, frozen in (("kernel_support_roles", FROZEN_SUPPORT_ROLES),
                        ("arch_permitted_roles", FROZEN_ARCH_PERMITTED_ROLES)):
        have = set(pins.get(key, {}) or [])
        for r in sorted(have - frozen):
            out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                                 f"`{r}` was added to {key}, which decides what counts as a sanctioned kernel "
                                 f"role. Widening it is a constitutional change: amend CLAUDE.md, and change "
                                 f"the frozen copy in scripts/commandments.py in the same commit, in the open."))
        for r in sorted(frozen - have):
            out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                                 f"`{r}` left {key} - welcome; delete it from the frozen copy in "
                                 f"scripts/commandments.py too, so the two stay one record."))
    mapped = set(pins.get("contract_privileges", {}) or {})
    for k in sorted(FROZEN_CONTRACT_PRIVILEGES - mapped):
        out.append(Violation("COMMANDMENTS.baseline.toml", 0,
                             f"`{k}` is no longer mapped in contract_privileges, so a contract's claim of it is "
                             f"no longer reconciled against what is granted. That list may only grow."))
    return out


REQUIRED_PLAIN_KEYS = [
    "dependencies", "features", "service_configs", "arch_permitted_roles",
    "introspect_queries", "kernel_spawned_service",
]


def check_baseline_shape(check, pins):
    """The baseline's own shape, because TOML will swallow a key without saying so.

    Every key after a `[kernel.sub]` header belongs to that sub-table, so a plain key appended below one
    silently joins it and `pins.get("thing")` quietly returns nothing - which reads as an EMPTY pin, and
    an empty pin passes everything. This happened four times while writing these checks; the self-test
    caught it each time, but only because a probe happened to cover it.

    A pin that vanishes must fail loudly rather than pass vacuously.
    """
    return [Violation("COMMANDMENTS.baseline.toml", 0,
                      f"[kernel] has no '{k}' key. Either it was deleted, or it was appended below a "
                      f"[kernel.sub-table] header and TOML swallowed it into that table - in which case "
                      f"the check that reads it is silently passing everything. Plain keys must come "
                      f"BEFORE any sub-table.")
            for k in REQUIRED_PLAIN_KEYS if k not in pins] + [
        Violation("COMMANDMENTS.baseline.toml", 0,
                  f"[kernel] key '{k}' begins with '_'. Those are TEST SEAMS used by the probe corpus "
                  f"to feed a check synthetic source. A real baseline must never define one: it would "
                  f"let a check be fed something other than the code it is meant to read.")
        for k in pins if k.startswith("_")]


CHECKS = [
    dict(nature="rule", id="integrity-baseline", commandment="-",
         title="the baseline's own pins are readable",
         kind="custom", fn=check_baseline_shape,
         scope="COMMANDMENTS.baseline.toml, [kernel] plain keys",
         proves="no pin has silently vanished into a sub-table, where it would read as empty and "
                "therefore pass everything",
         does_not_prove="that the pins CONTAIN the right things - only that they exist to be read",
         probes=[
             dict(why="a vanished pin must be caught", pins={}, expect=True),
             dict(why="the real baseline must be readable", pins=None, expect=False),
         ]),
    dict(nature="record", id="I-syscalls", commandment="I", title="the syscall surface is pinned",
         kind="custom", fn=check_syscall_surface,
         scope="kernel/src/syscall/dispatch.rs, enum SyscallNumber",
         proves="no syscall exists that was not deliberately admitted to the kernel's surface",
         does_not_prove="that an admitted syscall is mechanism rather than policy - that is review",
         probes=[
             dict(why="a new syscall must be caught",
                  pins={"syscalls": {}}, expect=True),
             dict(why="the real surface, fully pinned, must pass",
                  pins=None, expect=False),
         ]),
    dict(nature="record", id="I-authorities", commandment="I", title="the kernel's own authorities are pinned",
         kind="custom", fn=check_kernel_authorities,
         scope="kernel/src/capability/mod.rs, well-known ResourceIds",
         proves="the kernel mints authority over nothing that was not deliberately admitted",
         does_not_prove="that an admitted authority is granted to the right services. That is "
                        "Commandment VII, and as of 2026-09-14 it IS built: `VII-service-grants` "
                        "pins each service's grant set. What stays unproven here is narrower and "
                        "worth keeping separate - that a PINNED grant is deserved, which is review",
         probes=[
             dict(why="a new kernel authority must be caught", pins={"authorities": {}}, expect=True),
             dict(why="the real, fully pinned authority set must pass", pins=None, expect=False),
         ]),
    dict(nature="record", id="I-kernel-deps", commandment="I", title="what the kernel links is pinned",
         kind="custom", fn=check_kernel_dependencies,
         scope="kernel/Cargo.toml, all [dependencies] blocks including target-gated ones",
         proves="no crate runs in ring 0 that was not deliberately admitted",
         does_not_prove="anything about what those crates DO. A pinned dependency is trusted code "
                        "inside the TCB that none of these checks read",
         probes=[
             dict(why="a new kernel dependency must be caught", pins={"dependencies": []}, expect=True),
             dict(why="the real, fully pinned dependency set must pass", pins=None, expect=False),
         ]),
    dict(nature="rule", id="I-kernel-spawns", commandment="I",
         title="the kernel spawns exactly one service, and it is the supervisor",
         kind="custom", fn=check_kernel_spawns,
         scope="every spawn_service_with_config(\"name\") in kernel/src",
         proves="the kernel initiates a spawn for no service but the pinned one",
         does_not_prove="that the exception is still WARRANTED. It is warranted by Commandment V "
                        "having nothing beneath the supervisor to restart it; if that ever changes, "
                        "this pin should shrink to nothing",
         probes=[
             dict(why="a second kernel-spawned service must be caught",
                  pins={"kernel_spawned_service": "supervisor",
                        "_spawn_src": 'spawn_service_with_config("supervisor", X); '
                                      'spawn_service_with_config("events", Y);'},
                  expect=True),
             dict(why="the supervisor alone must pass - the tree is clean since C1-1",
                  pins={"kernel_spawned_service": "supervisor",
                        "_spawn_src": 'spawn_service_with_config("supervisor", X);'},
                  expect=False),
             dict(why="a pin for a service nothing spawns must be caught",
                  pins={"kernel_spawned_service": "ghost"}, expect=True),
             dict(why="turning the pin back into a LIST must be refused - the shape is the policy",
                  pins={"kernel_spawned_services": ["supervisor"]}, expect=True),
             dict(why="any non-string shape must be refused for the same reason",
                  pins={"kernel_spawned_service": ["supervisor"]}, expect=True),
         ]),
    dict(nature="record", id="I-introspect", commandment="I", title="the InspectKernel query space is pinned",
         kind="custom", fn=check_introspect_queries,
         scope="kernel/src/syscall/dispatch.rs, handle_inspect_kernel query ids",
         proves="the kernel answers no introspection query that was not deliberately admitted",
         does_not_prove="that OTHER id-dispatching surfaces are pinned. Pins catch addition at the "
                        "surface they pin and miss growth inside it - this check exists because "
                        "InspectKernel grew a second dispatch table behind an already-pinned syscall",
         probes=[
             dict(why="a new introspection query must be caught",
                  pins={"introspect_queries": []}, expect=True),
             dict(why="a pinned query that no longer exists must be caught",
                  pins={"introspect_queries": list(range(0, 40))}, expect=True),
             dict(why="the real, fully pinned query space must pass", pins=None, expect=False),
         ]),
    dict(nature="record", id="I-features", commandment="I", title="kernel feature flags are pinned",
         kind="custom", fn=check_kernel_features,
         scope="kernel/Cargo.toml [features]",
         proves="no build configuration of the kernel exists that was not deliberately admitted",
         does_not_prove="what a feature DOES. A pinned feature can still gate a new responsibility - "
                        "that is what the other checks are for",
         probes=[
             dict(why="a new kernel feature must be caught", pins={"features": []}, expect=True),
             dict(why="the real, fully pinned feature set must pass", pins=None, expect=False),
         ]),
    dict(nature="debt", id="I-service-table", commandment="I",
         title="the kernel's per-service policy table is pinned",
         kind="custom", fn=check_kernel_service_table,
         scope="kernel/src/task/mod.rs, service_config entries",
         proves="the kernel's catalogue of userspace policy has not grown",
         does_not_prove="that ANY of it belongs there. This is recorded debt, not an allowance: the "
                        "target is one entry - the supervisor, which the kernel must bootstrap - with "
                        "every other service's policy owned by the supervisor and its image handed to "
                        "the Spawn syscall. 218 is the distance from that",
         probes=[
             dict(why="a new kernel service config must be caught",
                  pins={"service_configs": []}, expect=True),
             dict(why="the real, fully pinned service set must pass", pins=None, expect=False),
         ]),
    dict(nature="rule", id="I-responsibilities", commandment="I",
         title="the kernel has six responsibilities, and every module claims one",
         kind="custom", fn=check_kernel_responsibilities,
         scope="kernel/src/* against the six of 4.3 plus sanctioned support roles",
         proves="no top-level module serves something outside the six without saying so",
         does_not_prove="that a module's CLAIM is honest, or that a module serving one of the six "
                        "has not grown a second job inside itself",
         probes=[
             dict(why="a module claiming nothing must be caught",
                  pins={"module_responsibility": {}}, expect=True),
             dict(why="a SEVENTH responsibility appearing in the constitution must be caught",
                  pins={"_law": "### 4.3 Kernel Scope" + chr(10) + "".join(
                      "- R%d (x)" % i + chr(10) for i in range(7)) + "### 4.4 Kernel Anti-Scope"},
                  expect=True),
             dict(why="an unreadable section 4.3 must fail, not pass vacuously",
                  pins={"_law": "no scope section here"}, expect=True),
             dict(why="a module claiming something outside the six must be caught",
                  pins={"module_responsibility": {"memory": "filesystem"}}, expect=True),
             # RATCHETED 2026-08-25: C1-6 is CLOSED - every top-level kernel module now claims one
             # of the six. The probe below used to assert the opposite (four modules claiming
             # nothing), and it BROKE when the last of them was resolved, which is precisely what it
             # was built to do: an improvement must not slip past unrecorded any more than a
             # regression may. Flipping the expectation is what locks the gain in - from here, a
             # module that goes back to claiming nothing breaks this probe again, in the other
             # direction.
             dict(why="the real module set has NO unclaimed modules (C1-6 closed, and must stay closed)",
                  pins=None, expect=False),
         ]),
    dict(nature="rule", id="I-frozen-tables", commandment="I",
         title="the whitelists the kernel checks trust are ratcheted",
         kind="custom", fn=check_frozen_tables,
         scope="kernel_support_roles, arch_permitted_roles and contract_privileges against frozen copies here",
         proves="a sanctioned kernel role cannot be added, nor a privilege key unreconciled, by a baseline "
                "edit alone",
         does_not_prove="that an edit to both copies was argued for; that is review, 21",
         probes=[
             dict(why="a seventh responsibility entering as a support role must be caught",
                  pins={"kernel_support_roles": {"arch-layer": "", "syscall-entry": "", "boot-entry": "",
                                                 "kernel-log-floor": "", "invariants": "", "filesystem": ""}},
                  expect=True),
             dict(why="a peripheral role added to the arch whitelist must be caught",
                  pins={"arch_permitted_roles": sorted(FROZEN_ARCH_PERMITTED_ROLES) + ["storage"]},
                  expect=True),
             dict(why="a privilege key dropped from IV's map must be caught",
                  pins={"contract_privileges": {"service_control": "SERVICE_CONTROL"}}, expect=True),
             dict(why="the real tables match their frozen copies",
                  pins=None, expect=False),
         ]),
    dict(nature="record", id="I-arch-drivers", commandment="I", title="no peripheral device driver lives in the kernel",
         kind="custom", fn=check_arch_device_drivers,
         scope="every .rs under kernel/src/arch, by declared role",
         proves="no file under arch/ is an undeclared or peripheral-driver responsibility",
         does_not_prove="that a file's DECLARED role is its true one. A USB stack labelled 'timer' "
                        "passes this check and fails review - the role is a claim, made in a diff",
         probes=[
             dict(why="an unclassified arch file must be caught",
                  pins={"arch_roles": {}, "arch_permitted_roles": ["mmu"]}, expect=True),
             dict(why="a device-driver role must be caught",
                  pins={"arch_roles": {"arm/dwc2.rs": "usb-host-stack"},
                        "arch_permitted_roles": ["mmu"]}, expect=True),
             dict(why="a role pinned for a file that no longer exists must be caught",
                  pins={"arch_roles": {"x86_64/deleted.rs": "mmu"},
                        "arch_permitted_roles": ["mmu"]}, expect=True),
             # Flipped to False in arm32 slice 5, when arch/arm/dwc2.rs and arch/hid.rs were DELETED.
             # The probe used to assert those drivers existed; asserting reality means a probe goes red
             # when the code is FIXED, which is the right kind of red - it forces the expectation to be
             # updated in the same commit rather than the fix being invisible.
             dict(why="no peripheral driver remains in arch/ - both were deleted in arm32 slice 5",
                  pins=None, expect=False),
         ]),
    dict(nature="rule", id="X-user-vocabulary", commandment="X",
         title="the user-facing vocabulary and its documentation agree",
         kind="custom", fn=check_user_vocabulary,
         scope="utilities/*.md against the verbs the shell answers (help_block)",
         proves="no documented command is missing from the shell, no shell command is undocumented, "
                "and a spec that documents an ABSENCE stays true",
         does_not_prove="X itself. 'Place complexity in the layer that naturally owns it' is a "
                        "judgement about layers that no pattern reads; the kernel half of X is "
                        "enforced under Commandment I (responsibilities, drivers, syscalls, deps), "
                        "and what neither covers is written down in docs/x-residue.md rather than "
                        "implied to be covered",
         probes=[
             dict(why="a spec with no command must be caught",
                  pins={"utility_spec_aliases": {}, "utility_vocab_debt": []}, expect=True),
             dict(why="the real tree, with its aliases and debt, must pass", pins=None, expect=False),
         ]),
    dict(nature="rule", id="III-duplicate-constants", commandment="III",
         title="one fact, one place - no constant declared twice in a crate",
         kind="custom", fn=check_duplicate_constants,
         scope="module-level integer consts in kernel/src, sdk/rust/src and services, grouped by "
               "crate (each arch/<isa> its own)",
         proves="no module-level constant is stored twice inside one crate, in either shape: two "
                "copies of one fact (free to drift), or two facts under one name (unreadable)",
         does_not_prove="the commandment itself. 'Does this reduce to one source, and does that "
                        "source win' is undecidable; this catches its crudest instance only. It sees "
                        "no derived VIEW without a repair path, nothing non-integer, and nothing "
                        "duplicated across crates. Matching by VALUE instead was measured and "
                        "abandoned: 322 candidates at a threshold of 4096, essentially all "
                        "coincidence",
         probes=[
             dict(why="a stale debt entry must be caught",
                  pins={"duplicate_const_debt": ["kernel:NO_SUCH_CONSTANT_EXISTS"]}, expect=True),
             dict(why="the real debt list against the real tree must pass", pins=None, expect=False),
         ]),
    dict(nature="rule", id="IV-contract-authority", commandment="IV",
         title="a contract's claim of authority matches what is actually granted",
         kind="custom", fn=check_contract_authority,
         scope="every services/*/contracts/*.toml and examples/*/contracts/*.toml, against the grant "
               "set VII-service-grants reads",
         proves="no contract claims an authority nothing grants (which fails SILENTLY at runtime), "
                "and no service holds a reconcilable authority its contract does not declare",
         does_not_prove="anything about hw_mmio / hw_pci_* / hw_interrupt. A driver's interrupt "
                        "vector is resolved from its DEVICE CLASS by the arch seam, so the contract's "
                        "number and the grant are different kinds of fact and pretending to reconcile "
                        "them would be the very thing this check exists to catch. Nor does it cover "
                        "INTROSPECT, REBOOT and GPIO, which have no contract key and ride the "
                        "supervisor's spawn request (13.6)",
         probes=[
             dict(why="a contract claiming authority it is not granted must be caught",
                  pins={"contract_privileges": {"log_write": "SERVICE_CONTROL"}}, expect=True),
             dict(why="the real map against the real tree must pass", pins=None, expect=False),
         ]),
    dict(nature="rule", id="IX-stdlib-delegates", commandment="IX",
         title="the library a service delegates recovery to must actually recover",
         kind="custom", fn=lambda check, pins: check_stdlib_delegates_reacquire(pins),
         scope="stdlib/rust/src/call.rs, whenever `reacquire_api` credits it",
         proves="that crediting the standard library with a reacquisition path is not a hole. "
                "`IX-peer-reacquire` passes a service for CALLING `gs::call`; this is what makes "
                "that credit mean something, by holding the callee to the same rule",
         does_not_prove="that the retry is reached on every path a caller might take, nor that the "
                        "caller handles the error it gets back",
         probes=[
             dict(why="the real library against the real tree must pass", pins=None, expect=False),
             dict(why="a library that stopped reacquiring must be caught",
                  pins={"reacquire_api": ["nothing_that_appears_in_the_file"]}, expect=True),
             dict(why="a credited `gs::cap::reacquire` whose body reaches no listed API must be caught",
                  pins={"reacquire_api": ["reacquire_cap", "gs::cap::reacquire"]}, expect=True),
         ]),
    dict(nature="rule", id="IX-peer-reacquire", commandment="IX",
         title="a service that sends to a peer can reacquire it after the peer restarts",
         kind="custom", fn=check_peer_reacquire,
         scope="every spawned service with a `peer:` grant, against its own services/<name>/src",
         proves="no service holds a send cap it has no way to refresh - which matters because every "
                "peer is restartable, chaos kills them all, and a stale cap fails SILENTLY",
         does_not_prove="that an existing path is CORRECT. A reacquire must be driven by `Err` (the "
                        "send failed) and never by `Ok(None)` (a deadline), and this cannot see the "
                        "difference. Nor does it look at what the dead instance handed over - a "
                        "socket id, a file cap, a cached view - which is paragraph two of the "
                        "commandment and reaches no pattern",
         probes=[
             dict(why="a service with no recovery path must be caught",
                  pins={"reacquire_api": []}, expect=True),
             dict(why="the real API list against the real tree must pass", pins=None, expect=False),
         ]),
    dict(nature="rule", id="VII-service-grants", commandment="VII",
         title="what each service may reach is pinned, not just that it has a name",
         kind="custom", fn=check_service_grants,
         scope="services/supervisor/src/main.rs IMAGES rows and BUILTIN contracts, and kernel/src/task/mod.rs "
               "service_privileges / service_hw / service_config authority fields",
         proves="no service's reach - privilege bits, send peers, device class, routed IRQ lines, the "
                "console keyboard, the right to re-delegate - widens without being pinned deliberately",
         does_not_prove="that a pinned grant is DESERVED (that is review, and 6.4 / SEC-2 are where "
                        "those arguments live), nor anything about authority a service obtains at "
                        "RUNTIME through an embedded-cap transfer, which is the capability model "
                        "working as designed",
         probes=[
             dict(why="a widened grant must be caught", pins={"service_grants": {}}, expect=True),
             dict(why="the real, fully pinned grant set must pass", pins=None, expect=False),
         ]),
    dict(nature="rule", id="II-chaos-exclusions", commandment="II",
         title="nothing escapes Maximum Carnage but chaos's own apparatus",
         kind="custom", fn=check_chaos_exclusions,
         scope="services/chaos/src/main.rs - is_transient() against chaos's own spawn calls",
         proves="nothing is excluded from the storm except chaos itself and what chaos spawns, with "
                "no setting anywhere that could widen it",
         does_not_prove="that chaos was ever RUN, or passed. That is the runtime half of this "
                        "Commandment and it is not built: `chaos max-carnage` is still an operator's "
                        "good intentions rather than a gate with a threshold",
         probes=[
             dict(why="a service chaos neither is nor spawns must be caught",
                  pins={"_src": 'fn is_transient(name: &str) -> bool {\n    name == "observe"\n}\nfn go() { ctx.spawn("mem-pressure"); }\n'}, expect=True),
             dict(why="chaos excluding itself is the instrument, not an escape",
                  pins={"_src": 'fn is_transient(name: &str) -> bool {\n    name == "chaos"\n}\nfn go() { ctx.spawn("mem-pressure"); }\n'}, expect=False),
             dict(why="what chaos SPAWNS is its ammunition, derived not declared",
                  pins={"_src": 'fn is_transient(name: &str) -> bool {\n    name == "mem-pressure"\n}\nfn go() { ctx.spawn("mem-pressure"); }\n'}, expect=False),
             dict(why="excluding something it no longer spawns must be caught - the permission "
                      "evaporates on its own",
                  pins={"_src": 'fn is_transient(name: &str) -> bool {\n    name == "mem-pressure"\n}\nfn go() { ctx.spawn("something-else"); }\n'}, expect=True),
             dict(why="a chaos that spawns nothing cannot have its apparatus derived - a failure, "
                      "never a pass",
                  pins={"_src": 'fn is_transient(name: &str) -> bool {\n    name == "chaos"\n}\n'}, expect=True),
             dict(why="an unfindable is_transient must fail, not pass vacuously",
                  pins={"_src": 'fn go() { ctx.spawn("mem-pressure"); }\n'}, expect=True),
         ]),
    dict(nature="rule", id="V-managed-watched", commandment="V",
         title="a managed service must be watched for its own death",
         kind="custom", fn=check_managed_watched,
         scope="supervisor MANAGED -> is_watched -> SPAWN_FLAG_WATCHED -> the kernel's per-task record -> "
               "the death path's notification and restart count",
         proves="every service the supervisor manages is spawned watched, and the kernel reports and counts "
                "exactly the deaths of watched tasks, with no list of service names of its own",
         does_not_prove="that the supervisor MANAGES everything it should - a service absent from MANAGED is "
                        "invisible to this check, which is how `dwc2` once hid (C5-1)",
         probes=[
             dict(why="a fully wired chain must pass",
                  pins={"_managed_src": "const MANAGED: [&str; 2] = [\"fs\", \"time\"];\nfn is_watched(name: &str) -> bool {\n    MANAGED.contains(&name)\n}\nfn spawn() { req.flags = flags | if is_watched(name) { SPAWN_FLAG_WATCHED } else { 0 }; }\nfn on_death() { if !name.is_empty() && is_watched(name) { log_fmt(\"{} died, restarting\") } }", "_notify_src": "if task_watched(slot) || task_name == \"supervisor\" { bump_name_restart(task_name); } if task_watched(slot) { ipc::names::lookup(\"supervisor\") }", "_flag_src": "req.flags & SPAWN_FLAG_WATCHED != 0, set_task_watched(task_slot, watched);"},
                  expect=False),
             dict(why="is_watched that does not answer from MANAGED must be caught",
                  pins={"_managed_src": "const MANAGED: [&str; 2] = [\"fs\", \"time\"];\nfn is_watched(name: &str) -> bool {\n    MANAGED.contains(&name)\n}\nfn spawn() { req.flags = flags | if is_watched(name) { SPAWN_FLAG_WATCHED } else { 0 }; }\nfn on_death() { if !name.is_empty() && is_watched(name) { log_fmt(\"{} died, restarting\") } }".replace("MANAGED.contains(&name)", "name == \"fs\""),
                        "_notify_src": "if task_watched(slot) || task_name == \"supervisor\" { bump_name_restart(task_name); } if task_watched(slot) { ipc::names::lookup(\"supervisor\") }", "_flag_src": "req.flags & SPAWN_FLAG_WATCHED != 0, set_task_watched(task_slot, watched);"}, expect=True),
             dict(why="is_watched that EXCLUDES a managed service with `&&` must be caught (backlog/90 E2)",
                  pins={"_managed_src": "const MANAGED: [&str; 2] = [\"fs\", \"time\"];\nfn is_watched(name: &str) -> bool {\n    MANAGED.contains(&name)\n}\nfn spawn() { req.flags = flags | if is_watched(name) { SPAWN_FLAG_WATCHED } else { 0 }; }\nfn on_death() { if !name.is_empty() && is_watched(name) { log_fmt(\"{} died, restarting\") } }".replace("MANAGED.contains(&name)", "MANAGED.contains(&name) && name != \"fs\""),
                        "_notify_src": "if task_watched(slot) || task_name == \"supervisor\" { bump_name_restart(task_name); } if task_watched(slot) { ipc::names::lookup(\"supervisor\") }", "_flag_src": "req.flags & SPAWN_FLAG_WATCHED != 0, set_task_watched(task_slot, watched);"}, expect=True),
             dict(why="is_watched that ADDS a name with `||` widens the set and must pass",
                  pins={"_managed_src": "const MANAGED: [&str; 2] = [\"fs\", \"time\"];\nfn is_watched(name: &str) -> bool {\n    MANAGED.contains(&name)\n}\nfn spawn() { req.flags = flags | if is_watched(name) { SPAWN_FLAG_WATCHED } else { 0 }; }\nfn on_death() { if !name.is_empty() && is_watched(name) { log_fmt(\"{} died, restarting\") } }".replace("MANAGED.contains(&name)", "MANAGED.contains(&name) || name == \"counter\""),
                        "_notify_src": "if task_watched(slot) || task_name == \"supervisor\" { bump_name_restart(task_name); } if task_watched(slot) { ipc::names::lookup(\"supervisor\") }", "_flag_src": "req.flags & SPAWN_FLAG_WATCHED != 0, set_task_watched(task_slot, watched);"}, expect=False),
             dict(why="a spawn request that never sets the flag must be caught",
                  pins={"_managed_src": "const MANAGED: [&str; 2] = [\"fs\", \"time\"];\nfn is_watched(name: &str) -> bool {\n    MANAGED.contains(&name)\n}\nfn spawn() { req.flags = flags | if is_watched(name) { SPAWN_FLAG_WATCHED } else { 0 }; }\nfn on_death() { if !name.is_empty() && is_watched(name) { log_fmt(\"{} died, restarting\") } }".replace("SPAWN_FLAG_WATCHED", "0"),
                        "_notify_src": "if task_watched(slot) || task_name == \"supervisor\" { bump_name_restart(task_name); } if task_watched(slot) { ipc::names::lookup(\"supervisor\") }", "_flag_src": "req.flags & SPAWN_FLAG_WATCHED != 0, set_task_watched(task_slot, watched);"}, expect=True),
             dict(why="a syscall that drops the flag must be caught",
                  pins={"_managed_src": "const MANAGED: [&str; 2] = [\"fs\", \"time\"];\nfn is_watched(name: &str) -> bool {\n    MANAGED.contains(&name)\n}\nfn spawn() { req.flags = flags | if is_watched(name) { SPAWN_FLAG_WATCHED } else { 0 }; }\nfn on_death() { if !name.is_empty() && is_watched(name) { log_fmt(\"{} died, restarting\") } }", "_notify_src": "if task_watched(slot) || task_name == \"supervisor\" { bump_name_restart(task_name); } if task_watched(slot) { ipc::names::lookup(\"supervisor\") }",
                        "_flag_src": "set_task_watched(task_slot, watched);"}, expect=True),
             dict(why="a restart count not guarded by the record must be caught",
                  pins={"_managed_src": "const MANAGED: [&str; 2] = [\"fs\", \"time\"];\nfn is_watched(name: &str) -> bool {\n    MANAGED.contains(&name)\n}\nfn spawn() { req.flags = flags | if is_watched(name) { SPAWN_FLAG_WATCHED } else { 0 }; }\nfn on_death() { if !name.is_empty() && is_watched(name) { log_fmt(\"{} died, restarting\") } }", "_flag_src": "req.flags & SPAWN_FLAG_WATCHED != 0, set_task_watched(task_slot, watched);",
                        "_notify_src": "bump_name_restart(task_name); if task_watched(slot) { ipc::names::lookup(x) }"},
                  expect=True),
             dict(why="a NAME LIST coming back into the death path must be caught",
                  pins={"_managed_src": "const MANAGED: [&str; 2] = [\"fs\", \"time\"];\nfn is_watched(name: &str) -> bool {\n    MANAGED.contains(&name)\n}\nfn spawn() { req.flags = flags | if is_watched(name) { SPAWN_FLAG_WATCHED } else { 0 }; }\nfn on_death() { if !name.is_empty() && is_watched(name) { log_fmt(\"{} died, restarting\") } }", "_flag_src": "req.flags & SPAWN_FLAG_WATCHED != 0, set_task_watched(task_slot, watched);",
                        "_notify_src": "if task_watched(slot) || task_name == \"supervisor\" { bump_name_restart(task_name); } if task_watched(slot) { ipc::names::lookup(\"supervisor\") }" + ' if matches!(task_name, "fs" | "time") { x() }'},
                  expect=True),
             dict(why="an unfindable MANAGED must fail, not pass vacuously",
                  pins={"_managed_src": "fn main() {}", "_notify_src": "if task_watched(slot) || task_name == \"supervisor\" { bump_name_restart(task_name); } if task_watched(slot) { ipc::names::lookup(\"supervisor\") }", "_flag_src": "req.flags & SPAWN_FLAG_WATCHED != 0, set_task_watched(task_slot, watched);"},
                  expect=True),
             dict(why="a death handler that does not answer from is_watched must be caught",
                  pins={"_managed_src": "const MANAGED: [&str; 2] = [\"fs\", \"time\"];\nfn is_watched(name: &str) -> bool {\n    MANAGED.contains(&name)\n}\nfn spawn() { req.flags = flags | if is_watched(name) { SPAWN_FLAG_WATCHED } else { 0 }; }\nfn on_death() { if !name.is_empty() && is_watched(name) { log_fmt(\"{} died, restarting\") } }".replace("is_watched(name) { log_fmt", "name == \"fs\" { log_fmt"),
                        "_notify_src": "if task_watched(slot) || task_name == \"supervisor\" { bump_name_restart(task_name); } if task_watched(slot) { ipc::names::lookup(\"supervisor\") }", "_flag_src": "req.flags & SPAWN_FLAG_WATCHED != 0, set_task_watched(task_slot, watched);"}, expect=True),
             dict(why="per-service death arms coming back must be caught",
                  pins={"_managed_src": "const MANAGED: [&str; 2] = [\"fs\", \"time\"];\nfn is_watched(name: &str) -> bool {\n    MANAGED.contains(&name)\n}\nfn spawn() { req.flags = flags | if is_watched(name) { SPAWN_FLAG_WATCHED } else { 0 }; }\nfn on_death() { if !name.is_empty() && is_watched(name) { log_fmt(\"{} died, restarting\") } }" + "\n    \"fs\" => {\n        ctx.log(\"supervisor: fs died, restarting\");",
                        "_notify_src": "if task_watched(slot) || task_name == \"supervisor\" { bump_name_restart(task_name); } if task_watched(slot) { ipc::names::lookup(\"supervisor\") }", "_flag_src": "req.flags & SPAWN_FLAG_WATCHED != 0, set_task_watched(task_slot, watched);"}, expect=True),
             dict(why="the real tree must pass",
                  pins={}, expect=False),
         ]),
    dict(nature="rule", id="V-no-panic", commandment="V", title="no service may halt the machine",
         kind="source", dirs=["services"],
         exclude=[dict(glob="build.rs",
                       reason="host build scripts: they run on the developer's machine at build time, "
                              "never on GodspeedOS, so a panic there correctly fails the build")],
         # The assert family panics at runtime too (backlog/90 E2). `runtime_only` skips what never runs on
         # GodspeedOS - `const _: () = assert!(..)`, which fails the BUILD, and `#[cfg(test)]` modules - so a
         # compile-time assertion stays the good pattern it is. `debug_assert*` is compiled out of the
         # release builds the boards run, and is left to review.
         pattern=r"\.unwrap\(\)|\.expect\(|(^|[^a-z_])panic!|todo!|unimplemented!|unreachable!"
                 r"|(^|[^a-z_])assert(_eq|_ne)?!",
         runtime_only=True,
         fix="a service must never halt the machine: return a loud error instead "
             "(unwrap_or / unwrap_or_else / let-else / an explicit match)",
         proves="no service contains a construct that panics by design",
         does_not_prove="that a service cannot HANG, which is the other half of the Rule Above The "
                        "Rules and needs the runtime dependency matrix",
         probes=[
             dict(why="unwrap must be caught", code="let x = foo.unwrap();", expect=True),
             dict(why="expect must be caught", code='let x = foo.expect("no");', expect=True),
             dict(why="panic! must be caught", code='panic!("dead");', expect=True),
             dict(why="todo! must be caught", code="todo!();", expect=True),
             dict(why="unreachable! must be caught", code="unreachable!();", expect=True),
             dict(why="unimplemented! must be caught", code="unimplemented!();", expect=True),
             dict(why="unwrap_or is the FIX, never a violation",
                  code="let x = foo.unwrap_or(0);", expect=False),
             dict(why="unwrap_or_else is the FIX, never a violation",
                  code="let x = foo.unwrap_or_else(|| 0);", expect=False),
             dict(why="let-else is the FIX, never a violation",
                  code="let Some(x) = foo else { return };", expect=False),
             dict(why="a comment explaining the rule is not a violation of it",
                  code="// never call .unwrap() in a service", expect=False),
             dict(why="a runtime assert! panics too (backlog/90 E2)", code="assert!(n < MAX);", expect=True),
             dict(why="assert_eq! likewise", code="assert_eq!(a, b);", expect=True),
             dict(why="a deref assignment is code, not a block comment (backlog/90 E2)",
                  code="*slot = next.unwrap();", expect=True),
             dict(why="a block comment's `* text` line is still a comment",
                  code=" * never call .unwrap() here", expect=False),
         ]),
    dict(nature="rule", id="VI-static-mut", commandment="VI", title="no unowned global mutable state in services",
         kind="source", dirs=["services"],
         exclude=[dict(glob="build.rs", reason="host build scripts, as above")],
         # `static mut` is the OBSOLETE spelling. The modern idiom for global mutable state carries no
         # `mut` keyword at all - `static X: AtomicU8`, a static lock, a static UnsafeCell - and
         # Invariant 9 forbids UNOWNED GLOBAL MUTABLE STATE, not a keyword. Matching only `static mut`
         # caught the form nobody writes any more and missed the one everybody does: a check
         # satisfiable without the property being true, which is the failure the honesty rule names.
         # WIDENED 2026-10-26 (backlog/90 E2): the type may be PATH-QUALIFIED
         # (`core::sync::atomic::AtomicBool`, which is how `fs` wrote four of them and how this missed
         # them), an ARRAY of one (`[AtomicU8; N]`), and the item `pub(crate)`.
         pattern=r"\bstatic\s+mut\b|^\s*(?:pub(?:\([a-z]+\))?\s+)?static\s+[A-Z_][A-Z0-9_]*\s*:\s*\[?\s*"
                 r"(?:[A-Za-z_][A-Za-z0-9_]*::)*(?:Atomic|SpinLock|Mutex|RwLock|UnsafeCell|Cell|RefCell|OnceCell)",
         debt_pin="static_state_debt",
         debt_key=r"static\s+(?:mut\s+)?([A-Z_][A-Z0-9_]*)",
         fix="unowned global mutable state: give it an owner, or pass it explicitly",
         proves="no service holds unowned global mutable state in any of its spellings - "
                "`static mut`, an atomic static, a static lock, a static cell",
         does_not_prove="that state is owned by the RIGHT service, or that two services hold two "
                        "irreducible copies of one truth (Commandment III)",
         probes=[
             dict(why="static mut must be caught", code="static mut COUNT: u32 = 0;", expect=True),
             dict(why="an ATOMIC static is global mutable state too - no `mut` keyword in sight",
                  code="static FS_TAG: AtomicU8 = AtomicU8::new(0);", expect=True),
             dict(why="a static lock is the same thing wearing a different type",
                  code="static T: SpinLock<u32> = SpinLock::new(0);", expect=True),
             dict(why="a static UnsafeCell likewise",
                  code="static C: UnsafeCell<u32> = UnsafeCell::new(0);", expect=True),
             dict(why="a PATH-QUALIFIED atomic is the same state (how `fs` wrote four; backlog/90 E2)",
                  code="static LATCH: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);",
                  expect=True),
             dict(why="an ARRAY of atomics likewise",
                  code="static SLOTS: [AtomicU8; 8] = [const { AtomicU8::new(0) }; 8];", expect=True),
             dict(why="`pub(crate)` does not make it owned",
                  code="pub(crate) static N: AtomicU32 = AtomicU32::new(0);", expect=True),
             dict(why="an immutable static is fine", code="static COUNT: u32 = 0;", expect=False),
             dict(why="a const is fine", code="const COUNT: u32 = 0;", expect=False),
         ]),

    dict(nature="rule", id="I-irq-lock", commandment="I",
         title="a lock held in interrupt code masks interrupts",
         kind="source",
         dirs=["kernel/src/interrupt", "kernel/src/arch/arm/irq.rs",
               "kernel/src/arch/aarch64/exceptions.rs", "kernel/src/arch/x86_64/interrupts.rs",
               "kernel/src/arch/riscv64/trap.rs", "kernel/src/arch/riscv64/plic.rs"],
         # A spinlock is NOT reentrant. A hold taken with a plain `lock()` stays preemptible, so the
         # interrupt can fire on the SAME core mid-hold and spin forever on a lock that core already
         # owns. The core keeps taking interrupts and makes no progress - which is precisely what the
         # liveness watchdog reports, and precisely how it reads: like a scheduler fault, nowhere near
         # the lock that caused it.
         #
         # This is scoped to the files that ARE interrupt handling, so it needs no call graph and has
         # no false positives: everything here runs in, or is called from, an ISR. Elsewhere a plain
         # `lock()` is fine and this says nothing about it.
         #
         # Written because it happened twice. `arch/arm/irq.rs::HIRES` deadlocked a 1754-round soak,
         # and `interrupt/route.rs::IRQ_TABLE` was found carrying the identical bug the moment this
         # check was drafted - read from the ISR, written from a syscall, unmasked on both sides.
         # `log.rs` has stated the rule in a comment since long before either.
         pattern=r"\.lock\(\)",
         fix="a lock held in interrupt code must mask interrupts: use `lock_irq()`, or wrap the hold "
             "in `smp::without_interrupts`. A plain `lock()` here is a same-core self-deadlock.",
         proves="no lock is held unmasked in the kernel's interrupt-handling files",
         does_not_prove="that a lock held elsewhere is safe from an ISR that reaches it through a "
                        "call chain this check cannot see - the scope is the files, not the graph",
         probes=[
             dict(why="a plain lock in interrupt code is the deadlock", code="let g = T.lock();", expect=True),
             dict(why="lock_irq is the fix", code="let g = T.lock_irq();", expect=False),
             dict(why="an unrelated call is not a lock", code="let g = t.locked();", expect=False),
         ]),
]

# What the checks above do NOT cover, per commandment. Printed on EVERY report so the gap cannot be
# forgotten. Each line names the part left to a human - most commandments now have a check, and none
# is covered whole, so a commandment with a check is listed here too, for its uncovered half.
#
# Rewritten 2026-10-10 (backlog/fixed/80 T4). The list said IV, V, VII and IX were "not built" while
# IV-contract-authority, V-managed-watched, V-no-panic, VII-service-grants and two IX checks ran on
# every build, and the summary line counted the `-` of `integrity-baseline` as a commandment, so it
# said 10/10 mechanised with VIII uncovered.
UNMECHANISED = [
    ("II", "runtime - half built", "Chaos. Who is EXCLUDED from the storm is pinned (II-chaos-exclusions); "
                                   "whether the storm was ever run and passed is not. `chaos max-carnage` "
                                   "needs to become a gate with a threshold, not an operator's good "
                                   "intentions."),
    ("III", "judgment - half built", "One irreducible truth. A constant declared twice in a crate is caught "
                                     "(III-duplicate-constants); whether a stored value is a derived view or "
                                     "a second truth is a design question: does it reduce to one source, and "
                                     "does that source win?"),
    ("IV", "static - half built", "Contracts. IV-contract-authority reconciles a contract's claimed authority "
                                  "with what is granted, and scripts/contract_check.py its peers, memory and "
                                  "core; neither proves a binary uses only what it declares (CLAUDE.md 13.4)."),
    ("V", "runtime - half built", "Restartable. Watched and not halting are checked (V-managed-watched, "
                                  "V-no-panic); a service must also not HANG - kill each dependency and "
                                  "assert every caller still answers."),
    ("VII", "static - half built", "Ambient authority. What each service may reach is pinned "
                                   "(VII-service-grants); that every capability-taking syscall validates a "
                                   "capability before acting is reviewed, not checked."),
    ("VIII", "static heuristic, not built", "Wait on truth. NO CHECK. A bound expressed in ITERATIONS rather "
                                            "than a clock, and a sleep in a loop whose exit never "
                                            "reads the thing awaited."),
    ("IX", "runtime - half built", "Recovery. That a peer can be reacquired, and that the library a service "
                                   "leans on recovers, is checked (IX-peer-reacquire, IX-stdlib-delegates); "
                                   "that recovery WORKS needs it run. If it cannot be tested, it does not exist."),
    ("X", "judgment - half built", "Complexity in the layer that owns it. The user vocabulary is checked "
                                   "(X-user-vocabulary); where complexity belongs is not a machine's call."),
]


def covered_commandments():
    """The commandments at least one check covers. `-` is a check of the baseline itself, not a
    commandment, and counting it is how this said 10/10 with VIII uncovered."""
    return {c["commandment"] for c in CHECKS} - {"-"}


def run_check(check, pins):
    return scan_source(check, pins) if check["kind"] == "source" else check["fn"](check, pins)


# --------------------------------------------------------------------------------------------------

def load_baseline():
    import toml_compat as tomllib  # tomllib on 3.11+, the subset parser below it (README: 3.8)
    if not os.path.exists(BASELINE):
        return {}, []
    try:
        with open(BASELINE, "rb") as f:
            data = tomllib.load(f)
    except tomllib.TOMLDecodeError as e:
        # Malformed baseline. It already fails safe - a crash exits non-zero and the build stops - but a
        # Python traceback is not a designed message, and this file is read under pressure by someone
        # trying to get a build through. Say what is wrong and where.
        print(f"{RED}{BOLD}COMMANDMENTS.baseline.toml is not valid TOML{OFF}: {e}")
        print("  Every check reads this file. Until it parses, nothing can be verified - which is a "
              "failure, never a pass.")
        sys.exit(1)
    return data.get("kernel", {}), data.get("exemption", [])


def apply_baseline(check_id, viols, exemptions):
    """Return (unexcused, ratchet_errors). The baseline may only ever shrink."""
    by_path = {}
    for v in viols:
        by_path.setdefault(v.path, []).append(v)

    unexcused, ratchet = [], []
    for ex in [e for e in exemptions if e.get("check") == check_id]:
        path, count = ex.get("path", ""), int(ex.get("count", 0))
        if not ex.get("amendment") or "TODO" in str(ex.get("reason", "TODO")):
            ratchet.append(f"{check_id} {path}: an exemption must cite a CLAUDE.md amendment that "
                           f"already accepts this, and give a real reason. If nothing accepts it, "
                           f"fix the violation or amend the constitution deliberately.")
            continue
        actual = len(by_path.get(path, []))
        if actual == 0:
            ratchet.append(f"{check_id} {path}: STALE exemption, nothing matches it. Delete the "
                           f"entry - the debt is paid.")
        elif actual < count:
            ratchet.append(f"{check_id} {path}: {actual} violations remain but the baseline allows "
                           f"{count}. Lower it to {actual}: a baseline not tightened when the debt "
                           f"shrinks rots into a permanent exemption.")

    for path, vs in by_path.items():
        allowed = max([int(e.get("count", 0)) for e in exemptions
                       if e.get("check") == check_id and e.get("path") == path
                       and e.get("amendment")] or [0])
        if len(vs) > allowed:
            unexcused.extend(vs[allowed:] if allowed else vs)
    return unexcused, ratchet


def selftest():
    """Prove every check still fires. A guard never observed firing is not evidence."""
    print(f"\n{BOLD}COMMANDMENT CHECKS - self-test{OFF}")
    print(f"{DIM}  Known-bad code each check must catch, and known-good code it must not.{OFF}\n")
    failed = 0
    for c in CHECKS:
        for p in c["probes"]:
            if c["kind"] == "source":
                rx = re.compile(c["pattern"])
                sk = re.compile(c["skip"]) if c.get("skip") else None
                got = matches_line(p["code"], rx, sk)
            else:
                pins, _ = load_baseline()
                got = bool(c["fn"](c, p["pins"] if p["pins"] is not None else pins))
            ok = (got == p["expect"])
            failed += 0 if ok else 1
            mark = f"{GREEN}ok{OFF}" if ok else f"{RED}BROKEN{OFF}"
            print(f"  {mark:<18} {c['id']:<14} {p['why']}")
            if not ok:
                print(f"      {RED}this check no longer does what it claims. Was it weakened?{OFF}")
    total = sum(len(c["probes"]) for c in CHECKS)

    # The TOML this file reads must parse the same on every supported Python. 3.11+ has `tomllib`;
    # below it `toml_compat` falls back to a parser for the subset these files use, and a hand parser
    # is only right until somebody writes a construct it lacks. So where both exist they must agree on
    # every file this script reads - and a contract using new TOML fails HERE, on the developer's
    # 3.11+, before it can mislead a build on 3.8.
    import toml_compat
    tomls = [BASELINE] + [os.path.join(ROOT, rel) for rel, _caps in _contracts().values()]
    disagree = toml_compat.self_check(sorted(set(tomls)))
    total += 1
    if disagree is None:
        print(f"  {DIM}--{OFF}                 toml           no tomllib on this Python: the subset parser IS "
              f"the reader, so there is nothing to compare it with")
    elif disagree:
        failed += 1
        for p, why in disagree:
            print(f"  {RED}BROKEN{OFF}             toml           {os.path.relpath(p, ROOT)}: {why}")
        print(f"      {RED}scripts/toml_compat.py would read this wrong on Python 3.8-3.10. Extend the "
              f"parser, or keep the file inside its subset.{OFF}")
    else:
        print(f"  {GREEN}ok{OFF}                 toml           the 3.8 fallback reads all {len(set(tomls))} TOML "
              f"file(s) exactly as tomllib does")
    if failed:
        print(f"\n{RED}{BOLD}  {failed}/{total} probes BROKEN - the enforcement layer is damaged.{OFF}")
        print(f"  A weakened check is worse than no check: it reports PASS over code it stopped "
              f"looking at.\n")
        return 1
    print(f"\n{GREEN}  {total}/{total} probes pass - every check still fires.{OFF}\n")
    return 0


def report(pins, exemptions):
    print(f"\n{BOLD}THE TEN COMMANDMENTS OF GODSPEED - mechanical enforcement{OFF}\n")
    for c in CHECKS:
        unexcused, ratchet = apply_baseline(c["id"], run_check(c, pins), exemptions)
        n = len(unexcused) + len(ratchet)
        mark = f"{GREEN}PASS{OFF}" if n == 0 else f"{RED}FAIL ({n}){OFF}"
        print(f"  {c['commandment']:>4}  {c['id']:<20} [{c['nature']:<6}] {mark}  {c['title']}")
        if c["kind"] == "source":
            inc, exc = files_in_scope(c)
            print(f"        scanned:     {len(inc)} files in {', '.join(c['dirs'])}")
            for e in c.get("exclude", []):
                print(f"        EXCLUDED:    {exc} x {e['glob']} - {e['reason']}")
        else:
            print(f"        scanned:     {c['scope']}")
        print(f"        proves:      {c['proves']}")
        print(f"        DOES NOT:    {c['does_not_prove']}")
        print()
    kinds = {}
    for c in CHECKS:
        kinds[c["nature"]] = kinds.get(c["nature"], 0) + 1
    print(f"  {BOLD}What the numbers in these checks MEAN - they are not all the same claim:{OFF}")
    print(f"    {BOLD}rule{OFF}    ({kinds.get('rule', 0)})  a fixed truth. Any deviation is a FAILURE. "
          f"§4.3 says six responsibilities; the kernel spawns exactly one service; nothing escapes Chaos.")
    # Read from the baseline, never typed in: these said 49 syscalls and 218 service configs long
    # after the pins held 54 and 1 (backlog/fixed/80 T4).
    nsys = len(pins.get("syscalls", {}))
    nconf = len(pins.get("service_configs", []))
    print(f"    {BOLD}record{OFF}  ({kinds.get('record', 0)})  a snapshot, NOT an endorsement. {nsys} syscalls "
          f"is not a claim that {nsys} is right - only that the next one must be deliberate. A pass here "
          f"means UNCHANGED, never correctly-sized.")
    print(f"    {BOLD}debt{OFF}    ({kinds.get('debt', 0)})  a distance from where it should be, which may "
          f"only shrink. {nconf} kernel service config(s) against a target of one." + chr(10))
    print(f"  {BOLD}Not mechanised - human review, every time:{OFF}")
    for num, bucket, why in UNMECHANISED:
        print(f"  {num:>4}  {DIM}[{bucket}]{OFF} {why}")
    covered = covered_commandments()
    missing = [n for n in ("I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X") if n not in covered]
    print(f"\n  {len(CHECKS)} checks touch {len(covered)} of 10 commandments (none for: "
          f"{', '.join(missing) or '-'}), and cover none of them whole. A green build does not claim "
          f"otherwise.\n")


def main():
    if "--selftest" in sys.argv:
        return selftest()
    pins, exemptions = load_baseline()
    if "--report" in sys.argv:
        report(pins, exemptions)
        return 0

    failures, ratchets = [], []
    for c in CHECKS:
        unexcused, ratchet = apply_baseline(c["id"], run_check(c, pins), exemptions)
        failures += [(c, v) for v in unexcused]
        ratchets += ratchet

    if not failures and not ratchets:
        covered = covered_commandments()
        print(f"{GREEN}commandments: {len(CHECKS)} checks pass{OFF} "
              f"({len(covered)}/10 have a check, none whole; {len(UNMECHANISED)} need human review "
              f"for what is left - see --report)")
        return 0

    print(f"\n{RED}{BOLD}{'=' * 94}{OFF}")
    print(f"{RED}{BOLD}  COMMANDMENT VIOLATION - the build stops here{OFF}")
    print(f"{RED}{BOLD}{'=' * 94}{OFF}\n")
    for c, v in failures:
        where = f"{v.path}:{v.line}" if v.line else v.path
        print(f"  {BOLD}Commandment {c['commandment']}{OFF} - {c['title']}")
        print(f"    {where}")
        print(f"    {v.detail}\n")
    for r in ratchets:
        print(f"  {YELLOW}{BOLD}baseline{OFF}  {r}\n")
    print("  COMMANDMENTS.md is the law; docs/anti-patterns.md has the correct pattern.")
    print("  An exemption is legitimate ONLY if a CLAUDE.md amendment already accepts it.\n")
    return 1


if __name__ == "__main__":
    sys.exit(main())
