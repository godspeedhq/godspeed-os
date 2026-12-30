// SPDX-License-Identifier: GPL-2.0-only
//! Frames from the air, and the USB host's other notices. The host keeps one bulk IN armed and says
//! `NOTE_BULK_IN` when a transfer is held (`usbfn::OP_BULK_IN`); this collects it, reads its packets
//! (`rtl_rx`) and each frame (`godspeed_wifi::mgmt`), and says what was heard (R3b). While a sweep runs,
//! each beacon also goes into it, which is all a passive scan is (R4, `station.rs`).
//!
//! These arrive with no reply cap, so they reach this service through the serve loop's [`Host`]: the
//! loop answers the shell, and hands the host's notices here. `NOTE_RADIO` - the dongle bound or
//! removed - ends the loop, so `main.rs` can bring up whatever is there now.
//!
//! **Data frames (R6).** Once the station is joined, a data frame from its access point to it (or to a
//! group address) that the chip decrypted becomes the ethernet frame inside it and waits in the [`Link`]'s
//! queue, which the station's `pull` hands `nic-driver`. The queue is shared with the station through a
//! `RefCell` `main.rs` owns, because the serve loop holds the station and this host apart.

use core::cell::RefCell;

use godspeed as gs;
use godspeed::ServiceContext;
use godspeed_wifi::bss::{self, Network, Scan};
use godspeed_wifi::data::{self, DataIn};
use godspeed_wifi::rxq::RxQueue;

use godspeed_wifi::serve::{Host, Notice};
use godspeed::driver::bus::UsbError;
use godspeed_wifi::{eapol, mgmt, usbfn, wire};

use crate::{rtl8188, Usb};
use crate::rtl_rx;
use gs::driver::delay;
use gs::driver::wait::Budget;

/// Networks remembered, so each is said once. Bounded: past it, beacons are still counted, not named.
const NETWORKS: usize = 8;
/// Transfers collected per notice, at most. The host holds one transfer at a time and arms again on each
/// collection, so a busy channel can keep this loop fed; the bound gives the loop back between notices.
const PER_NOTICE: u32 = 8;
/// A summary every this many transfers - a count, not a timer (the service blocks between notices).
const SUMMARY_FROM: u32 = 256;

/// `RX_DESC_ENC_AES`: the receive descriptor's `security` for a frame protected with CCMP.
const RX_ENC_AES: u8 = 4;
/// The CCMP MIC at the end of a frame the chip decrypted: `RCR` appends it (`RCR_APPEND_MIC`), and the
/// 802.11 layer above a radio strips it, as mac80211 does for a frame marked decrypted and not
/// `RX_FLAG_MIC_STRIPPED` - which `rtl8xxxu` never sets.
const CCMP_MIC: usize = 8;

/// The longest EAPOL frame taken or sent, as ethernet: the supplicant's own message buffer (its header,
/// the 99-byte key descriptor, a nonce's worth, and 512 bytes of key data).
pub const EAPOL_MAX: usize = 14 + 99 + 64 + 512;

