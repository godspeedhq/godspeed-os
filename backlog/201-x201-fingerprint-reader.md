# 201. X201: the fingerprint reader

**Status: OPEN - the reader answers its driver; no finger has been drawn over it yet.** Part of `backlog/178`.

The laptop's reader is a UPEK one on USB, `147e:2016`. Two packages in the X201 repository: `upek-finger`, the driver, and `fingerprint`, the command
that asks for a finger and shows roughly what passed. Neither recognises anybody, and the full picture is never kept, sent or logged.

## On the laptop, 2026-12-30

The first driver was written for another reader. UPEK gave three of them one USB identity, and this one answered the ordinary USB questions and
nothing else. Written again for the reader whose *release* number is 2:

```
ehci: 147e:2016 given to its driver, and to nobody else
upek-finger: ready, a sensor of 192 by 512 points that a finger is drawn over, on ehci
```

Killed, it came back and said the same.

## What is left

- A finger drawn over it.
- Comparing fingers, and logging in with one, would be a service above this, and are not part of it.
