# 214. After a restart net-stack opens from the port it opened from before

**Status: FIXED 2026-12-30, found the same day on the X201 (`backlog/212`).** It is `net-stack`'s, so it is every machine's.

Each start gave its first connection port 49152, and the next ones the ports after it. A peer remembers a connection for a minute or more after it ended. A
download from the same server soon after `restart net-stack`, or after a reboot, is then a new connection between two ports the server still holds, and
whether it answers depends on a sequence number that is as good as random:

```text
net-stack: connect to <server>:8083 failed - no answer to our SYN in time (reached 'syn-sent')
```

Seen once in about ten restarts. That this is the cause is read from the code and fits the case, a second download from the same server and port 40 seconds after
the first; it was not seen on the wire.

A start now begins at a port taken from the clock, among 15849. The self-test checks that two starts differ.
