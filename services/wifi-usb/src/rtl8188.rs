// SPDX-License-Identifier: GPL-2.0-only
//! The RTL8188CUS itself: its register file over the host's control transfers, its efuse, and its
//! power-on sequence (`docs/wifi-usb.md`, phase R1).
//!
//! Every register value and the order they go in are the SILICON's requirement, read from Linux's
//! `rtl8xxxu` (`rtl8xxxu_read_efuse`, `rtl8192cu_power_on`) with `rtlwifi`'s `rtl8192cu` beside it where
//! the two disagree (26.14). What is ours: every wait is bounded in TIME rather than in a count of reads,
//! because a read here is a USB round trip through two services, not a bus cycle - Linux's "1000 reads"
//! means nothing at this distance - and each step that fails says which it was.

use godspeed::driver::delay;
use godspeed::driver::wait::{self, Budget};
use godspeed::ServiceContext;
use godspeed_wifi::usbfn;

use crate::{dev, said};
use godspeed::driver::bus::UsbError;
use crate::rtl_iq::{self, Matrix, Reading};
use crate::rtl_power::{self, TxPower};
use crate::rtl_queues::{self, TxQueues};
use crate::rtl_tables;

/// The register access (`rtl8xxxu_read32` and friends): vendor request 0x05, register in `wValue`.
const VENDOR_REQ: u8 = 0x05;
const DIR_IN: u8 = 0xC0;
const DIR_OUT: u8 = 0x40;

/// One register read of `width` bytes (1, 2 or 4), or why not.
pub fn read(ctx: &ServiceContext, reg: u16, width: u8) -> Result<u32, &'static str> {
    let [lo, hi] = reg.to_le_bytes();
    let mut v = [0u8; 4];
    let w = (width as usize).min(4);
    let n = dev(ctx)?.control_in([DIR_IN, VENDOR_REQ, lo, hi, 0, 0, width, 0], &mut v[..w]).map_err(said)?;
    if n < w {
        return Err("the host refused the request as malformed");
    }
    Ok(u32::from_le_bytes(v))
}

/// One register write of `width` bytes.
pub fn write(ctx: &ServiceContext, reg: u16, width: u8, val: u32) -> Result<(), &'static str> {
    write_bytes(ctx, reg, &val.to_le_bytes()[..width as usize])
}

/// `bytes` written from register `reg` in ONE control transfer - a register's 1, 2 or 4 - which the host
/// may retry, since a register written twice holds the same value.
pub fn write_bytes(ctx: &ServiceContext, reg: u16, bytes: &[u8]) -> Result<(), &'static str> {
    write_op(ctx, false, reg, bytes)
}

/// One block of the firmware download (`rtl8xxxu_writeN`, 128 at a time for this family), sent EXACTLY
/// ONCE. A block the host retried could reach the chip twice, and the chip then never reports the
/// download's checksum (a Pi 2 replug, R2); Linux sends each block once and restarts the whole download
/// when one fails, which `download_firmware`'s caller does.
pub fn write_block(ctx: &ServiceContext, reg: u16, bytes: &[u8]) -> Result<(), &'static str> {
    write_op(ctx, true, reg, bytes)
}

fn write_op(ctx: &ServiceContext, once: bool, reg: u16, bytes: &[u8]) -> Result<(), &'static str> {
    let [lo, hi] = reg.to_le_bytes();
    let [nlo, nhi] = (bytes.len() as u16).to_le_bytes();
    if bytes.len() > crate::rtl_fw::BLOCK {
        return Err("a write longer than one 128-byte block");
    }
    let setup = [DIR_OUT, VENDOR_REQ, lo, hi, 0, 0, nlo, nhi];
    let d = dev(ctx)?;
    if once { d.control_out_once(setup, bytes) } else { d.control_out(setup, bytes) }.map_err(|e| match e {
        UsbError::BadRequest => "the host refused the write as malformed",
        e => said(e),
    })
}

pub fn read8(ctx: &ServiceContext, reg: u16) -> Result<u8, &'static str> { read(ctx, reg, 1).map(|v| v as u8) }
pub fn read16(ctx: &ServiceContext, reg: u16) -> Result<u16, &'static str> { read(ctx, reg, 2).map(|v| v as u16) }
pub fn read32(ctx: &ServiceContext, reg: u16) -> Result<u32, &'static str> { read(ctx, reg, 4) }
pub fn write8(ctx: &ServiceContext, reg: u16, v: u8) -> Result<(), &'static str> { write(ctx, reg, 1, v as u32) }
pub fn write16(ctx: &ServiceContext, reg: u16, v: u16) -> Result<(), &'static str> { write(ctx, reg, 2, v as u32) }
pub fn write32(ctx: &ServiceContext, reg: u16, v: u32) -> Result<(), &'static str> { write(ctx, reg, 4, v) }

/// Poll `reg` (of `width`) until `done(value)`, for at most `ms`; the value that satisfied it, or `None`.
fn poll(ctx: &ServiceContext, reg: u16, width: u8, ms: u64, done: impl Fn(u32) -> bool) -> Result<Option<u32>, &'static str> {
    let mut d = wait::Deadline::start(ctx, Budget::ms(ms));
    loop {
        let v = read(ctx, reg, width)?;
        if done(v) {
            return Ok(Some(v));
        }
        if d.expired() {
            return Ok(None);
        }
    }
}

// ---- Registers, by Linux's names (`rtl8xxxu_regs.h`). ---------------------------------------------
pub(crate) const REG_SYS_ISO_CTRL: u16 = 0x0000;
/// The chip's version and vendor bits - U1's identification (`main.rs`).
pub(crate) const REG_SYS_CFG: u16 = 0x00F0;
const REG_SYS_FUNC: u16 = 0x0002;
const REG_APS_FSMCO: u16 = 0x0004;
const REG_SYS_CLKR: u16 = 0x0008;
const REG_9346CR: u16 = 0x000A;
const REG_SPS0_CTRL: u16 = 0x0011;
const REG_RSV_CTRL: u16 = 0x001C;
const REG_LDOA15_CTRL_HI: u16 = 0x0021;
const REG_EFUSE_CTRL: u16 = 0x0030;
const REG_EFUSE_TEST: u16 = 0x00CF;
const REG_CR: u16 = 0x0100;
const REG_APSD_CTRL: u16 = 0x0600;
const REG_USB_UNDOCUMENTED: u16 = 0xFE10;
const REG_MCU_FW_DL: u16 = 0x0080;
const REG_TRXDMA_CTRL: u16 = 0x010C;
const REG_TRXFF_BNDY: u16 = 0x0114;
const REG_RQPN: u16 = 0x0200;
const REG_RQPN_NPQ: u16 = 0x0214;
const REG_NORMAL_SIE_EP_TX: u16 = 0xFE66;
/// The MAC's clock in `SYS_CLKR` (`SYS_CLK_MAC_CLK_ENABLE`), and the value `CR` reads on a MAC never set up.
const SYS_CLK_MAC_CLK_ENABLE: u16 = 1 << 11;
const CR_COLD: u8 = 0xEA;
/// The receive FIFO's boundary, `trxff_boundary` for this family, written at `TRXFF_BNDY + 2`.
const RX_BOUNDARY: u16 = 0x27FF;
/// `MCU_FW_DL` bits (`rtl8xxxu_regs.h`).
const MCU_FW_DL_ENABLE: u32 = 1 << 0;
const MCU_FW_DL_READY: u32 = 1 << 1;
const MCU_FW_DL_CSUM_REPORT: u32 = 1 << 2;
const MCU_WINT_INIT_READY: u32 = 1 << 6;
const MCU_FW_RAM_SEL: u32 = 1 << 7;
/// The 8051's enable in `SYS_FUNC` (`SYS_FUNC_CPU_ENABLE`).
const SYS_FUNC_CPU_ENABLE: u16 = 1 << 10;

/// The logical efuse is 512 bytes on this family (`EFUSE_MAP_LEN`), built from a physical stream of
/// headers and words; the physical stream is walked at most this far (`EFUSE_REAL_CONTENT_LEN_8192C`).
const EFUSE_MAP_LEN: usize = 512;
const EFUSE_PHYSICAL_MAX: u16 = 512;
/// `struct rtl8192cu_efuse`: the ID that must be there, the VID and PID, and the MAC address.
const EFUSE_ID: u16 = 0x8129;
const EFUSE_OFF_VID: usize = 0x0A;
const EFUSE_OFF_PID: usize = 0x0C;
const EFUSE_OFF_MAC: usize = 0x16;
/// `struct rtl8192cu_efuse`'s `rf_regulatory`: bit 5 marks an RTL8188RU (`rtl8192cu_parse_efuse`), which
/// the power-off treats differently (R9).
const EFUSE_OFF_RF_REGULATORY: usize = 0x79;
const RF_REGULATORY_8188RU: u8 = 0x20;

/// One physical efuse byte (`rtl8xxxu_read_efuse8`): the address in `EFUSE_CTRL` bytes 1-2, bit 31 clear
/// to start the read, then bit 31 SET means the byte in bits 7:0 is ready.
fn efuse_byte(ctx: &ServiceContext, addr: u16) -> Result<u8, &'static str> {
    write8(ctx, REG_EFUSE_CTRL + 1, (addr & 0xFF) as u8)?;
    let b2 = read8(ctx, REG_EFUSE_CTRL + 2)?;
    write8(ctx, REG_EFUSE_CTRL + 2, (b2 & 0xFC) | ((addr >> 8) & 0x3) as u8)?;
    let b3 = read8(ctx, REG_EFUSE_CTRL + 3)?;
    write8(ctx, REG_EFUSE_CTRL + 3, b3 & 0x7F)?;
    match poll(ctx, REG_EFUSE_CTRL, 4, 50, |v| v & 0x8000_0000 != 0)? {
        Some(v) => Ok(v as u8),
        None => Err("an efuse byte never reported ready"),
    }
}

/// What the efuse says about this dongle.
pub struct Efuse {
    pub id: u16,
    pub vid: u16,
    pub pid: u16,
    pub mac: [u8; 6],
    /// Physical bytes walked, and the sections found - for the log.
    pub walked: u16,
    pub sections: u16,
    /// The chip is an RTL8188RU (`rf_regulatory` bit 5), whose power-off has one step more (R9).
    pub is_8188r: bool,
    /// The transmit power calibration (`rtl_power::Calibration`, R11).
    pub power: [u8; rtl_power::EFUSE_LEN],
}

