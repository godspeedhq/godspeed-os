# 215. A lost SYN-ACK was never sent again

**Status: FIXED 2026-12-30, found reading the code for `backlog/212`.** It was `net-stack`'s, so every machine's.

When somebody connects to this machine, `net-stack` answers with a SYN-ACK, and a timer sends it again if nothing comes back. `poll_one` in
`services/net-stack/src/tcp.rs` has a branch that does so, but the branch for every other state's timer stands before it: that one took the timer, found nothing in
its own list to send, and set it again. So the answer went once. If it was lost, the connection waited for the caller's own timer, a second or more, to ask again.

The general branch now leaves that state to its own. The self-test lets the timer of an unanswered SYN-ACK run out and looks for another; with the condition taken
away it fails.
