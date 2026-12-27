# services/remote/

Holds the connection of somebody logged in from another machine, and serves it to `remote-shell`, the shell's own
program started under a second name (`backlog/148`). The messages between them are `lib/remotecmd`.

**Being built, and in no image anyone uses.** Its connection is plain TCP with no login, there to test the session
itself, and only `osdev test remote-shell` builds an image with it. SSH replaces it before anything ships.

**The shell asks and this answers.** One client, one request at a time, and the connection is touched only while a
request is in hand, so no request can arrive in the middle of a wait on `net-stack`.

## Traps when changing it

- **Close the connection before answering `OVER`.** That answer ends the shell, whose successor asks at once, and
  a request that arrives during a wait on `net-stack` is held behind it.
