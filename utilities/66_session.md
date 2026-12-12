# Utility: `session` - what the prompt keeps between lines

**Utility:** `session` - list, forget or clear the bindings and functions typed at the prompt
**Status:** Built 2026-12-12 (`backlog/fixed/105`). As-built reference.
**Shape:** shell built-in (see `0_conventions.md` section 2).

---

## 1. Purpose

The gsh language runs at the prompt (`docs/scripting.md` section 14), and what a typed line binds stays
for the rest of the session: a `let` or `let mut`, and a `fn` typed or imported there. `session` shows
what is kept and takes it away again.

```text
gsh> let gw = 192.168.11.1
gsh> fn soak { loop { ping count 1 $gw; if !wait 60 { break } } }
gsh> session
let gw = 192.168.11.1
fn soak
gsh> session forget gw
session: forgot gw
```

A script (`run`) starts with an empty table of its own, so nothing kept here reaches it. The session is lost
when the shell restarts, which is what a restarted shell is (CLAUDE.md 6.2).

## 2. Invocation

| Command | Meaning |
|---|---|
| `session` | List what is kept, one gsh line each: bindings first (`let x = 5`, `let mut n = 'a b'`), then functions (`fn name params`). |
| `session forget <name>` | Remove one binding or function. Its bytes are zeroed, not merely dropped. |
| `session clear` | Remove every binding and function. |
| `session \| match <name>` | The listing is a text producer, so it pipes like `echo`. `forget` and `clear` are actions and refuse to start a pipe. |

## 3. Behaviour

- **The listing reads back as typed.** A value that is empty or holds a space is shown in single quotes.
- **A secret is never kept.** A value read with `input secret` lives for the line that read it, and is then
  wiped and forgotten, with a line saying so; so it is never listed.
- **It runs on a line of its own.** Inside a typed line the session is held by the line that is running,
  and `session` says so rather than show a table that is in the middle of changing.
- **Bounded.** The table holds what a script's does (32 names, a 4 KiB value arena, 48 bytes for a `let mut`
  value) and 2 KiB of function source. Full is a loud refusal, never a silent drop.

## 4. Capabilities

- **Console output** only. It reads and changes the shell's own memory and asks no other service anything.

## 5. Conformance

Conforms: `session help`, `session version`, `session forget help` and `session clear help`; `forget` and
`clear` tab-complete; listed by the shell's top-level `help`; a pipe source for its listing (rule 12).
