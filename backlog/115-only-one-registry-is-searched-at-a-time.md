# 115. Only one registry is searched at a time

**Status: OPEN (2026-12-12),** being fixed on `feat/registry-address`.

## What is wrong

1. **Installing from a second registry means switching first.** The settings file names several registries and
   one `use` line, and only that one is searched, so a package on another registry is not found until the
   operator edits `use`, and switching back is another edit. On Fedora a repository is added once and
   `dnf install` finds a package in whichever enabled one has it.
2. **`godspeed registry add` and `use`, and `godspeed config set`, change nothing.** Since backlog/fixed/114 they
   check what they are given and print a line for the operator to type. Every check they make is made again
   when the file is read, by line, so they are a second way to say what the file already says. `use` reads as
   if it switched.
3. **A machine with no filesystem says `NoFilesystem`.** Every godspeed command first reads its settings, and on
   a machine where `drives flash` has not been run that read fails with the error's name, not with what to do.

## Ruled out

- **Fedora's model as it is.** dnf merges every enabled repository and, when two offer one name, picks by
  `priority=` and then the higher version, and a key imported for one repository is trusted by rpm for any
  package. So any repository added can replace any package. Here a silent pick between two registries is a
  guess (CLAUDE.md 26.4), and each registry's key stays bound to its own root.
- **A priority between registries.** Only needed to pick, and nothing picks.
- **Allowing a repeat when both registries have one pin** (a mirror beside its original). It would be safe, the
  same root signing both, but it is a second rule to explain; a mirror is used in place of its original, the
  original turned off with `#`.
- **Skipping a registry that cannot be reached.** A search that leaves one out answers a smaller question than
  was asked; the command fails, naming it, and the operator turns it off with `#` if they mean to.

## The design (agreed 2026-12-12)

1. **Every registry not turned off is searched.** `search` and `list available` list every one's packages, with
   a `registry` column; the note says what each was verified by.
2. **A name is fetched from the one registry that has it.** `info`, `list versions`, `resolve`, `fetch` and
   `inspect` find which registries list the package. One: that one. None: not published. Two or more: refused,
   naming them, and saying to turn the unwanted one off with `#`. With one registry in the file nothing is looked
   up first: it is that one.
3. **What is fetched still remembers where it came from,** and `list updates` and `upgrade` ask there (as
   before).
4. **A package file is checked against the registry whose pin is its root,** found by the SHA-256 of the root 1
   it carries, not the one in use.
5. **`use` lines are no longer read.** A file that has one still reads (every machine written since 2026-10-16
   has `use default`), and `godspeed registry` says the line can go. No registry on, every one turned off with
   `#`, is a problem by line; a file naming none at all uses the image's, as before.
6. **`godspeed registry add` and `use`, and `godspeed config set`, go,** each answering with the line of the file
   to change, as `remove` and `move` already do. `godspeed registry` and `godspeed config` stay: what is in
   effect, and every problem by line.
7. **No filesystem is said as such:** "no filesystem - run `drives flash` first", before anything else is tried.

## Next

Build 1 to 7, the shell's help and refusals, the documentation (`utilities/61_godspeed.md`,
`docs/self-hosted-registry.md`, `docs/developer-services-design.md` 10.8), and the QEMU suites (`godspeed`,
`registry-domain`, `self-hosted-registry`): two registries searched together, a name on both refused, a package
installed from the second with no edit.
