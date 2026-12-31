# The registry moved: `registry.godspeedhq.org`

**Status: done 2026-12-31 (`backlog/112`).** What to change on a machine or a computer that still uses the first address.

The official package registry answers at `https://registry.godspeedhq.org`. Its first address, one ending in `workers.dev`, is retired. It is the same registry: the same packages, the
same accounts, and the same signing root (`sha256:d769d1a6...`). Nothing has to be published or installed again, and installed packages go on working.

| what you have | what to do |
|---|---|
| GodspeedOS, installed new from an image after v0.35.0 | nothing |
| a machine set up by v0.35.0 or earlier | section 1 |
| the `godspeed` tool, v0.5.0 or earlier | section 2 |
| a CI job that names the registry | section 3 |

## 1. A GodspeedOS machine

Two things were written on its disk when it first started, and an image never rewrites them: the address, and the certificate authorities it trusts. The new address has its certificate
from another authority, so both change.

**The simple way.** Start an image newer than v0.35.0, and take both away. The next `godspeed` command writes them anew:

```
delete /system/services/godspeed/config
delete /system/services/godspeed/roots recursive
godspeed check
```

This loses what you changed in the settings file yourself, such as a registry of your own. If you did, keep the file and change it by hand.

**By hand.** Change the address on its line, and leave the rest of the line as it is:

```
edit /system/services/godspeed/config

registry default https://registry.godspeedhq.org sha256:d769d1a64c3105c8da0ffcc2f54aba1c3a16ce4ae707a6d206556f08824a146d
```

Then add the authority, Google Trust Services' GTS Root R4, as a file in `/system/services/godspeed/roots/`. It decides whom the machine believes, so check it before it goes there. On your
computer, fetch `https://i.pki.goog/r4.crt`, compare its SHA-256 with the one below, and bring it over (`docs/connecting.md` has the ways):

```
349dfa4058c5e263123b398ae795573c4e1313c83fe68f93556cd5e8031b3c7d
```

`godspeed check` says whether it worked: `registry` is the new address, and `tls` is `verified`.

## 2. The `godspeed` tool on your computer

Update it. The new address is built in. If you publish packages, your login is stored under the old address: in `credentials.toml` (`~/.config/godspeed/`, or `%APPDATA%\godspeed\` on Windows)
change that address to `https://registry.godspeedhq.org` wherever it stands, and `godspeed whoami` answers as before. Without that, `godspeed login` makes a new token, which has to be approved again.

An older tool reaches the registry with `--registry https://registry.godspeedhq.org`.

## 3. A CI job

Set the variable GODSPEED_REGISTRY to `https://registry.godspeedhq.org`, or leave it out with a tool that has it built in. The token does not change.

## A registry of your own

Nothing changes for it. A machine may know several, one line each (`utilities/61_godspeed.md` 2, `docs/self-hosted-registry.md`).
