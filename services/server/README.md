# services/server/

The service behind `serve` (`utilities/71_serve.md`): it gives one file, or one folder with everything under it, to the
machines on the same network over plain HTTP, or over TLS 1.3 for `serve secure`. The shell starts it for one `serve`, asks it how it stands (`lib/servecmd`), and
ends it when the operator quits, when its time is up, or with `jobs quit`.

- **It only reads.** `GET` and `HEAD` are answered and nothing else. It never writes a file, so ending it at any moment leaves nothing behind;
  `net-stack` gives its port back when the port is next wanted.
- **Only what was named.** A request's path is decoded first and looked at after (`ask` in `lib/servecmd`), so no spelling of `..` leaves the
  folder. `/`, `/system` and the WiFi keys are never served (`refused`).
- **It holds `fs` and `net-stack`**, and nothing else. That it reads only what was named is its own rule and not the capability's: `fs` as a peer
  reaches every file (recorded, CLAUDE.md 26.7).
- **`serve secure`'s key** is made here from the hardware's random numbers, held in this program's memory, and never written anywhere. The TLS is
  `lib/tls` (`server` and `identity`).
- **One request at a time**, the next waits. It is for sharing files at home, not a web server for real load.
- **Fixed memory.** A file goes out one `IO_CHUNK` at a time, a folder's page is at most `PAGE` bytes and says how many names it left out,
  and what it has said is kept in a ring of `LINES` bytes.

Tests: `cargo test` in `lib/servecmd`, and `osdev test serve`.
