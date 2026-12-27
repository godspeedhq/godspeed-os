# 151. `restart` says it failed when it worked

**Status: CLOSED 2026-12-27. Proven in QEMU and on the VisionFive.**

## What happened

On the VisionFive (`537c8e7a`), `restart time` restarted `time` and then said `restart failed: time`. Twenty in a row
did the same, all twenty.

    kill_task: slot=3 'time' freed 80 frames
    supervisor: time died, restarting - killed by shell
    supervisor: time restarted
    supervisor: SPAWN time core=65535
    task: spawn 'time' rejected: already running
    restart failed: time

## Why

`ServiceContext::restart` killed the service itself and then asked the supervisor to spawn it. The kernel tells the
supervisor of the death at once, and the supervisor restarts what it watches. Where it did so before the request
reached it, the request was refused as already running. For the same reason a core asked for with `restart time 2` was
ignored.

## The fix

One command. The supervisor already had `RESTART`, which kills and starts in one step and reads the death notice only
afterwards; `osdev restart` uses it. `ServiceContext::restart` now sends that. A caller without `service_control` is
still told `CapNotHeld`, and nothing is killed or started.

**One thing reads differently:** the kill is now the supervisor's, so `ask "why did time restart?"` names the
supervisor and not the shell. The supervisor's log line `RESTART time` is what says it was asked for.

## The test

`osdev test shell` restarts `time` ten times and wants every one to say so, then asks for a core and wants it used.

## Evidence

- QEMU: `shell` 277 passed and 0 failed, the two new checks among them; `identity` 25, `adv` 18 (a caller without
  `service_control` still restarts nothing), `replace` 38, none failed.
- VisionFive, the fixed shell started with `restart shell with`: twenty restarts of `time` in a row all said
  `restarted: time`, where the shell before it said `restart failed` to all twenty. `restart time 2` put it on core 2.
