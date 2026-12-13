# 125. `main` does not require the code owner's review

**Status: OPEN (2026-12-13).** The operator's to do: a repository setting on GitHub, not a change to the tree.

## What is wrong

`.github/CODEOWNERS` (backlog/fixed/124) names `bjo004` as owner of the core and the tools, so GitHub asks for
that review on a pull request that touches them. It only asks. `main` has no branch protection, so a pull request
can be merged without the review:

```
$ gh api repos/godspeedhq/godspeed-os/branches/main/protection
{"message":"Branch not protected", ... "status":"404"}
```

So the review-by-direction rule in `CONTRIBUTING.md` (a looser tool gets the core's scrutiny) is held by
whoever merges remembering it, not by the repository.

## What is ruled out

- **Doing it from this session.** It changes who can merge to `main`, which is the operator's decision, and is
  done in the repository's settings.
- **Requiring the review with no bypass.** GitHub does not let an author approve their own pull request, and
  `bjo004` is the one owner and the one collaborator. With no bypass, the owner could not merge their own work.

## The next step

On GitHub, `godspeedhq/godspeed-os`, Settings, protect `main` (a branch protection rule or a ruleset):

1. Require a pull request before merging, with review from Code Owners.
2. Let repository administrators bypass it, so the owner's own pull requests can still be merged. A bypass is
   recorded on the pull request, so it stays visible.
3. Check it took: `gh api repos/godspeedhq/godspeed-os/branches/main/protection` no longer answers 404 (for a
   ruleset, `gh api repos/godspeedhq/godspeed-os/rules/branches/main` lists the rule).

When a second maintainer joins, add them to `CODEOWNERS` for the paths they review, and the bypass can narrow.
