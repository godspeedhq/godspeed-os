# 117. A requirement could come from another registry

**Status: FIXED (2026-12-13),** on `feat/registry-address`, QEMU-verified; not pushed, no hardware card.

## What is wrong

1. **Dependency confusion.** `godspeed plan` marks a requirement that is not here `fetch`, and the shell then
   fetched it with a plain `godspeed fetch`, which searches every registry in the file. With two registries,
   the `dep-store` that `dep-user` needs could come from one that is not `dep-user`'s, signed by another key.
   The rule that a package two registries offer is refused (backlog/fixed/115) stops the case where both are
   searched at once, but not a requirement fetched from the wrong registry first, or one only the other
   registry publishes.
2. **`upgrade` searched too.** It reads the newest version from the package's own registry (`list updates`
   asks there), then fetched it with the same plain `fetch`. The documentation said `upgrade` asks the
   registry a package came from; the fetch did not.
3. **A requirement already here was taken whatever its origin.** A copy fetched or installed from another
   registry satisfied the plan.

## Ruled out

- **Teaching the shell which registry to use.** What a package came from is the package manager's record
  (each copy's `origin`), so the rule is the package manager's, and the shell only passes on what the plan says.
- **Refusing a package file's requirements.** A package file the operator trusts has no registry behind it.
  What it needs comes from the one registry that publishes it, a name two offer being refused, as before;
  `osdev test deps` installs that way.

## The decision (the operator, 2026-12-13)

Fetch a requirement only from the registry of the package that needs it, and refuse otherwise.

## Done

- `packages.rs`: `origin` says where a package's fetched copies came from: nowhere, one registry (or the
  operator's file), or two.
- `main.rs`: a package fetched here is asked of its origin and no other, for `info`, `fetch`, `inspect`,
  `list versions` and `resolve`; refused, naming the line, when that registry is turned off or gone, and when
  its copies came from two. `fetch` and `resolve` take `from <registry>`: that registry alone, refused if the
  package was fetched here from another. So `upgrade`'s fetch now goes to the origin with no change in the shell.
- `install.rs`: the plan refuses a requirement fetched or installed from another registry than the package's,
  naming both, and marks one not here `fetch from <registry>`.
- The shell's install reads that registry from the plan and runs `resolve ... from` and `fetch ... from`;
  `godspeed help fetch` and `help resolve` show the new form.
- `utilities/61_godspeed.md` 2 has a table of every change to the registry list and what follows from it
  (add, turn off, take away, move, plain http, a name two offer, back to the image's); 4f and the plan's
  `state` say where a requirement comes from. `docs/self-hosted-registry.md` 4 and
  `docs/developer-services-design.md` 16.3 too. Two `config.rs` comments still named `use`.
- `osdev test self-hosted-registry` publishes `dep-store` and `dep-user` into its folder and serves it at two
  addresses: a package fetched here is asked of its registry though another offers the name, never fetched
  from another even by name, and not looked for elsewhere when its line has `#`; a requirement fetched from
  the other is refused; removed, the install fetches it from the right one, and `list fetched` says so.
