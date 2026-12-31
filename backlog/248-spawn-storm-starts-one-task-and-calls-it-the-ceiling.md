# 248. `chaos spawn-storm` starts one task and calls it the ceiling

**Status: OPEN - found 2026-12-31**

`chaos spawn-storm` says that it fills the task pool and the memory until the kernel refuses a start. Two tasks may not run under one name, so its second `mem-pressure` is refused because
the first is there, and it reports that as the ceiling:

```text
ceiling: HIT at spawn #2 - the kernel REFUSED the spawn (loud Err, no panic). peak hogs 1, memory floor 114461 frames
verdict: PASS (ceiling held loudly + full reclaim + no service lost)
```

**What does not hold:** nothing tests that the task pool or the machine's memory running out is refused without a panic. The command, its check in `osdev test shell`, `utilities/38_chaos.md` and the
part of `backlog/49` that relies on it all read as if something did. One start, one refusal and one reclaim are tested, and no more. `docs/wifi-usb.md` noted this and nothing was opened for it.

## Next

1. Report the refusal for what it is. The verdict must not be PASS when the ceiling was not reached.
2. Reach the ceiling: one image started under many names, or fewer tasks that each take more. A name is the supervisor's to give, so this needs a look at what it accepts.
3. Make the test want more than one task at the peak.
