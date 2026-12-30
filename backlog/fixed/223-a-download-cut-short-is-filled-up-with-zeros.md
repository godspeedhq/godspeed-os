# 223. A download cut short is filled up with zeros

**Status: FIXED 2026-12-30.** Found in QEMU, by a test for `backlog/219` whose server ended without warning.

When the other end resets a connection, `net-stack` keeps what had arrived until its client has read it. But the search for the connection a
request names left out those that had ended, so the request fell through to the answer for something `net-stack` does not own: a byte 0. A read takes
whatever follows its tag for data, so the client got one byte of zero, asked again, and got another.

- Over `http` the zeros were written into the file, one for each request, until it had the size the server had promised. `download` would then have
  said it was saved. In the test it had added 6 KiB of them in 37 seconds, and the prompt was not back after two minutes.
- Over `https` the made-up bytes do not decrypt, so it ended with `DecryptFailed` after 16,195 of them.
- What had really arrived and was still waiting was never given to the client.

It has been so since connections were given as capabilities. An orderly end was not affected, only a reset or a peer that stopped answering.

## What was done

- A connection is found by its capability until it is released, ended or not. Reading gives what is left; then it is released, and the next request is
  refused by the kernel, which is how the client learns that it is over.
- Sending on one that has ended is refused, as before.
- A request for something `net-stack` no longer owns is answered with nothing, not with a byte. A read held while its connection was released
  would have been given one zero the same way.

`osdev test download` has a server that promises 600,000 bytes, sends 400,000 and resets the connection. With the old code the prompt does not come
back; now the download fails, and leaves no file.
