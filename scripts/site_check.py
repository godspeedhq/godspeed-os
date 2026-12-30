#!/usr/bin/env python3
"""Hold the five HAND-WRITTEN site pages to the repository they describe.

WHY THIS EXISTS. 83 of the site's 89 pages (2026-10-09, `SUMMARY.md` among the other six) are
`{{#include}}` views of real files, so they cannot drift - that is the whole design, and it works.
Five pages have no source to be a view of:

    introduction.md   the front door
    gallery.md        captures of the running system
    services.md       the service catalogue, with diagrams
    utilities.md      the index of every utility
    stdlib.md         the standard library's front door (points at /api and the design report)

Those five are prose someone wrote, and prose someone wrote is prose that goes stale. The question
asked was whether they could be GENERATED instead. Mostly they should not be: the spec files carry
inconsistent headers (`# Utility Spec: observe` in one, `# trace - what the kernel is doing` in the
next), so a generated table would have to invent its own descriptions, and generated prose would be
worse writing than what is there.

What CAN be mechanised is the part that actually rots: whether the pages still describe the system
that exists. A missing row for a new utility, a service that gained a peer, a page that quietly
became hand-written. So this checks facts and completeness, and leaves the writing alone.

Exit 0 when the five pages match the repository, 1 otherwise.
"""

import glob
import io
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SITE = os.path.join(ROOT, "website", "src")


def read(path):
    try:
        return io.open(path, encoding="utf-8", errors="ignore").read()
    except OSError:
        return ""


def expected_hand_written():
    """The pages with no source to be a view of. ONE definition, read by the check and by the
    report, so a page added to the set cannot leave the summary line saying the old number."""
    return {
        "introduction.md",   # the front door
        "gallery.md",        # captures of the running system
        "services.md",       # the service catalogue, with diagrams
        "utilities.md",      # the index of every utility
        # The standard library's front door. Hand-written because it is not a view of any ONE
        # file: it points at the rustdoc under /api (generated from the crate, not from docs/)
        # and at the design report, and shows the shortest program that does something. An
        # `{{#include}}` of stdlib-design.md would put a DESIGN REPORT in front of someone who
        # came to write a program - which is what backlog/fixed/45 and the Stranger Test (22.7) are
        # about.
        "stdlib.md",
    }


def check_standalone_inventory():
    """A NEW hand-written page is a decision, not an accident - so it has to be admitted here.

    Without this, someone adds a page, writes it by hand because that is easiest, and the site
    quietly grows a second copy of something. The four below were each a deliberate choice.
    """
    expected = expected_hand_written()
    found = set()
    for p in glob.glob(os.path.join(SITE, "**", "*.md"), recursive=True):
        rel = os.path.relpath(p, SITE).replace(os.sep, "/")
        if rel == "SUMMARY.md":
            continue
        if "{{#include" not in read(p):
            found.add(rel)
    out = []
    for extra in sorted(found - expected):
        out.append("new HAND-WRITTEN page '%s' - make it an `{{#include}}` of a real file, or add it "
                   "to the expected set in this script with a reason" % extra)
    for gone in sorted(expected - found):
        out.append("'%s' is no longer hand-written (good) - drop it from the expected set here" % gone)
    return out


