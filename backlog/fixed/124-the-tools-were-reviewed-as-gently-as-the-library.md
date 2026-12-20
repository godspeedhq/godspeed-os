# 124. The tools were reviewed as gently as the library

**Status: FIXED (2026-12-13).** Raised by the operator the same day: a contribution to the tools around
GodspeedOS should be scrutinised more, because those tools keep its integrity.

## What is wrong

`CONTRIBUTING.md` reviews a change by layer. `scripts/` shared a row with `gs` and was reviewed "careful", below
the core's "extra scrutiny". The other tools had no row at all: `osdev/` (its `EXTRA_CHECKS` and the test specs),
`verification/` (the invariant registry, MISCIS-Lean, its test map), the Kani, Creusot and host-IPC tests,
`tests/conformance/`, `.github/` and every baseline file. No `CODEOWNERS` existed, so nothing asked for a review by
path.

That ranks them backwards. A kernel bug usually fails loudly: a panic, an identity test, a board that does not
boot. A tool that stops noticing still passes, and nothing says it stopped, while it stands in front of every
change after it. The most dangerous edits are the smallest: one baseline line, one widened exemption, one checker
taken out of `EXTRA_CHECKS`.

## What is ruled out

- **Every tool change as slow as a kernel change.** The project asks contributors to strengthen gates. A stricter
  gate fails loudly when it is wrong (a false positive blocks a build), so it does not need the core's pace.

## The fix

Review the tools by direction, and name them all.

## Done

On `feat/registry-address`, `4aa29573`:

- **`CONTRIBUTING.md`**: `gs` and the tools are separate rows. The tools row lists every path above. A change that
  makes a tool stricter, with mutants showing it refuses what it was written to refuse, is reviewed carefully. A
  change that makes one looser gets the core's scrutiny and a written reason: a baseline that grows, an exemption
  widened, a checker out of `EXTRA_CHECKS`, a mutant, test spec, theorem or `Audit.lean` line removed, a vaguer
  diagnostic. A new paragraph: a looser gate and the code it would have refused go in separate pull requests; a
  new gate with the fix for what it found is fine.
- **`.github/CODEOWNERS`**: the core and the tools by path, owned by `bjo004`, the repository's one collaborator,
  so GitHub asks for that review on a pull request that touches them.

**Not covered**, as decided by the operator:

- **A gate that compares** the baselines and `EXTRA_CHECKS` against the base branch and fails on growth without a
  recorded reason. Left until this branch is on `main`, since a comparison made before then would trip on this
  branch's own growth. Until it exists, the direction rule is held by review alone.
- **Enforcement on GitHub** (backlog/125, the operator's). `main` has no branch protection, so `CODEOWNERS` requests a review and does not
  require one. Requiring it is a repository setting ("Require review from Code Owners"); with one owner it would
  also need an administrator's bypass for the owner's own pull requests, since GitHub does not let an author
  approve their own.
