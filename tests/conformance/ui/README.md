<!-- SPDX-License-Identifier: GPL-2.0-only -->
# tests/conformance/ui/

What a gate PRINTS when it fires. `commandments_redteam.py` proves a rule can fail; these cases prove the message
is good enough for a stranger to act on (CLAUDE.md 22.7: "A gate that fires with an unhelpful message is a
finding, not a pass"). The shape is rustc's UI tests: each `.case` file holds a deliberate violation and the exact
diagnostic `conform` must render for it.

```
py scripts/conform.py --selftest     # plant each case, run its checker, diff the render against `expect`
py scripts/conform.py --gallery      # regenerate tests/conformance/GALLERY.md from the same cases
```

## The case format

```
# target: examples/00-hello/src/main.rs
# mode: append
# checker: scripts/comment_symbol_check.py
# why: one line on what this case tests and why it is realistic
--- plant ---
<the text to plant>
--- expect ---
<the exact rendered diagnostic, or the single word NOTHING>
```

`mode` is `append`, `write` (the whole file), `create` (a new file, deleted after) or `replace` (the plant is the
old text, a `--- with ---` line, then the new; the old text must occur exactly once). A case touching several files
uses repeated `--- plant: <path> [mode] ---` blocks instead of `# target:` and `# mode:`. `NOTHING` asserts the
checker stays quiet, which matters as much: a gate must be quiet in the right places.

## Rules

- **A case is one `.case` file**, so the checkers it provokes do not scan it (only `line_ending_check.py` reads
  every tracked text file, and `.gitattributes` pins `*.case` to LF), and a reviewer sees the violation and its
  message together in one diff.
- **Bytes a plant needs are declared as `\uXXXX`**, never written literally: an em-dash, or a carriage return as
  `\u000d`. The file's own line endings are normalised, so a case cannot depend on who checked the tree out.
- **`--selftest` is safe on a dirty tree**: it refuses to plant into a file with uncommitted changes, restores
  byte for byte from memory rather than from git, and restores in a `finally`.
- **Write realistic cases.** A placeholder nobody would type produces an obviously fine message; the plausible
  break is the one whose message must carry the reason. Paste the `expect` block from a real run only after
  deciding a stranger could act on it: the golden file defends a judgement, it cannot make one.