/// The link as the station and this host share it: the network joined, and the frames received through
/// it waiting for the station's `pull`. Owned by `main.rs` for the life of the service.
pub struct Link {
    /// The joined network's BSSID, set by the station when it joins and cleared when it leaves; `None`
    /// means no data frame is taken.
    pub bssid: Option<[u8; 6]>,
    /// Frames decrypted and not yet handed to the serve loop's queue: as large as that one, in a region of its own
    /// (`RxQueue::alloc`). It was 8 slots inside this structure, and a download over the VisionFive's dongle lost
    /// 450 to 750 frames in 21,000 here, after the chip had acknowledged them, so TCP waited behind each gap
    /// (2026-12-27).
    pub frames: RxQueue,
    /// Frames taken, frames the queue had no room for, protected frames the chip did not decrypt, and
    /// rekey frames not answered (R7).
    pub data_in: u32,
    pub dropped: u32,
    pub undecrypted: u32,
    /// Of `undecrypted`, the frames to a group (broadcast or multicast) - so a refusal of the group key
    /// and a refusal of the pairwise key are told apart (`docs/wifi-usb.md` 43).
    pub undecrypted_group: u32,
    pub rekeys: u32,
    /// REPLAY PROTECTION: the highest CCMP packet number accepted under the pairwise key, and under each
    /// group key id. The chip decrypts and does not check them; a frame whose number is not above the last
    /// one accepted for its key is a replay - an old frame sent again - and is dropped. One per TID and one
    /// for non-QoS frames (`data::replay_slot`), as mac80211 keeps them: on a WMM association (R12a) the
    /// access point numbers each TID's frames apart, and one counter would drop a second TID as replays.
    pub pairwise_pn: [u64; data::REPLAY_SLOTS],
    pub group_pn: [[u64; data::REPLAY_SLOTS]; 4],
    pub replays: u32,
    /// A key frame from the access point on the joined link (a group rekey, R7), as ethernet, waiting for
    /// the station's `pull` to answer it. One slot: the access point sends the next only after this one is
    /// answered or timed out, and a second arriving meanwhile is counted in `rekeys_dropped`.
    pub rekey: [u8; EAPOL_MAX],
    pub rekey_len: usize,
    pub rekeys_dropped: u32,
    /// An ADDBA request from the access point (R12b): its dialog token and Block Ack parameters, for the
    /// station's `pull` to decline. One slot: a request repeated before it is answered replaces it.
    pub addba: Option<(u8, u16)>,
    pub addbas: u32,
    /// The access point ended the association (`mgmt::ended_by`), for the station's `pull` to report: the serve loop
    /// then says so and joins again. Nothing looked for it until 2026-12-27, and a dongle the access point had dropped
    /// went on saying it was joined, with nothing getting through.
    pub ended: Option<(u8, u16)>,
    /// Frames heard from the joined access point since `take_heard`, and its strength in sixteenths of a dBm,
    /// smoothed; 0 before the first.
    pub heard: u32,
    pub signal_16: i32,
    /// Data frames to us from the access point, by the rate they came at (`rtl_rx::RATES`), and how many it marked as
    /// sent again: what it does when our acknowledgement did not reach it.
    pub rates: [u32; rtl_rx::RATES.len()],
    pub resent: u32,
}

impl Link {
    /// `frames` is asked for once, by `main.rs`: a region is returned only when the program ends.
    pub fn new(frames: RxQueue) -> Self {
        Link {
            bssid: None, frames, data_in: 0, dropped: 0, undecrypted: 0, undecrypted_group: 0, rekeys: 0,
            pairwise_pn: [0; data::REPLAY_SLOTS], group_pn: [[0; data::REPLAY_SLOTS]; 4], replays: 0,
            rekey: [0; EAPOL_MAX], rekey_len: 0, rekeys_dropped: 0, addba: None, addbas: 0, ended: None, heard: 0, signal_16: 0,
            rates: [0; rtl_rx::RATES.len()], resent: 0,
        }
    }

    /// Another dongle, or the same one bound again: everything as [`Link::new`] leaves it, the queue's region kept.
    pub fn renew(&mut self) {
        let Link {
            bssid, frames, data_in, dropped, undecrypted, undecrypted_group, rekeys, pairwise_pn, group_pn, replays,
            rekey, rekey_len, rekeys_dropped, addba, addbas, ended, heard, signal_16, rates, resent,
        } = self;
        *signal_16 = 0;
        frames.clear();
        *bssid = None;
        *addba = None;
        *ended = None;
        *rekey = [0; EAPOL_MAX];
        *rekey_len = 0;
        *pairwise_pn = [0; data::REPLAY_SLOTS];
        *group_pn = [[0; data::REPLAY_SLOTS]; 4];
        *rates = [0; rtl_rx::RATES.len()];
        for n in [data_in, dropped, undecrypted, undecrypted_group, rekeys, replays, rekeys_dropped, addbas, heard, resent] {
            *n = 0;
        }
    }

    /// A join is starting: every replay counter back to zero, for the keys it is about to install - a new
    /// pairwise key starts its packet numbers at 1. The group key's counter is then set from its Key RSC
    /// when it is installed (`group_rsc`), which is why this runs at the START of a join and not its end.
    pub fn new_keys(&mut self) {
        self.pairwise_pn = [0; data::REPLAY_SLOTS];
        self.group_pn = [[0; data::REPLAY_SLOTS]; 4];
    }

    /// The group key at `key_id` starts above `rsc` (its Key RSC): a broadcast frame the access point sent
    /// under it before this station joined cannot be replayed to it.
    /// Every slot of it, as mac80211 seeds a group key's every TID from the one RSC.
    pub fn group_rsc(&mut self, key_id: u32, rsc: u64) {
        self.group_pn[key_id as usize & 3] = [rsc; data::REPLAY_SLOTS];
    }

