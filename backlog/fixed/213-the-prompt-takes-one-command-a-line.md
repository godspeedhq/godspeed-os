# 213. The prompt takes one command a line

**Status: CLOSED 2026-12-30 - built, and tried on the T630.** Recorded the same day. In a script `;` ends a statement as a newline does (`docs/scripting.md`, `utilities/33_run.md`). At the prompt a line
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

## What was built

`classify_typed` hands a line with a `;` outside quotes to the language, by the rule a statement ends by in a script. Tab completes a command's name after a
`;` as after a `|`. `docs/scripting.md` section 14 has the rule and its limits.

```text
gsh> read /nope; echo after
read: not found: /nope
after
gsh> read /nope; if result == FileNotFound { echo missed }
read: not found: /nope
missed
gsh> echo "one; two"
one; two
```

**`q` did not end the line everywhere.** The first build stopped `shutdown; echo went-on` at the countdown, cancelled the shutdown and went on. The line learnt of
a `q` only from the command's watch, and ten places in the shell read the key in a loop of their own: `shutdown` and `reboot`, `ping`, the sound commands,
`wifi scan`, `churn`, a pipe waiting for its reader among them. Each now marks the command as left (`ShellCtx::quits`), and the line looks at the mark between
its parts. It is not the watch's own mark, which would refuse the request such a command still makes to end tidily. A script has gained the same.

```text
gsh> shutdown; echo WRONG
shutdown in 3s   [q] quit   [b] background
shutdown: cancelled
stopped at your request - the statements after this point did not run
```

## What was checked

- On the T630: two commands, one after a failure, `result`, empty parts, a `;` at the end, quotes, an unclosed quote (the `;` stays text), `q` in `shutdown`,
  `ping`, `wait` and `drives check`, an app (`edit`) in the middle of a line, and the next command after it was left.
- `run`, `selfcheck`, the library commands and `session` are refused in a line of several, as in a script, and the line goes on.
- `osdev test files` holds the cases a machine can type.
- `restart shell; echo lost` on the T630: the new prompt comes and the rest is lost. The shell says that it restarts, not that a part of the line was dropped;
  the guide does.
- Not tried on hardware: a line from a remote login, which goes through the same classifier.

`&&` and a dot were weighed again and not taken: `&&` promises "only if that worked", and a dot is the current folder.
