# contracts/

The JSON Schema every service contract is validated against: `schema/service.schema.json`. No
contracts live here; each crate carries its own, at `services/<name>/contracts/<name>.toml` or
`examples/<name>/contracts/<name>.toml`. The format is CLAUDE.md 13.1, the validation CLAUDE.md 13.4.
What each key means is the `description` beside it in the schema.

## A contract declares; it does not grant

The kernel never reads a contract. Authority comes from the supervisor's spawn request (CLAUDE.md
13.6), so a key added to a contract without the matching grant does nothing. Two checkers, on every
build, hold the declaration and the grant together:

- `scripts/contract_check.py`: memory limit, placement core, `ipc_send`, the device class and
  `resource_mint` against the spawn row, and `log_write` / `console_push` against what the crate does.
- `IV-contract-authority` in `scripts/commandments.py`: the privilege keys against what is granted.
  Every capability key in the schema must be mapped in `[kernel.contract_privileges]` or listed in
  `[kernel.contract_not_reconciled]` of `COMMANDMENTS.baseline.toml`.

`placement.core` REQUIRES a core and `placement.prefer_core` prefers one (CLAUDE.md 9.2, 13.2); the schema checks
each for range (0-15) and refuses both together, and `contract_check.py` fails a spawn row whose strict flag
disagrees with the key (`backlog/fixed/01`).
`hw_pio` and `spawn` are dead keys, kept because removing a key is a breaking change.

## Changing the schema

The schema is covered surface (`docs/compatibility.md`). `scripts/surface_check.py` holds it against
`scripts/SURFACE.baseline.txt`: an added key is growth (`--bless`); a removed key, a new required key
or a tightened pattern fails until recorded with `--accept-break "<reason>"`.

## Validating

```bash
osdev validate
```

Checks every `.toml` in a `contracts/` directory against the schema. No build path runs it, so run it
by hand after touching a contract or the schema.
