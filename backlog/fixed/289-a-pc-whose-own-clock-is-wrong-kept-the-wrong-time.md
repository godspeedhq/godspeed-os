# 289. A PC whose own clock is wrong kept the wrong time, and said it was the network's

**Status: CLOSED 2027-01-02.** Found on the T630 on 2027-01-01. Once the wrongly recorded hour had passed, its `date` and a PC's agreed to the second.

Its own clock is 56 minutes fast. At each start the network's time came and was right, and `date` went on 56 minutes fast, with `(ntp, synced ...)` beside it:

```
time: serving; first reading 1798848644 (source 1)
time: wall clock set from the network (1798845289)
time: clock floor 1798848650 recorded
```

Two things were wrong in `services/time`:

1. **The machine's own clock was read first at every question**, so what the network had said was used once and forgotten. A PC that keeps local time, as Windows makes it, would be hours out.
   Now the network's time is kept, and counted on from, once there is one.
2. **The wrong time was written to disk as the earliest this machine will believe.** Only the network's time is recorded now.

- **The network does not move the clock back past the recorded one**, which was so before and stays: whoever can answer for the time server could otherwise turn it back to when an old certificate
  was good. It is now said in the log, with the file to delete. So on the T630 the last wrong record holds for up to an hour after the new version starts, and is then passed.
- A review of the change asked whether the recorded time can be lost. It could: when the network answered before the disk did, it was never read, and was written over. It is now read first. (2027-01-02)
- **While the machine runs, a later answer may set the clock back**, but never before the time recorded when it started. Raising that limit with each answer was considered and not done: one wrong answer
  from far ahead would then hold the clock there for good, where today the next right one corrects it.
- Until the network answers, a few seconds after a start, the time is still the machine's own, and `date` says `rtc`. A file written in that time has that date.
- GodspeedOS does not set the machine's own clock (`utilities/`, `date`).

`osdev test drives` starts a machine whose clock is an hour fast, where the network can be reached.
