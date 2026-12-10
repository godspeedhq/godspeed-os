# contracts/ - edit-time traps

- A contract key grants nothing by itself: the grant is the supervisor's spawn request (CLAUDE.md
  13.6). Change both: for the keys they reconcile, `scripts/contract_check.py` and
  `IV-contract-authority` in `scripts/commandments.py` fail when the two disagree.
- A new capability key in the schema needs an entry in `[kernel.contract_privileges]` or
  `[kernel.contract_not_reconciled]` of `COMMANDMENTS.baseline.toml`, or `scripts/commandments.py` fails.
- Removing a key, making one required or tightening a pattern is a break: `scripts/surface_check.py`
  fails until it is recorded with `--accept-break "<reason>"`. An added key needs `--bless`.

More: README.md in this directory.
