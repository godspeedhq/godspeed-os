# 188. X201: a changed driver of the same version ran the old one

**Status: FIXED (2026-12-29), seen on the X201.** Part of `backlog/178`.

## What happened

A driver was changed, packaged again without a new version, sent to the laptop and installed. The machine said `installed`, and ran the program it had before. The
only sign was `already fetched` in the middle of the output. A developer would have taken the change for one that did not work.

`godspeed-pm` keeps each version it is given in a folder of its own, and took a folder that was there for the same release. For a registry's release that
is so, because one never changes. For a file of the operator's own it is not.

## The fix

The manifest that is kept is compared with the one that is asked for. It holds the digest of the program and of the contract.

| What is kept | What happens |
|---|---|
| the same manifest | nothing: `already fetched, and the same` |
| another, from a file of the operator's | the new one takes its place once it is whole and checked, and the output says so |
| another, from a registry | refused: two different releases of one version are not settled here |

The same holds when a registry's release is fetched over a file of the operator's.

## The copy that is installed

A review of the change found that it went too far in one case. The copy that is installed is the one the supervisor starts, and replacing it deletes the record
of what its operator approved. A `no` at the install question, or a registry's release fetched over an installed file of the operator's, then left a driver that would not start at the next boot, and a service that
asks for nothing would have started without anybody's word. Now:

- An installed copy is not touched until the operator agrees to it: `install` asks, and `yes` on the line answers.
- A registry's release is refused while the operator's own file of that version is installed: `godspeed uninstall` comes first. This case has no test.
- The supervisor takes a missing record as not approved, and does not start the package.
