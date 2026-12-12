# Provenance register, 2026-12-12: code that came from somewhere else

**What this is.** The record behind the licensing audit's F5 (`audits/2026-12-12-licensing-audit.md`): every
place a provenance review of 2026-12-12 found material taken from, or closely following, another project's
code, its source and licence, and what has to happen before the file holding it can carry the licence its
tree is meant to. It is evidence for the copyright holder and for legal review. **It is not legal advice**,
and the categories below are a reviewer's reading, not a ruling.

**How each item is classified.**

| Category | Meaning | Effect on our licence |
|----------|---------|-----------------------|
| **A. Hardware constant** | A register address, bit, field width, opcode or magic value the silicon defines | None: a fact about the device (CLAUDE.md 26.14) |
| **B. Functional information** | What the device needs, said in our words: "write X before Y", "the PHY needs 1 ms" | None |
| **C. Hardware-mandated sequence** | An order of operations the silicon requires, written as our own code | Normally none; a long sequence that tracks one implementation's structure line for line edges toward D |
| **D. Possibly protected implementation** | Code, tables, comments or arithmetic copied, translated or mechanically extracted from another work | The file is under that work's terms until the item is reimplemented or cleared |
| **Q. Quotation** | Another work's source quoted in a comment, to show what it does | Small, attributed quotation is commonly tolerated; it still carries its licence's notice, and a GPL quote keeps a permissive file from being cleanly permissive |