def check_intro_counts():
    """The introduction states how many pages are views and how many are hand-written.

    It states them because a reader deserves to know which pages can drift - but a stated count is
    itself a thing that drifts, so it is checked here rather than trusted. Written as words
    ("Seventy of its seventy-four"), which reads better and is no harder to verify.
    """
    WORDS = {"sixty": 60, "seventy": 70, "seventy-four": 74, "seventy-three": 73,
             "seventy-five": 75, "sixty-nine": 69, "seventy-one": 71, "three": 3,
             "seventy-two": 72, "seventy-six": 76, "seventy-seven": 77,
             "seventy-eight": 78, "seventy-nine": 79, "eighty": 80,
             "eighty-one": 81, "eighty-two": 82, "eighty-three": 83,
             "eighty-four": 84, "eighty-five": 85, "eighty-six": 86,
             "eighty-seven": 87, "eighty-eight": 88, "eighty-nine": 89,
             "ninety": 90, "ninety-one": 91, "ninety-two": 92, "ninety-three": 93,
             "ninety-four": 94, "ninety-five": 95, "ninety-six": 96, "ninety-seven": 97,
             "ninety-eight": 98, "ninety-nine": 99, "four": 4, "five": 5}
    page = read(os.path.join(SITE, "introduction.md"))
    total = inc = 0
    for p in glob.glob(os.path.join(SITE, "**", "*.md"), recursive=True):
        if os.path.basename(p) == "SUMMARY.md":
            continue
        total += 1
        if "{{#include" in read(p):
            inc += 1

    # READ THE SENTENCE, do not substring-search for the words. The first version of this check
    # asked `"seventy" in page`, which is TRUE even when the page says "Sixty of its seventy-four" -
    # because "seventy-four" contains "seventy". It passed on a deliberately broken claim, which is
    # the one failure mode a check must not have.
    m = re.search(r"([A-Za-z0-9-]+) of its ([A-Za-z0-9-]+) pages", page, re.I)
    if not m:
        return ["introduction.md no longer states the page split ('N of its M pages') - either "
                "restore it or drop this check; it must not silently pass"]
    # In words below a hundred, in digits above.
    said_inc, said_total = (int(g) if g.isdigit() else WORDS.get(g.lower()) for g in m.groups())
    out = []
    if said_inc is None or said_total is None:
        out.append("introduction.md says '%s of its %s pages' and this check cannot read one of "
                   "those numerals - add it to WORDS here" % (m.group(1), m.group(2)))
        return out
    if said_inc != inc:
        out.append("introduction.md says %d pages are views; %d actually are" % (said_inc, inc))
    if said_total != total:
        out.append("introduction.md says there are %d pages; there are %d" % (said_total, total))
    hand = total - inc
    # DERIVED from the count, not hard-coded against it. This read `\bfour exceptions\b` with a
    # literal `hand != 4` beside it, so adding a fifth hand-written page meant editing the
    # checker to agree with the page - and a gate you edit to match the thing it checks has
    # stopped being a gate. Now the expected word falls out of the number.
    spelled = {2: "two", 3: "three", 4: "four", 5: "five", 6: "six", 7: "seven", 8: "eight"}
    word = spelled.get(hand)
    if word is None or not re.search(r"\b%s exceptions\b" % word, page, re.I):
        out.append("introduction.md should call out '%s exceptions'; %d pages are hand-written"
                   % (word or hand, hand))
    return out


def check_utilities_index():
    """Every utility spec has a row, every row has a spec, and every row is PUBLISHED.

    The third clause is the one that was missing: a row can link a page that `SUMMARY.md`
    does not list, which mdBook silently does not render. See the note inline.
    """
    page = read(os.path.join(SITE, "utilities.md"))
    if not page:
        return ["website/src/utilities.md is missing"]
    linked = set(re.findall(r"\]\(utilities/([a-z0-9_-]+)\.md\)", page))
    specs = set()
    for p in glob.glob(os.path.join(ROOT, "utilities", "[0-9]*.md")):
        specs.add(re.sub(r"^[0-9]+_", "", os.path.basename(p)[:-3]))
    out = []
    for missing in sorted(specs - linked):
        out.append("utilities.md has NO ROW for `%s` (utilities/*_%s.md exists)" % (missing, missing))
    for extra in sorted(linked - specs):
        out.append("utilities.md links `%s`, which has no spec under utilities/" % extra)

    # AND THE PAGE MUST ACTUALLY BE PUBLISHED. `SUMMARY.md` is the only file mdBook reads to decide
    # what to render, so a row linking a page SUMMARY does not list is a dead link on the live site -
    # not a broken build, not a warning, a 404 for readers while every gate stays green.
    #
    # This is exactly how `seal`, `tcp` and `serve` shipped unrendered for up to twelve days, and it
    # had happened before: commit `eb01c860`, "the `background` utility was never published to the
    # site". Fixed by hand that time, with nothing added to catch the third occurrence.
    summary = read(os.path.join(SITE, "SUMMARY.md"))
    if not summary:
        out.append("website/src/SUMMARY.md is missing - mdBook renders nothing without it")
        return out
    published = set(re.findall(r"\]\(utilities/([a-z0-9_-]+)\.md\)", summary))
    for unpublished in sorted(linked - published):
        out.append("utilities.md links `utilities/%s.md` but SUMMARY.md does not list it - "
                   "mdBook will not render it and the link 404s on the site" % unpublished)
    for orphan in sorted(published - linked):
        out.append("SUMMARY.md publishes `utilities/%s.md` but utilities.md has no row for it - "
                   "the page is unreachable from the index a reader browses" % orphan)
    return out


