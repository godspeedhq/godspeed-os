# 161: the VisionFive's network has only been tried on a good link

**Status: OPEN (2026-12-27).** Step C of `backlog/155`: the stand-in for `net-stack` that loses, repeats, reorders and
damages frames is built and passes in QEMU. No board has run it.

## Steps

- [ ] Files of known content fetched through it, each compared byte for byte.
- [ ] `ping`, `net dns` and a quit with `[q]` while it runs.
- [ ] The same after plain `restart net-stack` puts the real one back.
