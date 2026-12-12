# 105. The gsh language runs only in a script, not at the prompt

**Status: OPEN (2026-12-12).** Opened at the operator's request, on `feat/prompt-language`. The decisions
below are the operator's, taken on the recommendations recorded with them.

## What happens

The gsh language (`docs/scripting.md`: `let`, `if`, `for`, `loop`, `switch`, `fn`, `import`, `$( )`) is
complete, but only `run`, `selfcheck` and the library commands reach the interpreter (`run_lines` in
`services/shell/src/main.rs`). A line typed at `gsh>` goes to `execute`, which runs one command. So
`loop { ping count 1 192.168.11.1; if !wait 60 { break } }` answers `unknown: loop` at the prompt, and a
`$name` typed there is passed on as the literal text `$name`. Found when a soak instruction for
`backlog/64` told the operator to type exactly that loop.

A POSIX shell runs its language at its prompt (`while ...; do ...; done` works typed), so a person arriving
from one expects the same; and the language being script-only means trying a construct needs a file.

## Rejected: a `gsh "..."` command

It was proposed and turned down. Anything worth putting in a loop has quotes or a `$( )` inside it, so the
argument needs quotes inside quotes (the reason `sh -c '...'` is awkward), and it is a second way in to
what the prompt should already do (§26.4). POSIX's `sh -c` exists to start a NEW shell, not to reach the
language from its own prompt.

## The design

1. **A language line typed at the prompt runs as a one-line script.** A line goes to the interpreter when
   its first word is a language word (`let`, `if`, `for`, `loop`, `switch`, `fn`, `import`, `from`,
   `defer`, `fail`, `skip`), when it reassigns a variable (`x = ...`), when it calls a function defined at
   the prompt, or when it holds an unquoted `$` reference. Every other line takes the path it takes today.
   It runs quiet: no `> stmt` echo and no PASS/FAIL summary, the same mode a library command uses. `q`
   stops it between statements through the command's watch (`gs::call::Watch`), which already shows
   `[q] quit` at 2 s and keeps other keys as type-ahead; so a typed `loop` with no `wait` in it can be
   stopped like any command, and it cannot trap anyone. `break`, `continue` and `return` typed at the top
   are refused with the reason.
2. **Enter runs the input when it is complete.** No terminator: a line that leaves a `{` open shows a
   `...> ` prompt (the width of `gsh> `, so line editing keeps its column) and reads on until the braces
   balance; then the whole block runs. A `}` with nothing to close is refused before anything runs. Esc on
   an empty continuation line, or Ctrl-C, abandons the block. Only braces continue: a quote or a `$( )`
   never spans lines in gsh (the interpreter resets quote state at a newline), so continuing on one would
   build input no script could hold either. At the prompt `else` goes on the line of the `}` it follows
   (`} else {`), because a balanced `if` block runs on Enter.
3. **What is set at the prompt stays for the session.** `let` and `let mut` bindings and `fn` definitions
   typed at the prompt are kept, in one bounded session table the shell's main loop owns (no global,
   §3.9): the interpreter's own limits (`VAR_MAX` names, the `VAR_ARENA` value arena) and a fixed buffer
   of function source. Full is a loud refusal. A function is kept as its source and runs as if defined at
   the top of each later line, so an `import` typed at the prompt keeps the functions it brings. A script
   (`run`) still starts with its own empty table: nothing typed at the prompt leaks into one. The session
   is lost when the shell restarts, which is what §6.2 says a restarted shell is.
4. **A secret is not kept.** A value read with `input secret` lives for the line that read it and is then
   wiped (its bytes zeroed) and forgotten, with a line saying so. A line that reads one already never
   enters history (`line_reads_secret`).
5. **The session can be listed and cleared** by one new built-in, `session`, under the utility
   conventions (`help`, `version`, a producer that pipes): `session` lists what is set, `session forget
   <name>` removes one binding or function, `session clear` removes all.
6. **History keeps a block as one entry.** A block typed over several lines is saved with its lines joined
   by `; `, which the interpreter reads the same, so the up arrow recalls it as one editable line. A block
   longer than a history line (`MAX_LINE`) is run and is said not to be kept.
7. **The harness waits for either prompt.** `osdev shell --cmd` waits for a fresh `gsh> ` after each line;
   a line that opens a block is answered by `...> `, which it must accept too.
8. **POSIX words point at ours.** `while`, `until`, `do`, `done`, `then`, `fi`, `elif`, `esac`, `unset`
   and `export` join `FOREIGN_HINTS`: each answers with the gsh form and runs nothing.

## What the first version does not do

- **A library command, `run`, `repeat` or `assert` inside a typed block is refused**, as inside any
  script, because each is one more interpreter on the shell's stack. A typed loop calling `selfcheck` is
  the case that wants it. Lifting it needs the shell's deepest path measured with it allowed (the Pi 4's
  shell stack overflow is still open, which is the reason not to guess) and is left open here.

## Closing it

Built on `feat/prompt-language`, the shell suite and `osdev test files` green in QEMU, the documents
(`docs/scripting.md`, `utilities/33_run.md`, the help text, the new `session` spec) saying the language
runs at the prompt, `surface_check` recording the prompt change, and one hardware card typing a block at
the prompt.
