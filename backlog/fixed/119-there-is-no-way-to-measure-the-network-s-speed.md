# 119. There is no way to measure the network's speed: `net speed`

**Status: FIXED (2026-12-17), T630 carded on its cable and the USB radio (Evidence, at the end).** Asked for by the operator: "just as we use speedtest to test our
internet, I want GodspeedOS to be able to do the same". Design agreed in conversation the same day. Built on
`feat/net-speed` and passing `osdev test net-speed` in QEMU (16 checks); closed when the T630's cable and one radio
have given their first figures, recorded in backlog/93. "As built" at the end says where it differs from the mock.

## Why

The operator's link is 1 Gbit/s and GodspeedOS does not come close (backlog/93: the T630's cable 3.0 to 3.8 MiB/s,
the Pi 4's cable about 1.5 MiB/s, the radios tens to hundreds of KiB/s). Every figure so far came from
`godspeed fetch` or `download`, which also decrypt, write to the disk and draw a bar, so a slow result never says
whether the network was slow or something after it. There is no measure of the network alone, none of upload, and
none that takes the internet out of the question.

## What it is

A subcommand of the existing `net` (`utilities/40_net.md`), not a new utility: `net` reads the network and never
changes it, and a speed test fits that.

```
net speed                  the first target in the settings (the image's: Cloudflare), download, upload, latency
net speed <name>           a target named in the settings
net speed <ip|host>[:port] an address given there and then, over plain HTTP
net speed config           the targets in effect, where each came from, and the file's path
net speed config edit      the settings file, opened in the editor and checked when it closes (as backlog/120)
```

- **Download and upload**, each a fixed amount (about 25 MB) or a time cap, whichever comes first, so it never runs
  on; `q` stops it, as every wait does (`0_conventions.md`, the quit rule). The bytes are discarded: no disk, no
  screen, so it measures the network path alone.
- **Latency:** time to the first byte, and the connect.
- **What it ran over:** cable, radio or USB radio (`nic-driver`, `wifi-driver`, `wifi-usb`), and the link's
  negotiated speed, so a result is read against what the link offers.
- **Where the time went**, as `download`'s `time` row does: `nic-driver`, `net-stack`, the trip between them, and the
  reads that found nothing and waited (`tcp::Spent`, backlog/93 item 12). This is the point of it: a number that
  says where GodspeedOS is slow.
- **It pipes** (`0_conventions.md` rule 12): on the console a card, piped a typed table. Below.
- `speedtest` is a foreign-word hint (`FOREIGN_HINTS`): typed, it answers ``try `net speed` ``. "Speedtest" is
  another company's mark, and the project's habit is its own words (CLAUDE.md Appendix B.4).

## What it looks like (mock, agreed by the operator 2026-12-13)

The layout and the choices under it are agreed; the figures are made up for the mock, and no `gsh>` prompt is shown, since nothing here has been typed yet, in the range backlog/93 measured on the T630's cable.

**While it runs**, the same shape as `download`: one line of words and the bar under it, then the next phase.

```
net speed
net speed: cloudflare, https://speed.cloudflare.com, over the cable
latency   18 ms
download  41%  10.3 / 25.0 MiB  3.6 MiB/s  about 4 s left  [q] quit
#################-------------------------------
```

**When it is done**, a card (`key value note`, as `download` and `godspeed` print theirs):

```
key       value                    note
target    cloudflare               https://speed.cloudflare.com (104.16.248.249), TLS
link      cable, 1000 Mbit/s full  RTL8168; the most it carries is 119 MiB/s
latency   18 ms                    to the first byte, the best of 5; connecting 21 ms
download  3.6 MiB/s  30 Mbit/s     25.0 MiB in 6.9 s, 3% of the link
upload    410 KiB/s  3.4 Mbit/s    10.0 MiB in 25.0 s, stopped at the 25 s cap; 0.3% of the link
time      waited 5.6 s of 6.9      download: 6,342 reads of net-stack, 512 found nothing; nic-driver 0.8 s,
                                   net-stack 0.1 s, decrypting 0.4 s
```

**Piped**, a typed table, one row per measurement, every figure an `Int` so `where`, `sort` and `to json` work on
numbers, not on text with units in it. A cell that does not apply is `Empty`, shown `-`.

```
net speed | select test kib_per_s mbit_per_s link_pct
test      kib_per_s  mbit_per_s  link_pct
latency   -          -           -
download  3686       30          3
upload    410        3           0

net speed mypc | where test=download | select kib_per_s
kib_per_s
41200

net speed | to json
[{"test":"latency","bytes":0,"ms":18,"kib_per_s":null,"mbit_per_s":null,"link_pct":null,"waited_ms":null},
 {"test":"download","bytes":26214400,"ms":6944,"kib_per_s":3686,"mbit_per_s":30,"link_pct":3,"waited_ms":5600},
 {"test":"upload","bytes":10485760,"ms":25000,"kib_per_s":410,"mbit_per_s":3,"link_pct":0,"waited_ms":21300}]
```

Columns: `test` (`latency`, `download`, `upload`), `bytes`, `ms`, `kib_per_s`, `mbit_per_s`, `link_pct`,
`waited_ms` (of `ms`, the reads that found nothing), `target`, `over` (`cable`, `wifi`, `wifi-usb`). The card's
note text is the console's alone.

**Choices made for it** (agreed with the mock):