**The rule applied** (the operator's instruction of 2026-12-12): a tree with an unresolved D item, or a GPL Q
item, keeps its current licence. Only a tree whose provenance is established was relicensed. Code that was
independently written is not rewritten. A reimplementation, when one is planned, is written from the
manufacturer's documentation, the hardware specification and measurement, never from the code it replaces.

---

## 1. Trees kept GPL-2.0-only because of what is below

### 1.1 `services/dwc2` (Pi 2 USB host, and the LAN9514's Ethernet)

| Id | Where | From | Licence | Cat. | Note |
|----|-------|------|---------|------|------|
| DW-D1 | `src/net.rs`, `link_reconfigure` (about lines 543-613) | Linux `smsc95xx_mac_update_fullduplex` and `smsc95xx_phy_update_flowcontrol` | GPL-2.0-or-later | D | Its own comment says "Ported from". |
| DW-Q1 | `src/net.rs`, about lines 1225-1231 | Linux `smsc95xx.c` and `usbnet.c` | GPL-2.0 | Q | Quotes `usbnet`'s zero-length-packet logic. |

**Plan.** Rewrite `link_reconfigure` from the LAN9514 datasheet (MAC_CR, FLOW, AFC_CFG) and IEEE 802.3 Annex
28B (the resolution of pause capabilities), not from `smsc95xx`; replace DW-Q1 with a description of the
behaviour (a transfer that is a whole number of packets ends with a zero-length packet). Retest Ethernet on
the Pi 2, including a link renegotiated at 10 and 100 Mb/s, half and full duplex. Then `dwc2` can be
relicensed Apache-2.0.

### 1.2 `services/wifi-usb` (the RTL8188CUS USB radio)

| Id | Where | From | Licence | Cat. | Note |
|----|-------|------|---------|------|------|
| WU-D1 | `src/rtl_tables.rs`, the whole file | Linux `rtl8xxxu` (`core.c`, `8192c.c`) | GPL-2.0-only | D | Generated "mechanically" by a script that is not in the repository. Register values alone are facts (A), but the selection, order, duplicates and the RF table's delay pseudo-entries reproduce one work's tables wholesale. |
| WU-D2 | `src/rtl_power.rs`, tables (about lines 55-74) and arithmetic (about 116-206) | Linux `rtl8xxxu` | GPL-2.0-only | D | The file says "the arithmetic is Linux's to the byte". |
| WU-C1 | `src/rtl8188.rs`: `transmit_side` (about 910-932), `power_off` (about 710-759), `init_phy_bb`, `init_phy_rf`, `usb_quirks`, `init_radio`, `read_efuse` | Linux `rtl8xxxu` | GPL-2.0-only | C, borderline D | Hardware sequences; each needs a line-by-line comparison. |
| WU-C2 | `src/rtl_queues.rs` (about 60-112), `src/rtl_rx.rs` RSSI (about 124-140) | Linux `rtl8xxxu` | GPL-2.0-only | C, borderline D | As WU-C1. |

**Plan.** The hard part is WU-D1. Realtek publishes no register reference for this part, so an independent
table needs a source that is not `rtl8xxxu`: a register dump of the radio after the vendor's own Windows or
Linux driver initialised it (measurement, which is fact), cut to the registers the radio is shown to need.
WU-D2's arithmetic is rewritten from the EFUSE layout and the power-index description, measured against the
transmitted power. Until then the tree stays GPL-2.0-only; nothing else links it.

### 1.3 `services/wifi-driver` (the Pi 4's CYW43455 and the VisionFive's AIC8800)

| Id | Where | From | Licence | Cat. | Note |
|----|-------|------|---------|------|------|
| WD-Q1..Q3 | `src/host.rs`, about lines 53-55, 153-161 and 437-442 | Linux (`sdhci`, `dw_mmc`, `aic8800`) | GPL-2.0 | Q | Verbatim comment quotes. |
| WD-D4 | `src/aic_wire.rs`, about line 475 | AICSemi's Linux driver | GPL-2.0 | D | A line of logic as the vendor wrote it. |
| WD-D5 | `src/aic_wire.rs`, the CRC-8 (about lines 31-50) | AICSemi's Linux driver | GPL-2.0 | D | The table's VALUES are a polynomial's (A); its form follows the vendor's. Reimplement from the polynomial. |
| WD-D6 | `src/aic_wire.rs`, the transmit-power table (about 121-138) | AICSemi's Linux driver | GPL-2.0 | D | |
| WD-D7 | `src/aic_wire.rs`, the `ME_CONFIG` blob (about 161-169) | AICSemi's Linux driver | GPL-2.0 | D | Possibly pure device data (A); needs the field layout to tell. |
| WD-D8 | `src/dwmmc.rs`, about lines 214-218 | Linux `dw_mmc` | GPL-2.0 | D | |
| WD-N1 | `src/aicore.rs` (about 14-39), `src/erom.rs` (about 124-131), `src/upload.rs` (about 10-17, 33-34), `src/backplane.rs` (about 86-94) | `cyw43-driver` (George Robotics, for Raspberry Pi) | **its own licence, which restricts use** | Q | **The most urgent item in this register.** `cyw43-driver`'s licence is not open source and may not be compatible even with the GPL. These are verbatim quotations of its C in doc comments. Replace each with a statement of the behaviour (B), citing brcmfmac or bwfm (ISC) where a citation is wanted, then remove the quotes. |
| WD-I1 | `src/erom.rs`, `src/armcr4.rs`, `src/upload.rs`, `src/backplane.rs`, `src/ctrl.rs`, `src/scan.rs`, `src/bus.rs`, `src/join.rs` | Linux `brcmfmac` and OpenBSD `bwfm` | ISC | C / D | Close ports, which ISC permits in any licence on condition that the notice travels. The notices are now in `THIRD-PARTY-NOTICES.md` 3 and 4. Not a blocker once WD-N1 and the GPL items are gone. |
| WD-F1 | `build.rs` (about 54-64) embeds the Broadcom firmware in every build | Broadcom / Cypress | vendor licence | firmware | Recorded in `docs/licensing.md` 5a; the vendor permits redistribution. |
| WD-F2 | `src/aic_fw.rs` embeds the AIC8800 patch table | AICSemi | unstated | firmware | `aic_wire.rs`'s own `include_bytes!` of it is test-only. Legal item L5. |

**Plan.** WD-N1 first, then the GPL quotes (Q1-Q3), then D4-D8 from the AIC8800's own documentation where it
exists and from measurement where it does not. Then `wifi-driver` can be relicensed Apache-2.0 with the ISC
notices kept.

### 1.4 `services/godspeed-pm`

Not a provenance problem: it links `godspeed-package` from `godspeedhq/godspeed-cli` at rev `6bc893ac`, which
is GPL-2.0-only. That repository's later rev `9afe4ed` already licenses the crate `Apache-2.0 OR MIT`. Moving
the pin is a dependency change, so it waits for the operator's approval; after it, and a rebuild and the
package tests, `godspeed-pm` can be relicensed Apache-2.0.

---

## 2. Cleared, and relicensed, with notes

| Tree | Finding | Action |
|------|---------|--------|
| `lib/wifi` | Own code implementing IEEE 802.11. Quotes a few lines of OpenBSD net80211 in comments: `eapol.rs` (about 14-35, 69-79), `bss.rs` (about 50-52), `supplicant.rs` (about 298-310), `crypto.rs` (about 194-196). BSD-3/ISC. | Relicensed `MIT OR Apache-2.0`; the notices are in `THIRD-PARTY-NOTICES.md` 5. No split of the library was needed: `shell` and `ask` use only `wire` and `keyfile`, and `xhci` and `dwc2` only `usbfn`, all original. |
| `nic-driver` | Three or four short verbatim comment quotes of Linux (`main.rs` about 514-523; `genet.rs` about 66-69, 266-269, 476-497). The code is our own (C). | Relicensed Apache-2.0. **Recommended:** paraphrase the quotes (a comment-only change). |
| `xhci` | One quoted sentence of Linux (`radio.rs` about 323-324). | Relicensed Apache-2.0. **Recommended:** paraphrase it. |
| `audio-driver` | The Realtek ALC codec coefficient values and their order follow Linux `patch_realtek.c` (W1). Values are A; the order is C. | Relicensed Apache-2.0. Flagged for legal review as low risk. |
| `block-driver` | `sdhci.rs` names registers as the MIT raspi3-tutorial does (W3); no build compiles it. | Relicensed Apache-2.0; the MIT notice is in `THIRD-PARTY-NOTICES.md` 6. |
| `console` | Links `noto-sans-mono-bitmap` (MIT) and draws OFL glyphs. | Relicensed Apache-2.0; notices in `THIRD-PARTY-NOTICES.md` 2. |
| `ehci`, `pwm-audio`, `lib/audio`, `lib/usb`, `lib/tls`, `net-stack`, `hw-enumerator`, `power`, `time`, every other service, the SDK, `gs`, `osdev`, `scripts`, `editors`, `website`, `utilities`, `contracts` | Nothing taken from another work beyond facts and attributed algorithms (Hinnant's date algorithm is credited where used). | Relicensed per the matrix. |
| `services/supervisor` | Clean. | Stays GPL-2.0-only by design. |

---

## 3. The kernel (stays GPL-2.0-only; these items matter to the draft exception and to compatibility)

| Id | Where | From | Licence | Cat. | Note |
|----|-------|------|---------|------|------|
| K-D1 | `kernel/src/arch/riscv64/display.rs`, the Inno HDMI transmitter (about lines 1150-1300 and 1411-1532) | StarFive's vendor `inno_hdmi.c` / `.h` | GPL-2.0 | D | Compatible with a GPL-2.0-only kernel. The copyright holder cannot extend the draft exception over it, so the exception names it as excluded. |
| K-D2 | Same file, the DC8200 register list and the RGB-to-RGB table (about 488-560 and 741-1000) | StarFive's vendor display driver | GPL-2.0 | D | As K-D1. |
| K-W1 | `kernel/src/arch/aarch64/pcie.rs` | u-boot / Linux `pcie-brcmstb` | GPL-2.0-or-later | C (watch) | Reads as our own code following the sequence; record datasheet provenance where it exists. |
| K-W2 | The PWM clock-manager sequence, `kernel/src/arch/aarch64/mod.rs` (about 3233-3265) and `kernel/src/arch/arm/mod.rs` (about 2809-2845) | Cites Circle | **GPL-3.0-or-later** | C (watch) | **Matters for compatibility, not only for the exception:** GPL-3.0 code cannot be carried by a GPL-2.0-only kernel. If anything beyond the hardware sequence (A/C) was taken, it must be rewritten. Confirm against the BCM2835/BCM2711 peripheral documentation and record that as the source. |

---

## 4. Order of work, when the operator asks for it

1. **WD-N1** (cyw43-driver quotes): comment-only, and the only item whose licence may not be GPL-compatible.
2. **K-W2** (Circle): a check, possibly a comment, possibly a rewrite.
3. The paraphrases in `nic-driver` and `xhci` (comment-only).
4. `godspeed-pm`'s pin, with approval.
5. `dwc2` (one function and one comment, then a Pi 2 card).
6. `wifi-driver`'s GPL items, then a card on the Pi 4 and the VisionFive.
7. `wifi-usb`, the largest, last.

Every step that changes code is a functional change and waits for the operator's approval (2026-12-12).
