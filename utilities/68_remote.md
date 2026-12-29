# Utility: `remote` - let other machines log in to this one

**Status:** Being built (`backlog/148`), verified in QEMU (`osdev test remote-shell`) on the VisionFive 2 and on the
Pi 2, and in no released image yet.

    remote status
    remote on [port <number>]
    remote off
    remote keys
    remote keys add <file or key>
    remote keys wait <name>
    remote keys remove <name>
    remote config [edit]

Let somebody use this machine from another one over SSH, with the client every computer already has. It is off until
`remote on`, and it stays as it was left after a reboot.

## Letting a computer in

1. On that computer, make a key if it has none: `ssh-keygen -t ed25519`.
2. Here, `remote on`, then `remote keys wait laptop`. It says what to type on the other computer.
3. Type that there. It is refused, and its key's fingerprint appears on this screen with `Trust it as laptop? [y/N]`.
   `ssh-keygen -l -f <its .pub file>` shows the same line there. If they match, answer `y`.
4. Type it there again. It is in.

Or with no question asked: bring its `.pub` file here (`download`, or a USB stick) and `remote keys add laptop.pub`, or paste
the file's one line in place of the name.

The first time, that computer shows a fingerprint and asks whether to go on. It is this machine's own key: compare it with
`this machine` in `remote status`.

## What it holds to

- **Keys, never passwords.** Ed25519 keys and no other kind. RSA is not supported, and adding an RSA key says so.
- **It listens only while a key is trusted**, or while `remote keys wait` is running, which is 5 minutes at the most. The user
  name a caller gives is not looked at.
- **An unknown caller cannot put a question on this screen.** Only `remote keys wait` asks one, about the first unknown key
  offered since it was typed, and what is trusted is the key whose fingerprint was shown.
- **This machine's screen says who comes and goes:** `laptop has logged in`, `laptop has left`, and one line for each single
  command it runs.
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
- **A window made larger or smaller is noticed at the next key typed**, not the moment it changes.
- **A caller is not told if the `remote` service dies.** Their `ssh` waits until it gives up by itself.
- **The line that says who has logged in is written over what you are typing here.** Nothing typed is lost, and Enter still
  runs it, but the prompt is not drawn again until the next one. Drawing it would take the right to type at this machine, which
  this service is not given.
- **`remote keys wait` is refused in a session**, since one caller is served at a time.
- Copying files (`scp`, `sftp`) and forwarding ports are not supported.

## Capabilities

The service holds none but its connection to the network, its files, and its log. What a session may do is
`remote-shell`'s. It answers the commands above only for a sender that holds `service_control` (CLAUDE.md 14.4), since
trusting a key is giving that much away.
