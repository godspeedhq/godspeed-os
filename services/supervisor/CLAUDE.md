# services/supervisor/: edit-time traps

- Do not add a `target_arch` test to `src/main.rs` or `build.rs`: ask a `has_*` flag that `build.rs` sets. Both files are counted in `SHARED-SURFACE.baseline.txt` (and `main.rs` in `SHARED-SURFACE-SITES.baseline.txt`), which may fall but not rise without a recorded reason, or `scripts/shared_surface_check.py` fails.
- An `IMAGES` row is the grant. Change its memory, core or peers and the service's `contracts/<name>.toml` with it, or `scripts/contract_check.py` and `IV-contract-authority` (`scripts/commandments.py`) fail.
- A name added to `MANAGED` must be embedded for every arch in `build.rs`, or named with a reason in `ARCH_EXEMPT`, or `scripts/service_embed_check.py` fails.
- `is_watched` must answer from `MANAGED`, and every spawn must set `SPAWN_FLAG_WATCHED` through it, or `V-managed-watched` fails.

More: README.md in this directory.
