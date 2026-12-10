# examples/counter

A **stateful** service that survives its own restart. It keeps a running count, saves it to
`/counter.dat` in `fs` (8 little-endian bytes) after every increment, and reloads it on every spawn
(CLAUDE.md 14, 15).

```text
spawn -> load_count() from fs -> count = saved (or 0, said loudly)
         loop: count += 1 -> save_count(count) -> gs::task::sleep_ms(TICK_MS)
kill  -> supervisor respawns -> load_count() recovers the same count
```

- Requests go through `gs::call::request_within(.., "fs", .., FS_SECS)`, bounded at 120 s
  (CLAUDE.md 26.6). Generous on purpose: a load that times out reads as "no saved count", and the
  next save then overwrites the file. On `gs::Error::PeerDied` it reacquires and asks once more: a read and a
  whole-file write are both safe to repeat (CLAUDE.md 14.3).
- `fs_reachable` probes the name with `gs::cap::acquire` and then `gs::cap::remove`s the cap, so a
  long `fs` outage does not fill the cap table.
- If `fs` is unreachable or a save fails, it keeps counting in RAM, says it is not persisting, and
  re-probes each tick (CLAUDE.md 26.7). The file in `fs` is the truth; RAM is a working copy.
- The wire format is `[tag, op, path_len, path, data]`, reply `[tag, status, ...]`. `OP_WRITE_FILE`
  and `OP_READ_FILE` must match `services/fs/src/main.rs`; a reply with another tag is no answer.

Contract: `ipc_send = ["fs"]`, `ipc_receive = ["counter"]` (where `fs` replies), `log_write`.

## Test

Spawned at boot only in the supervisor's `counter-test` build, where it is the one example the
supervisor watches and restarts (`is_watched`). `osdev test counter` boots it on an AHCI disk, kills
it over the control channel, and asserts `counter: recovered count=M` with M > 0.
