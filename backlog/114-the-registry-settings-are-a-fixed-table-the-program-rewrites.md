# 114. The registry settings are a fixed table the program rewrites

**Status: OPEN (2026-12-12),** being fixed on `feat/registry-address`.

## What is wrong

1. **A machine knows at most eight registries.** `MAX_REGISTRIES = 8` and `FILE_MAX = 2048` in
   `services/godspeed-pm/src/config.rs`: the whole settings file is read into one 2 KiB buffer and its
   registries into a table of eight. The bound is how the reader is built, not a rule anyone chose.
2. **The program rewrites the file the operator owns.** `godspeed registry add`, `use`, `remove` and `move`,
   `godspeed config set`, and the automatic move of the default registry (`move_retired` in `main.rs`) each
   rebuild the file and write it over the old one in one `fs.write`. `fs` keeps its metadata crash-consistent,
   not a file's contents (CLAUDE.md 6.1), so a power cut during any of them can leave a file that does not
   read. And a file a program rewrites is not plainly the operator's.
3. **What a new machine knows is Rust.** `DEFAULT_REGISTRY` and `RETIRED_DEFAULTS` are constants in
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

## Next

Build 1 to 6 in that order, then the documentation (`utilities/61_godspeed.md`, `docs/self-hosted-registry.md`,
`docs/developer-services-design.md` 10.8), then the QEMU suites that drive `registry add`, `use` and `move`
(`registry`, `registry-domain`, `self-hosted-registry`, and the plain-HTTP case in the last).
