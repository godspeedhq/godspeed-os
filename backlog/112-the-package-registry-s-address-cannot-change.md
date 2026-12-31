# 112. The package registry's address cannot change, and the default one carries a personal name

**Status: OPEN (2026-12-12).** The domain serves the registry since 2026-12-31, and both the image and the CLI use it.
What is left is under Next.

## What is wrong

1. **The default registry's address is a personal `workers.dev` address.** The default registry (then a
   constant in `config.rs`, now the `registry default` line of `services/godspeed-pm/default-config`) is `https://godspeed-registry.<a personal name>.workers.dev`, compiled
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
   TLS client (`lib/tls/src/client.rs`) verifies ECDSA only (P-256, P-384), and the chain must end at a root
   in the `tls-roots` folder, which holds ISRG Root X2 alone at first.

## What is ruled out

- **Changing a registry's signing root silently.** The root is what says which registry it is. A move keeps
  the root; a registry with another root is another registry.
- **Following a retired address for a registry signed by any other root.** Only the default's own root
  moved automatically, while that existed.
- **Moving machines on their own at all, before v1** (the operator, 2026-12-13). No machine is in use yet, so
  nothing needs following (CLAUDE.md 26.2); the move is the operator's edit of a line. It comes back, from this
  entry's history, if machines in the field ever need it.

## The plan (decided 2026-12-12 by the operator)

1. A registry's address can change, keeping its name and root. (First built as `godspeed registry move`;
   since backlog/fixed/114 the operator changes the address on its line, and `move` says so.)
2. Machines moved on their own, through `retired` lines in the image's `default-config`. Built, then
   taken out on 2026-12-13 with its `registry-domain` suite (above, "ruled out").
3. The hosting requirements written in `utilities/61_godspeed.md` section 2.
3a. RSA is NOT supported, said plainly (the operator's call, 2026-12-12). It was built (commit `789f6156`:
   PKCS#1 v1.5 and PSS, heap-free, 9 tests, the live suite 174/0) and withdrawn: the registry works end to
   end with ECDSA, and a registry of one's own can use an ECDSA certificate. ECDSA-only limits reach, not
   security.
4. **The new domain is not set up yet.** The default stays at the `workers.dev` address until the domain
   serves the registry. Then, in one change: the new address goes on the `registry default` line, and the new
   domain's certificate chain is checked live against the TLS client's limits. A Cloudflare custom domain may be issued by another certificate authority than `workers.dev`'s
   Let's Encrypt, and if so that root ships in the `tls-roots` folder too.

## Done so far on the branch

- `config.rs`: a list of retired addresses (empty), an address comparison, and the move, with four host
  tests. A test was seen to fail with the root check removed.
- `main.rs`: the `move` subcommand, and the automatic move in `load`, which every command reads through.
- The shell: the `[y/N]` question, the help text, and `move` refused as the start of a pipe.
- `utilities/61_godspeed.md`: the command, moving, and running a registry of your own.
- `scripts/host_test_check.py` runs the TLS crate's 46 tests on every build; nothing ran them before. With
  the P-256 handshake scheme mapped to the P-384 verifier, it failed.
- `osdev test godspeed` checks `registry move` (asks, moves, refuses the same address, an unknown registry,
  `http://`, and a pipe): 174 passed, 0 failed against the live registry, 2026-12-12.

- The automatic move, rehearsed in QEMU before the domain exists: a `registry-domain` suite (since removed) built
  `godspeed-pm` with a `simulated-domain` feature (its default at `https://registry.10-0-2-2.sslip.io:8443`, workers.dev
  retired). Public DNS (sslip.io) answers that name with QEMU's host address, where
  `scripts/simulated_registry.py` serves the real registry's files under a test certificate
  (`osdev/fixtures/sim-registry-*`). An old machine's settings moved on its first command and once only; the
  new address was refused until its root was trusted, then reached over verified TLS; the signed files matched
  the same pin; a registry at the old address with another root stayed. 13 passed, 0 failed, 2026-12-12.
- 2026-12-13, the operator: the automatic move is taken out (the `retired` lines, `config::moved`,
  `default-config-simulated`, the `simulated-domain` feature and the `registry-domain` suite). Reaching a
  registry at its own domain over verified TLS stays tested by `osdev test self-hosted-registry`, which serves
  a folder at the same sslip.io name and test certificate.
- `godspeed-cli`: the same mechanism (`be8fcaf`, a list of retired official addresses followed by `resolve`,
  with 4 unit tests) was reverted by `e5aaa52` for the same reason, leaving the CLI as its `main` has it. The
  branch, `feat/registry-address`, was deleted on 2026-12-14. Moving the official registry is changing
  `OFFICIAL` in a CLI release.

## The domain (2026-12-31)

`registry.godspeedhq.org` is a custom domain of the same Worker. It serves what the first address serves, and the signing root is unchanged.

- **Its certificate is from another authority**, Google Trust Services, as was foreseen above. A machine with the first root alone refused it, naming the reason; with GTS Root
  R4 added it verified. Seen on the X201. The image now gives a new machine both roots.
- **GodspeedOS:** the address is on the `registry default` line, and the domain's real chain is a host test of `lib/tls`.
- **The CLI:** the official address is the new one alone.
- **The first address is retired, not kept** (decided 2026-12-31). Nobody outside the project uses a release yet, so nothing is kept alive for them. A machine or a CLI from
  an earlier release is moved by hand: `docs/registry-address.md`.

## Next

1. The registry's own settings file switches the first address off (`workers_dev = false`, `preview_urls = false`). Without it, its next deployment would switch the address
   back on, which is the deployment tool's default when no route is listed.
2. The registry's deployment asks the registry to sign again at the address in its REGISTRY_URL variable. That must be the new one first.
3. Releases of GodspeedOS and of the CLI with the new address.
