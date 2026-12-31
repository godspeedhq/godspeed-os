# 260. A utility that speaks at once is taken for refused

**Status: FIXED 2026-12-31.** Found by `osdev test kinds` while `backlog/fixed/254` was being built, and not caused by it.

An installed utility is started by the supervisor at the shell's request, and both of them send to the shell's one endpoint. The utility may be quicker:

```text
gsh> kind-slow | count
supervisor: installed godspeed/kind-slow 0.1.0 started
godspeed/kind-slow: not run - GSPROG1working for 8 seconds...
pipe: failed to spawn 'godspeed/kind-slow'
```

Its first word was read as the supervisor's refusal. It ran on, and its end mark arrived eight seconds later in the middle of another command, which ended there:
`godspeed: no answer came, so the shell ended it`.

**The fix.** While the shell waits for the supervisor, a message that is not a status is the program's. It is kept: progress is shown, output joins the output, and an end
mark ends it. A status is a byte from 0 to 2, and a program sends text, a record table, the end mark (4) or a progress frame. A frame begins with a byte that is also a status,
so it is looked for by its whole marker.
