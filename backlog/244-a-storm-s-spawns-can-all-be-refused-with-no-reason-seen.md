# 244. A storm's memory-pressure spawns can all be refused, and the reason is not seen

**Status: OPEN - seen once, 2026-12-31, in `osdev test shell`; the next run passed (306/0).**

`chaos max-carnage all-services 5 seed 4242` asks for a memory-pressure task in each round. Usually the first starts, and the supervisor names the refusal of
the others `AlreadyRunning`, which the suite checks. In one run all five were refused and that word was not printed during the run. The one start that came of them
was made after the report:

```text
total: 5 rounds, 25 kills, 21 flooded, 5 mem-pressure, 5 spawns (5 refused). kernel: alive (this command returned).
NOTE: every mem-pressure spawn was refused - no memory-pressure task ran, so that dimension was not exercised (see the kernel log for why).
supervisor: SPAWN mem-pressure core=65535
task: 'mem-pressure' spawned OK on core 3 (slot 11)
```

The kernel survived and the late task was reaped by the next run. So `chaos` was told no before the supervisor had acted on the request. Which step refused, and with
what error, is not known: `chaos` counts a failed spawn and drops its error (`services/chaos/src/main.rs`).

## Next

1. Have `chaos` say the error of the first refused spawn, so a report can be read without a guess.
2. Decide whether a request that is carried out after its asker was told no is right, or should be reported as an unknown outcome.
