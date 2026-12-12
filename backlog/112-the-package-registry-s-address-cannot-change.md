# 112. The package registry's address cannot change, and the default one carries a personal name

**Status: OPEN (2026-12-12),** being fixed on `feat/registry-address`.

## What is wrong

1. **The default registry's address is a personal `workers.dev` address.** `DEFAULT_REGISTRY` in
   `services/godspeed-pm/src/config.rs` is `https://godspeed-registry.bankole-422.workers.dev`, compiled
   into every image. It should be a proper domain name.
2. **A registry's address cannot be changed.** `godspeed registry` has `add`, `use` and `remove`, and
   nothing that updates a registry once it is added. `remove` refuses the registry in use.
3. **Moving the default would strand installed packages.** A fetched package remembers its registry by name
   (its `origin`), and `list updates` and `upgrade` look that name up in the configuration and use the
   address the configuration holds for it now (`with_ready` in `services/godspeed-pm/src/main.rs`). The
   only way to give `default` a new address today is to hand-edit the configuration file. Removing
   `default` and adding a new name instead leaves every package fetched from it answering "the registry it
   came from is no longer in `godspeed registry`".
4. **Running your own registry is possible but its requirements were not written down in one place.** The
   TLS client (`lib/tls/src/client.rs`) offers TLS 1.3, `TLS_AES_128_GCM_SHA256` and X25519 only, and ECDSA
   signatures only (P-256, P-384). The chain must end at a root in the `tls-roots` folder, which holds ISRG
   Root X2 alone at first.

## What is ruled out

- **Changing a registry's signing root silently.** The root is what says which registry it is. A move keeps
  the root; a registry with another root is another registry.
- **Following a retired address for a registry signed by any other root.** Only the default's own root
  moves automatically.

## The plan (decided 2026-12-12 by the operator)

1. `godspeed registry move <name> <url> [yes]`: the same registry at a new address, keeping its name and
   root, asked `[y/N]` in the shell because requests go to another host.
2. Machines move on their own: `RETIRED_DEFAULTS` lists every address the default has left. A registry still
   at one of them and signed by the default's root is moved to the current address by the next command,
   which says so. The operator chose this over leaving it to each machine's operator.
3. The hosting requirements written in `utilities/61_godspeed.md` section 2.
4. **The new domain is not set up yet.** The default stays at the `workers.dev` address until the domain
   serves the registry. Then, in one change: the new address goes in `DEFAULT_REGISTRY`, the old one in
   `RETIRED_DEFAULTS`, and the new domain's certificate chain is checked live against the TLS client's
   limits. A Cloudflare custom domain may be issued by another certificate authority than `workers.dev`'s
   Let's Encrypt, and if so that root ships in the `tls-roots` folder too.

## Done so far on the branch

- `config.rs`: `RETIRED_DEFAULTS` (empty), `same_address`, `is_retired`, `moved_from_retired`, with four host
  tests. A test was seen to fail with the root check removed.
- `main.rs`: the `move` subcommand, and the automatic move in `load`, which every command reads through.
- The shell: the `[y/N]` question, the help text, and `move` refused as the start of a pipe.
- `utilities/61_godspeed.md`: the command, moving, and running a registry of your own.

## Next

Build and pass every gate; run `move` and the automatic move in QEMU (the automatic move with a test build
whose `RETIRED_DEFAULTS` names the address the image starts at); then the domain, when it is live.
