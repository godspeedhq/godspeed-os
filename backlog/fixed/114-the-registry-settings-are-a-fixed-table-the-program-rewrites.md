# 114. The registry settings are a fixed table the program rewrites

**Status: FIXED (2026-12-12),** on `feat/registry-address`, QEMU-verified; not pushed, no hardware card.

## What is wrong

1. **A machine knows at most eight registries.** `MAX_REGISTRIES = 8` and `FILE_MAX = 2048` in
   `services/godspeed-pm/src/config.rs`: the whole settings file is read into one 2 KiB buffer and its
   registries into a table of eight. The bound is how the reader is built, not a rule anyone chose.
2. **The program rewrites the file the operator owns.** `godspeed registry add`, `use`, `remove` and `move`,
   `godspeed config set`, and the automatic move of the default registry (in `main.rs`) each
   rebuild the file and write it over the old one in one `fs.write`. `fs` keeps its metadata crash-consistent,
   not a file's contents (CLAUDE.md 6.1), so a power cut during any of them can leave a file that does not
   read. And a file a program rewrites is not plainly the operator's.
3. **What a new machine knows is Rust.** The default registry and the addresses it has left are constants in
   `config.rs`; changing the default registry's domain means editing code.
4. **A registry is HTTPS only, by a DNS name.** `config::url` refuses `http://` and an IP address. A lab or
   test server with no certificate, or no name, cannot be a registry, although the signatures, not TLS, are
   what make a registry trustworthy (`docs/self-hosted-registry.md` 2), and `godspeed download` already
   speaks plain HTTP to an IPv4 address (`config::link`).

## Ruled out

- **A larger table.** Any number is still a number; the file is read through a window instead, and its only
  bound is one line's length.
- **Copy-then-rename, or rewriting in place.** Both keep the program writing the operator's file; the first
  needs a rename that replaces in one step, the second can be cut half-shifted. Nothing is written at all.
- **Unsigned registries.** Signing keys need no authority (`godspeed-trust keygen`), every package is signed by
  its publisher anyway, and a machine with no registry already has `godspeed install <file>.gsp`.
- **Falling back to another registry when the one in use fails.** Exactly one is in use; switching is the
  operator's (CLAUDE.md 26.4).

## The design (agreed 2026-12-12)

1. **The file is the operator's, and the program only reads it.** Read in a sliding window of fixed size, one
   line at a time; any number of registries; a line longer than the line bound is refused by number. Every
   command checks the whole file and names each problem by line.
2. **`#` comments a line out.** A commented registry does not exist: not listed, not a duplicate. A `use` that
   names one says it is commented out, and on which line.
3. **`godspeed registry add <name> <url> <root>` and `use <name>` check, then print the line to write.** They
   write nothing. `remove` and `move` go: deleting or changing a line is the editor's (`edit`). `godspeed config
   set` likewise prints its line.
4. **What a new machine starts with is a file in the source,** `services/godspeed-pm/default-config`, in the
   settings file's own form: the registries, `use`, `retired` lines and the plain settings. It is compiled into
   the image and written once, on first start, when the settings file does not exist (a create, never a
   rewrite). A host test refuses a shipped file that does not read, uses `http://`, or retires an address its
   registry is still at.
5. **A retired address moves at read time.** `retired <name> <old url>`: a registry named `<name>` at that
   address, signed by the shipped registry's root, is used at the shipped address, and each command says so
   in a row, asking the operator to change the line. Nothing is rewritten.
6. **Plain `http://` registries, by name or IPv4 address,** with a row on every command that reads one: what
   is fetched is visible on the network; the signatures are still checked.

## Done

- `config.rs` reads the file through a fixed window, a line at a time (`Lines`, over a `Text` that is the
  file through `fs` or bytes in a test): any number of registries, a line at most 512 characters. Repeated
  names are found with a fixed bit filter and a rescan only on a likely repeat, so memory does not grow with
  the file. 21 host tests, among them a reader fed one byte a call, 1000 registries, a repeat 300 lines
  apart, every problem by its line, and both shipped files; six mutants of the reader, each caught.
- `services/godspeed-pm/default-config` (and `default-config-simulated` for the rehearsal build) is what a new
  machine starts with, compiled in and written once, on first start. The default registry and its retired
  addresses are lines in it, not Rust.
- `godspeed registry add` and `use`, and `godspeed config set`, check and print their line; `remove`, `move`
  and `registry list` point at the file. The shell asks nothing for them now. A retired address is reached at
  its new one on every command, which asks for the line to be changed.
- Plain `http://` registries by name or IPv4 address (`source::Plain` over `download::plain_get`), with a
  warning in every answer's status note, and `godspeed check` reaching one without TLS.
- Two shell faults found on the way: `echo "..."` in a pipe kept its quotes, against `utilities/8_echo.md`;
  and the status note under a list was cut at 240 bytes, which a warning and a verification chain together
  pass.
- QEMU: `osdev test godspeed` 167 passed, 0 failed (the live registry included); `registry-domain` 15/0;
  `self-hosted-registry` 13/0, now also installing from the same folder over plain HTTP by `10.0.2.2`. All
  2026-12-12.
