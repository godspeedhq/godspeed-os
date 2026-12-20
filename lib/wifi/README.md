# lib/wifi/

The chip-independent half of every WiFi driver, as a library: `godspeed-wifi` (`godspeed_wifi`).
`no_std`, `#![deny(unsafe_code)]`, and written on `gs` alone; it does not depend on the SDK
(`scripts/sdk_dependency_check.py`). Nothing here is spawned.

Three radios share it: the Pi 4's CYW43455 and the VisionFive 2 Lite's AIC8800D80 (SDIO, full-MAC, in
`services/wifi-driver`), and the RTL8188CUS USB dongle (soft-MAC, in `services/wifi-usb`, reached
through whichever USB host bound it). The bus, the firmware upload and the firmware's language differ;
the station above them does not. Design: `docs/wifi.md` 59, `docs/wifi-usb.md`.

The centre is the `Station` trait (`station.rs`), what the one serve loop (`serve.rs`) asks of a radio:
every radio service runs `serve` over its `Station`, so the shell's `wifi` ops, `nic-driver`'s frame ops,
scanning, the credential table and auto-join are written once. Around it: 802.11 frames (`mgmt.rs`,
`data.rs`, `bss.rs`), WPA2 (`crypto.rs`, `eapol.rs`, `supplicant.rs`), the SDIO card protocol and the
`SdioHost` trait each board's controller implements (`sdio.rs`), the saved credentials and chosen radio
under `/system/shared/wifi` (`keyfile.rs`), and the two wire vocabularies (`wire.rs` with the shell,
`usbfn.rs` with a USB host).

## Rules for changing it

- **Anything added here must be true of every radio.** A name, structure or constant from one vendor's
  firmware belongs in that vendor's driver (CLAUDE.md 26.14). Not in the SDK either: 802.11 is a domain
  only the radio drivers use, and the SDK is the system's interface and its audited `unsafe`.
- **One definition per protocol**: never copy a number from `wire.rs` or `usbfn.rs` into a second place.
  The recorded exception is `nic-driver`, which does not link this crate and writes the three frame ops
  as literals (`services/nic-driver/src/radio.rs`).
- **Recorded debt:** the AIC8800's scan reads beacons with its own parser
  (`services/wifi-driver/src/aic_wire.rs`), not `mgmt.rs` (`docs/wifi-usb.md` 9).
- **Tests:** `scripts/host_test_check.py` runs `mgmt.rs` and `data.rs` on the host; `crypto::selftest`
  checks every primitive against its published vector at every radio start.