/// Read the efuse into its logical map (`rtl8xxxu_read_efuse`), the loader enabled as Linux enables it
/// first and `EFUSE_TEST` put back after.
pub fn read_efuse(ctx: &ServiceContext) -> Result<Efuse, &'static str> {
    let cr = read8(ctx, REG_9346CR)?;
    ctx.log_fmt(format_args!(
        "wifi-usb: 9346CR={:#04x} - {}, {}",
        cr,
        if cr & 0x20 != 0 { "efuse autoload OK" } else { "efuse autoload NOT reported" },
        if cr & 0x10 != 0 { "boot from EEPROM" } else { "boot from efuse" }));
    // `rtl8xxxu_read_efuse`: the loader's power, clock and enable, set only where they are clear.
    write8(ctx, REG_EFUSE_TEST, 0x69)?;
    let iso = read16(ctx, REG_SYS_ISO_CTRL)?;
    if iso & (1 << 15) == 0 {
        write16(ctx, REG_SYS_ISO_CTRL, iso | (1 << 15))?;
    }
    let func = read16(ctx, REG_SYS_FUNC)?;
    if func & (1 << 12) == 0 {
        write16(ctx, REG_SYS_FUNC, func | (1 << 12))?;
    }
    let clk = read16(ctx, REG_SYS_CLKR)?;
    if clk & ((1 << 5) | (1 << 1)) != ((1 << 5) | (1 << 1)) {
        write16(ctx, REG_SYS_CLKR, clk | (1 << 5) | (1 << 1))?;
    }

    let mut map = [0xFFu8; EFUSE_MAP_LEN];
    let mut addr: u16 = 0;
    let mut sections = 0u16;
    let walk = (|| -> Result<(), &'static str> {
        while addr < EFUSE_PHYSICAL_MAX {
            let h = efuse_byte(ctx, addr)?;
            addr += 1;
            if h == 0xFF {
                break;
            }
            let (section, mask) = if h & 0x1F == 0x0F {
                let ext = efuse_byte(ctx, addr)?;
                addr += 1;
                ((((h & 0xE0) >> 5) | ((ext & 0xF0) >> 1)) as usize, ext & 0x0F)
            } else {
                ((h >> 4) as usize, h & 0x0F)
            };
            sections += 1;
            for word in 0..4 {
                if mask & (1 << word) != 0 {
                    continue; // a SET bit means the word is absent
                }
                let lo = efuse_byte(ctx, addr)?;
                let hi = efuse_byte(ctx, addr + 1)?;
                addr += 2;
                let at = section * 8 + word * 2;
                if at + 1 < EFUSE_MAP_LEN {
                    map[at] = lo;
                    map[at + 1] = hi;
                }
            }
        }
        Ok(())
    })();
    let _ = write8(ctx, REG_EFUSE_TEST, 0x00);
    walk?;

    let le16 = |at: usize| u16::from_le_bytes([map[at], map[at + 1]]);
    let mut mac = [0u8; 6];
    mac.copy_from_slice(&map[EFUSE_OFF_MAC..EFUSE_OFF_MAC + 6]);
    Ok(Efuse {
        id: le16(0), vid: le16(EFUSE_OFF_VID), pid: le16(EFUSE_OFF_PID), mac, walked: addr, sections,
        is_8188r: map[EFUSE_OFF_RF_REGULATORY] & RF_REGULATORY_8188RU != 0,
        power: {
            let mut p = [0u8; rtl_power::EFUSE_LEN];
            p.copy_from_slice(&map[rtl_power::EFUSE_OFF..rtl_power::EFUSE_OFF + rtl_power::EFUSE_LEN]);
            p
        },
    })
}

pub fn efuse_id_ok(e: &Efuse) -> bool {
    e.id == EFUSE_ID
}

/// Whether the MAC is COLD - never set up since power came on - asked BEFORE the power-on, as
/// `rtl8xxxu_init_device` asks it: `CR` reading `0xEA`, or the MAC's clock off. A cold MAC has its page
/// reservation written; a warm one keeps what it has.
pub fn mac_is_cold(ctx: &ServiceContext) -> Result<bool, &'static str> {
    Ok(read8(ctx, REG_CR)? == CR_COLD || read16(ctx, REG_SYS_CLKR)? & SYS_CLK_MAC_CLK_ENABLE == 0)
}

/// The dongle's transmit queues (`rtl8xxxu_config_endpoints_sie`): from `NORMAL_SIE_EP_TX`, or, where that
/// reads nothing, from the count of bulk OUT endpoints in its configuration descriptor - asked of the dongle
/// with a standard `GET_DESCRIPTOR` through the host. The queues, and the endpoint count when it was needed.
pub fn tx_queues(ctx: &ServiceContext) -> Result<(TxQueues, Option<u8>), &'static str> {
    let q = rtl_queues::from_sie(read16(ctx, REG_NORMAL_SIE_EP_TX)?);
    if q.count() > 0 {
        return Ok((q, None));
    }
    let n = rtl_queues::out_endpoints(&config_descriptor(ctx)?);
    rtl_queues::from_out_endpoints(n)
        .map(|q| (q, Some(n)))
        .ok_or("the dongle reports no transmit queue and declares no bulk OUT endpoint")
}

/// The configuration descriptor, whole (up to `CONTROL_MAX`): `GET_DESCRIPTOR(CONFIGURATION, 0)`, a standard
/// request every USB device answers, asked twice - nine bytes for its total length, then the total.
fn config_descriptor(ctx: &ServiceContext) -> Result<[u8; usbfn::CONTROL_MAX], &'static str> {
    let mut out = [0u8; usbfn::CONTROL_MAX];
    let head = control_in(ctx, [0x80, 0x06, 0x00, 0x02, 0, 0, 9, 0], &mut out)?;
    if head < 4 {
        return Err("the configuration descriptor's header came back short");
    }
    let total = (u16::from_le_bytes([out[2], out[3]]) as usize).min(usbfn::CONTROL_MAX);
    let [lo, hi] = (total as u16).to_le_bytes();
    control_in(ctx, [0x80, 0x06, 0x00, 0x02, 0, 0, lo, hi], &mut out)?;
    Ok(out)
}

/// One control transfer IN with the given setup packet; the bytes returned are copied into `out`.
fn control_in(ctx: &ServiceContext, setup: [u8; 8], out: &mut [u8]) -> Result<usize, &'static str> {
    dev(ctx)?.control_in(setup, out).map_err(|e| match e {
        UsbError::Host(e) => e.as_str(),
        _ => "a standard request to the dongle did not complete",
    })
}

/// The transmit queues set up, after the power-on and BEFORE the firmware download, as both Linux drivers
/// order it (`rtl8xxxu_init_device`; `rtlwifi`'s `_rtl92cu_init_mac` runs before `rtl92c_download_fw` too):
/// the page reservation on a cold MAC, the queue priority, and the receive FIFO's boundary.
pub fn init_queues(ctx: &ServiceContext, q: TxQueues, cold: bool) -> Result<(), &'static str> {
    if cold {
        let (npq, rqpn) = rtl_queues::reserved_pages(q);
        write32(ctx, REG_RQPN_NPQ, npq)?;
        write32(ctx, REG_RQPN, rqpn)?;
    }
    let old = read16(ctx, REG_TRXDMA_CTRL)?;
    let p = rtl_queues::priority(q, old).ok_or("no queue priority for this set of transmit queues")?;
    write16(ctx, REG_TRXDMA_CTRL, p)?;
    write16(ctx, REG_TRXFF_BNDY + 2, RX_BOUNDARY)
}

// ---- R3a: the MAC, the baseband and the RF, after the firmware (`rtl8xxxu_init_device`, then
// `rtl8xxxu_start`, then `rtl8xxxu_gen1_config_channel`). Registers by Linux's names (`rtl8xxxu_regs.h`). ----
const REG_LDOA15_CTRL: u16 = 0x0020;
const REG_AFE_XTAL_CTRL: u16 = 0x0024;
const REG_AFE_PLL_CTRL: u16 = 0x0028;
const REG_RF_CTRL: u16 = 0x001F;
const REG_LEDCFG2: u16 = 0x004E;
const REG_PBP: u16 = 0x0104;
const REG_LLT_INIT: u16 = 0x01E0;
const REG_TDECTRL: u16 = 0x0208;
const REG_TXDMA_OFFSET_CHK: u16 = 0x020C;
const REG_HIMR: u16 = 0x0120;
const REG_HISR: u16 = 0x0124;
const REG_HWSEQ_CTRL: u16 = 0x0423;
const REG_TXPKTBUF_BCNQ_BDNY: u16 = 0x0424;
const REG_TXPKTBUF_MGQ_BDNY: u16 = 0x0425;
const REG_TXPKTBUF_WMAC_LBK_BF_HD: u16 = 0x045D;
const REG_FAST_EDCA_CTRL: u16 = 0x0460;
// The transmit side of `rtl8xxxu_init_device` (`transmit_side`), with `rtl8xxxu_regs.h`'s names.
const REG_SPEC_SIFS: u16 = 0x0428;
const REG_RETRY_LIMIT: u16 = 0x042A;
const REG_DARFRC: u16 = 0x0430;
const REG_RARFRC: u16 = 0x0438;
const REG_RESPONSE_RATE_SET: u16 = 0x0440;
const RESPONSE_RATE_BITMAP_ALL: u32 = 0xF_FFFF;
const RESPONSE_RATE_RRSR_CCK_ONLY_1M: u32 = 0xF_FFF1;
const REG_EDCA_VO_PARAM: u16 = 0x0500;
const REG_EDCA_VI_PARAM: u16 = 0x0504;
const REG_EDCA_BE_PARAM: u16 = 0x0508;
const REG_EDCA_BK_PARAM: u16 = 0x050C;
const REG_MAC_SPEC_SIFS: u16 = 0x063A;
const REG_ACKTO: u16 = 0x0640;
const FWHW_TXQ_CTRL_AMPDU_RETRY: u8 = 1 << 7;
const REG_MAX_AGGR_NUM: u16 = 0x04CA;
const REG_BAR_MODE_CTRL: u16 = 0x04CC;
const REG_SIFS_CCK: u16 = 0x0514;
const REG_SIFS_OFDM: u16 = 0x0516;
const REG_TXPAUSE: u16 = 0x0522;
const REG_BW_OPMODE: u16 = 0x0603;
const REG_RCR: u16 = 0x0608;
const REG_RX_DRVINFO_SZ: u16 = 0x060F;
const REG_MAR: u16 = 0x0620;
const REG_R2T_SIFS: u16 = 0x063C;
const REG_T2T_SIFS: u16 = 0x063E;
const REG_CAM_CMD: u16 = 0x0670;
const REG_RXFLTMAP0: u16 = 0x06A0;
const REG_RXFLTMAP2: u16 = 0x06A4;
const REG_FPGA0_RF_MODE: u16 = 0x0800;
const REG_FPGA0_TX_INFO: u16 = 0x0804;
const REG_FPGA0_XA_HSSI_PARM1: u16 = 0x0820;
const REG_FPGA0_XA_HSSI_PARM2: u16 = 0x0824;
const REG_FPGA0_XA_LSSI_PARM: u16 = 0x0840;
const REG_FPGA0_XA_RF_INT_OE: u16 = 0x0860;
const REG_FPGA0_XA_RF_SW_CTRL: u16 = 0x0870;
const REG_FPGA0_XAB_RF_PARM: u16 = 0x0878;
const REG_FPGA0_ANALOG2: u16 = 0x0884;
const REG_FPGA0_XA_LSSI_READBACK: u16 = 0x08A0;
const REG_HSPI_XA_READBACK: u16 = 0x08B8;
const REG_FPGA1_RF_MODE: u16 = 0x0900;
const REG_OFDM0_TRX_PATH_ENABLE: u16 = 0x0C04;
const REG_OFDM0_XA_AGC_CORE1: u16 = 0x0C50;
const REG_OFDM1_LSTF: u16 = 0x0D00;
const REG_RX_WAIT_CCA: u16 = 0x0E70;
const REG_USB_SPECIAL_OPTION: u16 = 0xFE55;
/// RF registers (`RF6052_REG_*`): the mode and channel word, and the receive/transmit mode.
const RF_MODE_AG: u8 = 0x18;
const RF_AC: u8 = 0x00;
/// The bits of `RF_MODE_AG` a channel and a 20 MHz width occupy (`MODE_AG_CHANNEL_MASK`, `MODE_AG_BW_MASK`).
pub const RF_CHANNEL_MASK: u32 = 0x3FF;
const RF_BW_MASK: u32 = (1 << 10) | (1 << 11);
const RF_BW_20MHZ: u32 = 1 << 10;
/// The receive configuration while scanning (`init_device`'s `RCR`): accept frames to us, multicast,
/// broadcast and management, append the PHY status and the decryption results - and NOT the BSSID checks, so
/// any network's beacons pass.
const RCR_SCAN: u32 = (1 << 1) | (1 << 2) | (1 << 3) | (1 << 13) | (1 << 14) | (1 << 28) | (1 << 29) | (1 << 30);
/// `RCR_CHECK_BSSID_MATCH` and `RCR_CHECK_BSSID_BEACON` (bits 6 and 7): data and beacons only from the
/// network in `REG_BSSID`. `rtl8xxxu_configure_filter` sets both whenever mac80211 is not scanning (no
/// `FIF_BCN_PRBRESP_PROMISC`) - so joined, the chip drops every other network's beacons itself.
const RCR_CHECK_BSSID: u32 = (1 << 6) | (1 << 7);
/// The RF table's pseudo-register for a 50 ms pause (`rtl8xxxu_init_rf_regs`); the others are unused by this table.
const RF_TABLE_PAUSE_50MS: u8 = 0xFE;

