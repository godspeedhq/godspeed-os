# The utilities

The commands you type. Every one of them is documented here, and the documentation is the source of
truth the implementation is held to - `utilities/0_conventions.md` is the shared contract all of them
obey, and a utility that breaks it is a bug in the utility.

## Why they look the way they do

A GodspeedOS utility is not a Unix utility with the corners knocked off. The primitives Unix builds on
do not exist here: no `fork`, no `exec`, no inherited file descriptors, no ambient `stdin`, no
environment inheritance, no signals. What replaces them is capabilities.

```
   UNIX                              GODSPEEDOS
   ls /data | grep .txt              dir /data | match .txt
   ────────────────────              ──────────────────────
   fork + exec + pipe(2)             the shell carries each stage's output
   fd 1 inherited by the child       on; a SERVICE stage gets an endpoint
   ambient access to /data           `dir` holds a cap to `fs`, or it
                                     cannot read anything at all
```

Three consequences you will feel immediately:

- **`rm -rf /` cannot exist.** A utility can only touch what it was granted. There is no ambient
  authority to leak through a fork.
- **Words, not flags.** `write append /f.txt text`, not `write -a`. A flag is a character to memorise;
  a word is readable a year later. (`0_conventions.md` §1.)
- **Every utility answers `version` and `help`.** Not as a courtesy - as a contract, checked.

## The full set

Each links to its full specification: what it is, what it may do, what it may *not* do, and how it
fails.

### Files and directories

| | |
|---|---|
| [`dir`](utilities/dir.md) | list a directory |
| [`cd`](utilities/cd.md) | change current location |
| [`pwd`](utilities/pwd.md) | print the folder you are in |
| [`home`](utilities/home.md) | go to your home folder |
| [`read`](utilities/read.md) | print a file's contents |
| [`write`](utilities/write.md) | create, overwrite, append, or prepend a file |
| [`mkdir`](utilities/mkdir.md) | create a directory |
| [`copy`](utilities/copy.md) | copy a file or a whole subtree |
| [`generate`](utilities/generate.md) | a file of any size, full of known bytes, and whether it still holds them |
| [`move`](utilities/move.md) | relocate a file |
| [`rename`](utilities/rename.md) | rename a file or directory in place |
| [`delete`](utilities/delete.md) | remove a file, directory, or whole subtree |
| [`seal`](utilities/seal.md) | freeze a file's content, permanently (no unseal) |
| [`churn`](utilities/churn.md) | hammer the filesystem for N seconds so a power cut lands somewhere |
| [`find`](utilities/find.md) | search the tree for a name |
| [`tree`](utilities/tree.md) | print the directory hierarchy |
| [`edit`](utilities/edit.md) | the full-screen editor (a bounded piece table - any file size) |
| [`fcap`](utilities/fcap.md) | open a file as a real kernel capability |
| [`drives`](utilities/drives.md) | manage attached disks |
| [`os`](utilities/os.md) | which drives have the system, and putting it on one |

### Text and records

| | |
|---|---|
| [`echo`](utilities/echo.md) | write text |
| [`docs`](utilities/docs.md) | the manual: what the system is, and what you can rely on |
| [`paginate`](utilities/paginate.md) | read long output a screenful at a time (pipe stage) |
| [`scrollback`](utilities/scrollback.md) | read back what has scrolled off the screen (also: PgUp) |
| [`match`](utilities/match.md) | keep the lines that match (the grep-equivalent) |
| [`count`](utilities/count.md) | how many lines, words, and bytes |
| [`sort`](utilities/sort.md) | order the lines |
| [`unique`](utilities/unique.md) | drop the repeats, and say how many there were |
| [`first` / `last`](utilities/first-last.md) | keep the first or last N lines |
| [`where` / `select` / `to` / `from`](utilities/records.md) | typed record pipelines |
| [`fields`](utilities/fields.md) | make records of plain text, from a drawing of its line |
| [`replace`](utilities/replace.md) | put one text in place of another |

### The system

