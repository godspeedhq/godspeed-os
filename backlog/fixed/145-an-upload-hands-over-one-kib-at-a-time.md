# 145. An upload hands its data over 1 KiB at a time

**Status: FIXED (2026-12-23).** QEMU-verified and carded on the Wyse. Opened on the operator's word, after "I'm sure
the ethernet speeds can be better". Part of the wider question in `backlog/93`.

## What was seen

The Wyse, image `fc140502...`, 2026-12-23, on a 1 Gbit/s cable. The T630, with the same family of network chip, has
done 6.8 to 7.7 MiB/s down and 1.6 to 1.9 up (`backlog/133`).

| test | cable | WiFi dongle |
|---|---|---|
| download 9.5 MiB from the PC, saved to disk | 1.2 MiB/s | 293 KiB/s |
| upload 9.5 MiB to the PC | **558 KiB/s**, the disk 0.8 s of its 17.5 | 442 KiB/s |
| `net speed` download | 2.2 MiB/s | 506, 487 KiB/s |
| `net speed` upload | **351 KiB/s** | 436, 435 KiB/s |

## The cause, for uploads

`gs::net::Stream::send` moved at most 1024 bytes a request, where a message holds 4096. A request costs `net-stack`
about the same whatever it carries: the log has 64 sends in about 120 ms, 1.9 ms each, which is about 540 KiB/s. It
is the same code on every board.

## The fix

- A send carries up to `gs::net::SEND_MAX`, a whole message less its three-byte header, and an upload hands over
  pieces of that size.
- `gs::resource`'s request buffer and `net-stack`'s held-request slots take a whole message. The buffer was 3572
  bytes, which would have refused a full send.
- `held a client request` is logged at powers of two, not every 64th. At 115200 baud it is estimated to have taken
  about a tenth of the upload.

**QEMU, 2026-12-23:** `upload` 22/22, `net-speed` 16/16, `download` 14/14, `file-cap` 16/16, `files` 270/270,
`fs-restart` 11/11. The same 1 MiB uploads reached the server in 1.5 to 4.0 s, where they took 6.5 to 8.7 s. Also `godspeed` 170/170,
`identity` 25/25, and `scripts/tcp_serve_test.py` (a connection coming in) passed on every check.

## Not fixed by this

**Downloads.** A read already moves 4 KiB. What limits them on the Wyse is the time a request and its reply take
between programs, measured in `backlog/93` item 12.

## The card (Wyse, image `490bfdf5...`, 2026-12-23 09:40)

| test | before | after |
|---|---|---|
| cable: upload 9.5 MiB to the PC | 558 KiB/s | **2.4 MiB/s** (3.9 s, the disk 0.9 s of it) |
| cable: `net speed` upload | 351 KiB/s | **1.4, 1.5 MiB/s** |
| WiFi dongle: upload 9.5 MiB to the PC | 442 KiB/s | **1.1, 1.2 MiB/s** |
| WiFi dongle: `net speed` upload | 436, 435 KiB/s | **1.0 MiB/s, 933 KiB/s** |
| cable: download 9.5 MiB from the PC | 1.2 MiB/s | 1.5 MiB/s |
| cable: `net speed` download | 2.2 MiB/s | 2.5, 2.2 MiB/s |
| WiFi dongle: download 9.5 MiB from the PC | 293 KiB/s | 653 KiB/s |
| WiFi dongle: `net speed` download | 506, 487 KiB/s | 343, 395 KiB/s |

Every upload to the PC was answered `HTTP 201`, and there was no kernel panic. The log shows a held send of 4096
bytes, so full-size sends were in use. The download rows are recorded, not claimed: this change does not touch how a
download reads, and each is one or two runs. No storm was run on this card.

**The T630, same image, 2026-12-23 09:49, on the cable:** the same upload to the PC ran at 4.0 MiB/s, and after three
chaos storms at 3.1, 5.2 and 4.5. There is no earlier figure for that upload on this machine. `net speed` gave
9.9 MiB/s down and 1.8 up, so its upload to the internet is where it was (1.6 to 1.9, `backlog/133`).

**The Pi 4, image `f0263138...`, 2026-12-23 10:23:** the same upload by cable ran at 1.3 MiB/s, then 1.0 and, after the
last storm, 1.6 (926 KiB/s before, `backlog/fixed/140`); by WiFi at 792 and 933 KiB/s (626 before). The USB stick is
most of what is left: 4.5 to 5.4 s of a cable upload's 5.9 to 9.4. `net speed` by cable: 9.9 and 10.1 MiB/s down, 1.8
and 2.1 up. Three storms of `chaos max-carnage all-services 10` (seeds 996358419006, 517122855709, 473487347312): 233
kills, 18 supervisor respawns, no kernel panic, `read /t.txt` printing `hello` after each, on the USB keyboard by the
operator's report. After each storm the first request for the network time went unanswered; it was answered on a later
try after the first and the last, 92 s and 22 s on.

**The VisionFive, image `8f0d3f06...`, 2026-12-23 10:47** (no earlier figure for this upload there): by cable 1.2 MiB/s
twice, the USB stick 4.7 to 5.6 s of the 7.5 to 7.8; by WiFi 838 KiB/s. `net speed`: by cable 4.3 MiB/s down and 1.5 up,
by WiFi 1.1 MiB/s down and 876 KiB/s up. Four storms of `chaos max-carnage all-services 10` (seeds 137308445295,
458038166665, 258731893405, 421200261685), the last with the cable out: 268 kills, 20 supervisor respawns, no kernel
panic, `read /t.txt` printing `hello` after each, on the USB keyboard by the operator's report. WiFi rejoined and the
network time was answered after every one.

**The Pi 2, image `4164900a...`, 2026-12-23 11:58:** `net speed`'s upload by cable went from 347 and 349 KiB/s
(`backlog/fixed/137`) to 639, its download staying at 1.2 MiB/s. The 9.5 MiB upload, with no earlier figure: 293 KiB/s by
cable, 436 after the storms, 195 by the WiFi dongle; reading the USB stick is about half of a cable upload (18.1 s of
33.3, then 11.6 of 22.4). Downloads of the same file: 178 KiB/s by cable and 107 by the dongle, whose link dropped twice for
about 2 s; both are `backlog/fixed/137`'s. Three storms of `chaos max-carnage all-services 10` (seeds 1042258894980,
628140640159, 509170197706): 201 kills, 13 supervisor respawns, no kernel panic, `/t.txt` reading `hello` after each.
