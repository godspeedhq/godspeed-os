# services/ask/

`ask` (Assisted System Knowledge) answers one question about the running machine. The command is
`utilities/60_ask.md`; the design, and what it does not do yet, is `docs/ask-design.md`.

**A foreground program, not a service.** The shell starts it (`drain_service_with`), hands it the
question, reads the answer back as one record table and ends it before the prompt returns. It is in no
boot set and not in `MANAGED`, so nothing restarts it. It parks once its answer is sent; the shell ends it.

The supervisor has two spawn rows for this one program, because a task has at most `MAX_SEND_PEERS` send
peers: `ask` (`board::ASK_PEERS`: storage and the radio) and `ask-net` (`board::ASK_NET_PEERS`:
`net-stack` and the radios). The contract lists every board's peers; the rows grant them. The shell picks
the row by reading the question with this crate's own `know.rs`.

## Files

- `src/know.rs` - what a question means and what an answer may say. It depends on nothing outside
  `core`: the shell includes it by path, and `scripts/host_test_check.py` runs its tests on the host.
  Those tests are the contract.
- `src/main.rs` - asking the system, every request bounded (`ASK_SECS`, `ASK_FS_SECS`): the task table
  and each task's capabilities (INTROSPECT), the supervisor's read-only questions (`supcmd::MANAGED`,
  `supcmd::EVENTS`, `supcmd::DEATH`), `fs`'s drive report, the storage chain below `fs` when it has no
  disk (`block-driver` and its USB host), `net-stack`'s status (on the `ask-net` row) and each radio's.
- `build.rs` - generates what a service is from each crate's `description`, and what a term means from
  `GLOSSARY.md`, so neither has a second copy.

## Rules when changing it

- **Read only**: no spawn, no kill, no console input, no file writes (its contract; CLAUDE.md 3.1).
- Defined requests only; no log line is parsed as if it were a contract.
- Every line is a FACT, an INFERENCE (by a named rule) or an UNKNOWN. A source that did not answer is a
  hole the answer names, never a pass and never a fault. How a service ended is a fact (CLAUDE.md 6.2);
  why is usually UNKNOWN, and the answer says so (`docs/ask-design.md` 6).
