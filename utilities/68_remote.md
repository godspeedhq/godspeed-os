# Utility: `remote` - let other machines log in to this one

**Status:** Being built (`backlog/148`), QEMU-verified (`osdev test remote-shell`) and in no released image yet.

    remote status
    remote on [port <number>]
    remote off
    remote keys
    remote keys add <file or key>
    remote keys remove <name>
    remote config [edit]

Let somebody use this machine from another one over SSH, with the client every computer already has. It is off until
`remote on`, and it stays as it was left after a reboot.

## Letting a computer in

1. On that computer, make a key if it has none: `ssh-keygen -t ed25519`.
2. Bring its `.pub` file here (`download`, or a USB stick) and `remote keys add laptop.pub`, or paste the file's one line
   in place of the name.
3. `remote on`. It answers with what to type on the other computer.

The first time, that computer shows a fingerprint and asks whether to go on. It is this machine's own key: compare it with
`this machine` in `remote status`.

## What it holds to

- **Keys, never passwords.** Ed25519 keys and no other kind. RSA is not supported, and adding an RSA key says so.
- **It listens only while a key is trusted.** The user name a caller gives is not looked at.
- **The exchange is X25519 with ML-KEM-768**, which is safe against a quantum computer, and ChaCha20-Poly1305.
- **It needs a hardware source of random numbers.** On a machine without one, `remote on` refuses.
- **Removing a key, or `remote off`, ends its session at once.**

## In a session

It is the same shell, with everything the local one can do. `exit` leaves. A session nobody has typed in for an hour is
ended.

    ssh 192.168.4.95 status

runs one command and prints its answer alone, for a script.

## Files

`/system/services/remote/` holds `settings` (`on` and `port`), `keys` (one `.pub` line each; a line that is not an Ed25519
key is skipped, and the log names it and says why) and `host-key`, this machine's own.

## In a pipe

`remote keys` is a table of `name` and `fingerprint`; `status` and `config` are lines. The rest are actions and are refused.

## What it does not do

- **Whoever holds a trusted key can do anything you can here**: erase the disks, shut the machine down, trust more keys.
  That is to be narrowed when there are users.
- **One caller at a time.** The next one waits to be answered until the first has left.
- **`observe`, `chaos`, `ask`, `godspeed` and installed apps are refused in a session.** They answer on this machine's own screen.
- **One command given after the address needs its input left open.** Run from a script with its input closed
  (`< /dev/null`), it prints nothing: the SSH library ends the output when the caller's input ends.
- **`ssh` always ends with 255**, and says the connection was closed. The library sends neither a command's result nor a
  proper goodbye, so read what the command printed.
- **The size of the caller's window is read once**, at login. Making it larger or smaller afterwards is not noticed.
- **A caller is not told if the `remote` service dies.** Their `ssh` waits until it gives up by itself.
- Copying files (`scp`, `sftp`) and forwarding ports are not supported.

## Capabilities

The service holds none but its connection to the network, its files, and its log. What a session may do is
`remote-shell`'s. It answers the commands above only for a sender that holds `service_control` (CLAUDE.md 14.4), since
trusting a key is giving that much away.
