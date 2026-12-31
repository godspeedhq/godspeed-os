# Utility: `serve` - a file or a folder, given to the machines on the same network

**Status:** Built (`backlog/218`, `backlog/219`), verified in QEMU (`osdev test serve`).

    serve [secure] <file or folder> [for <time>] [port <number>]
    background serve [secure] <file or folder> [for <time>] [port <number>]

    gsh> serve /users/default/film.mkv for 2h
    serving  /users/default/film.mkv   2.1 GiB   for 2h
      from GodspeedOS     download http://192.0.2.10:8000/film.mkv
      from a browser      http://192.0.2.10:8000/film.mkv
      from a terminal     curl -O http://192.0.2.10:8000/film.mkv
      anybody on this network can read it: plain http, no password
    [q] quit   [b] background
    TIME      TO               FILE                      STATE    SIZE        SPEED         TOOK
    13:58:40  192.0.2.31       film.mkv                  stopped  12.0 MiB    26.1 MiB/s    <1s     of 2.1 GiB, the other end closed it
    14:02:11  192.0.2.22       film.mkv                  38%      812.0 MiB   27.2 MiB/s    29s

The first lines are how to fetch it, as they are typed. Then there is a line for each request: who asked, for what, how much went, how fast and in
how long, with a reason at the end where there is one. The line of a file on its way is redrawn in place, its share under `STATE`. A long name
keeps its end. A file under 1 MiB shows no speed.

- **A file** is given alone, by its name. **A folder** is given with everything under it; its address is a page that lists it, and
  each file has an address of its own. Sizes do not matter: a file goes out a piece at a time.
- **`for`** takes `30s`, `5m`, `2h`, `1d`. When the time is up nothing new is answered, and a file already on its way is finished, as long as it is taken at 10 KiB/s or more. Without it, it
  serves until you quit.
- **`port`** is 8000 unless told otherwise, and 8443 for `serve secure`.
- **`[q]`** ends it at once. **`[b]`** gives the prompt back and it goes on: `jobs` counts what was sent, `foreground <job>` shows how to fetch it and
  every line so far, `jobs quit <job>` ends it. A copy can run beside it.

## `serve secure`

    gsh> serve secure /users/default/film.mkv for 2h
    serving  /users/default/film.mkv   2.1 GiB   for 2h   encrypted
      from GodspeedOS     download https://192.0.2.10:8443/film.mkv code 7KQ4-M2XD
      from a browser      https://192.0.2.10:8443/film.mkv
                          it warns that it does not know this machine: choose to go on
      from a terminal     curl -k -O https://192.0.2.10:8443/film.mkv
      only `download` with the code checks that it is this machine that answers
      what is sent is encrypted, but anybody on this network can fetch it
    [q] quit   [b] background

The same, over TLS 1.3, with nothing to set up. A key and a certificate are made in memory when it starts, and are the same for every file and
every machine until it ends. They are never on the disk, and they go when `server` does: the kernel clears a program's memory before another gets it.

- **The code** is how another machine knows it is this one: eight letters and digits, made from the key and this machine's address by hashing them many thousand times, so that
  making a second key with the same code takes long: more than somebody nearby will do, and not beyond somebody with a great deal of computing
  to spend (`backlog/219`). A machine reached through a router that forwards has another address, and its code does not match. `download` works it out from the certificate it is given and refuses any other (`utilities/65_download.md`).
- **A browser and `curl -k` check nothing.** What they fetch is encrypted, which keeps out somebody listening, and not somebody pretending to be this
  machine.
- **It says who is sending, not who is asking.** Anybody on the network can still fetch the file.
- **It needs random numbers**, and is refused where the machine has not gathered enough: `random status`.
- **It is slower:** every byte is encrypted, and each connection begins with some arithmetic. The measurements are in `backlog/219`.
- A client that asks with `http://` is told to use `https://`. One that cannot do TLS 1.3 is refused, and the line says so.

**Who can read it:** anybody on the network, with no password, and without `secure` what is sent is not encrypted. Nobody can write: only `GET` and `HEAD` are
answered. A path that leaves the folder is refused, however it is spelled, and shown. `/`, `/system` and `/wifi.keys` are never served: they hold
this machine's keys and settings.

**One at a time.** A second `serve` is refused, and says which job is serving. Requests are answered one after another, so a second
download waits for the first. It is for sharing files at home, not a web server for real load. To share several things, put them in one folder.

**Not there:** fetching a whole folder in one command, and going on with a broken download.

The work is done by `server` (`services/server/README.md`), which holds `fs` and `net-stack` and nothing else. It keeps the last 4 KiB of what it said; a page lists
some 200 names and says how many it left out. Every other way in is `remote` (`utilities/68_remote.md`), which has a login.