    /// The same, for a key already held: the counter only ever rises (no KRACK-style reset).
    pub fn group_rsc_at_least(&mut self, key_id: u32, rsc: u64) {
        for p in self.group_pn[key_id as usize & 3].iter_mut() {
            *p = (*p).max(rsc);
        }
    }

    /// A join completed: take its network's frames from now, with nothing left queued from before. The
    /// replay counters stand as the join set them.
    pub fn joined(&mut self, bssid: [u8; 6]) {
        self.bssid = Some(bssid);
        self.frames.clear();
        self.rekey_len = 0;
        self.ended = None;
        self.heard = 0;
        self.signal_16 = 0;
    }

    /// A frame of the joined access point's came in, at `rssi` where the chip said.
    fn hear(&mut self, rssi: Option<i16>) {
        self.heard = self.heard.wrapping_add(1);
        if let Some(r) = rssi {
            self.signal_16 = if self.signal_16 == 0 { r as i32 * 16 } else { self.signal_16 + r as i32 - self.signal_16 / 16 };
        }
    }

    /// Frames heard from the access point since this was last asked, and its strength in dBm.
    pub fn take_heard(&mut self) -> (u32, i16) {
        (core::mem::take(&mut self.heard), (self.signal_16 / 16) as i16)
    }
}

/// What has been heard since the radio came up - and the dongle's [`Host`]: its notices are the USB host's.
pub struct Heard<'l> {
    usb: &'l Usb<'l>,
    link: &'l RefCell<Link>,
    transfers: u32,
    frames: u32,
    beacons: u32,
    crc: u32,
    cut: u32,
    seen: [[u8; 6]; NETWORKS],
    n_seen: usize,
    no_bulk_said: bool,
    /// What the host said was bound when the serve loop was entered (`main.rs`). A `NOTE_RADIO` ends the
    /// loop only when the host now says something else.
    pub serving: Result<Option<(u16, u16, u32)>, &'static str>,
    /// The dongle's own address, once it is a station (R5a): a probe response addressed to it answers OUR
    /// probe request, which is the proof a frame we sent reached the air.
    pub us: [u8; 6],
    /// Probe responses addressed to `us`.
    answers: u32,
    /// The chip, once a bring-up has made a station of it: what its power-off needs (R9). `None` while
    /// there is no dongle up, and then there is nothing to power off.
    pub chip: Option<rtl8188::Chip>,
    /// The bus the dongle is reached over, for `wifi hardware`: `USB` and the host serving it.
    bus: &'static str,
    /// The host serving it, by name, for `wifi hardware usb`.
    host: &'static str,
    /// For `wifi hardware usb` (`Host::details`): the IDs the host bound, the chip's `SYS_CFG` once read,
    /// and where the host says the dongle is, when it says.
    pub ids: Option<(u16, u16)>,
    pub sys_cfg: Option<u32>,
    pub place: Option<Where>,
}

/// Where a host says the dongle is (`usbfn::OP_INFO`'s optional part).
pub type Where = godspeed::driver::bus::Place;

/// One bulk IN transfer the host handed up: the bytes, and how many of them are the transfer.
pub struct Transfer {
    buf: [u8; usbfn::BULK_IN_MAX],
    n: usize,
}

impl Transfer {
    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.n]
    }
}

impl<'l> Heard<'l> {
    pub fn new(usb: &'l Usb<'l>, link: &'l RefCell<Link>, host: &str) -> Self {
        Heard {
            usb, link,
            bus: match host { "xhci" => "USB xhci", "dwc2" => "USB dwc2", "ehci" => "USB ehci", "ehci2" => "USB ehci2", _ => "USB" },
            host: match host { "xhci" => "xhci", "dwc2" => "dwc2", "ehci" => "ehci", "ehci2" => "ehci2", _ => "a USB host" },
            ids: None, sys_cfg: None, place: None,
            transfers: 0, frames: 0, beacons: 0, crc: 0, cut: 0, seen: [[0; 6]; NETWORKS], n_seen: 0,
            no_bulk_said: false, serving: Ok(None), us: [0; 6], answers: 0, chip: None,
        }
    }
}

/// Ask the host for the first time: it holds nothing yet, and the ask is what arms its IN.
pub fn start(ctx: &Usb) -> bool {
    if let Err(e) = crate::dev(ctx).and_then(|d| d.notify_bulk_in().map_err(crate::said)) {
        ctx.log_fmt(format_args!("wifi-usb: receive did not start - the host will not say when a frame came: {}", e));
        return false;
    }
    match ask(ctx) {
        Ok(None) | Ok(Some(_)) => {
            ctx.log("wifi-usb: receive started - the host's bulk IN is armed; frames are taken on its interrupt");
            true
        }
        Err(why) => {
            ctx.log_fmt(format_args!("wifi-usb: receive did not start - {}", why));
            false
        }
    }
}