fn set32(ctx: &ServiceContext, reg: u16, set: u32, clear: u32) -> Result<(), &'static str> {
    let v = read32(ctx, reg)?;
    write32(ctx, reg, (v & !clear) | set)
}

/// One RF register on path A (`rtl8xxxu_write_rfreg`): address and 20 bits of data through the LSSI parameter
/// register, which serialises them to the RF chip. No read-back, as Linux.
pub fn write_rf(ctx: &ServiceContext, reg: u8, data: u32) -> Result<(), &'static str> {
    write32(ctx, REG_FPGA0_XA_LSSI_PARM, ((reg as u32) << 20) | (data & 0xF_FFFF))?;
    delay::hold(ctx, Budget::us(1));
    Ok(())
}

/// One RF register on path A read back (`rtl8xxxu_read_rfreg`): the address put in HSSI parameter 2 with an
/// edge on its read bit, then the value from the HSPI or the LSSI read-back register, as parameter 1 says.
pub fn read_rf(ctx: &ServiceContext, reg: u8) -> Result<u32, &'static str> {
    let hssia = read32(ctx, REG_FPGA0_XA_HSSI_PARM2)?;
    let v = (hssia & !0x7F80_0000) | ((reg as u32) << 23) | (1 << 31);
    write32(ctx, REG_FPGA0_XA_HSSI_PARM2, hssia & !(1 << 31))?;
    delay::hold(ctx, Budget::us(10));
    write32(ctx, REG_FPGA0_XA_HSSI_PARM2, v)?;
    delay::hold(ctx, Budget::us(100));
    write32(ctx, REG_FPGA0_XA_HSSI_PARM2, hssia | (1 << 31))?;
    delay::hold(ctx, Budget::us(10));
    let from = if read32(ctx, REG_FPGA0_XA_HSSI_PARM1)? & (1 << 8) != 0 { REG_HSPI_XA_READBACK } else { REG_FPGA0_XA_LSSI_READBACK };
    Ok(read32(ctx, from)? & 0xF_FFFF)
}

/// `rtl8xxxu_gen1_init_phy_bb`, then the 1T tables: the PLL, the baseband out of reset, the RF gate open, the
/// RF enabled, the baseband and AGC tables, the LDO.
fn init_phy_bb(ctx: &ServiceContext) -> Result<(), &'static str> {
    let p = read8(ctx, REG_AFE_PLL_CTRL)?;
    delay::hold(ctx, Budget::us(2));
    write8(ctx, REG_AFE_PLL_CTRL, p | (1 << 1))?;
    delay::hold(ctx, Budget::us(2));
    write8(ctx, REG_AFE_PLL_CTRL + 1, 0xFF)?;
    delay::hold(ctx, Budget::us(2));
    let f = read16(ctx, REG_SYS_FUNC)?;
    write16(ctx, REG_SYS_FUNC, f | 0x03)?;
    set32(ctx, REG_AFE_XTAL_CTRL, 0, 1 << 14)?;
    write8(ctx, REG_RF_CTRL, 0x07)?;
    for (reg, val) in rtl_tables::PHY_1T.iter().chain(rtl_tables::AGC_STANDARD.iter()) {
        write32(ctx, *reg, *val)?;
        delay::hold(ctx, Budget::us(1));
    }
    write32(ctx, REG_LDOA15_CTRL, 0x0157_2505)
}

/// `rtl8xxxu_init_phy_rf` on path A: the RF environment saved, the interface's output enables and its 3-wire
/// address and data lengths set, the radio table written (its 0xFE entries are 50 ms pauses), the environment
/// restored. The number of RF registers written.
fn init_phy_rf(ctx: &ServiceContext) -> Result<usize, &'static str> {
    let rfenv = read16(ctx, REG_FPGA0_XA_RF_SW_CTRL)? & (1 << 4);
    set32(ctx, REG_FPGA0_XA_RF_INT_OE, 1 << 20, 0)?;
    delay::hold(ctx, Budget::us(1));
    set32(ctx, REG_FPGA0_XA_RF_INT_OE, 1 << 4, 0)?;
    delay::hold(ctx, Budget::us(1));
    set32(ctx, REG_FPGA0_XA_HSSI_PARM2, 0, 0x400)?;
    delay::hold(ctx, Budget::us(1));
    set32(ctx, REG_FPGA0_XA_HSSI_PARM2, 0, 0x800)?;
    delay::hold(ctx, Budget::us(1));
    let mut n = 0usize;
    for (reg, val) in rtl_tables::RADIO_A_1T.iter() {
        if *reg == RF_TABLE_PAUSE_50MS {
            delay::hold_parked(ctx, Budget::ms(50));
            continue;
        }
        write_rf(ctx, *reg, *val)?;
        n += 1;
    }
    let s = read16(ctx, REG_FPGA0_XA_RF_SW_CTRL)?;
    write16(ctx, REG_FPGA0_XA_RF_SW_CTRL, (s & !(1 << 4)) | rfenv)?;
    Ok(n)
}

/// The link-list table, entry by entry, each confirmed by the chip clearing its operation bits.
fn init_llt(ctx: &ServiceContext) -> Result<(), &'static str> {
    for (entry, next) in rtl_queues::llt_entries() {
        write32(ctx, REG_LLT_INIT, (1 << 30) | ((entry as u32) << 8) | next as u32)?;
        if poll(ctx, REG_LLT_INIT, 4, 20, |v| v & (0x3 << 30) == 0)?.is_none() {
            return Err("a link-list entry was never taken (LLT_INIT stayed busy)");
        }
    }
    Ok(())
}

/// `rtl8xxxu_gen1_usb_quirks`: the USB PHY writes Linux makes for the interface's interference, the second
/// block unconditionally: Linux skips it on a UMC A-cut, which this driver does not check yet.
fn usb_quirks(ctx: &ServiceContext) -> Result<(), &'static str> {
    for (a, b) in [(0xE0, 0x8D)] {
        write8(ctx, 0xFE40, a)?;
        write8(ctx, 0xFE41, b)?;
        write8(ctx, 0xFE42, 0x80)?;
    }
    write32(ctx, REG_TXDMA_OFFSET_CHK, 0x00FD_0320)?;
    for (a, b) in [(0xE6, 0x94), (0xE0, 0x19), (0xE5, 0x91), (0xE2, 0x81)] {
        write8(ctx, 0xFE40, a)?;
        write8(ctx, 0xFE41, b)?;
        write8(ctx, 0xFE42, 0x80)?;
    }
    Ok(())
}

/// `rtl8723a_phy_lc_calibrate`: transmit paused, the synthesiser's LC calibration started in `RF_MODE_AG` and
/// given 100 ms, transmit resumed. (The continuous-transmit branch cannot apply: nothing has transmitted.)
fn lc_calibrate(ctx: &ServiceContext) -> Result<(), &'static str> {
    let lstf = read32(ctx, REG_OFDM1_LSTF)?;
    if lstf & 0x7000_0000 != 0 {
        return Err("continuous transmit is on before calibration - not a state this driver puts the chip in");
    }
    write8(ctx, REG_TXPAUSE, 0xFF)?;
    let m = read_rf(ctx, RF_MODE_AG)?;
    write_rf(ctx, RF_MODE_AG, m | 0x0_8000)?;
    delay::hold_parked(ctx, Budget::ms(100));
    write8(ctx, REG_TXPAUSE, 0x00)
}

// What the IQ calibration writes and reads beside the registers named above (`rtl8xxxu`'s `regs.h`).
const REG_BEACON_CTRL: u16 = 0x0550;
const REG_FPGA0_XB_HSSI_PARM1: u16 = 0x0828;
const REG_FPGA0_XB_RF_INT_OE: u16 = 0x0864;
const REG_FPGA0_XCD_RF_SW_CTRL: u16 = 0x0874;
const REG_CONFIG_ANT_A: u16 = 0x0B68;
const REG_CONFIG_ANT_B: u16 = 0x0B6C;
const REG_OFDM0_TR_MUX_PAR: u16 = 0x0C08;
const REG_OFDM0_XA_RX_IQ_IMBALANCE: u16 = 0x0C14;
const REG_OFDM0_ENERGY_CCA_THRES: u16 = 0x0C4C;
const REG_OFDM0_XA_TX_IQ_IMBALANCE: u16 = 0x0C80;
const REG_OFDM0_XC_TX_AFE: u16 = 0x0C94;
const REG_OFDM0_RX_IQ_EXT_ANTA: u16 = 0x0CA0;
const REG_FPGA0_IQK: u16 = 0x0E28;
const REG_TX_IQK_TONE_A: u16 = 0x0E30;
const REG_RX_IQK_TONE_A: u16 = 0x0E34;
const REG_TX_IQK_PI_A: u16 = 0x0E38;
const REG_RX_IQK_PI_A: u16 = 0x0E3C;
const REG_TX_IQK: u16 = 0x0E40;
const REG_RX_IQK: u16 = 0x0E44;
const REG_IQK_AGC_PTS: u16 = 0x0E48;
const REG_IQK_AGC_RSP: u16 = 0x0E4C;
const REG_TX_POWER_BEFORE_IQK_A: u16 = 0x0E94;
const REG_TX_POWER_AFTER_IQK_A: u16 = 0x0E9C;
const REG_RX_POWER_BEFORE_IQK_A_2: u16 = 0x0EA4;
const REG_RX_POWER_AFTER_IQK_A_2: u16 = 0x0EAC;
/// The converters' power switches: the first takes the one-path chip's start value, the rest its on value.
const ADDA_REGS: [u16; 16] = [
    0x085C, 0x0E6C, 0x0E70, 0x0E74, 0x0E78, 0x0E7C, 0x0E80, 0x0E84, 0x0E88, 0x0E8C, 0x0ED0, 0x0ED4, 0x0ED8, 0x0EDC,
    0x0EE0, 0x0EEC,
];
/// The MAC's, a byte each and the last a word: transmit paused, the two beacon ports, the pins.
const IQK_MAC_REGS: [(u16, u8); 4] = [(REG_TXPAUSE, 1), (REG_BEACON_CTRL, 1), (REG_BEACON_CTRL + 1, 1), (REG_GPIO_MUXCFG, 4)];
/// The baseband's.
const IQK_BB_REGS: [u16; 9] = [
    REG_OFDM0_TRX_PATH_ENABLE, REG_OFDM0_TR_MUX_PAR, REG_FPGA0_XCD_RF_SW_CTRL, REG_CONFIG_ANT_A, REG_CONFIG_ANT_B,
    REG_FPGA0_XA_RF_SW_CTRL, REG_FPGA0_XA_RF_INT_OE, REG_FPGA0_XB_RF_INT_OE, REG_FPGA0_RF_MODE,
];

