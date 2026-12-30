# 213. The prompt takes one command a line

**Status: OPEN - recorded 2026-12-30.** In a script `;` ends a statement as a newline does (`docs/scripting.md`, `utilities/33_run.md`). At the prompt a line
that begins with a command is one command, so the `;` goes to it as text:

```text
gsh> echo one; echo two
one; echo two
```

So a step and the wait after it, `restart net-stack` and then `wait 12`, are two lines typed one after the other, or a script.

## What to build

A `;` outside quotes separates commands at the prompt, with the meaning it has in a script. `classify_typed` in `services/shell` already hands a line to the
language when it begins with a language word, and the language already splits on `;`: a line with an unquoted `;` goes the same way.

- **`;` means "and then", not "and if that worked".** A script goes on after a command that failed, and tells at the end. The prompt must not differ, or a line
  copied from one to the other changes its meaning.
- **"Only if that worked" is there already**, once such a line is the language's: `restart net-stack; if result == Ok { wait 12 }`. No `&&`: it would be a second
  way to say it, and it brings `||` and the question of which binds first. If the long form proves a nuisance in use, a word is to be weighed then.
- **`[q]` ends the whole line**, not the one command of it that is running.
- **A line that means a `;` as text must quote it**, as in a script: `echo "one; two"`.

## To check when it is built

- A command that asks a question (`y`), one that opens an app (`edit`) and one that can go on in the background (`drives check`), each in the middle of a line.
- `restart shell` in a line: the rest is lost with the shell, and is said to be.
- One command sent by a remote login goes through the same classifier, so it gains this too.
- What the run prints: each command's own output and no summary, as for a line of the language typed today.
- An unclosed quote, an empty piece (`;;`), and a `;` inside a pipe's text argument.
