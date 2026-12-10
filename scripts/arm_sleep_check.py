#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""D40's regression test: on ARMv7, no short sleep ends before its time.

A `Sleep` under 10 ms on ARMv7 used to block once and return, and a wake left pending by anything else ended the
next one at once, so two short sleeps in a row gave one of the asked time and one of none (backlog/90 D40,
MISCIS-Lean's `Wake.sleep`). dwc2 measures sixteen back-to-back sleeps of 125, 500 and 2000 us at bring-up, and two
again later on a quiet system, and logs the minimum of each. This boots the release ARMv7 kernel in QEMU
(`scripts/arm_run.py`) and fails if any minimum is below what was asked, or if the measurements are missing.

Before the fix the minimum was 31 us for both 125 and 2000 us; after it, 815 and 2834 us in QEMU. The check is a
lower bound only: a late wake is a latency question, not this defect.

Like the build's checkers it first runs its rule against canned lines (one from before the fix, one after), so a
parser that matches nothing cannot pass.

Run by hand (it needs QEMU and about a minute): py scripts/arm_sleep_check.py [--no-build] [--secs 40]
"""
import argparse
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LOG = os.path.join(ROOT, "build", "arm_serial.log")
LINE = re.compile(r"dwc2-svc: (QUIET )?sleep (\d+) us -> min (\d+) us")
# The bring-up sweep's three durations; the quiet ones are extra.
WANT = {125, 500, 2000}


def judge(text):
    """(problems, measurements) for a serial log."""
    seen = [(bool(q), int(w), int(m)) for q, w, m in LINE.findall(text)]
    bad = [f"{'quiet ' if q else ''}sleep {w} us ended after {m} us" for q, w, m in seen if m < w]
    missing = WANT - {w for q, w, _ in seen if not q}
    if missing:
        bad.append("no bring-up measurement for " + ", ".join(f"{w} us" for w in sorted(missing)))
    return bad, seen


def self_test():
    before = ("dwc2-svc: sleep 125 us -> min 31 us, mean 9 us, MAX 9 us\n"
              "dwc2-svc: sleep 500 us -> min 31 us, mean 9 us, MAX 9 us\n"
              "dwc2-svc: sleep 2000 us -> min 31 us, mean 9 us, MAX 9 us\n")
    after = ("dwc2-svc: sleep 125 us -> min 815 us, mean 9 us, MAX 9 us\n"
             "dwc2-svc: sleep 500 us -> min 900 us, mean 9 us, MAX 9 us\n"
             "dwc2-svc: sleep 2000 us -> min 2834 us, mean 9 us, MAX 9 us\n")
    problems = []
    if len(judge(before)[0]) != 3:
        problems.append("the rule does not fail the kernel before the fix")
    if judge(after)[0]:
        problems.append("the rule fails the kernel after the fix")
    if not judge("")[0]:
        problems.append("the rule passes a log with no measurement")
    return problems


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--no-build", action="store_true", help="boot the release kernel already built")
    ap.add_argument("--secs", type=float, default=40.0)
    args = ap.parse_args()

    dead = self_test()
    for d in dead:
        print(f"ARM SLEEP (self-test): {d}")
    if dead:
        return 1

    if not args.no_build:
        r = subprocess.run([sys.executable, os.path.join(ROOT, "scripts", "arm_build.py"), "--release"],
                           cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.STDOUT)
        if r.returncode:
            print("ARM SLEEP: scripts/arm_build.py --release failed")
            return 1
    if os.path.exists(LOG):
        os.remove(LOG)  # never judge a previous boot's log
    subprocess.run([sys.executable, os.path.join(ROOT, "scripts", "arm_run.py"), "--secs", str(args.secs)],
                   cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.STDOUT)
    if not os.path.exists(LOG):
        print(f"ARM SLEEP: QEMU wrote no serial log ({LOG})")
        return 1
    bad, seen = judge(open(LOG, encoding="utf-8", errors="replace").read())
    for q, w, m in seen:
        print(f"  {'quiet ' if q else ''}sleep {w} us -> min {m} us")
    for b in bad:
        print(f"ARM SLEEP: {b}")
    if bad:
        print("A short sleep ended early: backlog/90 D40 is back (handle_sleep, hires_pending).")
        return 1
    print(f"arm sleep: {len(seen)} measurements, none ended before its time (D40)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