/// `rtl8xxxu_gen1_phy_iq_calibrate` for a one-path chip: up to three measurements, two of which must agree, and the
/// correction they give written to the baseband (`rtl_iq`). What it used, or `None` when nothing agreed, which leaves
/// the table's values. Every register it borrows is put back after each measurement but the first, as Linux does.
/// Only for one path: a two-path chip has a second half to this that is not written here.
fn iq_calibrate(ctx: &ServiceContext) -> Result<Option<Reading>, &'static str> {
    let mut adda = [0u32; ADDA_REGS.len()];
    for (v, &reg) in adda.iter_mut().zip(&ADDA_REGS) {
        *v = read32(ctx, reg)?;
    }
    let mut mac = [0u32; IQK_MAC_REGS.len()];
    for (v, &(reg, width)) in mac.iter_mut().zip(&IQK_MAC_REGS) {
        *v = read(ctx, reg, width)?;
    }
    let mut bb = [0u32; IQK_BB_REGS.len()];
    for (v, &reg) in bb.iter_mut().zip(&IQK_BB_REGS) {
        *v = read32(ctx, reg)?;
    }
    let pi = read32(ctx, REG_FPGA0_XA_HSSI_PARM1)? & (1 << 8) != 0;

    let mut taken = [[0u32; 4]; 3];
    let mut best: Reading = [0; 4];
    let mut used = None;
    for t in 0..taken.len() {
        taken[t] = iq_measure(ctx, &mac, pi)?;
        write32(ctx, REG_FPGA0_IQK, 0)?;
        if t > 0 {
            if !pi {
                write32(ctx, REG_FPGA0_XA_HSSI_PARM1, 0x0100_0000)?;
                write32(ctx, REG_FPGA0_XB_HSSI_PARM1, 0x0100_0000)?;
            }
            for (&v, &reg) in adda.iter().zip(&ADDA_REGS) {
                write32(ctx, reg, v)?;
            }
            for (&v, &(reg, width)) in mac.iter().zip(&IQK_MAC_REGS) {
                write(ctx, reg, width, v)?;
            }
            for (&v, &reg) in bb.iter().zip(&IQK_BB_REGS) {
                write32(ctx, reg, v)?;
            }
            // The receive gain and the tones back to what the tables left.
            write32(ctx, REG_FPGA0_XA_LSSI_PARM, 0x0003_2ED3)?;
            write32(ctx, REG_TX_IQK_TONE_A, 0x0100_8C00)?;
            write32(ctx, REG_RX_IQK_TONE_A, 0x0100_8C00)?;
        }
        used = rtl_iq::choose(&taken[..=t], &mut best);
        if used.is_some() {
            break;
        }
    }
    let Some(m) = used else { return Ok(None) };
    let was = Matrix {
        tx: read32(ctx, REG_OFDM0_XA_TX_IQ_IMBALANCE)?,
        cca: read32(ctx, REG_OFDM0_ENERGY_CCA_THRES)?,
        afe: read32(ctx, REG_OFDM0_XC_TX_AFE)?,
        rx: read32(ctx, REG_OFDM0_XA_RX_IQ_IMBALANCE)?,
        rx_ext: read32(ctx, REG_OFDM0_RX_IQ_EXT_ANTA)?,
    };
    let now = was.with(&m);
    write32(ctx, REG_OFDM0_XA_TX_IQ_IMBALANCE, now.tx)?;
    write32(ctx, REG_OFDM0_ENERGY_CCA_THRES, now.cca)?;
    write32(ctx, REG_OFDM0_XC_TX_AFE, now.afe)?;
    write32(ctx, REG_OFDM0_XA_RX_IQ_IMBALANCE, now.rx)?;
    write32(ctx, REG_OFDM0_RX_IQ_EXT_ANTA, now.rx_ext)?;
    Ok(Some(m))
}

/// One measurement (`rtl8xxxu_phy_iqcalibrate` and `rtl8xxxu_iqk_path_a`): the converters on, the baseband and MAC set
/// for it, the tone sent, and the answer read, tried twice. All zero when the transmit half failed both times.
fn iq_measure(ctx: &ServiceContext, mac: &[u32; IQK_MAC_REGS.len()], pi: bool) -> Result<Reading, &'static str> {
    for (i, &reg) in ADDA_REGS.iter().enumerate() {
        write32(ctx, reg, if i == 0 { 0x0B1B_25A0 } else { 0x0BDB_25A0 })?;
    }
    if !pi {
        write32(ctx, REG_FPGA0_XA_HSSI_PARM1, 0x0100_0100)?;
        write32(ctx, REG_FPGA0_XB_HSSI_PARM1, 0x0100_0100)?;
    }
    set32(ctx, REG_FPGA0_RF_MODE, 0, 1 << 24)?;
    write32(ctx, REG_OFDM0_TRX_PATH_ENABLE, 0x03A0_5600)?;
    write32(ctx, REG_OFDM0_TR_MUX_PAR, 0x0008_00E4)?;
    write32(ctx, REG_FPGA0_XCD_RF_SW_CTRL, 0x2220_4000)?;
    set32(ctx, REG_FPGA0_XA_RF_SW_CTRL, (1 << 10) | (1 << 26), 0)?;
    set32(ctx, REG_FPGA0_XA_RF_INT_OE, 0, 1 << 10)?;
    set32(ctx, REG_FPGA0_XB_RF_INT_OE, 0, 1 << 10)?;
    write8(ctx, IQK_MAC_REGS[0].0, 0x3F)?;
    write8(ctx, IQK_MAC_REGS[1].0, mac[1] as u8 & !(1 << 3))?;
    write8(ctx, IQK_MAC_REGS[2].0, mac[2] as u8 & !(1 << 3))?;
    write8(ctx, IQK_MAC_REGS[3].0, mac[3] as u8 & !(1 << 5))?;
    write32(ctx, REG_CONFIG_ANT_A, 0x0008_0000)?;
    write32(ctx, REG_FPGA0_IQK, 0x8080_0000)?;
    write32(ctx, REG_TX_IQK, 0x0100_7C00)?;
    write32(ctx, REG_RX_IQK, 0x0100_4800)?;

    let mut got = [0; 4];
    for _ in 0..2 {
        write32(ctx, REG_TX_IQK_TONE_A, 0x1000_8C1F)?;
        write32(ctx, REG_RX_IQK_TONE_A, 0x1000_8C1F)?;
        write32(ctx, REG_TX_IQK_PI_A, 0x8214_0102)?;
        write32(ctx, REG_RX_IQK_PI_A, 0x2816_0502)?;
        write32(ctx, REG_IQK_AGC_RSP, 0x0010_28D1)?;
        write32(ctx, REG_IQK_AGC_PTS, 0xF900_0000)?;
        write32(ctx, REG_IQK_AGC_PTS, 0xF800_0000)?;
        delay::hold(ctx, Budget::ms(1));
        let eac = read32(ctx, REG_RX_POWER_AFTER_IQK_A_2)?;
        let e94 = read32(ctx, REG_TX_POWER_BEFORE_IQK_A)?;
        let e9c = read32(ctx, REG_TX_POWER_AFTER_IQK_A)?;
        let ea4 = read32(ctx, REG_RX_POWER_BEFORE_IQK_A_2)?;
        if let Some((r, both)) = rtl_iq::reading(eac, e94, e9c, ea4) {
            got = r;
            if both {
                break;
            }
        }
    }
    Ok(got)
}

/// `wifi radio off` (R6b): `rtl8xxxu_stop`'s writes to the chip - transmit paused, the management and data
/// receive filters closed - then `rtl8xxxu_gen1_disable_rf` for its one path. The host's bulk IN stays
/// armed; with the filters closed the chip hands it nothing.
pub fn radio_off(ctx: &ServiceContext) -> Result<(), &'static str> {
    write8(ctx, REG_TXPAUSE, 0xFF)?;
    write16(ctx, REG_RXFLTMAP0, 0x0000)?;
    write16(ctx, REG_RXFLTMAP2, 0x0000)?;
    write8(ctx, REG_TXPAUSE, 0xFF)?;
    disable_rf(ctx)
}

/// `wifi radio on` (R6b): what `rtl8xxxu_start` does after `radio_off` undid it - the RF enabled
/// (`enable_rf`, which also unpauses transmit) and the receive filters open again - and the channel the
/// dongle rests on tuned.
pub fn radio_on(ctx: &ServiceContext, channel: u8, power: &TxPower) -> Result<(), &'static str> {
    enable_rf(ctx)?;
    write16(ctx, REG_RXFLTMAP2, 0xFFFF)?;
    write16(ctx, REG_RXFLTMAP0, 0xFFFF)?;
    set_channel(ctx, channel, power)
}

/// `rtl8xxxu_gen1_disable_rf`, one RF path: the RF parameter word's path A bits cleared, every transmit path
/// off, Japan mode on (the power saving bit), the CCA wait with the AFE's power-down bits clear, RF register
/// 0 to zero (the RF module down), and the regulator bits off.
fn disable_rf(ctx: &ServiceContext) -> Result<(), &'static str> {
    let sps0 = read8(ctx, REG_SPS0_CTRL)?;
    set32(ctx, REG_FPGA0_XAB_RF_PARM, 0, (1 << 3) | (1 << 4) | (1 << 5))?;
    set32(ctx, REG_OFDM0_TRX_PATH_ENABLE, 0, 0xF0)?;
    set32(ctx, REG_FPGA0_RF_MODE, 1 << 1, 0)?;
    write32(ctx, REG_RX_WAIT_CCA, 0x001B_25A0)?;
    write_rf(ctx, RF_AC, 0)?;
    write8(ctx, REG_SPS0_CTRL, sps0 & !0x09)
}

