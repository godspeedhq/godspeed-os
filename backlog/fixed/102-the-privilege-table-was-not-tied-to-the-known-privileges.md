# 102. The kernel's privilege table was not tied to the privileges it knows

**Status: FIXED (2026-12-11),** `ff0fae8d`. A latent defect, never reached: found while closing the
`PrivsOK` row of MISCIS-Lean's refinement table (`verification/miscis-lean/docs/refinement.md`), not by
a failure. Recorded after the fact at the operator's request.

## The defect

`task::privileges_caller_lacks` refuses a privilege bit outside `privbits::KNOWN` as unknown, then asks
the caller to hold the resource that each requested bit's row names. Nothing tied the rows to `KNOWN`. A
privilege added to `KNOWN` without a row would have passed a spawn request's check unexamined: ambient
authority (CLAUDE.md 3.1), through an edit that looks complete.

## The fix

The 12 rows moved unchanged, in the same order, to a module const `PRIVILEGE_CHECKS`, which the function
walks as before. A const assertion, evaluated by every kernel build, requires that:

- each row is one bit;
- no two rows share a bit or a resource;
- the rows together are exactly `KNOWN`;
- every `SUPERVISOR_DELEGATABLE` pair is the row for its bit, so a privilege is checked against the
  resource it is minted as.

## Evidence

Four mutants, each through the real kernel build (the host `--lib` build does not compile
`task/mod.rs`), each failing with its own message: an extra `KNOWN` bit, a shared bit, a shared
resource, and a mismatched delegatable pair. QEMU: identity 24/24, adversarial 17/17. Behaviour is
unchanged; only an edit that would have broken the rule now fails to build.
