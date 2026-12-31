# 256. Nothing says which packages are official

**Status: OPEN - agreed as an idea on 2026-12-31, to be come back to. Nothing is built.**

A release is `godspeed/...` only when a key on the registry's signed list of publishers signed it, so nobody else can take that name. But `godspeed search` shows a package, its
latest version and its description, and nothing that says which packages are Godspeed's own.

## What it should look like

```
PACKAGE                    KIND     LATEST  STANDING   BY
godspeed/ironlake-display  driver   0.4.4   official   godspeed
godspeed/some-nic          driver   1.2.0   official   (contributor)
someone/other-nic          driver   0.3.0   community  someone
```

## Proposed

1. **The kind is a column, not part of the name.** Driver, app, service or utility is already in the signed contract. `godspeed/drivers/<name>` would repeat it, and a change of kind
   would rename the package.
2. **Official means three things:** we read the source, we built the release from that source ourselves, and we fix it when it breaks. Signing a file that somebody sent is not enough.
3. **Whoever wrote it keeps the credit.** The signature says who stands behind a release; `BY` says who wrote it.
4. **A package cannot call itself official.** The machine works it out from the signed list, and for the official registry alone. A registry of somebody's own could otherwise show the
   same word.
5. **How a contributor's package becomes official:** it is published as `someone/other-nic`; if it is taken on, it is reviewed, built and released as `godspeed/other-nic`, with its author's name.
6. **No middle standing**, such as reviewed but not ours. It would be read as official.

With the driver discovery of `backlog/245`: when two packages drive one device the official one is listed first, and the machine still does not choose.

## To settle

- Where the author's name is kept, so that it is signed with the rest.
- What becomes of `someone/other-nic`, and of the machines that have it, once `godspeed/other-nic` exists.
- What a machine shows for a package installed from a file.
