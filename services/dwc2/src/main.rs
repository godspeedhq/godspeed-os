// SPDX-License-Identifier: GPL-2.0-only
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! `dwc2` - the Raspberry Pi 2's USB host controller, as a userspace service.
//!
//! It drives the controller from the DWC2 register window, a DMA arena and the USB interrupt granted at
//! spawn: the root hub and hot-plug (`hub.rs`), a boot keyboard (`hid.rs`), mass storage served to
//! `block-driver` (`msc.rs`), the LAN9514's ethernet served to `nic-driver` (`net.rs`), and a USB WiFi
//! dongle served to `wifi-usb` (`rtl.rs`). The in-kernel `arch/arm/dwc2.rs` it replaced is deleted
//! (CLAUDE.md 6.4, 2026-08-17).
//!
//! It began as a skeleton that drove nothing and asked one question - *does a device interrupt arrive
//! in userspace on arm32?* (`docs/arm32-usb-userspace.md`). The answer was yes; the loop at the end of
//! `service_main`, entered only when no register window, or no arena the layout fits, was granted, is what is left of that
//! skeleton.

#![no_std]
#![no_main]

mod chan;
mod core;
mod enumerate;
mod hid;
mod hub;
mod msc;
mod net;
mod parts;
use parts::Parts;
mod regs;
mod rtl;

use godspeed as gs;
use godspeed::driver::irq::{Irq, Woke};
use godspeed::driver::wait::{self, Budget};
use gs::ServiceContext;

/// How often to report, in ms. Long enough not to be noise, short enough that a boot answers the
/// question without waiting around.
const REPORT_MS: u64 = 5_000;
/// How often the keyboard poll reports it is alive.
const HEARTBEAT_MS: u64 = 15_000;

/// Bound on messages retired per drain. The endpoint queue is 16 deep, so this is a storm detector
/// rather than a throttle - the same bound, for the same reason, as the one the `xhci` service
/// needed after an unbounded drain was found there (userspace audit A8-1). A sender enqueuing as
/// fast as we dequeue would otherwise keep this loop running forever.
const MSG_DRAIN_MAX: u32 = 256;

/// How long one serve pass may hold the thread before the keyboard is polled again.
///
/// This service is single-threaded: it serves block and frame IPC, and it polls the keyboard's
/// interrupt endpoint, on the same pass. Whatever the serving half spends, the keyboard waits.
/// Hardware showed the extreme of that - a storm of slowly-failing transmits held the thread for
/// ninety seconds, the keyboard went dead, `q` never reached the shell, and no heartbeat was printed
/// because a heartbeat only happens on an idle pass, so the busiest service looked like the deadest.
///
/// 20 ms is two keyboard poll intervals: late enough to be worth serving a batch, short enough that
/// a missed report is the worst case rather than a dead input path.
const PASS_BUDGET_MS: u64 = 20;

/// How long to wait before re-arming the USB line after an interrupt - in the skeleton loop only (no
/// register window granted); the driving loop re-arms through `usb_irq`.
///
/// The skeleton cannot clear the device condition, so the line is still asserted when it unmasks and
/// the next interrupt is immediate. One second turns that into a metronome instead of a livelock:
/// enough to watch the count climb over a fifteen-second boot, slow enough that the core is idle
/// between them.
const REARM_MS: u64 = 1_000;
/// Re-unmask delay when an interrupt arrived that this driver did NOT service. Short, but still a
/// BLOCK: the task must not spin, so the core stays free and the rate stays bounded by construction.
const REARM_SERVICED_MS: u64 = 1;
/// How often the hub is asked whether a port changed. A person plugging something in does not notice 100 ms.
const HUB_ASK_MS: u64 = 100;
/// Receive harvests per interrupt. Bounded so a talkative link cannot hold the serve loop.
const IRQ_RX_ROUNDS: u32 = 8;
// The USB controller's interrupt arrives as the kernel's one-byte notice of the vector it routed at spawn
// (`hwclass::DWC2` -> `DWC2_VECTORS`, 0x29 on arm), and `gs::driver::irq` tells it from a request: `Irq::take`
// in the drains, `Irq::wait` at the end of a pass (2026-10-22). It is told apart BEFORE `dispatch`, which
// takes a reply cap a request has and an interrupt does not - and so once dropped an interrupt as a capless
// request, leaving the vector masked for good. This file used to name the vector and test it by hand in
// each of its three receives; `godspeed_wifi::usbfn` still keeps the value free of its ops.

/// THE INTERRUPT, HANDLED WHERE THE HARDWARE IS: harvest the NIC's receive (bounded by `IRQ_RX_ROUNDS`)
/// and retire the radio's IN (`rtl::service`), then unmask. Serviced: the line is deasserted, so at once.
/// Serviced nothing with a channel still asking: block briefly first rather than risk the wedge an immediate
/// unmask on a still-asserted level line caused before (see the fallback arm). One function for the three
/// places an interrupt can be received, so none of them can forget it again.
#[allow(clippy::too_many_arguments)]
fn usb_irq(
    ctx: &ServiceContext, irq: &Irq, m: &godspeed::driver::Registers, d: &Parts,
    nic: Option<&mut (net::Nic, chan::Target)>, radio: Option<&mut rtl::Radio>,
    irq_count: &mut u64, irq_frames: &mut u64, irq_slept: &mut u64,
) {
    *irq_count = irq_count.saturating_add(1);
    let mut got = 0u32;
    if let Some((n, nt)) = nic {
        for _ in 0..IRQ_RX_ROUNDS {
            let f = net::rx(ctx, m, d, nt, n);
            got = got.saturating_add(f);
            if f == 0 { break; }
        }
    }
    *irq_frames = irq_frames.saturating_add(got as u64);
    let radio_halted = radio.map(|r| rtl::service(ctx, m, d, r)).unwrap_or(false);
    // Nothing done, and a channel still asks: the line is up, and only then is the sleep needed. Usually none
    // does - a request had collected the data before this interrupt was read - and this is the thread that
    // answers requests, so sleeping then cost each of them a millisecond (backlog/fixed/137).
    let asking = m.read32(regs::HAINT) & m.read32(regs::HAINTMSK) != 0;
    if got == 0 && !radio_halted && asking {
        *irq_slept = irq_slept.saturating_add(1);
        gs::task::sleep_ms(ctx, REARM_SERVICED_MS);
    }
    irq.rearm(ctx);
}

/// Tell the OPERATOR, not just the log.
///
/// Plugging something in is a physical act with an expectation attached: the person did it, and is
/// looking at the screen. `ctx.log` reaches the kernel log and the serial line - which is where every
/// hot-plug event went on the first attempt, so the driver detected and rebound the device perfectly
/// and the user saw nothing at all.
///
/// This writes OUTPUT to the console, which is not the mechanism that caused trouble before: that was
/// `console_push`, which injects into the INPUT ring and made the shell reprint its prompt on every
/// keyboard re-bind. Writing a line does not disturb the shell's input at all. It then pushes ONE
/// newline (`gs::driver::input::push`) so the shell redraws its prompt - restored, and why it is safe now, in the
/// body.
///
/// Leading newline so the line starts clean rather than merging into a half-typed command, and short
/// enough to stay inside the 256-byte console write limit. Not logged as well (see the body): the
/// console write already reaches serial, and the call sites log the port-level detail.
fn notify(ctx: &ServiceContext, args: ::core::fmt::Arguments) {
    // CONSOLE ONLY. The port-level detail is already logged beside every call site, and
    // logging here as well printed each notice TWICE in the serial capture - once from the
    // events and once from the console, which shares the same line.
    gs::io::print(ctx, "\r\n");
    gs::io::println_fmt(ctx, args);
    // GIVE THE PROMPT BACK, so the cursor is not left below a line the user did not type and the
    // machine does not look like it is waiting for something. A signal the shell redraws `gsh>` on
    // (`NOTICE_SIGNAL`); it was byte 10, Enter, until 2026-10-24, and an Enter answers a `[y/N]`
    // question waiting on the console or runs a half-typed line (`xhci`'s `notify`, the VisionFive card).
    //
    // This exact call was reverted once ("the cure was worse than the complaint"): it fired on
    // every keyboard RE-BIND, and re-binds were happening constantly during the wedge storms,
    // so a boot could collect four prompts and later far more. What changed is not the
    // mechanism but its trigger - this is reachable only from a hot-plug event, which is a
    // person physically plugging something in. That cannot storm, and it is bounded by the
    // one thing no software defect can accelerate.
    gs::driver::input::notice_shown(&ctx);
}

/// Answer a request `dispatch` could not route (an empty payload) with `STATUS_ERR`, instead of consuming
/// the message and going quiet. A BLOCK request with no disk no longer comes here: `dispatch` answers it
/// `STATUS_NO_DISK` (`backlog/fixed/57`). The history below is why this exists at all.
///
/// `recv_timeout` CONSUMES. The two call sites below used to take a message and then drop it whenever
/// `disk` was None, so a client blocked in request/reply waited forever for an answer that was never
/// coming. `block-driver` asks for capacity as the very first thing it does, so with no stick in the
/// machine it hung before printing a single line - and `fs` hung behind it - which reads as a dead
/// service rather than an empty drive bay.
///
/// The net path in `dispatch` already got this right ("a net request with no NIC bound is answered,
/// not ignored"). This is the same rule for storage: a missing dependency must RETURN, loudly, never
/// hang. A short/failed reply is exactly what `sectors_now` treats as "no disk", which is the truth.
fn answer_no_disk(ctx: &ServiceContext, capless: &mut bool) {
    match gs::ipc::take_sent_cap(ctx) {
        Some(reply) => {
            // STATUS_ERR, and one byte only: shorter than any real reply, so a reader that checks
            // the status and a reader that checks the length both take their error path.
            let _ = gs::ipc::reply(
                ctx, reply, &gs::ipc::Message::from_bytes(&[crate::msc::STATUS_ERR]));
        }
        None => {
            if !*capless {
                *capless = true;
                ctx.log("dwc2-svc: request had no reply cap - dropping (cannot answer without one)");
            }
        }
    }
}