/// The host's answer to one `OP_BULK_IN`: `Ok(None)` when it held nothing.
fn ask(ctx: &Usb) -> Result<Option<Transfer>, &'static str> {
    let mut t = Transfer { buf: [0u8; usbfn::BULK_IN_MAX], n: 0 };
    match crate::dev(ctx)?.bulk_in(&mut t.buf) {
        Ok(0) => Ok(None),
        Ok(n) => { t.n = n; Ok(Some(t)) }
        Err(UsbError::NoDevice) => Err("the dongle is no longer bound"),
        // Two causes reach this one status: no bulk IN was found, or repairing it failed. The host's
        // log says which; this line used to name only the first (backlog/fixed/80 D11).
        Err(UsbError::Failed) => Err("the host could not give this dongle a bulk IN (none found, or its repair failed - its log says which)"),
        Err(UsbError::Host(e)) => Err(e.as_str()),
        _ => Err("the host refused BULK_IN as malformed"),
    }
}

impl Host for Heard<'_> {
    fn hardware(&self) -> godspeed_wifi::serve::Hardware {
        godspeed_wifi::serve::Hardware { chip: "RTL8188CUS", bus: self.bus }
    }
    fn waiting(&mut self) -> Option<gs::ipc::Request> { self.usb.held() }
    // `wifi hardware usb`: what is true of the dongle while its chip is down - its identity as read, its
    // IDs, and where the host says it is.
    fn details(&self, d: &mut godspeed_wifi::serve::Details) {
        match self.sys_cfg {
            Some(c) => {
                let (kind, paths, cut, maker) = crate::chip_text(c);
                d.add("chip", format_args!("RTL8188CUS - {}, {}, cut {}, {}", kind, paths, cut, maker));
            }
            None => d.add("chip", format_args!("RTL8188CUS - not identified (its registers were not read)")),
        }
        if let Some((v, p)) = self.ids {
            d.add("id", format_args!("{:04x}:{:04x} (vendor:product)", v, p));
        }
        match self.place {
            Some(w) => {
                if w.hub >> 4 != 0 {
                    d.add("bus", format_args!("USB, {}, root port {} > hub port {} > hub port {}, address {}", self.host, w.root, w.hub & 0x0F, w.hub >> 4, w.slot));
                } else if w.hub != 0 {
                    d.add("bus", format_args!("USB, {}, root port {} > hub port {}, slot {}", self.host, w.root, w.hub, w.slot));
                } else {
                    d.add("bus", format_args!("USB, {}, root port {}, slot {}", self.host, w.root, w.slot));
                }
                struct Outs<'o>(&'o [u8]);
                impl core::fmt::Display for Outs<'_> {
                    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
                        for (i, a) in self.0.iter().enumerate() {
                            write!(f, "{}{:#04x}", if i == 0 { "" } else { " " }, a)?;
                        }
                        Ok(())
                    }
                }
                if w.in_addr != 0 {
                    d.add("endpoints", format_args!("bulk IN {:#04x} {} B; bulk OUT {}",
                        w.in_addr, w.in_mps, Outs(&w.outs[..w.n_out as usize])));
                }
            }
            None => d.add("bus", format_args!("USB, {} (this host does not report where the dongle is)", self.host)),
        }
    }
    fn notice(&mut self, msg: &[u8], sweep: Option<&mut Scan>, _: &ServiceContext) -> Notice {
        let ctx = self.usb;
        match msg {
            [usbfn::NOTE_BULK_IN] => {
                collect(ctx, self, sweep);
                Notice::Taken
            }
            // The binding MAY have changed: ask, and end the loop only if it did. A `NOTE_RADIO` can repeat
            // what `OP_INFO` at start already said (an `OP_SYNC` re-send, or a notice that arrived before the
            // start), and the first card of R4 (2026-10-06) showed what ending the loop on
            // each costs: the loop entered three times at boot, `/system/shared/wifi/keys` loaded three times, and the
            // auto-join tried three times - harmless while a join is refused, and three real joins once R5
            // makes one. `main.rs` asked the same question of every notice before the loop was shared.
            //
            // EXCEPT WHILE THE RADIO IS DOWN. Then the same IDs are not a repeat worth ignoring: a host
            // sends `NOTE_RADIO` when it binds the dongle, and the bring-up this loop was entered with has
            // already stopped. Seen on the T630 on 2026-10-08: chaos killed `xhci` in the middle of the
            // efuse read ("the service could not be reached"), the respawned `xhci` bound the same
            // 0bda:8176 and said so, and this answered "the same as before" and stayed down until `wifi
            // radio on` restarted it. The host that the stopped bring-up asked is gone; the one telling us
            // now enumerated the dongle afresh (14.3: what hung off the old instance is not ours to keep).
            // So a down radio takes the notice as a new binding and is brought up again - once per notice,
            // a fact the host asserted, never on a timer. With a station up nothing changes, which is the
            // case the repeated auto-join above was about.
            [usbfn::NOTE_RADIO] => {
                let now = crate::bound(ctx);
                // THE SAME DONGLE, BOUND AGAIN. The IDs match and the gen does not: the host enumerated it
                // afresh - a replug, or a host that restarted, whose enumeration reset the chip - so the
                // firmware, the keys and the association this station holds are the old binding's (14.3).
                // `kill all-services` on the Pi 2 killed `dwc2` and not this, and this answered "still
                // joined" over a cold chip until it was restarted by hand.
                if let (Ok(Some((v, p, g))), Ok(Some((sv, sp, sg)))) = (now, self.serving) {
                    if (v, p) == (sv, sp) && g != sg {
                        ctx.log_fmt(format_args!(
                            "wifi-usb: {} bound the dongle afresh (binding {:#x}, was {:#x}) - the chip was reset, so it is brought up again from cold",
                            self.host, g, sg));
                    }
                }
                if now != self.serving {
                    Notice::Changed
                } else if self.chip.is_none() && matches!(now, Ok(Some(_))) {
                    ctx.log("wifi-usb: the host bound the dongle while its bring-up was stopped - bringing it up again");
                    Notice::Changed
                } else {
                    Notice::Taken
                }
            }
            _ => Notice::Ignored,
        }
    }
    // R9: THE CHIP'S OWN POWER-DOWN, NOT ITS PORT'S. The dongle's 5 V is its USB port's, behind the hub the
    // disk, the keyboard and the ethernet share, and nothing here touches it. What this service can do is
    // what Linux does when the dongle is unplugged: `rtl8188::power_off`, which stops the 8051 - by force
    // when it does not answer - and suspends the chip, through the dongle's own control endpoint. So `off
    // hard` stops the firmware without trusting it, and `powercycle` is that followed by the cold bring-up
    // the shell's restart of this service runs. What it cannot recover is a dongle whose USB block no
    // longer answers; that is said, and only unplugging it helps.
    fn can_cut_power(&self) -> bool {
        self.chip.is_some()
    }

    fn cut_power(&mut self, _: &ServiceContext) -> bool {
        let ctx = self.usb;
        let Some(chip) = self.chip else { return false };
        match rtl8188::power_off(ctx, chip) {
            Ok(stop) => {
                ctx.log_fmt(format_args!("wifi-usb: the chip powered down (Linux's rtl8192cu_power_off) - {}; R9",
                    match stop {
                        rtl8188::FwStop::NotRunning => "no firmware was marked running",
                        rtl8188::FwStop::Itself => "the firmware stopped its CPU when asked",
                        rtl8188::FwStop::Forced => "the firmware did NOT answer the stop request and its CPU was stopped from the host",
                    }));
                true
            }
            Err(why) => {
                ctx.log_fmt(format_args!(
                    "wifi-usb: the power-off stopped - {} - the dongle is not answering on USB; only unplugging it recovers that", why));
                false
            }
        }
    }

    fn verify_off(&mut self, _: &ServiceContext) -> u8 {
        let ctx = self.usb;
        match rtl8188::firmware_ready(ctx) {
            Ok(false) => {
                ctx.log("wifi-usb: checked - no firmware is marked running (MCU_FW_DL); the chip is suspended for the host");
                wire::OFF_VERIFIED
            }
            Ok(true) => {
                ctx.log("wifi-usb: checked - a firmware is STILL marked running after the power-off (MCU_FW_DL)");
                wire::OFF_CONTRADICTED
            }
            Err(why) => {
                ctx.log_fmt(format_args!("wifi-usb: the check after the power-off could not be read - {}", why));
                wire::OFF_UNVERIFIED
            }
        }
    }

    /// Nothing to restore in place: the chip's power-down is undone by the bring-up - the power-on and the
    /// firmware upload - which the restart the shell does next runs from the beginning.
    fn restore_power(&mut self, _: &ServiceContext) -> bool {
        let ctx = self.usb;
        ctx.log("wifi-usb: `on` after the chip's power-down - the restart that follows powers it on and uploads its firmware");
        true
    }

    /// The power-down, held for `units` of 100 ms. The power-on is the restarted service's bring-up.
    fn power_cycle(&mut self, _: &ServiceContext, units: u8) -> bool {
        let ctx = self.usb;
        if !self.cut_power(ctx) {
            return false;
        }
        delay::hold(ctx, Budget::ms(units as u64 * 100));
        ctx.log_fmt(format_args!(
            "wifi-usb: held powered down for {} ms - the restart that follows brings the chip up cold", units as u32 * 100));
        true
    }
}

