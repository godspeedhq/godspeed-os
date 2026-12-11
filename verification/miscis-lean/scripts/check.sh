#!/bin/bash
# The whole MISCIS-Lean check, as CI runs it (.github/workflows/verify-miscis.yml):
#   1. build every model file, proof and test;
#   2. refuse a `sorry`, an `admit` or a declared `axiom` anywhere in the sources;
#   3. print each milestone theorem's axioms, and refuse any outside the accepted list (docs/assumptions.md).
# Run from anywhere: bash verification/miscis-lean/scripts/check.sh
set -u
cd "$(dirname "$0")/.." || exit 2
export PATH="$HOME/.elan/bin:$PATH"

echo "== build"
lake build || { echo "FAIL: the Lean build failed"; exit 1; }

echo "== placeholders"
if grep -rnwE 'sorry|admit' MISCIS MISCIS.lean Tests Tests.lean Audit.lean; then
  echo "FAIL: a proof placeholder is in the sources"; exit 1
fi
if grep -rnE '^\s*axiom\s' MISCIS MISCIS.lean Tests Tests.lean Audit.lean; then
  echo "FAIL: a declared axiom is in the sources"; exit 1
fi
echo "none"

echo "== axioms"
out=$(lake env lean Audit.lean 2>&1) || { echo "$out"; echo "FAIL: the axiom audit did not run"; exit 1; }
echo "$out"
# The accepted foundations (docs/assumptions.md): propositional extensionality, the axiom of choice, quotient
# soundness - the three every ordinary Lean proof uses. Anything else fails: `sorryAx` (an unfinished proof),
# `Lean.ofReduceBool` (trusts the compiler), or an axiom someone declared.
# Count every audited theorem, including one that rests on no axiom at all (Lean prints that differently).
n=$(echo "$out" | grep -cE "depends on axioms|does not depend on any axioms")
[ "$n" -ge 211 ] || { echo "FAIL: expected 211 audited theorems, found $n"; exit 1; }
extra=$(echo "$out" | grep -o 'depends on axioms: \[.*\]' | sed 's/.*\[//; s/\]//' | tr ',' ' ' \
        | xargs -n1 | grep -vxE 'propext|Classical\.choice|Quot\.sound' | sort -u)
if [ -n "$extra" ]; then
  echo "FAIL: a theorem rests on an axiom outside the accepted list: $extra"; exit 1
fi
echo "OK: $n theorems, no axiom beyond propext, Classical.choice and Quot.sound"