/// Answer one request on a dwc2 granted NO hardware window or arena, which has nothing to serve it with.
///
/// The fallback loop used to count such a message and drop it - its reply capability with it - so a
/// client waited out its whole deadline against a clean log (backlog/fixed/80 D6). Each is answered here as
/// `dispatch` answers it with nothing bound, routed by op the same way: the supervisor's report ask
/// with an absent device, a radio op `ST_NO_DEVICE` (an `OP_SYNC` only gives its capability back, as
/// `rtl::serve` does), a net op the empty `[0]`, and a block op `STATUS_NO_DISK` - no disk can be bound to
/// a host with no hardware, and a flush answered `STATUS_ERR` would read as the drive refusing it
/// (`backlog/fixed/57`).
fn answer_ungranted(ctx: &ServiceContext, msg: &gs::ipc::Message, capless: &mut bool) {
    let p = msg.payload_bytes();
    let Some(&op) = p.first() else { return };
    if p == [godspeed_usb::usbdev::ASK] {
        rtl::report_device(ctx, None);
        rtl::report_storage(ctx, false);
        return;
    }
    let Some(reply) = gs::ipc::take_sent_cap(ctx) else {
        if !*capless {
            *capless = true;
            ctx.log("dwc2-svc: request had no reply cap - dropping (cannot answer without one)");
        }
        return;
    };
    if op == godspeed_wifi::usbfn::OP_SYNC {
        gs::cap::remove(ctx, reply);
    } else if godspeed_wifi::usbfn::is_request(op) {
        let _ = gs::ipc::reply(ctx, reply,
            &gs::ipc::Message::from_bytes(&[op, godspeed_wifi::usbfn::ST_NO_DEVICE]));
    } else if op >= net::OP_NET_INFO {
        let _ = gs::ipc::reply(ctx, reply, &gs::ipc::Message::from_bytes(&[0u8]));
    } else {
        let _ = gs::ipc::reply(ctx, reply, &gs::ipc::Message::from_bytes(&[crate::msc::STATUS_NO_DISK]));
    }
}

/// The supervisor's two messages to this host that carry no request to answer. True when `msg` was one and is dealt with.
///
/// `usbdev::ASK` also owes the device list again (`listed`), and still goes to `dispatch`, which sends the other two
/// reports. `devlist::SWITCH` is put in `switch` for the main loop, and only for a sender the kernel says held
/// `service_control`: the storage, network and radio clients of this endpoint may not switch each other's devices off.
fn host_message(ctx: &ServiceContext, msg: &gs::ipc::Message, listed: &mut Option<godspeed_usb::devlist::List>,
                switch: &mut Option<godspeed_usb::devlist::Switch>) -> bool {
    use godspeed_usb::{devlist, usbdev};
    let p = msg.payload_bytes();
    if p == [usbdev::ASK] { *listed = None; }
    let Some(s) = devlist::decode_switch(p) else { return false };
    let from = gs::ipc::Request::of(ctx, gs::ipc::Message::from_bytes(p));
    // The supervisor sends none; one that came all the same is given back, or each would keep a slot of this task's table.
    if let Some(c) = from.reply { gs::cap::remove(ctx, c); }
    if from.controls {
        *switch = Some(s);
    } else {
        ctx.log("dwc2-svc: refused to switch a device - the sender does not hold service_control");
    }
    true
}

/// What a device is used as (`devlist`), from which of the four bindings its port holds.
///
/// The LAN9514's own ethernet is soldered on, so it is not switched. Its IDs alone do not say so, since any device can
/// claim them: it must also be in the port the chip wires it to, and be bound as the network adapter.
fn device_kind(keyboard: bool, disk: bool, nic: bool, radio: bool, port: u8, vid: u16, pid: u16) -> u8 {
    const LAN9514_NET_PORT: u8 = 1;
    let soldered = nic && port == LAN9514_NET_PORT && (vid, pid) == (0x0424, 0xec00);
    use godspeed_usb::devlist::{FUNCTION, KEYBOARD, NETWORK, OTHER, SOLDERED, STORAGE};
    if soldered { SOLDERED } else if keyboard { KEYBOARD } else if disk { STORAGE } else if nic { NETWORK } else if radio { FUNCTION } else { OTHER }
}

