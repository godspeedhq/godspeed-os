# services/remote/

Lets somebody log in from another machine over SSH, and serves them to `remote-shell`, the shell's own program started
under a second name (`backlog/148`). The command is `utilities/68_remote.md`; the messages are `lib/remotecmd`.

**Being built, and in no image anyone uses:** only `osdev test remote-shell` builds an image with it.

- `main.rs`: the one loop, the settings, and the session between a caller and the shell.
- `ssh.rs`: one connection. `sunset` speaks the protocol and touches no device; this moves its bytes.
- `keys.rs`: the trusted keys, their file and their fingerprints.

## Traps when changing it

- **Every request carries its own reply capability and its sender's authority**, read at the receive (`gs::ipc::Request`).
  A message that arrives during a call to `net-stack` is held with both, so nothing here reads "the last capability".
- **Refuse a sender without `service_control` before reading the message.** Anything that could answer `KEYS` or trust a
  key would have the shell's authority.
- **Nothing in the session's loop may wait long.** The `remote` command is answered from it.
