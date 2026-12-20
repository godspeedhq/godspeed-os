# 87. The Wyse's echo of a typed line was corrupted while the shell received it clean

**Status: CLOSED, not reproduced (2026-12-12); last seen 2026-09-16.** Its own next step (below) was run on
the T630 and the Wyse; see the end. Moved out of `backlog/fixed/29` when that entry
was closed: it was in that entry's "Also still open" list and recorded nowhere else.

## Evidence

Dell Wyse 5070, 2026-09-16 (`backlog/fixed/29`, "And the console echo is NOT the input"). A typed
`tcp 192.168.4.40 7777 hello` echoed as

```
tcp 192.168,4.40 7777 hello4.40 7777 hello.4.40 7777 hello
```

with a comma in the address and the tail repeated three times, while `net-stack` received a clean
`192.168.4.40` and a 5-byte `hello`. Seen alongside `xhci: probes 0/2172 ok` (every hub probe
failing) and `a HID report arrived with no interrupt - polling input at the 10ms tick`.

## What is ruled out

- Not the shell's input buffer: what it parsed was right.

## Next step

On the next Wyse boot, type a long line with punctuation at the prompt and compare the echo on the
screen and on serial with what the shell ran. Clean on both: close this as not reproduced since
2026-09-16. Corrupted on one only: the fault is in that output path (`console` or the kernel serial
writer; `backlog/04`'s splice is the one known way serial mixes lines).

## Closed: not reproduced (2026-12-12)

The next step above was run on 2026-12-12, on `9c098867`, typing on each machine's own keyboard.

- **T630:** `echo 192.168.4.40, port 7777: hello-world (test)` printed exactly that. The serial echo showed
  the operator's own typos and their corrections (the log drops a backspace, so a deleted character stays in
  it), and nothing else: no comma for a dot, no tail repeated.
- **Wyse:** every line typed after `backlog/fixed/106`'s fix echoed once and clean.

One echo fault was found and fixed the same day: after any app closed, `gs::app` turned the kernel's
keystroke echo back on beside the shell's, so every key appeared twice (`backlog/fixed/106`). Whether that is
what produced 2026-09-16's line is not known: a doubled echo explains repetition, not the comma, and that
boot also had every hub probe failing. If the corrupted echo comes back, reopen this with that boot's log.