/// Route one request to the radio, frame or block server.
///
/// ONE endpoint carries three protocols, so the opcode decides. The reply cap is taken HERE, once, so
/// no server can take it twice or forget to - and a request with none is dropped loudly, because
/// it cannot be answered and silence would leave the client to time out against a clean log.
#[allow(clippy::too_many_arguments)]
fn dispatch(
    ctx: &ServiceContext, m: &godspeed::driver::Registers, d: &Parts,
    disk: Option<&mut (msc::Disk, chan::Target, u64)>, nic: Option<&mut (net::Nic, chan::Target)>,
    radio: Option<&mut rtl::Radio>,
    msg: &gs::ipc::Message, capless: &mut bool,
) -> bool {
    let p = msg.payload_bytes();
    if p.is_empty() {
        return false;
    }
    // The supervisor asking for this host's device report again (`usbdev::ASK`): no reply capability, by
    // design - the answer is the report itself, sent the way every report is (rtl.rs).
    if p == [godspeed_usb::usbdev::ASK] {
        rtl::report_device(ctx, radio.as_deref());
        rtl::report_storage(ctx, disk.is_some());
        return true;
    }
    // Taken through `gs`, and answered through it: every server below replies with `gs::ipc::reply`,
    // which gives the one-shot capability back as part of answering.
    let reply = match gs::ipc::take_sent_cap(ctx) {
        Some(c) => c,
        None => {
            if !*capless {
                *capless = true;
                ctx.log("dwc2-svc: request had no reply cap - dropping (cannot answer without one)");
            }
            return true;
        }
    };
    // The radio's function protocol FIRST: its ops (0x20 up) are above the net ops' floor, so the net
    // test below would take them.
    if godspeed_wifi::usbfn::is_request(p[0]) {
        rtl::serve(ctx, m, d, radio, msg, reply);
        return true;
    }
    if p[0] >= net::OP_NET_INFO {
        if let Some((n, nt)) = nic {
            return net::serve(ctx, m, d, nt, n, msg, reply);
        }
        // A net request with no NIC bound is answered, not ignored: the client is blocked waiting,
        // and an empty reply degrades it where silence would hang it.
        let _ = gs::ipc::reply(ctx, reply, &gs::ipc::Message::from_bytes(&[0u8]));
        return true;
    }
    match disk {
        Some((dk, dt, sectors)) => msc::serve(ctx, m, d, dt, dk, msg, *sectors, reply, capless),
        // A BLOCK request with no disk bound: one byte, `STATUS_NO_DISK` (`backlog/fixed/57`), on the cap this
        // function already took - not `answer_no_disk`'s `STATUS_ERR`, so a flush here reads as "no
        // device reached" rather than as a stick refusing it. Only block requests reach here now - before, a diskless dwc2 answered
        // EVERY request this way, net and radio included, because the no-disk paths never routed by
        // op: `wifi-usb`'s first QEMU boot got a disk error back to its INFO (2026-10-05).
        None => {
            let _ = gs::ipc::reply(ctx, reply, &gs::ipc::Message::from_bytes(&[crate::msc::STATUS_NO_DISK]));
            true
        }
    }
}

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    // DECLARE THIS SERVICE'S NAME, once. Identity is not ambient - a service cannot ask what it is
    // called - so a traced service says. Without it every event reads `?` in the caller column, and
    // worse, every METRIC published lands under a BLANK owner: the metric key is (owner, name), so
    // ten unnamed services all collide into one row and their counters interleave. Observed as a
    // single `msgs.received 1920` belonging to nobody.
    gs::trace::as_name(&ctx, "dwc2");
    // PREFIX `dwc2-svc:`, not `dwc2:`.
    //
    // Chosen while the IN-KERNEL driver still owned the `dwc2:` prefix and printed heavily - hub
    // ports, MSC capacity, FUA - so the two could be told apart on one serial console. That driver is
    // deleted (CLAUDE.md 6.4, 2026-08-17); the prefix stays because logs and tests match on it.
    // Which life of this host this is: the high half of every binding gen it gives (backlog/fixed/84 C2).
    ctx.log_fmt(format_args!("dwc2-svc: starting - USB host (hub, keyboard, storage, ethernet), instance {}", ctx.instance()));

    // The two hardware grants, reported rather than assumed. A driver that cannot reach its
    // registers is not a degraded driver, it is not a driver at all, and the boot log should say
    // which of the two is missing rather than leaving the reader to infer it from silence.
    match godspeed::driver::registers(&ctx) {
        Some(m) => ctx.log_fmt(format_args!(
            "dwc2-svc: MMIO window granted - {} bytes (DWC2 core registers)", m.len())),
        None => ctx.log("dwc2-svc: NO MMIO window - the kernel granted none (hw_device mismatch?)"),
    }
    // Laid out once, here, and the parts passed wherever the arena was (`parts.rs`).
    let parts = match godspeed::driver::arena(&ctx) {
        Some(a) => {
            ctx.log_fmt(format_args!(
                "dwc2-svc: DMA arena granted - {} bytes at phys {:#x}", a.len(), a.phys_at(0)));
            parts::lay_out(&ctx, a)
        }
        None => {
            ctx.log("dwc2-svc: NO DMA arena - the kernel granted none");
            None
        }
    };

    // SLICE 1a: bring the controller up ourselves.
    //
    // There is no kernel driver for this controller any more, so from here the service owns it. Everything below is reported rather than assumed: a driver that cannot
    // reach or reset its hardware must say which step failed, not present as a driver that found no
    // devices.
    // Declared out here so the poll loop below can see it: the bring-up borrows `mmio`, and the
    // keyboard it finds has to outlive that borrow.
    let mut kbd: Option<(hid::Keyboard, chan::Target, u32)> = None;
    let mut disk: Option<(msc::Disk, chan::Target, u64)> = None;
    let mut nic: Option<(net::Nic, chan::Target)> = None;
    // Owned by the enumeration loop, not a static (C6-1). The bus hands out addresses in sequence and
    // this is the thing that runs the bus, so this is where the counter belongs.
    let mut next_addr: u8 = hub::FIRST_DOWNSTREAM_ADDR;
    // Whether the root hub has a TT per port or one shared translator - it decides where a TT remedy
    // must be addressed (see `hub::tt_windex`). Defaults to the single-TT reading, which is the
    // conservative one: a request aimed at TT 1 on a multi-TT hub is at worst the wrong translator,
    // whereas assuming per-port translators on a single-TT hub sends every remedy into a void.
    let mut hub_multi_tt = false;
    // The hub itself, its status-change endpoint, and the toggle for that endpoint - everything the
    // hot-plug watch needs, learned once at enumeration.
    let mut hub_target: Option<chan::Target> = None;
    let mut hub_status_ep: Option<(u8, u16)> = None;
    let mut hub_status_pid: u32 = chan::PID_DATA0;
    // How many downstream ports the hub has - the bound on the change bitmap walk.
    let mut hub_ports_total: u8 = 0;
    // Which hub port each binding came from, so a disconnect knows what to drop.
    //
    // The bindings themselves do not record it: the keyboard's port is recoverable from its split
    // descriptor, but the disk and NIC are direct and carry no port at all. Without this, "port 2 went
    // away" cannot be turned into "the disk is gone".
    let mut kbd_port: u8 = 0;
    let mut disk_port: u8 = 0;
    let mut nic_port: u8 = 0;
    // THE RADIO, bound by VID:PID and served to `wifi-usb` over `godspeed_wifi::usbfn` (rtl.rs): who it is
    // and its receive, and the port it came from so a removal can drop it.
    let mut radio: Option<rtl::Radio> = None;
    let mut radio_port: u8 = 0;
    // Every device on the sockets, whoever drives it, for `hardware usb` (`devlist`); and the list as last sent, `None`
    // when it is owed.
    let mut devices = godspeed_usb::devlist::List::new();
    let mut listed: Option<godspeed_usb::devlist::List> = None;
    // `hardware <device> off` or `on`, as it arrived, for the main loop to act on.
    let mut switch: Option<godspeed_usb::devlist::Switch> = None;
    // The gen of the dongle's last bind on this host (`usbfn::next_gen`): the report's generation
    // (`usbdev`) and `OP_INFO`'s: different from the last bind, and from any earlier instance's, because
    // it carries this instance's number (`ctx.instance()`).
    let mut radio_binds: u32 = 0;
    if let Some(m) = godspeed::driver::registers(&ctx) {
        if core::identify(&ctx, &m).is_some() {
            let ok = core::reset_and_host_mode(&ctx, &m);
            ctx.log_fmt(format_args!(
                "dwc2-svc: core bring-up {}", if ok { "OK" } else { "COMPLETED WITH WARNINGS (see above)" }));
            match core::port_bring_up(&ctx, &m) {
                Some(hprt) => ctx.log_fmt(format_args!(
                    "dwc2-svc: root port HPRT={:#010x} connected={} enabled={} speed={}",
                    hprt,
                    hprt & regs::HPRT_PRTCONNSTS != 0,
                    hprt & regs::HPRT_PRTENA != 0,
                    core::speed_name(hprt))),
                None => ctx.log("dwc2-svc: root port bring-up FAILED - no device will enumerate"),
            }
            // SLICE 1b: ask the attached device who it is.
            //
            // A device descriptor read is the smallest thing that exercises the whole transfer path -
            // channel programming, a DMA the controller performs against OUR granted arena, the bus
            // alias translation, and all three control stages. If the VID/PID come back matching what
            // the kernel driver reports, every one of those is right; if they do not, the failing
            // stage has already named itself.
            //
            // Address 0, MPS 8: the mandatory state of a just-reset device before SET_ADDRESS. 8 is
            // the safe minimum every device must accept for its first descriptor read.
            // SLICE 1c: address the root device and identify it.
            //
            // The acceptance test was a COMPARISON, not a plausible-looking line: the VID/PID and port
            // count had to match what the in-kernel driver reported for the same hardware (that
            // driver is deleted now). Anything else means the transfers worked and the parsing did
            // not, which a lone "looks like a hub" would hide.
            if let Some(d) = parts {
                match enumerate::root_device(&ctx, &m, &d) {
                    Some(dev) => {
                        hub_multi_tt = dev.hub_multi_tt;
                        hub_target = Some(dev.target);
                        hub_ports_total = dev.hub_ports.unwrap_or(0);
                        hub_status_ep = dev.hub_status_ep;
                        match dev.hub_status_ep {
                            Some((ep, mps)) => ctx.log_fmt(format_args!(
                                "dwc2-svc: hub status-change endpoint {} mps {} - hot-plug is watched",
                                ep, mps)),
                            None => ctx.log(
                                "dwc2-svc: hub reports NO status-change endpoint - hot-plug cannot be detected"),
                        }
                        ctx.log_fmt(format_args!(
                            "dwc2-svc: ENUMERATION OK - {:04x}:{:04x} class={:#04x} ports={}",
                            dev.vid, dev.pid, dev.class,
                            match dev.hub_ports { Some(n) => n, None => 0 }));
                        // SLICE 1c-ii: survey the hub's downstream ports.
                        //
                        // Every request here is addressed to the HUB, which is direct - so this
                        // still needs no split transactions. What it produces is the map that says
                        // WHERE splits will be needed, which is the last piece of Slice 1.
                        if let Some(n) = dev.hub_ports {
                            let (port_status, n_status) = hub::survey(&ctx, &m, &d, &dev.target, n);
                            // SLICE 1c-iii: reach a device BEHIND the hub, through a split.
                            //
                            // The first port reporting a device is enough to prove the path. Doing
                            // all four would prove the same thing four times and take four times as
                            // long to read when it fails.
                            // TRY EVERY CONNECTED PORT, not just the first.
                            //
                            // This is the discriminator for "hub or device?". There are four devices
                            // down there from four different vendors at two different speeds, and
                            // four different devices do not fail identically. So:
                            //
                            //   all four STALL the same way  -> not the device. The fault is ours or
                            //                                   the hub's, and it is systematic.
                            //   some work, some do not       -> device- or speed-specific, and the
                            //                                   ones that differ say which property
                            //                                   matters (port 4 is the only LOW-speed
                            //                                   device on this board).
                            //
                            // Costs three extra transfers on a path that runs once. Stopping at the
                            // first failure throws away the comparison that answers the question.
                            // LOW-SPEED (the keyboard) FIRST - see `hub::visit_order`. A storm
                            // restarts this service faster than a full bring-up completes, so a
                            // partial enumeration is the normal case during chaos, and whatever is
                            // last is what the operator loses. Storage and network reacquire and
                            // retry; a keyboard has nobody to type its retry.
                            let (order, n_order) = hub::visit_order(&port_status, n_status);
                            for &p in order[..n_order].iter() {
                                if let Some(st) = hub::port_status(&ctx, &m, &d, &dev.target, p) {
                                    if st.connected() {
                                        // SLICE 2: bind a boot keyboard if this is one.
                                        //
                                        // `bind` returns None for a device that is not a keyboard,
                                        // which is an ordinary outcome on three of these four ports
                                        // and must not be reported as a failure.
                                        if let Some((dvid, dpid, _, dt, dsplt)) =
                                            hub::enumerate_downstream(&ctx, &m, &d, &dev.target, p, &mut next_addr)
                                        {
                                            // A device is one thing or the other, so try the
                                            // keyboard binding first and the disk only if that
                                            // declined. Both return None for "not mine", which is
                                            // the ordinary answer on most ports and is not logged.
                                            if let Some(k) = hid::bind(&ctx, &m, &d, &dt, dsplt) {
                                                kbd_port = p;
                                                // (History - superseded by "NO CONSOLE SIGNAL HERE"
                                                // below, which is what the code does.)
                                                // TELL THE USER INPUT IS LIVE, once, by making the
                                                // shell reprint its prompt. The prompt appears about
                                                // 2.5 s before this - deliberately, so it never waits
                                                // on hardware bring-up - and a prompt you cannot type
                                                // at looks like a broken machine.
                                                //
                                                // Only on the FIRST bind. This lived inside `bind`,
                                                // which the recovery path also calls, so every
                                                // re-enumeration printed another prompt: four binds in
                                                // one boot gave four `gsh>` lines. A re-bind is not
                                                // news to someone already typing; the first one is.
                                                // NO CONSOLE SIGNAL HERE. Binding the
                                                // keyboard used to push a newline so the shell
                                                // reprinted `gsh>` - a marker that input was live,
                                                // since the prompt appears about 2.5 s earlier and a
                                                // prompt you cannot type at looks broken.
                                                //
                                                // It is removed because the cure was worse than the
                                                // complaint: it produced a second prompt at every
                                                // boot, which reads as the shell glitching. The fact
                                                // is already in the log ("BOOT KEYBOARD bound"), and
                                                // an operator who is typing finds out by typing.
                                                //
                                                // Worth remembering if this is ever revisited: the
                                                // right signal would be one that does not imitate a
                                                // shell event, because anything the shell also emits
                                                // is indistinguishable from the shell misbehaving.
                                                kbd = Some((k, dt, dsplt));
                                            } else if dvid == 0x0424 && dpid == 0xec00 {
                                                // The LAN9514's ethernet function. Matched by VID:PID
                                                // rather than by class, because it reports 0xff
                                                // (vendor-specific) - there is no class to match on,
                                                // and guessing from "has two bulk endpoints" would
                                                // also match the disk.
                                                if let Some(n) = net::bind(&ctx, &m, &d, &dt) {
                                                    nic_port = p;   // the port this came from - see the removal handler
                                                    nic = Some((n, dt));
                                                }
                                            } else if dvid == rtl::VID && dpid == rtl::PID {
                                                // The RTL8188CUS WiFi dongle. Matched by VID:PID for
                                                // the same reason the LAN9514 above is: it reports
                                                // class 0xff, so there is no class to match on.
                                                //
                                                // Milestone 1's two reads, then BOUND as the radio:
                                                // from here `wifi-usb` reaches it over usbfn (rtl.rs).
                                                // Bound whether or not the reads answered - the
                                                // driver asks again and says what it got.
                                                radio_port = p;
                                                radio_binds = godspeed_wifi::usbfn::next_gen(ctx.instance(), radio_binds);
                                                radio = Some(rtl::bind(&ctx, &m, &d, &dt, dvid, dpid, radio_binds));
                                            } else if radio.is_none() && rtl::vendor_specific(&ctx, &m, &d, &dt) {
                                                // Any other vendor-specific device, for a driver package that names it:
                                                // bound as the dongle is, and reported; the supervisor decides its driver.
                                                radio_port = p;
                                                radio_binds = godspeed_wifi::usbfn::next_gen(ctx.instance(), radio_binds);
                                                radio = Some(rtl::bind(&ctx, &m, &d, &dt, dvid, dpid, radio_binds));
                                            } else if let Some(mut dk) = msc::bind(&ctx, &m, &d, &dt, dsplt) {
                                                // Prove the bulk path the way the kernel driver did:
                                                // ask the device its size, then read block 0. Capacity
                                                // alone would prove the command path; reading a block
                                                // proves the DATA path, which is where a short
                                                // transfer would silently corrupt.
                                                match msc::read_capacity(&ctx, &m, &d, &dt, &mut dk) {
                                                    Some((sectors, block)) => {
                                                        ctx.log_fmt(format_args!(
                                                            "dwc2-svc: USB DISK - {} sectors of {} B ({} MiB)",
                                                            sectors, block,
                                                            sectors.saturating_mul(block as u64) / (1024 * 1024)));
                                                        // Read BEFORE handing `dk` to `disk`. The
                                                        // previous order moved it in and then borrowed
                                                        // it straight back out with `unwrap()` - an
                                                        // unwrap that existed only because of the
                                                        // ordering, in the one service the Pi 2's
                                                        // storage, keyboard and network all depend on.
                                                        // Provably safe today; a machine-halt the first
                                                        // time someone moves the assignment.
                                                        if msc::read_block(&ctx, &m, &d, &dt, &mut dk, 0, block) {
                                                            let b0 = d.disk.read8(0);
                                                            let b1 = d.disk.read8(1);
                                                            let b2 = d.disk.read8(2);
                                                            let b3 = d.disk.read8(3);
                                                            ctx.log_fmt(format_args!(
                                                                "dwc2-svc: sector 0 first bytes {:02x} {:02x} {:02x} {:02x}",
                                                                b0, b1, b2, b3));
                                                        } else {
                                                            ctx.log("dwc2-svc: sector 0 read FAILED");
                                                        }
                                                        disk_port = p;  // the port this came from - see the removal handler
                                                        disk = Some((dk, dt, sectors));
                                                    }
                                                    None => ctx.log("dwc2-svc: READ CAPACITY FAILED"),
                                                }
                                            }
                                            let _ = devices.set(godspeed_usb::devlist::Dev {
                                                port: p.into(), vid: dvid, pid: dpid, state: godspeed_usb::devlist::ON,
                                                kind: device_kind(
                                                    kbd.is_some() && kbd_port == p, disk.is_some() && disk_port == p,
                                                    nic.is_some() && nic_port == p, radio.is_some() && radio_port == p, p, dvid, dpid),
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                    None => ctx.log("dwc2-svc: enumeration FAILED - see the step above"),
                }
            }
        }
    }
    // The boot enumeration is over: the supervisor and the radio's driver are told what it found, the
    // dongle or nothing (rtl.rs). Once, here, rather than at the bind as well: the bind is part of this.
    rtl::announce(&ctx, radio.as_ref());
    // ...and whether it found a disk, which the supervisor grants `block-driver` this host for (`usbdev::STORAGE`).
    rtl::report_storage(&ctx, disk.is_some());

    // Interrupts arrive as ordinary IPC on this service's receive endpoint: the kernel's neutral
    // router enqueues a one-byte message carrying the vector. That is the same delivery the `xhci`
    // service receives on the Pi 4, which is what makes this test meaningful - it exercises the
    // shared path, not an arm32-only shim. The vector is the one the kernel routed at spawn.
    let irq = Irq::granted(&ctx);
    let mut irqs: u64 = 0;
    let mut msgs: u64 = 0;
    let mut last_report = wait::Since::now(&ctx);
    let boot_tsc = wait::ticks(&ctx);
    let mut quiet_swept = false;
    let mut first_logged = false;

    // SLICE 2b: poll the keyboard, if one was bound.
    //
    // A periodic split is ONE attempt per poll and reschedules on any failure, so this loop is the
    // schedule: at the keyboard's requested interval it asks once, and an idle keyboard's NAK is a
    // positive "nothing happened" rather than an error. That structure is what makes a
    // microframe-scheduled transfer safe in a PREEMPTIBLE task - being descheduled at the wrong
    // moment costs one attempt, not correctness.
    // ONE LOOP, BOTH JOBS. The keyboard is polled and block requests are served from the same pass,
    // because they share one controller and one set of channels - two loops would have to exclude
    // each other anyway, and the exclusion would be the bug.
    //
    // Serving comes FIRST in the pass. A block request is a client blocked waiting on an answer,
    // where a keyboard poll that slips a period costs nothing a human can perceive.
    if let (Some(m), Some(d)) = (godspeed::driver::registers(&ctx), parts) {
        let mut state = hid::KeyState::new(&ctx);
        // Consecutive recoveries with no healthy polling in between, and whether we have already
        // announced giving up. Both reset the moment the keyboard actually works again.
        let mut recoveries_in_a_row = 0u32;
        let mut recovery_gave_up = false;
        let mut gave_up_at: Option<wait::Since> = None;
        // When the hub's transaction translator was last reset. Rate-limits the rung so a fault it
        // cannot fix falls through to the port reset instead of looping on it.
        let mut tt_reset_at: Option<wait::Since> = None;
        // Set when the keyboard has been re-bound but has not yet delivered a report.
        //
        // The driver used to announce "RECOVERED by re-enumeration" the instant the device re-bound.
        // Twelve of those lines were printed in one minute while not a single keystroke arrived: the
        // bind proves the control path works, which was never the broken part. Recovery is claimed
        // on EVIDENCE now - a delivered report - so the log cannot say the repair worked while the
        // operator is looking at a dead keyboard.
        let mut awaiting_report = false;
        /// How long to leave a hopeless keyboard alone before trying once more. Long enough that a
        /// dead device costs nothing, short enough that a transient storm is not a permanent loss.
        const RECOVERY_BACKOFF_MS: u64 = 10_000;
        let mut reports: u64 = 0;
        let mut last_beat = wait::Since::now(&ctx);
        // The interval the DEVICE asked for, floored to what a service can actually schedule, and 10
        // when there is no keyboard - the loop still has block requests to serve. The kernel's sleep
        // ends on a 10 ms tick, so anything finer is fiction here - and saying so beats pretending to
        // honour a 1 ms interval.
        let period_ms = kbd.as_ref().map(|(k, _, _)| (k.interval as u64).max(10)).unwrap_or(10);
        ctx.log_fmt(format_args!("dwc2-svc: serving block I/O; keyboard poll every {} ms", period_ms));
        let mut capless = false;
        let mut served: u64 = 0;
        // WHERE THE TIME GOES, split by segment - and how many PASSES it took.
        //
        // The per-stage busy counters came back all zero, so the stall is not in BOT: transfers are
        // not retrying, not failing, and not recovering. Yet throughput collapses from 19 requests a
        // second to one in forty-four, which is something ACCUMULATING rather than a slow device.
        //
        // Counting passes as well as requests is the part that matters. "1 request in 44 seconds"
        // could be ONE pass taking 44 s or 4400 passes each serving nothing, and those are completely
        // different faults - the current log cannot tell them apart, and every guess at the cause
        // implicitly assumes one of them.
        //
        // The counter (`wait::Since`) measures WALL time, so a segment that blocks reads the same as one that spins.
        // That is the right unit here: the question is where the pass goes, not who is burning CPU.
        let mut passes: u64 = 0;
        let mut seg_serve: u64 = 0;
        let mut seg_kbd: u64 = 0;
        let mut seg_sleep: u64 = 0;
        // Interrupts taken, and frames harvested from them. Loop-local, not a static (Invariant 9).
        // Reported with the other net counters: whether receive is actually interrupt-DRIVEN or just
        // interrupt-CAPABLE is the difference between a driver and a poller, and only these say so.
        let mut irq_count: u64 = 0;
        let mut irq_frames: u64 = 0;
        // Interrupts nothing could be done for while a channel still asked: each slept (`usb_irq`).
        let mut irq_slept: u64 = 0;

        // ARM THE USB LINE, from the loop that can actually service it.
        //
        // The only `irq_unmask` used to sit in the fallback loop below, which a board with hardware
        // never reaches - so the line was never enabled and not one interrupt was ever delivered.
        // The kernel routes this vector to us because the spawn request names the device class
        // (`hwclass::DWC2`), not because the contract lists `hw_interrupt = [41]` - the kernel never
        // reads a contract (CLAUDE.md 13.6). Until something unmasks, that routing goes nowhere.
        //
        // Loud either way, once: whether receive is interrupt-driven or still client-polled is the
        // difference between a driver and a poller, and it should not have to be inferred from
        // throughput a month later.
        // The CPU side of the path. The DEVICE side is enabled where the bulk-IN is armed
        // (`net::arm_in`), because that is the first moment there is anything to interrupt about -
        // before this session both halves were missing, and the vector produced zero interrupts.
        //
        // This says ARMED, not "interrupt-driven". Whether interrupts actually arrive is a fact
        // about the hardware, and the `USB IRQ` counters below are what report it. A status line
        // that asserts the outcome is how a claim outlives the thing it described.
        // The vector the kernel routed at spawn: `hwclass::DWC2` -> `DWC2_VECTORS`, which on arm is
        // 0x29. `rearm` unmasks it.
        irq.rearm(&ctx);
        ctx.log("dwc2-svc: USB vector armed - see the 'USB IRQ' counters for whether it fires");

        // When the keyboard and the hub were last asked. Each question waits for its turn on the bus, and this
        // thread answers every request: asking on each pass cost each of them 0.6 ms in a download (backlog/fixed/137).
        let mut kbd_asked: Option<wait::Since> = None;
        let mut hub_asked: Option<wait::Since> = None;

        loop {
            passes = passes.wrapping_add(1);
            let t_pass = wait::Since::now(&ctx);
            let mut served_this_pass = 0u32;
            // Drain block requests, BOUNDED - the endpoint queue is 16 deep, so this is a storm
            // detector rather than a throttle (the same bound the xhci service needed after an
            // unbounded drain was found there).
            // With NO DISK this used to skip the drain entirely, which is its own failure: requests
            // then sat in the 16-deep endpoint queue until it filled, and every later sender blocked
            // on a full queue instead of being told there is no disk. Drain either way, and answer
            // either way.
            if disk.is_none() {
                let mut drained = 0u32;
                loop {
                    // Bounded BEFORE taking, as the two drains below are: what is not taken stays
                    // queued for the next pass (`backlog/fixed/84` C3).
                    if drained >= MSG_DRAIN_MAX {
                        ctx.log("dwc2-svc: no-disk drain hit its bound - a sender is enqueuing as fast as we retire");
                        break;
                    }
                    let msg = match irq.take(&ctx) {
                        Some(Woke::Request(msg)) => msg,
                        Some(_) => {
                            drained += 1;
                            usb_irq(&ctx, &irq, &m, &d, nic.as_mut(), radio.as_mut(), &mut irq_count, &mut irq_frames, &mut irq_slept);
                            continue;
                        }
                        None => break,
                    };
                    drained += 1;
                    // Routed by op, not answered as a block request: net and radio requests do not
                    // need a disk (see `dispatch`).
                    if !host_message(&ctx, &msg, &mut listed, &mut switch)
                        && !dispatch(&ctx, &m, &d, None, nic.as_mut(), radio.as_mut(), &msg, &mut capless) {
                        answer_no_disk(&ctx, &mut capless);
                    }
                }
            }
            if let Some(bound_disk) = disk.as_mut() {
                let mut drained = 0u32;
                // TIME-BOUND THE DRAIN, not just its length - and test it BEFORE taking a message.
                //
                // The keyboard is polled once per pass, after this loop, and its endpoint has a 10 ms
                // interval, so however long this loop runs is how late the next keystroke is
                // collected. A COUNT cannot bound that: sixteen queued requests are trivial when each
                // is a sector read and catastrophic when each is a transmit that fails slowly, which
                // is exactly what a NIC with a stuck receive path produces.
                //
                // The check sits here, not after `Irq::take`, and the difference matters. `take`
                // CONSUMES: a budget tested after it would leave a taken request that must be answered
                // with an error, which would report "this failed" about a request that was merely
                // unlucky in its timing - and for a NET request it is not even the right shape of
                // reply. Declining to TAKE work leaves it in the endpoint queue for the next pass,
                // which is the only version of "pick it up later" that is true.
                //
                // What this cannot bound alone is a SINGLE slow operation, which is why the transmit
                // budget was cut to match. The two together bound the pass.
                //
                // ON A MACHINE WHOSE CLOCK THE KERNEL COULD NOT CALIBRATE THIS LOOP TAKES NOTHING.
                // `wait::Since::passed` is true at once there (no duration can be measured), so the
                // budget is spent before the first look. Requests are then served by the timed wait at
                // the bottom of the pass, ONE per pass and only on a pass that served nothing else.
                while !t_pass.passed(&ctx, Budget::ms(PASS_BUDGET_MS)) {
                    // THE COUNT BOUND IS TESTED BEFORE TAKING, like the time bound above it. Testing it
                    // after `take` meant answering a request it had already CONSUMED - first by
                    // dropping it (its owner waited forever), then with `answer_no_disk`'s
                    // `STATUS_ERR`, which on a flush reads to `fs` as the DRIVE refusing the barrier
                    // while a disk was bound and no device had been asked (`backlog/fixed/57`). Declining to
                    // take leaves the request queued for the next pass, which is true.
                    if drained >= MSG_DRAIN_MAX {
                        ctx.log("dwc2-svc: block drain hit its bound - a sender is enqueuing as fast as we retire");
                        break;
                    }
                    let msg = match irq.take(&ctx) {
                        Some(Woke::Request(msg)) => msg,
                        Some(_) => {
                            drained += 1;
                            // The interrupt: see below.
                            usb_irq(&ctx, &irq, &m, &d, nic.as_mut(), radio.as_mut(), &mut irq_count, &mut irq_frames, &mut irq_slept);
                            continue;
                        }
                        None => break,
                    };
                    drained += 1;
                    // THE INTERRUPT, HANDLED WHERE THE HARDWARE IS.
                    //
                    // This arm existed only in the fallback loop below - the one entered when there
                    // is NO mmio/dma - so on a real board, where this loop runs forever, it was
                    // unreachable. Its `irq_unmask` was unreachable too, so the line was never
                    // enabled and not one interrupt was ever delivered: the Pi 2 log shows zero
                    // "USB INTERRUPT DELIVERED". Receive was therefore driven entirely by clients
                    // asking, and a FIFO holding about one burst drops whatever arrives between asks.
                    //
                    // `net::rx` reads the channel's HCINT and writes it back, which clears the device
                    // condition so the level-triggered line can deassert, then harvests the completed
                    // burst and re-arms. That is what EARNS the unmask - exactly what the fallback
                    // arm's own comment anticipated a real driver would do.
                    //
                    // Bounded: at most IRQ_RX_ROUNDS harvests, stopping early on an empty round. The radio's
                    // IN is retired there too (`usb_irq`). It is taken out by `Irq::take` above, before the
                    // request is.
                    if !host_message(&ctx, &msg, &mut listed, &mut switch)
                        && dispatch(&ctx, &m, &d, Some(&mut *bound_disk), nic.as_mut(), radio.as_mut(), &msg, &mut capless) {
                        served = served.wrapping_add(1);
                        served_this_pass += 1;
                    }
                }
                // Gathered runs nothing has joined for a while go to the stick (`msc::write_held`).
                let (dk, dt, _) = bound_disk;
                msc::write_held_if_idle(&ctx, &m, &d, dt, dk);
            }
            // --- HOT-PLUG: the hub tells us what changed -------------------------------------
            //
            // One interrupt transfer per pass. The hub NAKs when nothing has happened, so the quiet
            // case - which is nearly all of them - costs a single transfer and no port is interrogated
            // at all. When something DOES change, the hub hands back a bitmap of which ports, and only
            // those are looked at.
            //
            // This is the whole reason the driver was blind: `hub::survey` ran once during boot
            // enumeration and nothing ever asked again, so a device plugged in afterwards did not
            // exist and one unplugged was still being driven.
            //
            // `hardware <device> on` (`devlist::SWITCH`) is the same path for a port the hub has nothing to say about:
            // its device is reset and bound as if it had just been plugged in.
            let switched_on = switch.take_if(|s| s.on)
                .filter(|s| devices.get(s.port, s.vid, s.pid).is_some_and(|d| d.state == godspeed_usb::devlist::OFF))
                .map_or(0, |s| s.port as u8); // the one hub's port: under 16
            if let (Some(ht), Some((sep, smps)), true) =
                (hub_target, hub_status_ep, switched_on != 0 || hub_asked.is_none_or(|at| at.passed(&ctx, Budget::ms(HUB_ASK_MS))))
            {
                hub_asked = Some(wait::Since::now(&ctx));
                let changed = hub::status_change(&ctx, &m, &d, &ht, sep, smps, &mut hub_status_pid);
                let asked = if switched_on != 0 { 1u32 << (switched_on & 7) } else { 0 };
                if let Some(bits) = changed.or((asked != 0).then_some(0)).map(|b| b | asked) {
                    // Bit 0 is the hub itself (over-current and the like); ports start at bit 1.
                    // Bounded to the ports this hub actually has, so a garbled bitmap cannot send us
                    // walking ports that do not exist.
                    let nports = hub_ports_total.min(8);
                    for port in 1..=nports {
                        if bits & (1 << port) == 0 {
                            continue;
                        }
                        // Acknowledge FIRST - every change bit, not only the connection's. An
                        // unacknowledged change is re-reported forever, and a handler that fails
                        // partway would then spin on the same event (`hub::clear_changes`).
                        let seen = hub::clear_changes(&ctx, &m, &d, &ht, port)
                            .map(|st| st.connected())
                            .unwrap_or(false);
                        // A device that has just arrived is debounced before it is reset (USB 2.0
                        // 7.1.7.3, `hub::debounce`): what is acted on is the connection once it has
                        // held for 100 ms. One that has not settled within 2 s is said and left; the hub
                        // reports the port again when its connection next changes.
                        let connected = if seen {
                            match hub::debounce(&ctx, &m, &d, &ht, port) {
                                Some(c) => c,
                                None => {
                                    ctx.log_fmt(format_args!(
                                        "dwc2-svc: port {} - the connection did not settle within 2 s; not enumerated", port));
                                    continue;
                                }
                            }
                        } else {
                            false
                        };
                        if connected {
                            ctx.log_fmt(format_args!("dwc2-svc: port {} - device CONNECTED", port));
                            if let Some((hvid, hpid, _, dt, dsplt)) =
                                hub::enumerate_downstream(&ctx, &m, &d, &ht, port, &mut next_addr)
                            {
                                if hvid == rtl::VID && hpid == rtl::PID {
                                    // The radio, plugged in after boot: bound as at boot, and said.
                                    radio_binds = godspeed_wifi::usbfn::next_gen(ctx.instance(), radio_binds);
                                    radio = Some(rtl::bind(&ctx, &m, &d, &dt, hvid, hpid, radio_binds));
                                    notify(&ctx, format_args!("usb: WiFi dongle connected (port {})", port));
                                    radio_port = port;
                                    rtl::announce(&ctx, radio.as_ref());
                                } else if radio.is_none() && rtl::vendor_specific(&ctx, &m, &d, &dt) {
                                    // Another vendor-specific device, plugged in after boot: bound for a driver of its own.
                                    radio_binds = godspeed_wifi::usbfn::next_gen(ctx.instance(), radio_binds);
                                    radio = Some(rtl::bind(&ctx, &m, &d, &dt, hvid, hpid, radio_binds));
                                    notify(&ctx, format_args!("usb: USB device {:04x}:{:04x} connected (port {})", hvid, hpid, port));
                                    radio_port = port;
                                    rtl::announce(&ctx, radio.as_ref());
                                } else if let Some(k) = hid::bind(&ctx, &m, &d, &dt, dsplt) {
                                    notify(&ctx, format_args!("usb: keyboard connected (port {}) - ready", port));
                                    kbd_port = port;
                                    state = hid::KeyState::new(&ctx);
                                    kbd = Some((k, dt, dsplt));
                                } else if let Some(mut dk) = msc::bind(&ctx, &m, &d, &dt, dsplt) {
                                    // Capacity is asked for the same way the boot path asks: it is what
                                    // `block-driver` reads first, so binding without it would serve a
                                    // disk of size zero.
                                    let sectors = msc::read_capacity(&ctx, &m, &d, &dt, &mut dk)
                                        .map(|(s, _)| s)
                                        .unwrap_or(0);
                                    notify(&ctx, format_args!(
                                        "usb: storage connected (port {}) - {} MiB",
                                        port, sectors.saturating_mul(512) / (1024 * 1024)));
                                    disk_port = port;
                                    disk = Some((dk, dt, sectors));
                                    rtl::report_storage(&ctx, true);
                                } else if let Some(n) = net::bind(&ctx, &m, &d, &dt) {
                                    notify(&ctx, format_args!("usb: network adapter connected (port {})", port));
                                    nic_port = port;
                                    nic = Some((n, dt));
                                } else {
                                    ctx.log_fmt(format_args!(
                                        "dwc2-svc: port {} - device is none of keyboard, disk or NIC", port));
                                }
                                let _ = devices.set(godspeed_usb::devlist::Dev {
                                    port: port.into(), vid: hvid, pid: hpid, state: godspeed_usb::devlist::ON,
                                    kind: device_kind(
                                        kbd.is_some() && kbd_port == port, disk.is_some() && disk_port == port,
                                        nic.is_some() && nic_port == port, radio.is_some() && radio_port == port, port, hvid, hpid),
                                });
                            } else {
                                ctx.log_fmt(format_args!(
                                    "dwc2-svc: port {} - enumeration FAILED; nothing bound", port));
                                if port == switched_on {
                                    // The reset switched the port on; nothing answered in it, so it goes back off.
                                    let _ = hub::disable_port(&ctx, &m, &d, &ht, port);
                                    notify(&ctx, format_args!(
                                        "usb: the device in port {} did not answer, so it stays off. Unplug it and plug it back", port));
                                }
                            }
                        } else {
                            // REMOVED. Drop the binding so requests are ANSWERED rather than sent to a
                            // device that is not there: `dispatch` answers a block request `STATUS_NO_DISK`
                            // and a net request empty, so a client hears "unavailable" (§26.7).
                            ctx.log_fmt(format_args!("dwc2-svc: port {} - device REMOVED", port));
                            devices.remove(port.into());
                            if kbd.is_some() && kbd_port == port {
                                kbd = None;
                                notify(&ctx, format_args!(
                                    "usb: keyboard removed (port {}) - use serial until one is plugged in", port));
                            }
                            if disk.is_some() && disk_port == port {
                                if let Some((dk, _, _)) = disk.as_ref() {
                                    msc::note_drop(&ctx, dk);
                                }
                                disk = None;
                                rtl::report_storage(&ctx, false);
                                notify(&ctx, format_args!(
                                    "usb: storage removed (port {}) - drives will report no disk", port));
                            }
                            if nic.is_some() && nic_port == port {
                                nic = None;
                                notify(&ctx, format_args!(
                                    "usb: network adapter removed (port {})", port));
                            }
                            if radio.is_some() && radio_port == port {
                                rtl::stop(&ctx, &m);
                                radio = None;
                                rtl::announce(&ctx, None);
                                notify(&ctx, format_args!("usb: WiFi dongle removed (port {})", port));
                            }
                        }
                    }
                }
            }

            // --- SWITCHED OFF BY THE OPERATOR (`hardware <device> off`, `backlog/fixed/168`) --------------------
            //
            // From here the device is one that was pulled out, whatever it was in the middle of: recovering from that is
            // what every client of this host already does, so nothing is asked to finish first. It comes back by `on`, by
            // a replug, or when this host starts again.
            if let Some(s) = switch.take_if(|s| !s.on) {
                let known = devices.get(s.port, s.vid, s.pid).is_some_and(
                    |d| d.state == godspeed_usb::devlist::ON && d.kind != godspeed_usb::devlist::SOLDERED);
                let port = s.port as u8; // the one hub's port: under 16
                if let (true, Some(ht)) = (known, hub_target) {
                    if kbd_port == port { kbd = None; }
                    if nic_port == port { nic = None; }
                    if radio.is_some() && radio_port == port {
                        rtl::stop(&ctx, &m);
                        radio = None;
                        rtl::announce(&ctx, None);
                    }
                    if disk_port == port {
                        if let Some((dk, _, _)) = disk.take() {
                            msc::note_drop(&ctx, &dk);
                            rtl::report_storage(&ctx, false);
                        }
                    }
                    let off = hub::disable_port(&ctx, &m, &d, &ht, port);
                    devices.set_state(s.port, godspeed_usb::devlist::OFF);
                    notify(&ctx, format_args!("usb: {:04x}:{:04x} (port {}) {}", s.vid, s.pid, s.port,
                        if off { "is switched off" } else { "is no longer used, but its socket could not be switched off" }));
                }
            }

            // --- THE RADIO HAS STOPPED ANSWERING ITS DRIVER (`usbfn::OP_REPLUG`) ---------------------
            //
            // Its socket is switched off and the operator is told, and that is all: resetting the port never brought
            // one back, and what does - starting the whole bus again - takes the disk, the cable and the keyboard
            // away, which is not this driver's to decide (`backlog/160`). Off, it cannot disturb the others. The hub
            // still sees it pulled out and put back, and the hot-plug above binds it afresh.
            if radio.as_ref().is_some_and(|r| r.replug_asked) {
                rtl::stop(&ctx, &m);
                radio = None;
                rtl::announce(&ctx, None);
                let off = hub_target.is_some_and(|ht| hub::disable_port(&ctx, &m, &d, &ht, radio_port));
                devices.set_state(radio_port.into(), godspeed_usb::devlist::OFF);
                notify(&ctx, format_args!(
                    "usb: the WiFi dongle has stopped answering - its socket (port {}) {}. Unplug it and plug it back to use it again",
                    radio_port, if off { "is switched off" } else { "could not be switched off" }));
            }

            // --- THE DISK HAS STOPPED ANSWERING (`msc::Disk::given_up`) --------------------------------
            //
            // The same remedy, for the same reason: every command to it costs the one thread that also polls the
            // keyboard and serves the network. From here it is a stick that was pulled out.
            if disk.as_ref().is_some_and(|(dk, _, _)| dk.given_up(&ctx)) {
                if let Some((dk, _, _)) = disk.as_ref() { msc::note_drop(&ctx, dk); }
                disk = None;
                rtl::report_storage(&ctx, false);
                let off = hub_target.is_some_and(|ht| hub::disable_port(&ctx, &m, &d, &ht, disk_port));
                devices.set_state(disk_port.into(), godspeed_usb::devlist::OFF);
                notify(&ctx, format_args!(
                    "usb: the storage has stopped answering - its socket (port {}) {}. What was still being written to it is lost. Unplug it and plug it back to use it again",
                    disk_port, if off { "is switched off" } else { "could not be switched off" }));
            }

            // What is on the sockets, when it has changed or the supervisor asked.
            if listed != Some(devices) {
                listed = Some(devices);
                rtl::report_list(&ctx, &devices);
            }

            seg_serve = seg_serve.wrapping_add(t_pass.elapsed_ticks(&ctx));
            let t_kbd = wait::Since::now(&ctx);
            if let (Some((k, kt, ksplt)), true) =
                (kbd.as_ref(), kbd_asked.is_none_or(|at| at.passed(&ctx, Budget::ms(period_ms))))
            {
            kbd_asked = Some(t_kbd);
            // AN ENDPOINT STUCK IN XACTERR IS RE-ENUMERATED, not polled forever.
            //
            // Measured at the moment the keyboard died: 1512 consecutive XACTERR, zero data, zero
            // NAK. Clear_TT_Buffer had already fired and been accepted, so the transaction translator
            // was not the thing stuck this time - the DEVICE's endpoint was, and no number of further
            // transfers changes that. Enumeration ran once at startup and there was no path back, so
            // the keyboard stayed dead for the life of the service. That is the actual gap.
            //
            // Recovery is the same sequence that bound it in the first place: reset its hub port
            // (which returns the device to address 0 and clears its endpoint state, toggles
            // included), re-address it, and re-bind. It touches ONLY that port, so storage and the
            // NIC on their own ports are undisturbed.
            //
            // Bounded and loud: ~3 s of solid errors triggers one attempt, and the attempt reports
            // its own outcome. If it fails the run restarts, so a permanently absent keyboard costs
            // one recovery attempt every few seconds and says so, rather than a silent error storm.
            // TWO THRESHOLDS, because a cold error storm and one that follows a failed TT clear are
            // not the same evidence.
            //
            // Measured across three wedges on hardware, every one of them ran: TT wedged -> clear
            // accepted -> STILL broken -> re-enumerate -> recovered. The clear has never once fixed
            // it on its own. So after a clear we already know the endpoint - not the translator - is
            // the thing stuck, and spending the full cold budget re-proving that was three of the
            // roughly four seconds the operator sees as a pause. The repair itself takes 0.31 s.
            //
            // Cold, with no clear behind it, the generous budget stays: ordinary XACTERR noise on a
            // low-speed device behind a translator must never trigger a port reset.
            let recently_cleared = state.cleared_at
                .is_some_and(|at| !at.passed(&ctx, Budget::ms(2000)));
            // 30 after a failed clear, not 10. Ten was part of the same regression: paired with a
            // NYET threshold below the noise floor it turned every ordinary error run into a port
            // reset, 394 times over. Thirty (~300 ms) still shortens the pause materially against the
            // cold 300, without treating routine XACTERR noise on a low-speed device behind a
            // translator as a stuck endpoint.
            let stuck_at = if recently_cleared { 30 } else { 300 };
            // A NYET STORM REACHES THIS RUNG TOO.
            //
            // The condition below is an XACTERR count, so a wedge that produces only NYET could never
            // get here: it looped on the TT clear instead, three hundred times, while the keyboard sat
            // at "0 data, 0 nak, 1497 nyet" - the remedy running continuously and none of it working.
            //
            // Six clears with no report in between is the same evidence an XACTERR run is: the device
            // is not delivering and the cheaper rungs have had their turn. `hid` resets the translator
            // at three; if six go by, the translator was not it either, and the port gets reset.
            const CLEARS_STUCK: u32 = 6;
            // A PORT RESET RUNS AT MOST ONCE EVERY REENUM_MIN_MS, whatever any counter says.
            //
            // The reset itself takes ~310 ms and the device needs time afterwards to settle, so a
            // remedy driven faster than that cannot work by construction - it interrupts its own
            // recovery. Hardware showed the loop precisely: re-enumerate, wedge, re-enumerate, every
            // 500 ms without end. Three attempts at tuning the THRESHOLD produced this same shape
            // three times; the floor is what none of them had.
            const REENUM_MIN_MS: u64 = 10_000;
            let reenum_ready = state.reenum_at
                .map_or(true, |at| at.passed(&ctx, Budget::ms(REENUM_MIN_MS)));
            let clears_stuck = state.clears_since_data >= CLEARS_STUCK && reenum_ready;
            if (state.xacterr_run >= stuck_at && reenum_ready) || clears_stuck {
                state.xacterr_run = 0;
                let hub_port = (*ksplt & 0x7F) as u8;
                let hub_addr = ((*ksplt >> 7) & 0x7F) as u8;
                let hub_t = chan::Target { addr: hub_addr, mps: 64, low_speed: false };
                // RUNG 2: RESET THE TRANSLATOR, before resetting the device.
                //
                // A buffer clear has just been tried and did not help, and the next rung down has
                // always been a port re-enumeration - which hardware proved cannot fix this fault,
                // twelve times in one minute: every re-enumeration SUCCEEDED (control transfers are
                // non-periodic and were never broken) and the interrupt endpoint was dead again 18 ms
                // later. The device was never the stuck thing. The TT's periodic side was, and
                // nothing in the ladder addressed it.
                //
                // Bounded, so it cannot become the thrash the port reset once was: one Reset_TT per
                // 3 s window. If the fault survives that, the run climbs again and the port reset
                // below still happens - this rung delays the expensive one by ~300 ms, never replaces
                // it.
                let now_tsc = wait::Since::now(&ctx);
                let recently_reset_tt = tt_reset_at
                    .is_some_and(|at| !at.passed(&ctx, Budget::ms(3000)));
                if recently_cleared && !recently_reset_tt {
                    tt_reset_at = Some(now_tsc);
                    state.cleared_at = None;
                    let _ = hub::reset_tt(&ctx, &m, &d, &hub_t, hub_port, hub_multi_tt);
                    continue;
                }
                if clears_stuck {
                    ctx.log_fmt(format_args!(
                        "dwc2-svc: keyboard endpoint stuck - {} TT clears and a translator reset with no report; re-enumerating hub port {}",
                        state.clears_since_data, hub_port));
                } else {
                    ctx.log_fmt(format_args!(
                        "dwc2-svc: keyboard endpoint stuck - {} consecutive XACTERR{}, no data; re-enumerating hub port {}",
                        stuck_at, if recently_cleared { " after a TT clear that did not help" } else { "" },
                        hub_port));
                }
                state.clears_since_data = 0;
                state.reenum_at = Some(wait::Since::now(&ctx));
                state.cleared_at = None;
                let mut addr = kt.addr; // re-assign the address it already had
                // A RECOVERY THAT RUNS IN A LOOP IS NOT A RECOVERY.
                //
                // 394 re-enumerations in one session, with nobody typing, flooded the console and
                // never let the device settle - each port reset stranding the transaction that
                // triggered the next cycle. Bound it (§26.6): a few attempts close together means the
                // fault is not the kind this repairs, so stop, say so ONCE, and leave the keyboard
                // dead rather than thrash. Any successful poll clears the streak, so a device that is
                // genuinely recovering is never cut off.
                const RECOVERY_BURST_MAX: u32 = 4;
                if recoveries_in_a_row >= RECOVERY_BURST_MAX {
                    // BACK OFF, do not give up forever.
                    //
                    // The bound is right - four resets in a row without a single healthy poll means
                    // the fault is not the kind a reset repairs, and thrashing helps nobody. But
                    // "input is dead until you replug" is not an acceptable resting state on a
                    // machine whose whole design is that things recover. Hardware showed exactly that
                    // after heavy typing: 20 re-enumerations, then a permanently dead keyboard while
                    // the rest of the system carried on perfectly.
                    //
                    // So the burst stops and a SLOW retry takes over. The condition that provokes
                    // this is transient (a storm of errors under load), so the thing to do is wait
                    // out the storm rather than declare the device gone. Still bounded: one attempt
                    // per backoff window, not a loop.
                    if !recovery_gave_up {
                        recovery_gave_up = true;
                        gave_up_at = Some(wait::Since::now(&ctx));
                        ctx.log_fmt(format_args!(
                            "dwc2-svc: keyboard re-enumerated {} times without settling - backing off for {} s. Input is dead meanwhile; storage and networking are unaffected.",
                            recoveries_in_a_row, RECOVERY_BACKOFF_MS / 1000));
                    }
                    if gave_up_at.is_some_and(|at| !at.passed(&ctx, Budget::ms(RECOVERY_BACKOFF_MS))) {
                        continue;
                    }
                    // Window elapsed: allow ONE fresh attempt, and say so, so a keyboard that keeps
                    // failing produces a slow visible heartbeat rather than either silence or a flood.
                    ctx.log("dwc2-svc: keyboard backoff elapsed - trying the port once more");
                    recoveries_in_a_row = 0;
                    recovery_gave_up = false;
                }
                recoveries_in_a_row += 1;
                match hub::enumerate_downstream(&ctx, &m, &d, &hub_t, hub_port, &mut addr) {
                    Some((_, _, _, ndt, nsplt)) => match hid::bind(&ctx, &m, &d, &ndt, nsplt) {
                        Some(nk) => {
                            // CARRY THE RATE LIMITS ACROSS THE RE-BIND.
                            //
                            // `KeyState::new` starts a fresh binding, which is right for toggles and
                            // counters and WRONG for the cooldowns: re-enumeration is the action being
                            // limited, so resetting its timestamp as part of doing it erased the limit
                            // every time. Hardware showed a 10 s floor firing at ~1 s intervals, which
                            // is the limit deleting itself.
                            //
                            // These belong to the PORT, not to a binding of it, and the binding is
                            // exactly what the remedy replaces.
                            let (keep_tt, keep_re) = (state.tt_reset_at, state.reenum_at);
                            // "re-bound", not "RECOVERED". The bind exercises the control path,
                            // which was never what broke; only a delivered report proves the
                            // interrupt endpoint is alive again, and that is where the recovery is
                            // announced below.
                            ctx.log("dwc2-svc: keyboard re-bound after re-enumeration - awaiting a report to confirm");
                            awaiting_report = true;
                            state = hid::KeyState::new(&ctx); // toggles and repeat start clean
                            state.tt_reset_at = keep_tt;
                            state.reenum_at = keep_re;
                            kbd = Some((nk, ndt, nsplt));
                        }
                        None => ctx.log("dwc2-svc: keyboard re-enumerated but did NOT re-bind - input stays dead"),
                    },
                    None => ctx.log("dwc2-svc: keyboard port re-enumeration FAILED - input stays dead"),
                }
                continue;
            }
            // NOTE: this poll deliberately does NOT stand the bulk IN down.
            //
            // It did for two commits, on the theory that a NAK-retrying bulk IN starved the keyboard's
            // split of bus time. That theory was refuted by its own test - the keyboard storms XACTERR
            // with the network completely idle - and the real cause was the start-split's MICROFRAME
            // PLACEMENT (see `chan::periodic_split_in`).
            //
            // Worse, the stand-down actively broke receive. This poll runs every 10 ms and `rx` re-arms
            // only when the client next asks, so halting here left the bulk IN unarmed nearly all the
            // time: the device's RX FIFO read empty, DHCP got no offer and ARP no reply, while transmit
            // carried on working and made it look like a network fault. A remedy for a cause that was
            // not there, with a cost that was.
            if hid::poll(&ctx, &m, &d, kt, *ksplt, k, &mut state, hub_multi_tt) {
                // A real report is proof the endpoint is healthy: the streak starts over.
                recoveries_in_a_row = 0;
                recovery_gave_up = false;
                tt_reset_at = None;
                if awaiting_report {
                    awaiting_report = false;
                    ctx.log("dwc2-svc: keyboard RECOVERED - reports are flowing again");
                }
                reports = reports.wrapping_add(1);
                if reports == 1 {
                    ctx.log("dwc2-svc: *** FIRST KEY REPORT FROM USERSPACE *** - type and it reaches the console");
                }
            }
            }
            seg_kbd = seg_kbd.wrapping_add(t_kbd.elapsed_ticks(&ctx));
            if last_beat.passed(&ctx, Budget::ms(HEARTBEAT_MS)) {
                last_beat = wait::Since::now(&ctx);
                // Report the busy counts as a RATIO against completed commands. A total says the
                // device is slow; a ratio says which stage is making it slow, which is the thing
                // that can be acted on.
                let (bc, bd, bs, cmds) = disk
                    .as_ref()
                    .map(|(d, _, _)| (d.busy_cbw, d.busy_data, d.busy_csw, d.commands))
                    .unwrap_or((0, 0, 0, 0));
                // Where the writes' time goes, stage by stage (`msc::Disk::w_cmds`).
                if let Some((d, _, _)) = disk.as_ref() {
                    let per = |us: u64| if d.w_cmds == 0 { 0 } else { us / d.w_cmds as u64 };
                    ctx.log_fmt(format_args!(
                        "dwc2-svc: disk writes - {}, each {} us command, {} us data, {} us status",
                        d.w_cmds, per(d.w_cbw_us), per(d.w_data_us), per(d.w_csw_us)));
                }
                let ms = (wait::ticks_per_10ms(&ctx) / 10).max(1);
                // THE DRIVER CHECKS ITS OWN HARDWARE, on its own heartbeat.
                //
                // This check used to run only inside the OP_NET_INFO handler - so it happened only
                // when a CLIENT asked. That makes recovery from a dead NIC depend on somebody else
                // still being interested in it, and the failure mode it recovers from is exactly the
                // one that makes clients give up. A driver owns its device; noticing that the device
                // has stopped answering is its job, not `net-stack`'s.
                if let Some((n, nt)) = nic.as_mut() {
                    net::health_check(&ctx, &m, &d, nt, n);
                }
                let ns = nic.as_ref().map(|(n, _)| {
                    let s = &n.stats;
                    (s.tx_ok, s.tx_fail, s.rx_bursts, s.rx_bytes, s.rx_frames, s.rx_bad, s.rx_hcint, s.rx_nohalt, s.bmsr, s.rx_fifo, s.int_sts,
                     n.tx_hcint, n.tx_nohalt, n.tx_fail_run, n.tx_nptxsts, n.tx_fifo_free,
                     s.rx_dropped, n.rxq_count as u32, s.rx_unicast, s.rx_bcast, s.rx_other,
                     s.rx_uni_arp, s.rx_uni_ipv4, s.rx_popped, s.rx_tglerr, s.reg_read_fails, s.chip_reinits,
                     s.rx_caught, s.rx_joined)
                }).unwrap_or((0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0));
                // RE-MEASURE ONCE, QUIET. The boot-time sweep runs while the console is saturated,
                // and a serial write is an un-preemptible syscall of ~9 ms per log line - which is
                // the mean it reported. One repeat on a settled system separates "the timer is slow"
                // from "the boot is loud".
                //
                // It lives HERE, beside the alive report, because that is code known to run: the
                // first attempt put it in the service's OTHER loop, which is only reached when there
                // is no keyboard and no disk - so on real hardware it was unreachable and printed
                // nothing, twice. The same mistake as putting an IRQ enable in a function with no
                // callers, and it cost two boots to notice.
                if !quiet_swept {
                    quiet_swept = true;
                    let per_us = (wait::ticks_per_10ms(&ctx) / 10_000).max(1);
                    for want_us in [125u64, 2000] {
                        let want = per_us.saturating_mul(want_us).max(1);
                        let (mut lo, mut hi, mut sum) = (u64::MAX, 0u64, 0u64);
                        for _ in 0..16 {
                            let t0 = wait::Since::now(&ctx);
                            // A sleep of `want` counter ticks, from the truncated per-us rate this
                            // measurement has always used. `gs::task::sleep_us` rounds the rate
                            // differently, which would change what is being measured.
                            gs::task::sleep_ticks(&ctx, want);
                            let d = t0.elapsed_ticks(&ctx);
                            lo = lo.min(d); hi = hi.max(d); sum += d;
                        }
                        ctx.log_fmt(format_args!(
                            "dwc2-svc: QUIET sleep {} us -> min {} us, mean {} us, MAX {} us",
                            want_us, lo / per_us, (sum / 16) / per_us, hi / per_us));
                    }
                }
                ctx.log_fmt(format_args!(
                    "dwc2-svc: alive - {} key ({} chars from reports, {} from auto-repeat), {} blocks, {} cmds; busy CBW {} DATA {} CSW {}; {} passes, serve {}ms kbd {}ms sleep {}ms",
                    reports, state.emitted_report, state.emitted_repeat, served, cmds, bc, bd, bs,
                    passes, seg_serve / ms, seg_kbd / ms, seg_sleep / ms));
                // The keyboard's poll outcomes get their own line too, for the same 256-byte reason.
                // This is the line that explains a silent keyboard: the service can be provably
                // healthy (pass count unchanged, still spending time in the poll) while the endpoint
                // answers nothing, and only the breakdown says which of "nothing" it is.
                ctx.log_fmt(format_args!(
                    "dwc2-svc: kbd polls - {} data, {} nak, {} nyet, {} stall, {} xacterr, {} SILENT (no halt), {} other (last {:#010x})",
                    state.n_data, state.n_nak, state.n_nyet, state.n_stall, state.n_xacterr,
                    state.n_silent, state.n_other, state.last_other));
                state.n_data = 0; state.n_nak = 0; state.n_nyet = 0; state.n_stall = 0;
                state.n_xacterr = 0; state.n_silent = 0; state.n_other = 0;

                // The net counters get their OWN line. Appending them to the line above pushed it past
                // the SDK's fixed 256-byte format buffer, so the tail - the value being measured - was
                // silently truncated away. An instrument that does not fit in the log is not an
                // instrument; this cost a boot.
                // The TX failure REASON, alongside the count. A count says a transmit failed; only
                // HCINT says whether the device refused it (NAK), the wire broke (XACTERR), or the
                // channel never halted - three faults with three different fixes, previously
                // indistinguishable from this log.
                ctx.log_fmt(format_args!(
                    // GNPTXSTS field order, because getting it wrong inverted a diagnosis: [15:0]
                    // is FIFO words free, [23:16] is REQUEST QUEUE entries free, [30:24] is the queue
                    // TOP. This printed bits 24+ labelled "qfree" and so reported 24 free entries when
                    // the true figure in [23:16] was ZERO - the register said the queue was exhausted
                    // and the log said it was healthy, which killed a correct hypothesis for a boot.
                    "dwc2-svc: net tx {}/{} fail (last HCINT=0x{:08x} nohalt {}, run {}, dev TX_FIFO_FREE {}, NPTXSTS=0x{:08x} qfree {} fifofree {}), rx {} bursts {} bytes {} frames {} unparsed, {} DROPPED, {} queued; {} caught by a transmit, {} frames joined across transfers",
                    ns.0, ns.1, ns.11, ns.12, ns.13, ns.15, ns.14,
                    (ns.14 >> 16) & 0xFF, ns.14 & 0xFFFF,
                    ns.2, ns.3, ns.4, ns.5, ns.16, ns.17, ns.27, ns.28));
                ctx.log_fmt(format_args!(
                    "dwc2-svc: net IN HCINT=0x{:08x} nohalt {} BMSR=0x{:04x} RX_FIFO=0x{:08x} INT_STS=0x{:08x}",
                    ns.6, ns.7, ns.8, ns.9, ns.10));
                // HOW THE RECEIVED FRAMES WERE ADDRESSED. A count of zero in the first column, with the
                // second climbing, is a port that receives broadcast and nothing else - which is a
                // device-filter fault, and reads identically to a network where no host answers.
                ctx.log_fmt(format_args!(
                    "dwc2-svc: net RX addressing - {} to us ({} ARP, {} IPv4), {} broadcast, {} other; {} frames PARSED, {} HANDED OUT, {} TOGGLE ERRORS, {} register reads FAILED, {} chip RESETS recovered",
                    ns.18, ns.21, ns.22, ns.19, ns.20, ns.4, ns.23, ns.24, ns.25, ns.26));
                // INTERRUPTS TAKEN vs FRAMES THEY YIELDED. A count of zero means the line is armed
                // but nothing is arriving, and receive is still whatever a client asks for - which
                // is the state this driver was in without anyone noticing. The count is of the ONE
                // USB vector, which the radio's bulk IN shares since R3b: it was labelled "net IRQ",
                // and on the R3b run 13033 radio interrupts read as a busy NIC with nothing to show.
                // The four reasons are the NIC's, asked on every interrupt whoever raised it.
                let r0 = nic.as_ref().map(|(n, _)| n.rx0).unwrap_or([0; 4]);
                ctx.log_fmt(format_args!(
                    "dwc2-svc: USB IRQ - {} interrupts (one vector, the NIC's and the radio's), {} slept on, {} net frames harvested; net receive empty because: {} not armed, {} still in flight, {} stalled, {} zero-length",
                    irq_count, irq_slept, irq_frames, r0[0], r0[1], r0[2], r0[3]));
                if let Some(r) = radio.as_ref() {
                    rtl::report(&ctx, r);
                }
            }
            // DO NOT SLEEP WHEN THERE WAS WORK. This is the whole of the throughput problem.
            //
            // The segment timing was unambiguous: five passes in nineteen seconds, of which 18.9 s
            // was SLEEP and 12 ms was serving. A `sleep(10ms)` was taking 3.8 SECONDS, and the
            // average grew across the run - 28 ms, then 33, then 44. The work was never slow; the
            // pass was.
            //
            // A sleep asks the scheduler for a MINIMUM, not a maximum. Under `selfcheck` this service
            // shares a core with everything driving it, so the wait to be rescheduled dwarfs the 10 ms
            // requested - and because `fs` sends one request and waits for the reply, every request
            // costs a whole pass and therefore a whole one of those waits. That is a throughput
            // ceiling of one request per reschedule, and it degrades exactly as the load that causes
            // it grows.
            //
            // So: if this pass served anything, go straight round again. A client is blocked waiting
            // for the next answer, and there is no reason to yield the core before giving it. Sleep
            // only when the pass found nothing to do, which is when the sleep is doing its actual job
            // of not busy-spinning an idle driver.
            // BLOCK ON THE ENDPOINT, do not sleep. An arriving request cannot wake a sleeping task.
            //
            // The previous fix - skip the sleep when the pass did work - was right and insufficient,
            // and the numbers said so: 25 passes, 13 served, 18.7 s of sleep across the 12 IDLE ones.
            // Roughly 1.5 s per `sleep(10ms)`.
            //
            // Those idle passes are the gap while `fs` is thinking between requests, and that is the
            // flaw: a task in `sleep` sleeps out its full duration no matter what arrives, so every
            // gap costs a whole scheduler-stretched sleep before the next request is even LOOKED at.
            // The sleep was not conserving CPU during a quiet moment - it was inserting one.
            //
            // `Irq::wait` blocks on the ENDPOINT: an arriving message wakes it immediately because
            // that wake is event-driven, and the deadline still provides the keyboard's poll cadence
            // when nothing arrives. Same idle behaviour, none of the latency.
            //
            // The message it returns must be SERVED, not dropped - the wait consumes. That is
            // the exact bug that made the keyboard report `0 USB IRQ(s)` on a boot where the kernel
            // had delivered the interrupt, and it is one `let _ =` away from happening again.

            // The radio's IN, once a pass: put back after the transfers this pass stood it aside for, and a
            // refused notice sent again. Before the block, so it is armed while the loop sleeps - which is
            // when frames arrive.
            if let Some(r) = radio.as_mut() {
                let _ = rtl::service(&ctx, &m, &d, r);
            }
            if served_this_pass == 0 {
                let t_sleep = wait::Since::now(&ctx);
                match irq.wait(&ctx, Budget::ms(period_ms)) {
                    Woke::Timeout => {}
                    Woke::Interrupt => {
                        usb_irq(&ctx, &irq, &m, &d, nic.as_mut(), radio.as_mut(), &mut irq_count, &mut irq_frames, &mut irq_slept);
                    }
                    Woke::Request(msg) => if let Some(bound_disk) = disk.as_mut() {
                        if !host_message(&ctx, &msg, &mut listed, &mut switch)
                        && dispatch(&ctx, &m, &d, Some(&mut *bound_disk), nic.as_mut(), radio.as_mut(), &msg, &mut capless) {
                            served = served.wrapping_add(1);
                        }
                    } else {
                        // No disk: ANSWER anyway. Dropping it here is what hung `block-driver` before
                        // its first log line, and `fs` behind it. Routed by op, so a net or radio
                        // request gets its own answer and only a block request the no-disk one.
                        if !host_message(&ctx, &msg, &mut listed, &mut switch)
                        && !dispatch(&ctx, &m, &d, None, nic.as_mut(), radio.as_mut(), &msg, &mut capless) {
                            answer_no_disk(&ctx, &mut capless);
                        }
                    }
                }
                seg_sleep = seg_sleep.wrapping_add(t_sleep.elapsed_ticks(&ctx));
            }
        }
    }

    // Said once: a request with no reply capability (`answer_ungranted`).
    let mut capless = false;
    loop {
        // Block until something arrives, with a deadline so the report still lands on a quiet
        // machine. A service that only speaks when the hardware speaks cannot report that the
        // hardware is silent - which is the single most interesting outcome here.
        //
        // COUNT WHAT THIS RETURNS. It was `let _ = ...`, and `recv_timeout` does not peek - it
        // CONSUMES the message. So the one interrupt that arrived was received here and thrown away,
        // the drain below then found an empty queue, and the service reported `0 USB IRQ(s)` on a
        // boot where the kernel's own `deliver() vector=0x29` line proves the interrupt had been
        // delivered. A discarded return value, reporting the opposite of what happened.
        let mut first = Some(irq.wait(&ctx, Budget::ms(REPORT_MS)));

        let mut drained = 0u32;
        loop {
            // Bounded BEFORE taking: a message taken and then dropped at the bound took its reply
            // capability with it, and its sender waited out its whole deadline (the block drain above).
            if drained >= MSG_DRAIN_MAX {
                ctx.log("dwc2-svc: message drain hit its bound - a sender is enqueuing as fast as we retire (storm?)");
                break;
            }
            let woke = match first.take() {
                Some(Woke::Timeout) => break,
                Some(w) => w,
                None => match irq.take(&ctx) { Some(w) => w, None => break },
            };
            drained += 1;
            msgs = msgs.wrapping_add(1);
            if let Woke::Request(m) = woke {
                // A REQUEST, which this loop has no hardware to serve: answered, not dropped.
                answer_ungranted(&ctx, &m, &mut capless);
            } else {
                irqs = irqs.wrapping_add(1);
                if !first_logged {
                    first_logged = true;
                    // THE LINE THIS SERVICE EXISTS TO PRINT.
                    ctx.log("dwc2-svc: *** USB INTERRUPT DELIVERED TO USERSPACE *** - arm32 device IRQ routing works");
                }
                // THROTTLED RE-ARM: sleep, THEN unmask.
                //
                // Not unmasking at all proved DELIVERY (one interrupt, `*** DELIVERED ***`). It could
                // not prove REPEAT delivery, and Phase 3 rests on repeat: a driver that receives one
                // interrupt and never another is no driver. So the count has to climb.
                //
                // Unmasking IMMEDIATELY is what wedged core 0 three boots ago. DWC2's line is
                // level-triggered and stays asserted until the DEVICE condition is cleared; a skeleton
                // clears nothing, so an instant unmask re-asserts inside the handler and the core never
                // leaves it. The sleep is what makes the difference - the task is BLOCKED, not
                // spinning, so the core is free and the rate is bounded to one interrupt per
                // REARM_MS by construction rather than by hope.
                //
                // A real driver will not need this: it earns its unmask by servicing the device, which
                // deasserts the line. This is the cheapest way to ask "can it happen twice?" without
                // writing the driver first.
                gs::task::sleep_ms(&ctx, REARM_MS);
                irq.rearm(&ctx);

                // (Retained for the record - the reasoning that made the previous build a proof of
                // delivery rather than a livelock.)
                // DO NOT UNMASK IMMEDIATELY. This is the whole difference between a proof and a livelock.
                //
                // The first version unmasked here, reasoning that the count would then "climb fast".
                // It does not climb - it livelocks. DWC2's interrupt is LEVEL-triggered: it stays
                // asserted until the DEVICE condition is cleared, and a skeleton that drives nothing
                // clears nothing. So unmask re-asserts instantly, the core re-enters the handler, and
                // core 0 makes no forward progress at all:
                //
                //   KERNEL PANIC: LIVENESS WEDGE: core 0 made NO progress for 10007781 ticks;
                //                 last running task slot 8; detected by core 3.
                //
                // The watchdog was right and the design was wrong. A real driver earns its unmask by
                // servicing the device first; this one has not earned it.
                //
                // Leaving the line masked costs nothing HERE, because one delivered interrupt is the
                // entire question: it proves the arm32 route reaches userspace. Counting to a hundred
                // would prove nothing further and cost the machine.
            }
        }

        if last_report.passed(&ctx, Budget::ms(REPORT_MS)) {
            last_report = wait::Since::now(&ctx);
            // Report BOTH counts, because they answer different questions: `irqs` says the routing
            // works, `msgs` says whether anything else is arriving on this endpoint. Zero irqs with
            // nonzero msgs would mean the endpoint is live and the ROUTE is not - a different fault
            // from silence, and one that silence alone could not distinguish.
            // Say what the number MEANS, not just what it is. The question this build exists to
            // answer is whether interrupts arrive more than once, and a reader should not have to
            // diff two log lines to find out.
            let verdict = if irqs >= 2 {
                "REPEAT DELIVERY WORKS"
            } else if irqs == 1 {
                "one only so far - not yet repeat"
            } else {
                "none yet"
            };
            ctx.log_fmt(format_args!(
                "dwc2-svc: alive - {} USB IRQ(s), {} message(s) total ({})", irqs, msgs, verdict));
        }
    }
}