/// How far apart the join's own asks are (`wait_frames`): often enough that a 200 ms answer window holds
/// dozens of looks, rarely enough that the host is not asked for nothing hundreds of times a second.
const JOIN_PACE_MS: u64 = 2;

/// THE ONE PLACE THIS SERVICE ASKS RATHER THAN IS TOLD. A join (R5b) is a sequence of exchanges with an
/// access point inside ONE `Station::join` call, and while it runs the serve loop is not receiving, so the
/// host's `NOTE_BULK_IN` cannot reach the code waiting for the answer. So the join asks the host for held
/// transfers itself, `JOIN_PACE_MS` apart, for at most `budget_ms`, and hands each good packet to `f` until
/// `f` says it has what it was waiting for. The notices the host sends meanwhile stay queued, and the loop
/// takes them afterwards as it would any notice - a collection that finds nothing held, which is harmless.
/// `true` when `f` said so before the budget ran out.
pub fn wait_frames(ctx: &Usb, budget_ms: u64, f: &mut dyn FnMut(&rtl_rx::Packet) -> bool) -> bool {
    let since = gs::driver::wait::Since::now(ctx);
    let budget = gs::driver::wait::Budget::ms(budget_ms);
    loop {
        match ask(ctx) {
            Ok(Some(m)) => {
                let mut done = false;
                rtl_rx::walk(m.bytes(), &mut |pk| {
                    if !done && pk.desc.rpt_sel == 0 && !pk.desc.crc_err && !pk.desc.icv_err && !pk.truncated {
                        done = f(&pk);
                    }
                });
                if done {
                    return true;
                }
            }
            Ok(None) => gs::task::sleep_ms(ctx, JOIN_PACE_MS),
            Err(_) => return false,
        }
        if since.passed(ctx, budget) {
            return false;
        }
    }
}