/// `rtl8xxxu_gen1_enable_rf`: the regulator, the RF parameter word, path A as the transmit path, Japan mode
/// off, the CCA wait, and RF register 0 into its receive mode.
fn enable_rf(ctx: &ServiceContext) -> Result<(), &'static str> {
    let s = read8(ctx, REG_SPS0_CTRL)?;
    write8(ctx, REG_SPS0_CTRL, s | 0x09)?;
    set32(ctx, REG_FPGA0_XAB_RF_PARM, 1 << 3, (1 << 4) | (1 << 5))?;
    set32(ctx, REG_OFDM0_TRX_PATH_ENABLE, 1 << 4, 0xF0)?;
    set32(ctx, REG_FPGA0_RF_MODE, 0, 1 << 1)?;
    write32(ctx, REG_RX_WAIT_CCA, 0x631B_25A0)?;
    write_rf(ctx, RF_AC, 0x3_2D95)?;
    write8(ctx, REG_TXPAUSE, 0x00)
}

/// `REG_MACID`: the station's own address, six bytes. The chip ACKs and passes up a unicast frame only when it
/// matches (`RCR_ACCEPT_PHYS_MATCH`), so a probe response to us is dropped until it is set.
const REG_MACID: u16 = 0x0610;
/// `REG_MSR`: the link type of port 0 in bits 1:0 (`MSR_LINKTYPE_STATION` = 2), port 1's in bits 3:2.
const REG_MSR: u16 = 0x0102;
const MSR_LINKTYPE_STATION: u8 = 0x2;

/// R5a: the chip told it is a station at `mac` - `rtl8xxxu_add_interface`'s two writes, `rtl8xxxu_set_linktype`
/// for port 0 (keeping port 1's bits) and `rtl8xxxu_set_mac` a byte at a time. Linux does this when the
/// interface is added, before any scan; R3a left it out because nothing was sent or addressed to us yet.
pub fn set_station(ctx: &ServiceContext, mac: &[u8; 6]) -> Result<(), &'static str> {
    let m = read8(ctx, REG_MSR)? & 0x0C;
    write8(ctx, REG_MSR, m | MSR_LINKTYPE_STATION)?;
    for (i, &b) in mac.iter().enumerate() {
        write8(ctx, REG_MACID + i as u16, b)?;
    }
    Ok(())
}

/// The key store (R5c): `REG_CR`'s security enable, `REG_SECURITY_CFG`, and the CAM - written a word at a
/// time through `REG_CAM_WRITE`, each word committed by a command in `REG_CAM_CMD`.
// `REG_CR` is the power-on's, above.
const CR_SECURITY_ENABLE: u16 = 1 << 9;
const REG_SECURITY_CFG: u16 = 0x0680;
/// rtlwifi's value for a WPA2 station on a normal chip (`rtl92cu_enable_hw_security_config`): TX encryption
/// and RX decryption on, and the default keys for BROADCAST only - `SCR_TXENCENABLE | SCR_RXDECENABLE |
/// SCR_TXBCUSEDK | SCR_RXBCUSEDK`, 0xcc. A unicast frame is matched on its address against the pairwise
/// entry; `SCR_TXUSEDK` and `SCR_RXUSEDK` are for WEP and IBSS, where every key is a default key.
///
/// A DELIBERATE DIVERGENCE from `rtl8xxxu_set_key`, which this followed until `docs/wifi-usb.md` 43: it
/// sets all six bits (0xcf) and takes the first free entry for every key. rtlwifi, Realtek's own driver
/// for the family, puts each default key in the entry its key id names, and the first free entry is not
/// that entry for a group key with id 2 - the id this card's access point uses. This follows rtlwifi
/// (26.14: where the key sits is what the silicon reads).
const SECURITY_CFG: u8 = (1 << 2) | (1 << 3) | (1 << 6) | (1 << 7);
/// The pairwise key's CAM entry, rtlwifi's `CAM_PAIRWISE_KEY_POSITION`: entries 0 to 3 are the default keys,
/// one per key id.
pub const CAM_PAIRWISE: u8 = 4;
// `REG_CAM_CMD` is R3a's, above, where the init clears the CAM.
const CAM_CMD_POLLING: u32 = 1 << 31;
const CAM_CMD_WRITE: u32 = 1 << 16;
const CAM_CMD_KEY_SHIFT: u32 = 3;
const REG_CAM_WRITE: u16 = 0x0674;
const CAM_WRITE_VALID: u32 = 1 << 15;
/// The CAM's cipher field for CCMP: `rtl8xxxu_cam_write` takes the cipher suite's low nibble, which for
/// `WLAN_CIPHER_SUITE_CCMP` (00-0F-AC:4) is 4, into bits 4:2.
const CAM_CIPHER_CCMP: u32 = 4 << 2;

/// R5c: a CCMP key into CAM entry `entry` - the security enables, then six words, the highest first, words
/// 2-5 the key, word 1 the address's last four bytes, word 0 the control word (valid, cipher, key id) with
/// the address's first two; each committed with a write command and 100 us (`rtl_cam_program_entry`). The
/// control word is rtlwifi's `rtl_cam_add_one_entry`'s: no group flag; a group key is told apart by its
/// entry and its broadcast address. `mac` is the peer for the pairwise key and ff:ff:ff:ff:ff:ff for a
/// group key, as rtlwifi passes them.
pub fn install_key(
    ctx: &ServiceContext, entry: u8, key_id: u8, key: &[u8; 16], mac: &[u8; 6],
) -> Result<(), &'static str> {
    let cr = read16(ctx, REG_CR)?;
    write16(ctx, REG_CR, cr | CR_SECURITY_ENABLE)?;
    write8(ctx, REG_SECURITY_CFG, SECURITY_CFG)?;
    let ctrl = CAM_CIPHER_CCMP | (key_id as u32 & 0x3) | CAM_WRITE_VALID;
    let addr = (entry as u32) << CAM_CMD_KEY_SHIFT;
    for j in (0..6u32).rev() {
        let v = match j {
            0 => ctrl | (mac[0] as u32) << 16 | (mac[1] as u32) << 24,
            1 => u32::from_le_bytes([mac[2], mac[3], mac[4], mac[5]]),
            _ => {
                let i = ((j - 2) * 4) as usize;
                u32::from_le_bytes([key[i], key[i + 1], key[i + 2], key[i + 3]])
            }
        };
        write32(ctx, REG_CAM_WRITE, v)?;
        write32(ctx, REG_CAM_CMD, CAM_CMD_POLLING | CAM_CMD_WRITE | (addr + j))?;
        delay::hold(ctx, Budget::us(100));
    }
    Ok(())
}

/// What the key store's two enables hold, read back (`docs/wifi-usb.md` 40): `REG_CR` (its bit 9 the
/// security enable) and `REG_SECURITY_CFG`. The CAM entries are NOT read: the first card's read of them
/// (`REG_CAM_CMD` with the polling bit, the word from 0x0678) returned the same word, 0xff10 with a zero
/// address, for a pairwise and a group entry that were written differently, so it was not reading the
/// CAM, and a reading that looks like a fact and is not one was taken out rather than left in the log.
pub struct KeyStore {
    pub cr: u16,
    pub sec_cfg: u8,
}

/// The key store's enables, read back - see [`KeyStore`].
pub fn key_store(ctx: &ServiceContext) -> Result<KeyStore, &'static str> {
    Ok(KeyStore { cr: read16(ctx, REG_CR)?, sec_cfg: read8(ctx, REG_SECURITY_CFG)? })
}

/// A CAM entry emptied - `rtl8xxxu_set_key`'s `DISABLE_KEY`: zero written to the entry's control word, which
/// clears its valid bit.
pub fn clear_key(ctx: &ServiceContext, entry: u8) -> Result<(), &'static str> {
    write32(ctx, REG_CAM_WRITE, 0)?;
    write32(ctx, REG_CAM_CMD, CAM_CMD_POLLING | CAM_CMD_WRITE | ((entry as u32) << CAM_CMD_KEY_SHIFT))
}

/// What the power-off needs to know about the chip it stops (R9), as `rtl8192cu_power_off` asks it: an
/// RTL8188RU (from the efuse) gets an LNA leakage workaround, and a UMC chip of cut B one more bit in
/// the switching regulator's last setting (from `SYS_CFG`).
#[derive(Clone, Copy)]
pub struct Chip {
    pub is_8188r: bool,
    pub umc_cut_b: bool,
}

/// How the 8051's firmware stopped in [`power_off`].
pub enum FwStop {
    /// None was marked ready (`MCU_FW_DL`): nothing to stop.
    NotRunning,
    /// It answered the stop request and turned its own CPU off.
    Itself,
    /// It did not answer within `FW_STOP_MS`, and the CPU was stopped from the host - the case a hung
    /// firmware is.
    Forced,
}

const REG_FPGA0_XCD_RF_PARM: u16 = 0x087C;
const FPGA0_RF_PARM_CLK_GATE: u32 = 1 << 31;
const REG_FWIMR: u16 = 0x0130;
const REG_GPIO_MUXCFG: u16 = 0x0040;
const REG_GPIO_PIN_CTRL: u16 = 0x0044;
const APSD_CTRL_OFF: u8 = 1 << 6;
/// `REG_SYS_FUNC`'s low byte: the baseband global reset, the USB analog and the USB digital blocks.
const SYS_FUNC_BB_GLB_RSTN: u8 = 1 << 1;
const SYS_FUNC_USBA: u8 = 1 << 2;
const SYS_FUNC_USBD: u8 = 1 << 4;
/// `REG_SYS_FUNC`'s high bits: the loader (`ELDR`) and the hardware power-down (`HWPDN`).
const SYS_FUNC_ELDR: u16 = 1 << 12;
const SYS_FUNC_HWPDN: u16 = 1 << 14;
/// `REG_APS_FSMCO` as the power-off leaves it: the autoload done, suspended by the hardware, for the host.
const APS_FSMCO_PFM_ALDN: u16 = 1 << 1;
const APS_FSMCO_HW_SUSPEND: u16 = 1 << 11;
const APS_FSMCO_HOST: u16 = 1 << 14;
/// How long a running firmware has to stop its own CPU. Linux reads 100 times, 50 us apart - about 5 ms;
/// a count is not a duration, so this is that time with room.
const FW_STOP_MS: u64 = 10;
/// After stopping the CPU from the host, as Linux's `msleep(10)`.
const FW_FORCED_SETTLE_MS: u64 = 10;