def check_services_peers():
    """`**Peers:**` on the services page must match the contract's `ipc_send`.

    Checked in one direction only: every name the PAGE claims must really be a declared peer. The
    reverse would fire on prose that legitimately summarises (`net-stack` -> `nic-driver`), and a
    check with false alarms gets switched off.
    """
    page = read(os.path.join(SITE, "services.md"))
    out = []
    section = []
    for line in page.split("\n"):
        if line.startswith("### "):
            # A heading may cover SEVERAL services - `### `nic-driver` and `net-stack`` is one
            # section about the network, and its Peers line describes the pair. Reading only the
            # first name made this script's own first run produce three false alarms, all of them
            # correct prose. Take every name in the heading and accept a peer declared by any of
            # them; a check with false alarms gets switched off, which is worse than no check.
            section = re.findall(r"`([a-z0-9-]+)`", line)
            continue
        m = re.match(r"^\*\*Peers:\*\* (.+)$", line)
        if not m or not section:
            continue
        claimed = set(re.findall(r"`([a-z0-9-]+)`", m.group(1)))
        declared = set()
        seen_contract = False
        for svc in section:
            contract = read(os.path.join(ROOT, "services", svc, "contracts", svc + ".toml"))
            if not contract:
                continue
            seen_contract = True
            cm = re.search(r"ipc_send\s*=\s*\[([^\]]*)\]", contract)
            if cm:
                declared |= set(re.findall(r'"([a-z0-9-]+)"', cm.group(1)))
            declared.add(svc)   # a combined section naming its own subjects is not a peer claim
        if not seen_contract:
            continue
        # `supervisor` reaches every service by spawning it, and a driver's own hardware peer may be
        # named in prose; neither is an `ipc_send` entry, and neither is wrong.
        for name in sorted(claimed - declared - {"supervisor"}):
            if os.path.isdir(os.path.join(ROOT, "services", name)):
                out.append("services.md says `%s` has peer `%s`, but no contract in that section "
                           "declares it" % ("/".join(section), name))
    return out


def check_services_covered():
    """A service the supervisor manages should be on the page describing the services."""
    page = read(os.path.join(SITE, "services.md"))
    sup = read(os.path.join(ROOT, "services", "supervisor", "src", "main.rs"))
    # FROM THE SUPERVISOR'S ROSTER. This read the kernel's restart list, which is gone: the supervisor
    # now tells the kernel which tasks to watch (`SPAWN_FLAG_WATCHED`, from `MANAGED`), so `MANAGED` is
    # the one list (docs/audio.md, "No service names in the kernel"). Comments are stripped first - a
    # prose semicolon inside the array once truncated a parse of it - and the match runs to the `];`,
    # not a fixed length: a fixed length once let this check pass while reading nothing.
    code = re.sub(r"//[^\n]*", "", sup)
    m = re.search(r"const MANAGED:\s*\[&str;[^\]]*\]\s*=\s*\[(.*?)\]\s*;", code, re.S)
    if not m or not re.findall(r'"([a-z0-9-]+)"', m.group(1)):
        return ["site_check: cannot find a non-empty `const MANAGED` in services/supervisor/src/main.rs "
                "- refusing to call a check passed that read nothing"]
    managed = set(re.findall(r'"([a-z0-9-]+)"', m.group(1)))
    managed -= {"counter", "supervisor"}          # a test service, and the page's own subject
    out = ["services.md does not mention `%s`, which the supervisor manages (`MANAGED`)"
           % n for n in sorted(managed) if "`%s`" % n not in page]

    # AND FROM ITS IMAGE TABLES. The page says it is written from `IMAGES`, and checking `MANAGED`
    # alone let five programs the supervisor starts on demand - `ask`, `godspeed-pm`, `copier`,
    # `chaos`, `observe` - go unmentioned, `godspeed-pm` among them, the package manager two releases
    # were about. A row is required when its program is a crate under `services/`; the rows for
    # `examples/` crates are the test suites' worked examples, and a row sharing another's binary
    # under a second name (`ask-net`, `observe-now`) has no crate of its own. Both are told apart by
    # the tree, not by a list kept here.
    rows = []
    # `BUILTIN` too (2026-12-04): a driver that moved to its contract is still a program it starts.
    # (`USB_IMAGES` too, until its last row moved to `BUILTIN` on 2026-12-06.)
    for table in ("IMAGES", "BUILTIN"):
        t = re.search(r"const %s:[^=]*=\s*&\[(.*?)\n\];" % table, code, re.S)
        if not t:
            return out + ["site_check: cannot find `const %s` in services/supervisor/src/main.rs - "
                          "refusing to call a check passed that read nothing" % table]
        rows += re.findall(r'\(\s*"([a-z0-9-]+)",\s*[A-Z0-9_]+_ELF', t.group(1))
    if not rows:
        return out + ["site_check: the supervisor's image tables have no rows this could read"]
    for name in sorted(set(rows) - managed - {"supervisor"}):
        if os.path.isdir(os.path.join(ROOT, "services", name)) and "`%s`" % name not in page:
            out.append("services.md does not mention `%s`, which the supervisor can start (`IMAGES`)"
                       % name)
    return out


def main():
    problems = []
    for fn in (check_standalone_inventory, check_intro_counts, check_utilities_index,
               check_services_peers, check_services_covered):
        problems += fn()

    if not problems:
        print("site: the %d hand-written pages match the repository "
              "(utility index complete, service peers and coverage agree)"
              % len(expected_hand_written()))
        return 0

    print("site: %d hand-written page(s) no longer match the repository\n" % len(problems))
    for p in problems:
        print("  %s" % p)
    print("\nThese %d pages have no source to be a view of, so nothing else catches them."
          % len(expected_hand_written()))
    return 1


if __name__ == "__main__":
    sys.exit(main())