/// `NOTE_BULK_IN` arrived: collect what the host holds, up to `PER_NOTICE` transfers, keeping each beacon
/// in `sweep` when one is running.
fn collect(ctx: &Usb, h: &mut Heard, mut sweep: Option<&mut Scan>) {
    for _ in 0..PER_NOTICE {
        let m = match ask(ctx) {
            Ok(Some(m)) => m,
            Ok(None) => return,
            Err(why) => {
                if !h.no_bulk_said {
                    h.no_bulk_said = true;
                    ctx.log_fmt(format_args!("wifi-usb: collecting a transfer - {}", why));
                }
                return;
            }
        };
        let t = m.bytes();
        h.transfers = h.transfers.wrapping_add(1);
        let first = h.frames == 0;
        rtl_rx::walk(t, &mut |pk| heard(ctx, h, sweep.as_deref_mut(), &pk));
        if first && h.frames > 0 {
            ctx.log_fmt(format_args!(
                "wifi-usb: the FIRST frame from the air - a {}-byte transfer; R3b done", t.len()));
        }
        if h.transfers >= SUMMARY_FROM && h.transfers.is_power_of_two() {
            ctx.log_fmt(format_args!(
                "wifi-usb: rx - {} transfers, {} frames ({} beacons, {} failed their CRC, {} cut short), {} networks named, {} answers to our probes",
                h.transfers, h.frames, h.beacons, h.crc, h.cut, h.n_seen, h.answers));
        }
    }
}

