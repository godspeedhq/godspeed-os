# 141. A broken download starts again from nothing, and is not retried

**Status: OPEN (2026-12-22).** Opened on the operator's word: "Open the backlog for download resume and retry."
The switching between the cable and the radio belongs to the programs using `net-stack`, not to `net-stack`
(the operator, 2026-12-22, after `backlog/fixed/139` 2), and `download` is the first of them.

## Evidence

- `utilities/65_download.md`, recorded: "No resume and no retry yet. A download that breaks starts again from the
  beginning when it is run again ... resuming is what will make that cheap, and it is the next step."
- `backlog/fixed/139` 2, carded 2026-12-22 on the Pi 4: a link change ends every open connection at once, loudly
  (`ended 1 open connection(s)`), and the client sees its stream end. A download caught in one loses everything
  it had, though its bytes were already on disk in `<file>.partial`.

## The design (agreed in outline 2026-12-22)

**The state lives in a file of its own, `<file>.partial.state`**, beside the partial, and the partial holds only
the file's own bytes. `fs` has no truncate (`stdlib/rust/src/fs.rs`): `download` sizes the partial up front
(`create_sized`) and fills it with `write_at`, so state kept inside it would have to be cut off at the end by
copying the whole file. Kept apart, the rename to `<file>` is unchanged and the state file is deleted after it.

The state is one fixed-size record, rewritten in place with `write_at`: the link as typed and where its
redirects ended, the total size, the server's version of the file (`ETag`, or `Last-Modified`), the bytes
written, and a checksum over the record. A torn, missing or disagreeing record (its size not the partial's)
means start again, saying why.

**Resume:** a `download` that finds a state for the same link asks for the rest, `Range: bytes=N-` with
`If-Range: <version>`. A `206` with the matching `Content-Range` carries on at N; a `200` (the file changed, or
the server does not do ranges) starts again from 0 and says which. Two versions of a file are never joined.
N is a whole number of `write_at` blocks (an offset must be a multiple of 508), which `download`'s whole-chunk
writes already give.

**Retry:** within one run, a connection that breaks after bytes arrived is retried by resuming: the card says
so each time, the tries are bounded, and the wait for the network to come back is bounded too (CLAUDE.md 26.4:
a retry nobody sees is the rejected kind; 26.6: bounded). A refusal (a 4xx, a failed certificate check) is not
retried: it is a truth, not an interruption.

**Quit with `q`** keeps the partial and its state; the next run resumes from them instead of deleting them.

## To settle while building

1. **Durability.** `gs::fs` has no per-file flush (`quiesce` is the shutdown's), so after a power cut the
   recorded count may be ahead of what reached the disk. Either the record carries a checksum of the last chunk,
   re-read and compared on resume (stepping back a chunk on a mismatch), or a resume after an unclean shutdown
   starts again. To choose from what `fs` actually orders.
2. **The retry bound and the wait**, as numbers in `godspeed config` beside `timeout-secs`, or fixed.
3. **`godspeed fetch`** (a package) shares the same HTTP layer; whether it resumes too, or only `download`.

**Next step:** settle 1, then build in `services/godspeed-pm/src/download.rs`, with an `osdev test download`
case that breaks a transfer mid-way (the host-side server closing the connection) and checks the file is whole
and that only the rest was fetched.