/// R9: `rtl8192cu_power_off`, what Linux runs when the dongle is unplugged or its driver unloaded - the
/// chip's own power-down, through register writes alone. Every one is a USB control transfer the chip's
/// USB block answers, not its 8051, so a firmware that has hung cannot stop it: asked to stop and silent,
/// it is stopped from the host. In Linux's order and with its names:
/// - `_DisableRFAFEAndResetBB`: transmit paused, the RF's mode bits to zero, APSD off, the RF clock gated,
///   the baseband reset;
/// - `_ResetDigitalProcedure1`: a firmware marked ready asked to stop, and stopped if it does not;
/// - `_DisableGPIO` and `_DisableAnalog`: the pins quiet, the regulator to its low setting, the chip
///   suspended for the host, and the ISO, clock and power registers locked.
///
/// The dongle stays on its USB port and answers control transfers; [`power_on`] and the firmware upload
/// bring it back - the bring-up a restart of this service runs.
pub fn power_off(ctx: &ServiceContext, chip: Chip) -> Result<FwStop, &'static str> {
    // The 8188RU's LNA power leakage workaround.
    if chip.is_8188r {
        set32(ctx, REG_FPGA0_XCD_RF_PARM, 1 << 1, 0)?;
    }
    // _DisableRFAFEAndResetBB
    write8(ctx, REG_TXPAUSE, 0xFF)?;
    let ac = read_rf(ctx, RF_AC)?;
    write_rf(ctx, RF_AC, ac & !0xFF)?;
    let a = read8(ctx, REG_APSD_CTRL)?;
    write8(ctx, REG_APSD_CTRL, a | APSD_CTRL_OFF)?;
    set32(ctx, REG_FPGA0_XCD_RF_PARM, FPGA0_RF_PARM_CLK_GATE, 0)?;
    write8(ctx, REG_SYS_FUNC, SYS_FUNC_USBA | SYS_FUNC_USBD | SYS_FUNC_BB_GLB_RSTN)?;
    write8(ctx, REG_SYS_FUNC, SYS_FUNC_USBA | SYS_FUNC_USBD)?;
    // _ResetDigitalProcedure1: ask a running firmware to stop (the download-ready flag cleared, its
    // interrupt mask set, the stop request in the mailbox's top byte), and wait for its CPU to go off.
    let mut stop = FwStop::NotRunning;
    if read8(ctx, REG_MCU_FW_DL)? as u32 & MCU_FW_DL_READY != 0 {
        write8(ctx, REG_MCU_FW_DL, 0x00)?;
        write8(ctx, REG_FWIMR, 0x20)?;
        write8(ctx, REG_HMTFR + 3, 0x20)?;
        stop = if poll(ctx, REG_SYS_FUNC, 2, FW_STOP_MS, |v| v & SYS_FUNC_CPU_ENABLE as u32 == 0)?.is_some() {
            FwStop::Itself
        } else {
            // Silent: the CPU off from here, the loader and the hardware power-down left on.
            write8(ctx, REG_SYS_FUNC + 1, ((SYS_FUNC_HWPDN | SYS_FUNC_ELDR) >> 8) as u8)?;
            delay::hold(ctx, Budget::ms(FW_FORCED_SETTLE_MS));
            FwStop::Forced
        };
    }
    // The CPU enabled again with no firmware marked ready - as Linux leaves it; the next upload resets it.
    write8(ctx, REG_SYS_FUNC + 1, ((SYS_FUNC_HWPDN | SYS_FUNC_ELDR | SYS_FUNC_CPU_ENABLE) >> 8) as u8)?;
    // _DisableGPIO: every pin an input, its output value kept in the output byte; the mux likewise, and
    // the LED pins (`0x0780`) disabled.
    write16(ctx, REG_GPIO_PIN_CTRL + 2, 0)?;
    let mut pins = read32(ctx, REG_GPIO_PIN_CTRL)? & 0xFFFF_00FF;
    pins |= (pins & 0xFF) << 8;
    pins |= 0x00FF_0000;
    write32(ctx, REG_GPIO_PIN_CTRL, pins)?;
    write8(ctx, REG_GPIO_MUXCFG + 3, 0)?;
    let mut mux = read16(ctx, REG_GPIO_MUXCFG + 2)? & 0xFF0F;
    mux |= (mux & 0x0F) << 4;
    mux |= 0x0780;
    write16(ctx, REG_GPIO_MUXCFG + 2, mux)?;
    // _DisableAnalog
    write8(ctx, REG_SPS0_CTRL, 0x23 | if chip.umc_cut_b { 1 << 3 } else { 0 })?;
    write16(ctx, REG_APS_FSMCO, APS_FSMCO_HOST | APS_FSMCO_HW_SUSPEND | APS_FSMCO_PFM_ALDN)?;
    write8(ctx, REG_RSV_CTRL, 0x0E)?;
    Ok(stop)
}

/// Whether a firmware is marked ready (`MCU_FW_DL`) - after [`power_off`], the check that it took.
pub fn firmware_ready(ctx: &ServiceContext) -> Result<bool, &'static str> {
    Ok(read8(ctx, REG_MCU_FW_DL)? as u32 & MCU_FW_DL_READY != 0)
}

/// The host-to-firmware mailboxes (R8): four 32-bit boxes and their 16-bit extensions, taken in turn; a box's
/// bit in `REG_HMTFR` is set while the firmware has not yet read it.
const REG_HMTFR: u16 = 0x01CC;
const REG_HMBOX_0: u16 = 0x01D0;
const REG_HMBOX_EXT_0: u16 = 0x0088;
const H2C_MAX_MBOX: u8 = 4;
/// `H2C_SET_RATE_MASK` (6, with `H2C_EXT`: the command has extension bytes) and `H2C_JOIN_BSS_REPORT` (2).
const H2C_SET_RATE_MASK: u8 = 6 | 0x80;
const H2C_JOIN_BSS_REPORT: u8 = 2;
/// How long a mailbox may stay unread. Linux tries 100 reads; a count is not a duration, so this is the
/// time those reads take over USB with room.
const MBOX_FREE_MS: u64 = 20;
const REG_BCN_MAX_ERR: u16 = 0x055D;
const REG_BCN_PSR_RPT: u16 = 0x06A8;
const REG_FWHW_TXQ_CTRL: u16 = 0x0420;
const REG_TBTT_PROHIBIT: u16 = 0x0540;

/// One host-to-firmware command, `rtl8xxxu_gen1_h2c_cmd`: wait for mailbox `mbox` to be free, write the
/// extension (bytes 4-5) first when there is one, then the box (bytes 0-3); the next command takes the next box.
fn h2c(ctx: &ServiceContext, mbox: &mut u8, cmd: &[u8; 6], len: usize) -> Result<(), &'static str> {
    let nr = *mbox % H2C_MAX_MBOX;
    if poll(ctx, REG_HMTFR, 1, MBOX_FREE_MS, |v| v & (1 << nr) == 0)?.is_none() {
        return Err("the firmware's mailbox stayed busy");
    }
    if len > 4 {
        write16(ctx, REG_HMBOX_EXT_0 + nr as u16 * 2, u16::from_le_bytes([cmd[4], cmd[5]]))?;
    }
    write32(ctx, REG_HMBOX_0 + nr as u16 * 4, u32::from_le_bytes([cmd[0], cmd[1], cmd[2], cmd[3]]))?;
    *mbox = (nr + 1) % H2C_MAX_MBOX;
    Ok(())
}

/// R8, what `rtl8xxxu_bss_info_changed` does once associated, in its order: the rate mask to the firmware
/// (`rtl8xxxu_update_rate_mask`: `mask_hi`, `arg` 0x80 - no short guard interval - and `mask_lo`, in
/// `struct h2c_cmd`'s `ramask` layout), `REG_BCN_MAX_ERR`, the port's beacon transmission stopped
/// (`rtl8xxxu_stop_tx_beacon`), `REG_BCN_PSR_RPT` with the association ID, and the connect report
/// (`rtl8xxxu_gen1_report_connect`). With these the firmware adapts the data rate within `mask`.
/// `sgi` (R12b): the access point takes the short guard interval, so the argument byte gains 0x20 - what
/// `rtl8xxxu_update_rate_mask` sets for an HT peer that offers it.
pub fn joined(ctx: &ServiceContext, mbox: &mut u8, mask: u32, sgi: bool, aid: u16) -> Result<(), &'static str> {
    let arg = 0x80 | if sgi { 0x20 } else { 0 };
    let ramask = [H2C_SET_RATE_MASK, (mask >> 16) as u8, (mask >> 24) as u8, arg, mask as u8, (mask >> 8) as u8];
    h2c(ctx, mbox, &ramask, 6)?;
    write8(ctx, REG_BCN_MAX_ERR, 0xFF)?;
    let q = read8(ctx, REG_FWHW_TXQ_CTRL + 2)?;
    write8(ctx, REG_FWHW_TXQ_CTRL + 2, q & !(1 << 6))?;
    write8(ctx, REG_TBTT_PROHIBIT + 1, 0x64)?;
    let t = read8(ctx, REG_TBTT_PROHIBIT + 2)?;
    write8(ctx, REG_TBTT_PROHIBIT + 2, t & !1)?;
    write16(ctx, REG_BCN_PSR_RPT, 0xC000 | aid)?;
    h2c(ctx, mbox, &[H2C_JOIN_BSS_REPORT, 1, 0, 0, 0, 0], 2)
}

/// The rates the chip may acknowledge at, once joined (`rtl8xxxu_set_basic_rates`): 24 Mb/s and under, and what the
/// access point marks basic (`rtl_tx::basic_rates`). Left out until 2026-12-27, so the chip acknowledged at up to 54,
/// and an acknowledgement the access point does not hear is a frame it sends again.
const RESPONSE_RATE_RRSR_INIT_2G: u32 = 0x0_015F;
const REG_INIRTS_RATE_SEL: u16 = 0x0480;
pub fn ack_rates(ctx: &ServiceContext, basic: u32) -> Result<(), &'static str> {
    let basic = basic & RESPONSE_RATE_BITMAP_ALL;
    let rates = RESPONSE_RATE_RRSR_CCK_ONLY_1M & RESPONSE_RATE_RRSR_INIT_2G | basic;
    set32(ctx, REG_RESPONSE_RATE_SET, rates, RESPONSE_RATE_BITMAP_ALL)?;
    write8(ctx, REG_INIRTS_RATE_SEL, basic.checked_ilog2().unwrap_or(0) as u8)
}

/// The rate the firmware sends this station's data at now (`REG_INIDATA_RATE_SEL`, the byte for MAC ID 0): its number
/// in the low six bits (`rtl_rx::RATES`), and bit 6 for the short guard interval, as rtlwifi reads it.
const REG_INIDATA_RATE_SEL: u16 = 0x0484;
pub fn sending_rate(ctx: &ServiceContext) -> Result<u8, &'static str> {
    read8(ctx, REG_INIDATA_RATE_SEL)
}

/// The false-start counters (rtlwifi's `ROFDM_PHYCOUNTER1` to `3`, `RCCK0_FACOUNTERLOWER` and the top byte of
/// `RCCK0_FACOUNTERUPPER`), and the CCK report register that holds and restarts them.
const REG_OFDM_FALSE_STARTS: u16 = 0x0DA0;
const REG_CCK_FALSE_STARTS_LOW: u16 = 0x0A5C;
const REG_CCK_FALSE_STARTS_HIGH: u16 = 0x0A5B;
const REG_CCK_FALSE_START_REPORT: u16 = 0x0A2C;

