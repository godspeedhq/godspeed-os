# 116. The registry move follows machines that do not exist

**Status: FIXED (2026-12-13),** on `feat/registry-address`, QEMU-verified; not pushed, no hardware card.

## What is wrong

1. **A mechanism with no user.** backlog/112 built a way for a machine to follow the default registry to a new
   address on its own: `retired <name> <old address>` lines in the image's `default-config`, a registry still at
   one of them and signed by the same root reached at the new one, a warning on every command and a `MOVED`
   note in `godspeed registry`. It exists for machines set up before a move and still in use after it. No
   machine runs Godspeed yet, and it is not at v1, so there is nothing to follow (CLAUDE.md 26.2).
2. **It costs a build variant and a suite.** A second shipped file (`default-config-simulated`), a cargo
   feature to select it, a branch in `osdev`'s build, a proxy mode in `scripts/simulated_registry.py`, and the
   `registry-domain` QEMU suite, which needs the live registry to run.

## Ruled out

- **Keeping it for the domain move.** The domain move is one line: the address on `registry default` in
  `services/godspeed-pm/default-config`, in a new image. A machine set up before that edits its own line.
- **Losing the test of a registry at its own domain.** `osdev test self-hosted-registry` already reaches a
  registry at the same sslip.io name, over verified TLS, under the same test certificate.

## The decision (the operator, 2026-12-13)

Take it out. It comes back, from backlog/112's history, if machines in the field ever need it.

## Done

- `config.rs`: `retired` is no longer a key (it reads as any unknown one); `Entry::Retired`, `Bad::RetiredHere`,
  the move and the address comparison it used are gone, with their host tests; `read` lost the flag that said
  whether `retired` lines were allowed. 17 host tests pass.
- `main.rs`: the "has moved" warning, the `MOVED` note in `godspeed registry` and the moved-address roots check
  are gone; a registry is reached at the address its line names.
- `default-config-simulated`, the `simulated-domain` feature and its `osdev` build branch are gone.
- The `registry-domain` suite is gone. `scripts/simulated_registry.py` serves a folder only; its proxy to the
  live registry is gone.
- Documentation: `utilities/61_godspeed.md` 2 and the shell's help say a move is the operator's edit;
  `docs/developer-services-design.md` records the change; backlog/112's plan and next step no longer name a
  `retired` line; the fixtures README.
- Not here: the CLI's own list of retired official addresses, on `godspeed-cli`'s unpushed
  `feat/registry-address` branch, is the same mechanism in the other repository and is still there.
- Gates: dash, doc refs, backlog, doc symbols, comment symbols, doc commands, line refs, foreign words,
  surface, commandments 22, stack fit on four targets; host tests pass.
- QEMU, 2026-12-13: `osdev test godspeed` 164 passed, 0 failed, including `selfcheck packages` online against the
  live registry with nothing skipped; `self-hosted-registry` 19/0; `script` 11/0, the whole `selfcheck` green twice
  in one boot (its packages part skips there, having no network).
