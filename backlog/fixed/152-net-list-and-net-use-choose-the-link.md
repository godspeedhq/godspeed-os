# 152: `net list` and `net use`: see the links, and choose WiFi with the cable in

**Status: CLOSED (2026-12-27): built, and proven on the VisionFive with the cable in.**

## The gap

The cable always wins (`utilities/56_wifi.md` 10): while it reports a link, every frame goes over it. So the radio
cannot be used, or measured, without pulling the cable out, and nobody away from the machine can do that.

## What was built

| Command | What it does |
|---|---|
| `net list` | One row for each link: the cable, `wifi`, and `wifi-usb` where the board can have a dongle. Its state, and which one is in use. A report, so it pipes. |
| `net use` | Which link is in use, and whether it was chosen. |
| `net use wifi` | Frames go over the radio, with the cable in. Refused if no radio is joined. |
| `net use auto` | The machine chooses: the cable while it is in, the radio when it is out. How every boot starts. |

## Decisions

1. **`auto` is not a third link.** It means nothing was chosen. It does not need every link to be there.
2. **No `net use cable`.** `auto` already uses the cable, and a forced cable would leave the machine with no network
   when it is pulled out.
3. **No `net use wifi-usb`.** Which RADIO is used is `wifi hardware use`, which is remembered; a second command
   setting the same thing could disagree with it. `net list` shows the dongle, and says which command chooses it.
4. **The choice ends with the boot.** A forgotten one would look like a slow cable weeks later. `net` says it is in
   force. A restart of `nic-driver` ends it too, since that is where it is held.
5. **If the chosen radio leaves its network, the cable carries the frames again**, as the cable's own rule does the
   other way round, and the log says so. The choice stays, so the radio takes them back when it rejoins.
6. **Where it lives.** In `nic-driver`, beside the rule it changes (`Carrier`, `radio.rs`), so every board with a radio
   has it and `net-stack` still never learns that there are two links.

## Done when

- `net list` and `net use` work on the VisionFive with the cable in: `net speed` runs over the radio, and again over
  the cable after `net use auto`, with nobody touching the board.
- The refusal, the reboot and a radio that leaves its network behave as decided above.
- `utilities/40_net.md` and `utilities/56_wifi.md` 10 say so, and the shell suite has a check for each new word.

## Proven on the VisionFive, 2026-12-27, the cable in throughout

- `net use wifi` moved the frames to the radio, which got an address of its own, and `net speed` ran over it; `net use
  auto` brought them back to the cable. Nobody touched the board.
- **The radio leaving:** its service was replaced while chosen. `the chosen radio is not joined - the cable carries the
  frames until it is`, and 8 s later `the chosen radio has joined again - it carries the frames`.
- **A false refusal, found and fixed:** just after the radio's service restarted, `net use wifi` said no radio was joined
  while `net list` showed it joined. The first question had gone to the old address, and silence was read as "not joined".
  It is asked twice now, and a radio that does not answer has a sentence of its own.
- `net list` pipes: `net list | to json`, `net list | where in_use=yes`.
- Every start of the driver is back to `auto`, a reboot included. Seen when the driver was replaced with WiFi chosen;
  not separately at a reboot.
- In a whole image, booted over the network: the same, `chaos kill-storm nic-driver 4` and `net-stack 4` recovered 4 of 4
  each, and `selfcheck` ran 678 with 0 failed.

The refusal with no radio, and each word, are checks in the shell suite. The Pi 4, the Pi 2 and the PCs share the code
(`Radio::carries_cable`) and have not run it.
