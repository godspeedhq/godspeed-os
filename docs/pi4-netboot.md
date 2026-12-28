# Booting a Pi 4 over the network

For development: a new image reaches the board from this PC in about a minute, with no card in it. The Pi 4's boot loader
is in a chip on the board, and that chip holds the order it tries things in. As shipped the order does not include the
network, so it is changed once.

## Changing the order, once

The new order is `0xf421`, read from the right: the card, then the network, then a USB disk, then round again. A board
with a bootable card in it starts as it always did. Take the card out and it asks the network.

1. From [rpi-eeprom](https://github.com/raspberrypi/rpi-eeprom), `firmware-2711/default`, take `recovery.bin`,
   `recovery.dat` and the newest `pieeprom-*.bin`, all from the same release, and the script `rpi-eeprom-config`.
2. Read the settings it ships with: `python rpi-eeprom-config pieeprom-<date>.bin --out boot.conf`.
3. Add `BOOT_ORDER=0xf421` and `DHCP_TIMEOUT=15000`, and set `BOOT_UART=1` to see the boot loader on the serial line.
4. Write them back: `python rpi-eeprom-config --config boot.conf --out pieeprom.upd pieeprom-<date>.bin`.
5. Make `pieeprom.sig`: the SHA-256 of `pieeprom.upd` in hexadecimal on the first line, then `ts: <unix time>`, then
   `target-soc: 2711`.
6. Copy `recovery.bin`, `recovery.dat`, `pieeprom.upd` and `pieeprom.sig` to the card's boot partition, and start the board
   from it. **Do not cut the power until it has restarted.** It renames `recovery.bin` when it is done, so this happens once.

This replaces the boot loader and every setting it had. If the board does not start afterwards, Raspberry Pi Imager
writes a card that puts the shipped one back: Misc utility images, Bootloader, SD Card Boot.

## Each time

```
py scripts/board_console.py open --allow-danger      # in a window of its own
py scripts/board.py pi4 --development
py scripts/pi_netboot.py --board pi4                 # `--power` when the board is off
```

The board needs its ethernet cable, and no card. The firmware is served from a copy of a card's boot partition in
`build/pi-card`, `overlays` included. Nothing checks who answers, so it is for a network you trust.