/// One packet: counted; a beacon kept in the sweep when one runs; a network not yet named, named.
fn heard(ctx: &Usb, h: &mut Heard, sweep: Option<&mut Scan>, pk: &rtl_rx::Packet) {
    if pk.desc.rpt_sel != 0 {
        return;
    }
    h.frames = h.frames.wrapping_add(1);
    if pk.desc.crc_err || pk.desc.icv_err {
        h.crc = h.crc.wrapping_add(1);
        return;
    }
    if pk.truncated {
        h.cut = h.cut.wrapping_add(1);
        return;
    }
    if pk.frame.len() >= 24 && pk.frame[0] & 0x0c == 0x08 {
        data_frame(ctx, h, pk);
        return;
    }
    // R12b: the joined access point asking to aggregate - kept for the station's `pull` to decline.
    {
        let mut l = h.link.borrow_mut();
        if let Some(bssid) = l.bssid {
            if let Some(end) = mgmt::ended_by(pk.frame, &bssid, &h.us) {
                l.ended = Some(end);
                return;
            }
            if let Some(req) = mgmt::addba_request(pk.frame, &bssid, &h.us) {
                l.addba = Some(req);
                l.addbas = l.addbas.wrapping_add(1);
                return;
            }
        }
    }
    let Some(b) = mgmt::beacon(pk.frame) else { return };
    h.beacons = h.beacons.wrapping_add(1);
    let bssid = b.bssid();
    if b.answers_a_probe() && h.us != [0; 6] && mgmt::addressed_to(pk.frame, &h.us) {
        h.answers = h.answers.wrapping_add(1);
        if h.answers == 1 {
            ctx.log("wifi-usb: the FIRST probe response addressed to us - a probe request we sent reached the air; R5a done");
        }
    }
    let rssi = rtl_rx::rssi(pk.phy, pk.desc.rxmcs);
    {
        let mut l = h.link.borrow_mut();
        if l.bssid == Some(bssid) {
            l.hear(rssi);
        }
    }
    if let Some(scan) = sweep {
        keep(scan, &b, rssi);
    }
    if h.n_seen >= NETWORKS || h.seen[..h.n_seen].contains(&bssid) {
        return;
    }
    h.seen[h.n_seen] = bssid;
    h.n_seen += 1;
    let mut name = [0u8; 32];
    let shown = printable(b.ssid().unwrap_or(&[]), &mut name);
    ctx.log_fmt(format_args!(
        "wifi-usb: {} '{}' {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} on channel {}, {} dBm",
        if b.answers_a_probe() { "probe response" } else { "beacon" },
        shown, bssid[0], bssid[1], bssid[2], bssid[3], bssid[4], bssid[5],
        b.channel().map(|c| c as i16).unwrap_or(-1), rssi.unwrap_or(0)));
}