- **Bytes first, bits beside them.** Every size in GodspeedOS is in bytes; an internet plan is sold in bits. The
  card shows both, the bytes first; the table carries both as numbers.
- **The share of the link** (`link_pct`), because "3.6 MiB/s" means nothing until it is set against the 119 MiB/s
  the cable can carry, and that is the number the operator is after.
- **No verdict.** The card does not say why it was slow ("your router", "the server"); the `time` row says where
  the time went, measured, and the reader judges. A guessed cause is the thing this project refuses to print.
- **No dial, no colour.** The bar `download` already draws is enough, and a pipe carries no decoration.
- **Upload stops at a time cap** as well as a size, because it will start slow (the 2 KiB send arena, backlog/93 item 7, since backlog/fixed/132), and
  a test that takes minutes will not be run.

## The targets, and the settings

Not hard-coded: the registry's address was, and backlog/112 was about undoing it. The pattern is the registry
settings' (`utilities/61_godspeed.md` 3, backlog/fixed/114):

- `/system/services/net/speed`, the operator's, read a line at a time, one target a line, `#` turning one off:
  ```
  # name        address
  cloudflare    https://speed.cloudflare.com
  mypc          http://192.168.1.20:8080
  ```
- The image carries a default with the `cloudflare` line alone; a missing file is written from it on first use, so
  the file shows what is in effect. Deleted, it is the image's again.
- A line that does not read is named by its number, never skipped; a file with a problem is not half used.
- `https://` or `http://` on the line decides TLS. Over a LAN plain HTTP is the useful mode: it leaves out our
  decrypt cost, so it measures the bare path, and comparing the two modes shows what TLS costs.
- **What a target must answer:** "send me N bytes" and "take these N bytes", in the request shapes Cloudflare's
  speed test uses. The spec says that plainly; another speed-test service works only if it answers the same.
- **Your own server:** `scripts/speed_server.py`, standard library only, answering the same two requests over HTTP,
  started on a PC on the LAN with one command. A LAN result with the internet out of it is the one that proves where
  the slowness is.

## Recorded

- Running it against Cloudflare tells Cloudflare this machine's address, as any speed test does; the spec says so.
- Upload depends on the send path backlog/93 item 7 names (the send arena was 2 KiB; backlog/fixed/132): the first figures will be low, and
  that is a finding, not a reason to wait.
- Peers: whatever runs it already reaches `net-stack`; `fs` for the settings. No privilege.

## Done when

`net speed`, `net speed <name>`, `net speed <address>`, `net speed config` and `net speed config edit` work as
above, the card and the piped table as the mock shows them; `utilities/40_net.md` and its help say so; `scripts/speed_server.py` exists; the shell test covers the
settings (a bad line named, `#` honoured) and a run against a QEMU host server; and a card on the T630's cable and
one radio gives the first real figures, recorded in backlog/93.

## As built (2026-12-13)

- **In `godspeed-pm`, beside `download`** (`services/godspeed-pm/src/speed.rs`, the file's lines in `speed_lines.rs`
  with host tests): it already holds `net-stack`, TLS, the roots and `fs`. The shell asks it as `speed ...` and adds
  the link facts only `nic-driver` has. No new peer, no privilege. `gs::net::Stream::spent` (new) reads `net-stack`'s
  count over the connection's own capability.
- **The image's default target is plain http** (`http://speed.cloudflare.com`), with the TLS line shipped turned
  off: Cloudflare's chain ends at GTS Root R4, which the image's roots do not hold (only ISRG Root X2), so the
  https line fails until the operator adds that root. Plain http is also the measure of the bare path the mock
  argued for. Reversible by one line of `speed_lines::SHIPPED`.
- **Amounts:** 25 MiB down, 10 MiB up, or 25 s each. Upload stopped at the cap is counted to what the target
  acknowledged (sent less `net-stack`'s unacknowledged bytes), on a connection of its own; a capped download
  leaves the first one mid-answer.
- **`over` is `cable` or `wifi`**, from `nic-driver`'s link answer; a USB radio is not told apart from the SDIO
  radio, and a radio's rate is not read, so its `link_pct` is empty. The card does not name the chip, and the
  running header line of the mock is not printed (the progress line names the target).
- **The upload's `time` row** has no `net-stack` split: its count starts at a connection's first read (backlog/93,
  progress). The download's has it.
- **Found and fixed on the way:** `net-stack` dropped full-size TCP sends met during a driver exchange
  (`HELD_BYTES`, backlog/93 progress).

## Evidence

T630, 2026-12-17, image `0573c6e8`, `net speed` against Cloudflare over plain http:

| link | latency | download | upload |
|------|---------|----------|--------|
| cable, RTL8168, 1000 Mbit/s | 40 ms (connect 70 ms) | 6.5 MiB/s, 55 Mbit/s: 25.0 MiB in 3.8 s, 5% of the link | 9 KiB/s: 231 KiB in the 25 s cap, 5217 sends refused for room |
| USB radio, RTL8188CUS, -44 dBm | 50 ms (connect 164 ms) | 629 KiB/s, 5 Mbit/s: 15.3 MiB in the 25 s cap | 9 KiB/s: 228 KiB in the 25 s cap, 4305 sends refused for room |

The same upload on two links 3 ms of latency apart says the send path, not the network, sets it: backlog/93 step 5.
Recorded there with the download's split. The card also showed the T630's settings file still carrying `use`,
removed in backlog/fixed/115, refused by line, and fixed by the operator with `edit`.