| | |
|---|---|
| [`status`](utilities/status.md) | what is running, and where |
| [`observe`](utilities/observe.md) | the live full-screen view |
| [`caps`](utilities/caps.md) | what authority a service actually holds |
| [`whatis`](utilities/whatis.md) | what a name is: built-in, script, pipe stage, or service |
| [`trace`](utilities/trace.md) | live kernel state: what is stuck, who can reach whom |
| [`events`](utilities/events.md) | what was recorded: IPC ring, metrics, logs, capture to disk |
| [`mem`](utilities/mem.md) | memory |
| [`cores`](utilities/cores.md) | the cores that came up |
| [`hardware`](utilities/hardware.md) | this machine's devices, and what drives each |
| [`ask`](utilities/ask.md) | plain questions about this machine, answered from what its services know |
| [`godspeed`](utilities/godspeed.md) | the native package manager: its settings, and the registry reached over verified TLS |
| [`download`](utilities/download.md) | a file from a web server, saved here: https:// checked, http:// said to be unchecked |
| [`upload`](utilities/upload.md) | a file from here, sent to a web server: https:// checked, http:// said to be unchecked |
| [`serve`](utilities/serve.md) | a file or folder given to the machines on this network, read-only, over plain http or encrypted (`serve secure`) |
| [`remote`](utilities/remote.md) | let other machines log in to this one over SSH, by key |
| [`spawncap`](utilities/spawncap.md) | diagnostic: spawn a service and prove the capability to it routes |
| [`uptime`](utilities/uptime.md) | how long since boot |
| [`date`](utilities/date.md) | the wall clock |
| [`audio`](utilities/audio.md) | sound: what is playing, the volume, a test tone |
| [`about`](utilities/about.md) | what this system is |
| [`version`](utilities/version.md) | version, of anything |
| [`clear`](utilities/clear.md) | clear the screen |

### Lifecycle

| | |
|---|---|
| [`spawn`](utilities/spawn.md) | start a service |
| [`kill`](utilities/kill.md) | stop one |
| [`restart`](utilities/restart.md) | stop and start, possibly on another core |
| [`chaos`](utilities/chaos.md) | kill things deliberately, and see what survives |
| [`reboot`](utilities/reboot.md) | restart the machine, now or after a delay |
| [`poweroff`](utilities/poweroff.md) | **not provided** - and the page says why |
| [`shutdown`](utilities/shutdown.md) | turn the machine off, now or after a delay (hardware-verified on all five boards) |
| [`background`](utilities/background.md) | run long work as a job, so the prompt stays usable |

### Networking

| | |
|---|---|
| [`net`](utilities/net.md) | am I on the network? |
| [`wifi`](utilities/wifi.md) | what wireless networks are there, and join one |
| [`sock`](utilities/sock.md) | a UDP socket as a capability |
| [`ping`](utilities/ping.md) | continuous ICMP echo |
| [`tcp`](utilities/tcp.md) | one TCP transaction: connect, send, read, close |

### Scripting

| | |
|---|---|
| [`run`](utilities/run.md) | execute a script of commands |
| [`assert`](utilities/assert.md) | verify a result or output (the test verb) |
| [`result`](utilities/result.md) | the previous command's result (Ok / Err) |
| [`wait`](utilities/wait.md) | wait |
| [`repeat`](utilities/repeat.md) | run a command again and again |
| [`session`](utilities/session.md) | what the prompt keeps between lines: let bindings and functions |
| [`fmt`](utilities/fmt.md) | format a script to the GodspeedOS standard |

### The shared contract

| | |
|---|---|
| [Conventions](utilities/conventions.md) | the fourteen rules every utility above obeys |

## One page worth reading even if you skip the rest

[`poweroff`](utilities/poweroff.md) documents a utility that **does not exist**. It was built, tested,
and removed - the firmware's ACPI `\_PTS` method could not be executed without an AML interpreter, and
adding one to reach a power state was not a trade worth making. The page records what was tried, what
stopped it, and what would have to change.

That is the house style: a limitation that cannot be closed is written down, never quietly left
(§26.7).