/// How many times the receiver started on something that was not a frame since this was last called, and the count
/// started again: `rtl92c_dm_false_alarm_counter_statistics`, in its order.
pub fn false_starts(ctx: &ServiceContext) -> Result<u32, &'static str> {
    let halves = |v: u32| (v >> 16, v & 0xFFFF);
    let (parity, _) = halves(read32(ctx, REG_OFDM_FALSE_STARTS)?);
    let (crc, rate) = halves(read32(ctx, REG_OFDM_FALSE_STARTS + 4)?);
    let (_, mcs) = halves(read32(ctx, REG_OFDM_FALSE_STARTS + 8)?);
    set32(ctx, REG_CCK_FALSE_START_REPORT, 1 << 14, 0)?;
    let cck = read8(ctx, REG_CCK_FALSE_STARTS_LOW)? as u32 | (read8(ctx, REG_CCK_FALSE_STARTS_HIGH)? as u32) << 8;
    set32(ctx, REG_OFDM1_LSTF, 1 << 27, 0)?;
    set32(ctx, REG_OFDM1_LSTF, 0, 1 << 27)?;
    set32(ctx, REG_CCK_FALSE_START_REPORT, 0, 0xC000)?;
    set32(ctx, REG_CCK_FALSE_START_REPORT, 0x8000, 0x4000)?;
    Ok(parity + crc + rate + mcs + cck)
}

/// The receiver's gain (`rtl_gain`), in the low seven bits of path A's register.
pub fn set_gain(ctx: &ServiceContext, gain: u8) -> Result<(), &'static str> {
    set32(ctx, REG_OFDM0_XA_AGC_CORE1, gain as u32 & 0x7F, 0x7F)
}

/// The connect report's other half, on leaving (`report_connect(..., false)`).
pub fn left(ctx: &ServiceContext, mbox: &mut u8) -> Result<(), &'static str> {
    h2c(ctx, mbox, &[H2C_JOIN_BSS_REPORT, 0, 0, 0, 0, 0], 2)
}

/// `REG_BSSID`: the network the station is joining, six bytes.
const REG_BSSID: u16 = 0x0618;

/// Hear only the joined network (`on`), or every network for a scan (`RCR_CHECK_BSSID`).
///
/// **Why it matters to speed.** Each frame the chip passes is one bulk IN through the USB host and one
/// exchange with this service, and with the scan-time filter kept after the join, a download over the Pi 2
/// spent 1662 of 2560 transfers in 14 s on beacons, eight networks' worth (2026-10-22).
pub fn bssid_filter(ctx: &ServiceContext, on: bool) -> Result<(), &'static str> {
    if on { set32(ctx, REG_RCR, RCR_CHECK_BSSID, 0) } else { set32(ctx, REG_RCR, 0, RCR_CHECK_BSSID) }
}

/// R5b: the network being joined - `rtl8xxxu_set_bssid` for port 0, a byte at a time, which mac80211 has
/// the driver do before the authentication (`BSS_CHANGED_BSSID`).
pub fn set_bssid(ctx: &ServiceContext, bssid: &[u8; 6]) -> Result<(), &'static str> {
    for (i, &b) in bssid.iter().enumerate() {
        write8(ctx, REG_BSSID + i as u16, b)?;
    }
    Ok(())
}

/// `REG_HPON_FSM`: an 8192C's bonding (`HPON_FSM_BONDING_MASK`), which says whether it transmits on one
/// path or two (`rtl8192cu_identify_chip`).
pub(crate) const REG_HPON_FSM: u16 = 0x00EC;
pub(crate) const HPON_FSM_BONDING_MASK: u32 = (1 << 22) | (1 << 23);
pub(crate) const HPON_FSM_BONDING_1T2R: u32 = 1 << 22;

/// R11: `rtl8xxxu_gen1_set_tx_power` for `channel` - the efuse's calibration into the transmit gain
/// registers (`rtl_power::words`). The CCK indexes go in by read-modify-write, as their registers hold
/// other fields; the rest are whole words. Nothing is written for an efuse that was never programmed,
/// which keeps the gain the baseband table set - what every channel had before R11.
pub fn set_tx_power(ctx: &ServiceContext, power: &TxPower, channel: u8) -> Result<(), &'static str> {
    if !power.cal.programmed() {
        return Ok(());
    }
    let w = rtl_power::words(power, channel);
    let [a, b] = w.cck.map(|c| c as u32);
    set32(ctx, rtl_power::REG_TX_AGC_A_CCK1_MCS32, a << 8, 0x0000_FF00)?;
    set32(ctx, rtl_power::REG_TX_AGC_B_CCK11_A_CCK2_11, a << 8 | a << 16 | a << 24, 0xFFFF_FF00)?;
    set32(ctx, rtl_power::REG_TX_AGC_B_CCK11_A_CCK2_11, b, 0x0000_00FF)?;
    set32(ctx, rtl_power::REG_TX_AGC_B_CCK1_55_MCS32, b << 8 | b << 16 | b << 24, 0xFFFF_FF00)?;
    // Linux's order: path A's last word, its IQ bytes, then path B's last word and its IQ bytes.
    for &(reg, val) in &w.gains[..11] {
        write32(ctx, reg, val)?;
    }
    for (i, &v) in w.iq_c.iter().enumerate() {
        write8(ctx, rtl_power::REG_OFDM0_XC_TX_IQ_IMBALANCE + i as u16, v)?;
    }
    write32(ctx, w.gains[11].0, w.gains[11].1)?;
    for (i, &v) in w.iq_d.iter().enumerate() {
        write8(ctx, rtl_power::REG_OFDM0_XD_TX_IQ_IMBALANCE + i as u16, v)?;
    }
    Ok(())
}

/// `rtl8xxxu_gen1_config_channel` for a 20 MHz HT channel: the band width registers, the channel into
/// `RF_MODE_AG`, the SIFS timings, the 20 MHz bit. `channel` is 1 to 14.
pub fn set_channel(ctx: &ServiceContext, channel: u8, power: &TxPower) -> Result<(), &'static str> {
    let o = read8(ctx, REG_BW_OPMODE)?;
    write8(ctx, REG_BW_OPMODE, o | (1 << 2))?;
    set32(ctx, REG_FPGA0_RF_MODE, 0, 1 << 0)?;
    set32(ctx, REG_FPGA1_RF_MODE, 0, 1 << 0)?;
    set32(ctx, REG_FPGA0_ANALOG2, 1 << 10, 0)?;
    let m = read_rf(ctx, RF_MODE_AG)?;
    write_rf(ctx, RF_MODE_AG, (m & !RF_CHANNEL_MASK) | channel as u32)?;
    write8(ctx, REG_SIFS_CCK + 1, 0x0E)?;
    write8(ctx, REG_SIFS_OFDM + 1, 0x0E)?;
    write16(ctx, REG_R2T_SIFS, 0x0808)?;
    write16(ctx, REG_T2T_SIFS, 0x0A0A)?;
    let m = read_rf(ctx, RF_MODE_AG)?;
    write_rf(ctx, RF_MODE_AG, (m & !RF_BW_MASK) | RF_BW_20MHZ)?;
    // R11: the channel's own transmit power, as `rtl8xxxu_config` sets it after every tune.
    set_tx_power(ctx, power, channel)
}

/// THE TRANSMIT SIDE of `rtl8xxxu_init_device`, "Init adaptive controls" to "Set ACK timeout", with its
/// values: the response rate set (CCK at 1 Mb/s, every OFDM and HT rate), the SIFS the chip waits before it
/// answers, the retry limits, the EDCA parameters, the rate-fallback tables, A-MPDU retry and the ACK timeout.
///
/// **Left out at R3a, as not deciding whether a beacon is heard - true, and it decides how the chip
/// ANSWERS what it hears.** Its acknowledgements are sent by the chip itself, with these timings. On the Pi 2
/// an access point ended an association with reason 34 (frames left unacknowledged) before the handshake, a
/// download brought 41 frames a second over a 25 ms path, and earlier runs saw the access point resend frames
/// already received (wifi-usb's "replayed" lines) - all what an access point does when it misses our
/// acknowledgements (2026-10-22). The channel's own SIFS byte follows in `set_channel`, as `rtl8xxxu_gen1_config_channel`
/// follows this in Linux.
fn transmit_side(ctx: &ServiceContext) -> Result<(), &'static str> {
    let rrsr = read32(ctx, REG_RESPONSE_RATE_SET)?;
    write32(ctx, REG_RESPONSE_RATE_SET, (rrsr & !RESPONSE_RATE_BITMAP_ALL) | RESPONSE_RATE_RRSR_CCK_ONLY_1M)?;
    // `rtl8xxxu_set_spec_sifs(0x10, 0x10)`, the retry limits 0x30 and 0x30, then `set_spec_sifs(0x0a, 0x10)`:
    // CCK in the low byte, OFDM in the high; the short limit in bits 13:8, the long in 5:0.
    write16(ctx, REG_SPEC_SIFS, 0x1010)?;
    write16(ctx, REG_RETRY_LIMIT, (0x30 << 8) | 0x30)?;
    write16(ctx, REG_SPEC_SIFS, 0x100A)?;
    write16(ctx, REG_MAC_SPEC_SIFS, 0x100A)?;
    write16(ctx, REG_SIFS_CCK, 0x100A)?;
    write16(ctx, REG_SIFS_OFDM, 0x100A)?;
    write32(ctx, REG_EDCA_BE_PARAM, 0x005E_A42B)?;
    write32(ctx, REG_EDCA_BK_PARAM, 0x0000_A44F)?;
    write32(ctx, REG_EDCA_VI_PARAM, 0x005E_A324)?;
    write32(ctx, REG_EDCA_VO_PARAM, 0x002F_A226)?;
    write32(ctx, REG_DARFRC, 0x0000_0000)?;
    write32(ctx, REG_DARFRC + 4, 0x1008_0404)?;
    write32(ctx, REG_RARFRC, 0x0403_0201)?;
    write32(ctx, REG_RARFRC + 4, 0x0807_0605)?;
    let q = read8(ctx, REG_FWHW_TXQ_CTRL)?;
    write8(ctx, REG_FWHW_TXQ_CTRL, q | FWHW_TXQ_CTRL_AMPDU_RETRY)?;
    write8(ctx, REG_ACKTO, 0x40)
}

