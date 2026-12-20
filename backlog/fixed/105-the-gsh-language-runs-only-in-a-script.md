# 105. The gsh language runs only in a script, not at the prompt

**Status: FIXED (2026-12-12),** `1e5ac149` to `5515e5a0` and `7b4156f6` on `feat/v1-groundwork`. The gsh
language runs at the prompt, and its limits are written down as decisions (below). Verified on all four
ports on `7b4156f6`: `selfcheck` with no failure (VisionFive 677, Pi 2 670, Pi 4 679, Wyse 673), and at the
prompt a `let` carried between lines, a block read under `...>` until its braces balanced, the block recalled
by the up arrow as one line, a typed `loop` stopped with `q`, Esc abandoning an open block, `run` refused
inside a typed line, a secret wiped, and `session`, `session forget` and `session clear`. The Wyse run found
`backlog/fixed/106`, which is not this item's.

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

## Limits, on purpose

The operator's direction (2026-12-12): nobody is expected to paste a `selfcheck` script into the prompt, so
the prompt's limits are written down as decisions, not as debt to lift. They keep a typed line small, and
each is the point at which the work belongs in a script. `docs/scripting.md` section 14 is where a reader
meets them; the same list:

**Limits, on purpose.** The prompt is for a line or a short block typed by a person. A script is for
anything longer, and `run` is how it runs. Each limit below is a fixed ceiling, refused loudly when it is
reached, and each is also the point at which the work belongs in a script.

| Limit | What happens at it |
|---|---|
| A typed block holds 1024 bytes | The block is abandoned and nothing of it runs; the message says to put it in a script |
| A block in history is one 256-character line | A longer block runs, and is said not to be kept |
| The session holds 32 bindings, 4 KiB of values (48 bytes for a `let mut`), 2 KiB of function source | A binding or function past it is refused, by name |
| `run`, `selfcheck` and the library commands (`health`, `online`, `size`, `busiest`) are refused inside a typed line | As inside a script: each is one more interpreter on the shell's 256 KiB stack. Type them on a line of their own. `repeat` and `assert` do run; `help` and `docs` print whole rather than open their browser |
| `session` is refused inside a typed line | The running line holds the session; type `session` on its own |
| A string, a quote or a `$( )` does not continue onto the next line | Only an open `{` does (§2) |
| `else` goes on the `}` line | A balanced `if` runs on Enter, before a separate `else` line could arrive |
| A `{` or `}` is structural at the prompt, as in a script | `echo {` opens a block; quote it (`echo '{'`) to print a brace |
| A `$` is a reference at the prompt now | `echo $5` still prints `$5` (a digit is not a name), but `echo $x` expands `x` or fails loudly; quote it (`echo '$x'`) for the text |
| Nothing from the prompt reaches a script | A `run` starts with an empty table of its own |
| A line that uses `$` runs as a statement, so it cannot hand a session value to `run` or `selfcheck` | `run /s.gsh $gw` is refused; type the value itself. `repeat wait 60 ping count 1 $gw` works |
| A `for` loop's variable stays after the loop, as in a script | `for f in range 3 { ... }` leaves `let mut f = 2` in the session; `session forget f` removes it |
| The session is lost when the shell restarts | As every other part of a restarted shell is (CLAUDE.md 6.2) |
| A secret is not kept past its line | `input secret` values are wiped after the line that read them, so a secret cannot be reused on the next line |

Two changes from the design above, both made while building: `do` and `done` are not hinted (`done` is the
state `jobs` prints for a finished job, and the foreign-word gate flagged that output as a command), and
the foreign-word gate now reads every hint, where it skipped any whose answer was not plain words.

## Closing it

Built on `feat/prompt-language`, the shell suite and `osdev test files` green in QEMU, the documents
(`docs/scripting.md`, `utilities/33_run.md`, the help text, the new `session` spec) saying the language
runs at the prompt, `surface_check` recording the prompt change, and one hardware card typing a block at
the prompt.

**Regression, fixed 2026-12-13.** `from` was in `LANG_WORDS` whole, so a typed `from version` (the record command
`from`) went to the import parser and printed "import: expected 'from <path> import <name> ...'". The shell suite
caught it. `classify_typed` now sends a line to the language only when `import` is its third word, and the shell
test pins both readings.
