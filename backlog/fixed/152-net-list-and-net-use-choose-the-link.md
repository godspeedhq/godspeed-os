# 152: `net list` and `net use`: see the links, and choose WiFi with the cable in

**Status: OPEN (2026-12-27): designed, being built.**

## The gap

The cable always wins (`utilities/56_wifi.md` 10): while it reports a link, every frame goes over it. So the radio
cannot be used, or measured, without pulling the cable out, and nobody away from the machine can do that.

## What is being built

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
   force.
5. **If the chosen radio leaves its network, the cable carries the frames again**, as the cable's own rule does the
   other way round, and the log says so. The choice stays, so the radio takes them back when it rejoins.
6. **Where it lives.** In `nic-driver`, beside the rule it changes (`Carrier`, `radio.rs`), so every board with a radio
   has it and `net-stack` still never learns that there are two links.

## Done when

- `net list` and `net use` work on the VisionFive with the cable in: `net speed` runs over the radio, and again over
  the cable after `net use auto`, with nobody touching the board.
- The refusal, the reboot and a radio that leaves its network behave as decided above.
- `utilities/40_net.md` and `utilities/56_wifi.md` 10 say so, and the shell suite has a check for each new word.
