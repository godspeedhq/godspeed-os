# 123. The section 22 tests and the Lean proofs are not mapped to each other

**Status: OPEN (2026-12-13).** Asked for by the operator the same day: can the seven test categories (identity,
property, fuzz, stress, performance, adversarial, chaos) be proved in Lean too?

## What is wrong

CLAUDE.md 22 lists seven categories of tests, each a claim about the kernel. MISCIS-Lean proves 291 theorems about
a model of it. Neither says which of the other's claims it covers. The invariant registry
(`verification/invariants/registry.md`) cites eight property tests and nine adversarial ones beside its rows,
but no list says, test by test, "this claim is also proved, by these theorems" or "this claim is out of the
model's reach, because ...". So a reader cannot tell a test with a proof behind it from one with only its runs,
and nobody can see which tests are still worth proving.

## What is ruled out

- **Replacing a test with a proof.** A proof is about the model; whether the model is the Rust is
  source-reviewed (`verification/miscis-lean/docs/limitations.md`). A test runs the real binary on an emulator
  or a board. They are different evidence and the registry already keeps their words apart.
- **Four categories as Lean work.** Fuzz claims the real kernel never panics on any input: that is about the
  implementation (Kani and Creusot's ground), not a model. Stress is drift over hours, performance is cycle
  counts, chaos is degraded hardware (an AP that does not start, a lost timer interrupt): none is a property of
  the model. They stay tests, and the map says so with that reason.

## What could be proved

Three categories state universal claims, which is what Lean proves:

- **Property (P1-P10)**: each is a "for every input" claim. The registry already names theorems beside P1-P4 and
  P7-P10; P5 (every live endpoint has one owner) and P6 (queue bounds) are to be checked against the model.
- **Adversarial (A1-A18)**: the model's threat is already "any task makes any call with any arguments". The
  capability attacks are in reach: A1, A2, A4, A9, A10, A11-A13, A17, A18. A3 and A6 (resource exhaustion), A7
  (timing), A8 (preemption), A14 and A15 (CPU faults) and A16 (a deadline's time) are partly or wholly outside it.
- **Identity (Tests 1-15)**: Tests 2, 3B, 4, 5, 6B, 9B, 10B, 11, 14 and 15 state capability, generation or
  restart claims the model has; Tests 1, 7, 8, 12 and 13 are about boot, memory limits, the timer, an IOMMU and a
  disk, which it does not.

## The next step

1. A map, `verification/miscis-lean/docs/test-map.md`: one row per section 22 test ID, naming the theorems that
   prove its claim in the model, or the reason none can.
2. A gate in `osdev`'s build: every test ID in `osdev/src/validator.rs` and CLAUDE.md 22 has a row, every theorem
   a row names is in `Audit.lean`'s axiom audit, and a row may not say "proved" without one.
3. The rows that are in reach but unproved become the proof work, one theorem per test, each with a `Tests/`
   example showing it is not vacuous, as backlog/fixed/121 did.