/// R3a: everything `rtl8xxxu_init_device` does after the firmware that bears on RECEIVING, its transmit side
/// (`transmit_side`, since 2026-10-22), then `rtl8xxxu_start`'s RF enable, filters and gain, then `channel`.
/// Still left out, and recorded in `docs/wifi-usb.md`: the beacon timings, the thermal meter, and the IQ
/// calibration of a two-path chip.
/// `RF_MODE_AG` read back after the channel is set, for the caller to check.
pub fn init_radio(ctx: &ServiceContext, cold: bool, channel: u8, power: &TxPower) -> Result<(usize, u32), &'static str> {
    for (reg, val) in rtl_tables::MAC_INIT.iter() {
        write8(ctx, *reg, *val)?;
    }
    write8(ctx, REG_MAX_AGGR_NUM, 0x0A)?;
    init_phy_bb(ctx)?;
    let rf = init_phy_rf(ctx)?;
    write32(ctx, REG_FPGA0_TX_INFO, 0x0000_0003)?;
    // The T/R and antenna switches, and the PA enable (`no_pape` is 0 for this part): 0x07000760.
    write32(ctx, REG_FPGA0_XA_RF_SW_CTRL, 0x0700_0760)?;
    write32(ctx, REG_FPGA0_XA_RF_INT_OE, 0x66F6_0210)?;
    if cold {
        for reg in [REG_TXPKTBUF_BCNQ_BDNY, REG_TXPKTBUF_MGQ_BDNY, REG_TXPKTBUF_WMAC_LBK_BF_HD, REG_TRXFF_BNDY, REG_TDECTRL + 1] {
            write8(ctx, reg, 0xF9)?;
        }
    }
    write8(ctx, REG_PBP, 0x11)?;
    if cold {
        init_llt(ctx)?;
        usb_quirks(ctx)?;
    }
    write8(ctx, REG_RX_DRVINFO_SZ, 4)?;
    write32(ctx, REG_HISR, 0xFFFF_FFFF)?;
    write32(ctx, REG_HIMR, 0xFFFF_FFFF)?;
    write32(ctx, REG_RCR, RCR_SCAN)?;
    write32(ctx, REG_MAR, 0xFFFF_FFFF)?;
    write32(ctx, REG_MAR + 4, 0xFFFF_FFFF)?;
    transmit_side(ctx)?;
    // Receive aggregation OFF (`rtl8xxxu_gen1_init_aggregation`, its default): one frame per bulk transfer.
    let u = read8(ctx, REG_USB_SPECIAL_OPTION)?;
    write8(ctx, REG_USB_SPECIAL_OPTION, u & !(1 << 3))?;
    let t = read8(ctx, REG_TRXDMA_CTRL)?;
    write8(ctx, REG_TRXDMA_CTRL, t & !(1 << 2))?;
    set32(ctx, REG_FPGA0_RF_MODE, (1 << 24) | (1 << 25), 0)?;
    write32(ctx, REG_CAM_CMD, (1 << 31) | (1 << 30))?;
    let l = read8(ctx, REG_LEDCFG2)?;
    write8(ctx, REG_LEDCFG2, l | (1 << 7))?;
    write8(ctx, REG_HWSEQ_CTRL, 0xFF)?;
    write32(ctx, REG_BAR_MODE_CTRL, 0x0201_FFFF)?;
    write16(ctx, REG_FAST_EDCA_CTRL, 0)?;
    lc_calibrate(ctx)?;
    if power.tx_paths == 1 {
        match iq_calibrate(ctx)? {
            Some([tx_x, tx_y, rx_x, rx_y]) => ctx.log_fmt(format_args!(
                "wifi-usb: the radio measured its own error and corrects it - transmit {:#05x} {:#05x}, receive {:#05x} {:#05x}{}",
                tx_x, tx_y, rx_x, rx_y, if rx_x == 0 { " (its receive half failed, so receive is not corrected)" } else { "" })),
            None => ctx.log("wifi-usb: the radio's own measurements did not agree - it runs uncorrected, and the higher rates suffer first"),
        }
    }
    enable_rf(ctx)?;
    write16(ctx, REG_RXFLTMAP2, 0xFFFF)?;
    write16(ctx, REG_RXFLTMAP0, 0xFFFF)?;
    set_gain(ctx, crate::rtl_gain::MIN)?;
    set_channel(ctx, channel, power)?;
    Ok((rf, read_rf(ctx, RF_MODE_AG)?))
}

/// `rtl8xxxu_reset_8051`: the 8051 held and released - `RSV_CTRL + 1` bit 0 and the CPU enable, off then on.
fn reset_8051(ctx: &ServiceContext) -> Result<(), &'static str> {
    let r = read8(ctx, REG_RSV_CTRL + 1)?;
    write8(ctx, REG_RSV_CTRL + 1, r & !0x01)?;
    let f = read16(ctx, REG_SYS_FUNC)? & !SYS_FUNC_CPU_ENABLE;
    write16(ctx, REG_SYS_FUNC, f)?;
    let r = read8(ctx, REG_RSV_CTRL + 1)?;
    write8(ctx, REG_RSV_CTRL + 1, r | 0x01)?;
    write16(ctx, REG_SYS_FUNC, f | SYS_FUNC_CPU_ENABLE)
}

/// `rtl8xxxu_download_firmware`: the 8051 enabled, a running firmware reset, the download enabled and the
/// checksum report reset, then every block of `code` (the file after its header) into its page, and the
/// download DISABLED whatever happened - as Linux does on its abort path. The number of blocks written.
pub fn download_firmware(ctx: &ServiceContext, code: &[u8]) -> Result<usize, &'static str> {
    let f = read8(ctx, REG_SYS_FUNC + 1)?;
    write8(ctx, REG_SYS_FUNC + 1, f | 0x04)?;
    let f = read16(ctx, REG_SYS_FUNC)?;
    write16(ctx, REG_SYS_FUNC, f | SYS_FUNC_CPU_ENABLE)?;
    if read8(ctx, REG_MCU_FW_DL)? as u32 & MCU_FW_RAM_SEL != 0 {
        ctx.log("wifi-usb: a firmware is already running from RAM - resetting the 8051 first, as Linux does");
        write8(ctx, REG_MCU_FW_DL, 0x00)?;
        reset_8051(ctx)?;
    }
    let d = read8(ctx, REG_MCU_FW_DL)?;
    write8(ctx, REG_MCU_FW_DL, d | MCU_FW_DL_ENABLE as u8)?;
    let d = read32(ctx, REG_MCU_FW_DL)?;
    write32(ctx, REG_MCU_FW_DL, d & !(1 << 19))?;
    let d = read8(ctx, REG_MCU_FW_DL)?;
    write8(ctx, REG_MCU_FW_DL, d | MCU_FW_DL_CSUM_REPORT as u8)?;
    let written = (|| -> Result<usize, &'static str> {
        let mut n = 0usize;
        let mut page = u8::MAX;
        for b in crate::rtl_fw::blocks(code) {
            if b.page != page {
                let p = read8(ctx, REG_MCU_FW_DL + 2)?;
                write8(ctx, REG_MCU_FW_DL + 2, (p & 0xF8) | b.page)?;
                page = b.page;
            }
            write_block(ctx, b.addr, b.bytes)?;
            n += 1;
        }
        Ok(n)
    })();
    let d = read16(ctx, REG_MCU_FW_DL)?;
    write16(ctx, REG_MCU_FW_DL, d & !(MCU_FW_DL_ENABLE as u16))?;
    written
}

/// `rtl8xxxu_start_firmware`: the checksum the chip computed must be reported, then READY set and
/// `WINT_INIT_READY` cleared, the 8051 reset so it starts from RAM, and `WINT_INIT_READY` waited for - the
/// firmware's own word that it is running. `MCU_FW_DL` as it read then.
pub fn start_firmware(ctx: &ServiceContext) -> Result<u32, &'static str> {
    if poll(ctx, REG_MCU_FW_DL, 4, 200, |v| v & MCU_FW_DL_CSUM_REPORT != 0)?.is_none() {
        return Err("the chip never reported the download's checksum (MCU_FW_DL bit 2)");
    }
    let d = read32(ctx, REG_MCU_FW_DL)?;
    write32(ctx, REG_MCU_FW_DL, (d | MCU_FW_DL_READY) & !MCU_WINT_INIT_READY)?;
    reset_8051(ctx)?;
    match poll(ctx, REG_MCU_FW_DL, 4, 500, |v| v & MCU_WINT_INIT_READY != 0)? {
        Some(v) => Ok(v),
        None => Err("the firmware never reported it was running (MCU_FW_DL bit 6, WINT_INIT_READY)"),
    }
}

/// `rtl8192cu_power_on`, step by step; `Err` names the step that did not complete.
pub fn power_on(ctx: &ServiceContext) -> Result<u16, &'static str> {
    // 1. The autoload must be done (`PFM_ALDN`, bit 1 of APS_FSMCO).
    if poll(ctx, REG_APS_FSMCO, 1, 200, |v| v & 0x02 != 0)?.is_none() {
        return Err("step 1: the efuse autoload never reported done (APS_FSMCO bit 1)");
    }
    // 2. Unlock the ISO, clock and power registers.
    write8(ctx, REG_RSV_CTRL, 0x00)?;
    // 3. The switching regulator into PWM mode, then 100 us.
    write8(ctx, REG_SPS0_CTRL, 0x2B)?;
    delay::hold(ctx, Budget::us(100));
    // 4. The LDO, if it is off; then the MD2PP isolation off.
    let ldo = read8(ctx, REG_LDOA15_CTRL_HI)?;
    if ldo & 0x01 == 0 {
        write8(ctx, REG_LDOA15_CTRL_HI, ldo | 0x01)?;
        delay::hold(ctx, Budget::us(100));
        let iso = read8(ctx, REG_SYS_ISO_CTRL)?;
        write8(ctx, REG_SYS_ISO_CTRL, iso & !0x01)?;
    }
    // 5. MAC_ENABLE (bit 8 of APS_FSMCO), which the chip clears when the power-up is done.
    let f = read16(ctx, REG_APS_FSMCO)?;
    write16(ctx, REG_APS_FSMCO, f | 0x0100)?;
    if poll(ctx, REG_APS_FSMCO, 2, 200, |v| v & 0x0100 == 0)?.is_none() {
        return Err("step 5: MAC_ENABLE never cleared - the MAC did not power up");
    }
    // 6. HW_SUSPEND, ENABLE_POWERDOWN and PFM_ALDN, as a plain write (both drivers write this literal).
    write16(ctx, REG_APS_FSMCO, 0x0812)?;
    // 7. The RF isolation off (DIOR, bit 9 of SYS_ISO_CTRL).
    let iso = read16(ctx, REG_SYS_ISO_CTRL)?;
    write16(ctx, REG_SYS_ISO_CTRL, iso & !(1 << 9))?;
    // 8. APSD off, and wait for its state bit to clear. rtlwifi carries on if it does not; this says so.
    let apsd = read8(ctx, REG_APSD_CTRL)?;
    write8(ctx, REG_APSD_CTRL, apsd & !0x40)?;
    if poll(ctx, REG_APSD_CTRL, 1, 200, |v| v & 0x80 == 0)?.is_none() {
        ctx.log("wifi-usb: step 8: APSD_CTRL bit 7 did not clear - carrying on, as rtlwifi does");
    }
    // 9. The DMA, protocol, schedule and MAC TX/RX blocks (rtl8xxxu's `| 0x00FF`; rtlwifi also sets ENSEC).
    let cr = read16(ctx, REG_CR)?;
    write16(ctx, REG_CR, cr | 0x00FF)?;
    // 10. rtl8xxxu writes 0x19 here and does not say why; rtlwifi does not. Done as rtl8xxxu does, since
    // the firmware path R2 follows is rtl8xxxu's.
    write8(ctx, REG_USB_UNDOCUMENTED, 0x19)?;
    read16(ctx, REG_CR)
}