/// A data frame (R6): taken into the link's queue as ethernet when it is from the joined network's access
/// point, to us or to a group, and the chip decrypted it. Everything else is not this station's.
fn data_frame(ctx: &Usb, h: &mut Heard, pk: &rtl_rx::Packet) {
    let mut l = h.link.borrow_mut();
    let Some(bssid) = l.bssid else { return };
    let f = pk.frame;
    // From DS, transmitted by our access point, and to us or to a group.
    if f[1] & 0x03 != 0x02 || f[10..16] != bssid || (f[4..10] != h.us && f[4] & 1 == 0) {
        return;
    }
    l.hear(rtl_rx::rssi(pk.phy, pk.desc.rxmcs));
    if f[4] & 1 == 0 {
        if let Some(n) = l.rates.get_mut(pk.desc.rxmcs as usize) {
            *n = n.wrapping_add(1);
        }
        if f[1] & 0x08 != 0 {
            l.resent = l.resent.wrapping_add(1);
        }
    }
    if f[1] & 0x40 == 0 || pk.desc.security != RX_ENC_AES || pk.desc.swdec {
        l.undecrypted = l.undecrypted.wrapping_add(1);
        let to_group = f[4] & 1 != 0;
        if to_group {
            l.undecrypted_group = l.undecrypted_group.wrapping_add(1);
        }
        // The first of each kind, and every 64th after, with the running split.
        let n = if to_group { l.undecrypted_group } else { l.undecrypted - l.undecrypted_group };
        if n == 1 || n % 64 == 0 {
            ctx.log_fmt(format_args!(
                "wifi-usb: a data frame {} from the access point the chip did not decrypt (protected {}, security {}, swdec {}) - not taken; {} refused so far, {} of them to a group",
                if to_group { "to a group" } else { "to us" },
                f[1] & 0x40 != 0, pk.desc.security, pk.desc.swdec, l.undecrypted, l.undecrypted_group));
        }
        return;
    }
    // REPLAY: the packet number must climb, per key - the pairwise one for a frame to us, the group key
    // its header names for a frame to a group.
    let Some((pn, key_id)) = data::ccmp_pn(f) else { return };
    let Some(slot) = data::replay_slot(f) else { return };
    let group = f[4] & 1 != 0;
    let k = key_id as usize & 3;
    let last = if group { l.group_pn[k][slot] } else { l.pairwise_pn[slot] };
    if pn <= last {
        l.replays = l.replays.wrapping_add(1);
        if l.replays.is_power_of_two() {
            ctx.log_fmt(format_args!(
                "wifi-usb: a data frame replayed - packet number {} not above the {} already accepted (x{}) - dropped",
                pn, last, l.replays));
        }
        return;
    }
    if group {
        l.group_pn[k][slot] = pn;
    } else {
        l.pairwise_pn[slot] = pn;
    }
    let Some(d) = data::llc_payload(f, true) else { return };
    // The MIC off first, for every frame - a key frame's own MIC is computed over its exact length, so a
    // trailing 8 bytes would fail it.
    let body = &d.body[..d.body.len().saturating_sub(CCMP_MIC)];
    let inner = DataIn { ethertype: d.ethertype, da: d.da, sa: d.sa, body };
    if d.ethertype == eapol::ETHERTYPE_EAPOL {
        // A key frame on the joined link: the access point's group rekey, for the station's `pull` (R7).
        l.rekeys = l.rekeys.wrapping_add(1);
        if l.rekey_len != 0 {
            l.rekeys_dropped = l.rekeys_dropped.wrapping_add(1);
            return;
        }
        let mut eth = [0u8; EAPOL_MAX];
        let n = data::to_ethernet(&inner, &mut eth);
        if n == 0 {
            l.rekeys_dropped = l.rekeys_dropped.wrapping_add(1);
            return;
        }
        l.rekey[..n].copy_from_slice(&eth[..n]);
        l.rekey_len = n;
        return;
    }
    let mut eth = [0u8; godspeed_wifi::rxq::FRAME_MAX];
    let n = data::to_ethernet(&inner, &mut eth);
    if n == 0 || !l.frames.push(&eth[..n]) {
        l.dropped = l.dropped.wrapping_add(1);
        if l.dropped.is_power_of_two() {
            ctx.log_fmt(format_args!(
                "wifi-usb: {} received frame(s) lost here so far - the link's {} slots were full, or the frame did not fit one ({} taken)",
                l.dropped, l.frames.capacity(), l.data_in));
        }
        return;
    }
    l.data_in = l.data_in.wrapping_add(1);
    if l.data_in == 1 {
        ctx.log_fmt(format_args!(
            "wifi-usb: the FIRST data frame through the link - ethertype {:#06x}, {} bytes, decrypted by the chip; R6 receive works",
            d.ethertype, n));
    }
}

/// A beacon heard during a sweep, as the record `wifi list` prints: the network's own channel from its DS
/// Parameter Set (a neighbour's beacon leaks onto the channel tuned, so the tuned one would be wrong), and
/// its security read from its elements by the one classifier every radio uses (`bss::classify`).
///
/// No channel element means a channel of 0 rather than a guess. No signal reading means 0 dBm, which the
/// shell prints as it is; the descriptor carries one on every frame this chip has handed up so far.
fn keep(scan: &mut Scan, b: &mgmt::Beacon, rssi: Option<i16>) {
    let mut n = Network::blank();
    n.bssid = b.bssid();
    if let Some(ssid) = b.ssid() {
        let len = ssid.len().min(wire::SSID_MAX);
        n.ssid[..len].copy_from_slice(&ssid[..len]);
        n.ssid_len = len as u8;
    }
    // 2.4 GHz: band bits 15:14 are 0, so the chanspec is the channel (`wire::RECORD`).
    n.chanspec = b.channel().unwrap_or(0) as u16;
    n.rssi = rssi.unwrap_or(0);
    n.security = bss::classify(b.elements(), b.capability());
    scan.results = scan.results.wrapping_add(1);
    scan.keep(n);
}

/// An SSID as text: printable ASCII kept, anything else a `?`. It is the air's, so nothing about it is trusted.
fn printable<'a>(ssid: &[u8], out: &'a mut [u8; 32]) -> &'a str {
    let n = ssid.len().min(out.len());
    for (o, &c) in out.iter_mut().zip(&ssid[..n]) {
        *o = if (0x20..0x7f).contains(&c) { c } else { b'?' };
    }
    core::str::from_utf8(&out[..n]).unwrap_or("?")
}
