# 210. The test suites took too long

**Status: FIXED 2026-12-29.** Two suites one after the other took 14 minutes, most of it the same checks and builds again. They take 5. No check and no test was
dropped. Measured on a PC with four cores:

| What | Before | After |
|---|---|---|
| the 38 checks a build runs | over 150 s, one after another | 54 s, side by side, their words still in order |
| `scripts/facts_check.py` | 26 s, reading every document again for every fact | 3 s |
| `scripts/host_test_check.py` | 30 s | 16 s |
| building services in which nothing changed | 46 s | 1 s, the same bytes |

`osdev test kinds shell` runs several suites and does the checks once. A suite is told which files the checks passed on, and does them itself if one has
changed since. With two faults planted at once, both were refused by name.

Not done: 112 waits of a fixed time inside the suites, which could end when the thing they wait for happens.
