// SPDX-License-Identifier: MIT OR Apache-2.0
//! `bus` - a device a driver reaches through the host of the bus it is on, not through registers of its own.
//!
//! A USB device has no register window and no DMA arena a driver could be granted: its host controller owns both,
//! and talks to every device on its bus. So a USB device's driver is the host's CLIENT. The host binds the device
//! (`xhci` and `dwc2` for one device each that they do not drive themselves, `ehci` for eight), the supervisor starts the driver
//! the device's VID:PID names with that host as its peer, and the driver asks the host for the device's transfers:
//! who it is, control transfers on its default endpoint, and its bulk and interrupt endpoints. That conversation is
//! `godspeed_sdk::usbfn`; this module is it in the one shape a driver should use.
//!
//! **A bus, not a class.** Nothing here knows what the device is - a radio, a serial adapter, a sensor - any more
//! than `registers` knows what a register does. It moves transfers, and the device's meaning is its driver's
//! (`docs/driver-library.md`, "What belongs here").
//!
//! What a host answers is narrow on purpose: the device it bound for this driver, and nothing else on the bus.
//!
//! **Two ways to reach the host, and a driver need not know which it has.** `ehci` gives its driver a capability to the
//! device itself, stamped by the kernel on every request, and answers nobody without one: the driver has no way to name
//! another device, or the host. `xhci` and `dwc2` are still their driver's peer (`docs/usb-device-capability-design.md`).

use core::cell::{Cell, RefCell};

use godspeed_sdk::capability::CapHandle;
use godspeed_sdk::service_context::ReqOutcome;
use godspeed_sdk::{Message, ServiceContext};

use crate::resource::{self, Held};

pub use godspeed_sdk::usbfn as wire;

/// The hosts that bind a device for a driver of its own. A driver is given exactly one of them as its peer, so
/// trying each in turn finds the one it was given: the one it holds a capability to, else the one it may reacquire
/// by name (`UsbDevice::granted`).
const HOSTS: [&str; 4] = ["xhci", "dwc2", "ehci", "ehci2"];
/// The bound on one request to the host. A control transfer takes milliseconds; a host retrying a device that does
/// not answer can use up this bound, so a request that is not answered in it means the device is not answering.
const HOST_SECS: i64 = 2;
/// How long a driver waits at its start for the host to give it its device. The supervisor asks the host to as soon as
/// it has started the driver.
const GRANT_SECS: i64 = 5;
/// How many of the host's notices may arrive in place of an answer before that is said rather than chased
/// (`wire::OP_SYNC`).
const SYNC_MAX: u32 = 8;

/// Why a transfer did not happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UsbError {
    /// The host has no device bound for this driver: unplugged, or not enumerated yet.
    NoDevice,
    /// The host tried, and the device or the bus did not complete it.
    Failed,
    /// The request was not one the host takes: too long, an endpoint the device does not have, or empty.
    BadRequest,
    /// The host itself did not answer, or answered something that was not this protocol.
    Host(crate::Error),
}

impl UsbError {
    /// A sentence for a log line.
    pub fn as_str(&self) -> &'static str {
        match self {
            UsbError::NoDevice => "the host has no device bound for this driver",
            UsbError::Failed => "the device or the bus did not complete the transfer",
            UsbError::BadRequest => "the host refused the request as malformed",
            UsbError::Host(e) => e.as_str(),
        }
    }
}

/// Where the host says the bound device is, from a host that says (`wire::INFO_WHERE_AT`): for a driver's
/// report of its hardware, never to address it by - the host does that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// The root port it is on, from 1.
    pub root: u8,
    /// The hub port it is behind, or 0 when it is on the root port itself. Behind a second hub plugged into the first, that
    /// hub's port is in the upper four bits and the first's in the lower.
    pub hub: u8,
    /// The host's slot for it (`xhci`), or its USB address (`ehci`).
    pub slot: u8,
    /// Its bulk IN endpoint's address, or 0 when it has none; and that endpoint's packet size.
    pub in_addr: u8,
    pub in_mps: u16,
    /// Its bulk OUT endpoints' addresses, in the order `bulk_out` counts them: the first `n_out`.
    pub outs: [u8; 4],
    pub n_out: u8,
}

/// Who the bound device is, as its host enumerated it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bound {
    pub vid: u16,
    pub pid: u16,
    /// Which binding of it this is: the same device bound again (a replug) has a different one.
    pub gen: u32,
}

/// The device this driver was started for, reached through its host.
pub struct UsbDevice<'a> {
    ctx: &'a ServiceContext,
    host: &'static str,
    /// The device's own capability, from a host that gives one.
    cap: Option<CapHandle>,
    /// The last request's number, so its answer is told from one to a request given up on; and that one, while owed.
    tag: Cell<u8>,
    owed: Cell<Option<[u8; 2]>>,
    held: RefCell<Held>,
    /// `wire::NOTE_BULK_IN` came while an answer was awaited.
    noted: Cell<bool>,
}

/// An answer: the message, and where `[op, status, ...]` starts in it.
struct Answer(Message, usize);

impl Answer {
    fn bytes(&self) -> &[u8] { self.0.payload_bytes().get(self.1..).unwrap_or(&[]) }
}

impl<'a> UsbDevice<'a> {
    /// The device this driver was started for, or `None` when it was given none - it was not started for a USB device,
    /// or its host did not give it one within 5 seconds. Call it first: what other messages come while it waits are
    /// kept for [`take_held`](UsbDevice::take_held).
    ///
    /// Where the host is this driver's peer, that is how the device is reached. A host spawned after this driver is named but not yet wired, so one this driver may REACQUIRE by
    /// name is taken next. The kernel mints a capability by name only for a peer this driver was spawned with (or for
    /// a holder of `ACQUIRE_ANY`), so this reaches no host the driver was not given, and widens nothing.
    pub fn granted(ctx: &'a ServiceContext) -> Option<UsbDevice<'a>> {
        HOSTS.iter().copied().find(|h| crate::ipc::peer(ctx, h).is_some())
            .or_else(|| HOSTS.iter().copied().find(|h| crate::cap::reacquire(ctx, h)))
            .map(|host| UsbDevice::over(ctx, host, None, Held::new()))
            .or_else(|| UsbDevice::given(ctx))
    }

    fn over(ctx: &'a ServiceContext, host: &'static str, cap: Option<CapHandle>, held: Held) -> UsbDevice<'a> {
        UsbDevice { ctx, host, cap, tag: Cell::new(0), owed: Cell::new(None), held: RefCell::new(held), noted: Cell::new(false) }
    }

    /// Wait for the host's `wire::NOTE_DEVICE`, which carries the device's capability.
    fn given(ctx: &'a ServiceContext) -> Option<UsbDevice<'a>> {
        let mut held = Held::new();
        let t0 = ctx.epoch_secs_monotonic();
        loop {
            let left = GRANT_SECS - (ctx.epoch_secs_monotonic() - t0);
            if left <= 0 { return None; }
            let Some(m) = crate::ipc::recv_within(ctx, left) else { continue };
            let p = m.payload_bytes();
            if p.first() != Some(&wire::NOTE_DEVICE) {
                if !held.put(ctx, crate::ipc::Request::of(ctx, m)) { ctx.log("usb device: a message that came before the device had no room, and is lost"); }
                continue;
            }
            // Without a capability it is the host asking whether there is room.
            let Some(cap) = crate::ipc::take_sent_cap(ctx) else { continue };
            // The name is for the log: the device is reached through the capability. So a host newer than this library, whose name
            // is not in the list, gives a device like any other - what decides is whether a device answers, below.
            let host = HOSTS.iter().copied().find(|h| h.as_bytes() == &p[1..]).unwrap_or("a USB host");
            // Whoever may send to this driver can send such a note. It cannot carry a capability to a device: the kernel
            // lets nobody but the maker of one pass it on. It can carry a useless one, so it is TRIED before it is taken, and
            // taken only when a device answers. A host that was slow is asked once more: its answer is what is wanted.
            let dev = UsbDevice::over(ctx, host, Some(cap.handle()), held);
            let answer = match dev.info() {
                Err(UsbError::Host(crate::Error::OutcomeUnknown)) => dev.info(),
                a => a,
            };
            match answer {
                Ok(_) => return Some(dev),
                Err(e) => {
                    crate::cap::remove(ctx, cap);
                    ctx.log_fmt(format_args!("usb device: this driver was sent a capability no device answered through ({}) - dropped", e.as_str()));
                    held = dev.held.into_inner();
                }
            }
        }
    }

    /// A message that was not for this library, taken while it waited for the host: a client's request, which only you
    /// can answer. A driver that serves others asks this after its own calls, before it receives. The host's own
    /// `wire::NOTE_BULK_IN` is among them, once however often it came ([`notify_bulk_in`](UsbDevice::notify_bulk_in)).
    pub fn take_held(&self) -> Option<crate::ipc::Request> {
        if self.noted.take() {
            return Some(crate::ipc::Request { msg: Message::from_bytes(&[wire::NOTE_BULK_IN]), reply: None, controls: false, badge: None });
        }
        self.held.borrow_mut().take()
    }

    /// The host's name, for a log line.
    pub fn host(&self) -> &'static str {
        self.host
    }

    /// Who the bound device is (`wire::OP_INFO`).
    pub fn info(&self) -> Result<Bound, UsbError> {
        let r = self.ask(&[wire::OP_INFO])?;
        let p = r.bytes();
        status(p, wire::OP_INFO)?;
        if p.len() < wire::INFO_GEN_AT + 4 {
            return Err(UsbError::Host(crate::Error::Malformed));
        }
        Ok(Bound {
            vid: u16::from_le_bytes([p[2], p[3]]),
            pid: u16::from_le_bytes([p[4], p[5]]),
            gen: u32::from_le_bytes([p[6], p[7], p[8], p[9]]),
        })
    }

    /// Where the host says the device is, or `None` from a host that does not say, or did not answer.
    pub fn place(&self) -> Option<Place> {
        let r = self.ask(&[wire::OP_INFO]).ok()?;
        let p = r.bytes();
        let w = wire::INFO_WHERE_AT;
        if status(p, wire::OP_INFO).is_err() || p.len() < w + 7 {
            return None;
        }
        let n_out = (p[w + 6] as usize).min(4).min(p.len() - (w + 7));
        let mut outs = [0u8; 4];
        outs[..n_out].copy_from_slice(&p[w + 7..w + 7 + n_out]);
        Some(Place {
            root: p[w], hub: p[w + 1], slot: p[w + 2], in_addr: p[w + 3],
            in_mps: u16::from_le_bytes([p[w + 4], p[w + 5]]), outs, n_out: n_out as u8,
        })
    }

    /// One control transfer IN on the default endpoint: `setup` is the 8-byte setup packet as USB defines it, and
    /// what the device returned is copied into `out`. How many bytes it returned. The setup packet asks for at most
    /// `wire::CONTROL_MAX` bytes, or `wire::CONTROL_IN_MAX` on `ehci`; more is `BadRequest`.
    pub fn control_in(&self, setup: [u8; 8], out: &mut [u8]) -> Result<usize, UsbError> {
        let mut req = [0u8; 9];
        req[0] = wire::OP_CONTROL;
        req[1..9].copy_from_slice(&setup);
        let r = self.ask(&req)?;
        let p = r.bytes();
        status(p, wire::OP_CONTROL)?;
        let n = (p.len() - 2).min(out.len());
        out[..n].copy_from_slice(&p[2..2 + n]);
        Ok(n)
    }

    /// One control transfer OUT on the default endpoint, with `data` as its data stage (at most
    /// `wire::CONTROL_MAX` bytes; the setup packet's length field is the caller's to set to match).
    pub fn control_out(&self, setup: [u8; 8], data: &[u8]) -> Result<(), UsbError> {
        self.control_out_as(wire::OP_CONTROL, setup, data)
    }

    /// `control_out`, attempted exactly once: the host does not retry it. For a write whose effect a second attempt
    /// would repeat - a device that acts on the first copy and NAKs the rest (`wire::OP_CONTROL_ONCE`).
    pub fn control_out_once(&self, setup: [u8; 8], data: &[u8]) -> Result<(), UsbError> {
        self.control_out_as(wire::OP_CONTROL_ONCE, setup, data)
    }

    fn control_out_as(&self, op: u8, setup: [u8; 8], data: &[u8]) -> Result<(), UsbError> {
        if data.len() > wire::CONTROL_MAX {
            return Err(UsbError::BadRequest);
        }
        let mut req = [0u8; 9 + wire::CONTROL_MAX];
        req[0] = op;
        req[1..9].copy_from_slice(&setup);
        req[9..9 + data.len()].copy_from_slice(data);
        let r = self.ask(&req[..9 + data.len()])?;
        status(r.bytes(), op)
    }

    /// Tell the host this device has stopped answering and needs unplugging and plugging back (`wire::OP_REPLUG`). On
    /// `Ok` the host does what it can and reports the device gone, so this driver is stopped, and a fresh one is started
    /// when the device is bound again. `Failed` is a host that has done what it may; `BadRequest` one that does not take
    /// it (`xhci`, `ehci`).
    pub fn replug(&self) -> Result<(), UsbError> {
        let r = self.ask(&[wire::OP_REPLUG])?;
        status(r.bytes(), wire::OP_REPLUG)
    }

    /// One bulk OUT transfer to the device's `out`th bulk OUT endpoint, counted in the order its configuration
    /// descriptor lists them, from 0. At most `wire::BULK_OUT_MAX` bytes.
    pub fn bulk_out(&self, out: u8, data: &[u8]) -> Result<(), UsbError> {
        if data.is_empty() || data.len() > wire::BULK_OUT_MAX {
            return Err(UsbError::BadRequest);
        }
        let mut req = [0u8; 2 + wire::BULK_OUT_MAX];
        req[0] = wire::OP_BULK_OUT;
        req[1] = out;
        req[2..2 + data.len()].copy_from_slice(data);
        let r = self.ask(&req[..2 + data.len()])?;
        status(r.bytes(), wire::OP_BULK_OUT)
    }

    /// The bulk IN transfer the host holds from the device, copied into `out`: how many bytes, 0 when it holds
    /// none. The host keeps one IN armed and arms it again as each is collected, so the first call is what starts
    /// receiving; it sends `wire::NOTE_BULK_IN` when one is held, for a driver that waits rather than asks (`xhci`,
    /// `dwc2`). `ehci` holds nothing and sends no notice unless it was asked to ([`notify_bulk_in`](UsbDevice::notify_bulk_in)):
    /// each call waits up to 20 ms for the device and returns what came, so a driver there asks again.
    pub fn bulk_in(&self, out: &mut [u8]) -> Result<usize, UsbError> {
        self.transfer_in(wire::OP_BULK_IN, out)
    }

    /// Be told when the device has sent something on its bulk IN endpoint, instead of asking: from here [`bulk_in`](UsbDevice::bulk_in)
    /// answers at once on every host, and `wire::NOTE_BULK_IN` arrives as a message when a transfer is held. Collect until it returns 0.
    /// A note can come while this library waits for an answer, and is then given by [`take_held`](UsbDevice::take_held).
    pub fn notify_bulk_in(&self) -> Result<(), UsbError> {
        if self.cap.is_none() { return Ok(()); } // `xhci` and `dwc2` always tell
        let r = self.ask(&[wire::OP_BULK_NOTIFY])?;
        status(r.bytes(), wire::OP_BULK_NOTIFY)
    }

    /// What the device's first interrupt IN endpoint has sent, copied into `out`: how many bytes, 0 when it has nothing to say. For
    /// events a device reports when they happen, such as a Bluetooth adapter's. Each call waits up to 20 ms for the device, which keeps
    /// what it has until it is asked, so ask again rather than waiting to be told. Only `ehci` does it: `xhci` and `dwc2` answer
    /// `BadRequest`. `Failed` also where the device has no such endpoint.
    pub fn interrupt_in(&self, out: &mut [u8]) -> Result<usize, UsbError> {
        self.transfer_in(wire::OP_INTERRUPT_IN, out)
    }

    /// Start a stream: put `interface` in the `setting` in which it sends on its isochronous IN endpoint `ep`, and have the host collect it. `packet` is
    /// that endpoint's `wMaxPacketSize` as its descriptor writes it. This is how a camera sends pictures: a packet in every microframe, and none
    /// sent twice. Collect with [`stream_in`](UsbDevice::stream_in) every 10 to 20 ms, and stop with [`stream_stop`](UsbDevice::stream_stop); **a
    /// stream nobody has collected from for 2 seconds is stopped by the host, and the device sends nothing more**, so a driver that dies leaves no
    /// camera on. `Failed`: the host carries another device's stream, or the device did not take the setting. `BadRequest`: the packets
    /// of a microframe are more than 2048 bytes together, which the host cannot hold for long enough. Only `ehci` does it, for a high-speed device.
    pub fn stream_start(&self, interface: u8, setting: u8, ep: u8, packet: u16) -> Result<(), UsbError> {
        let [lo, hi] = packet.to_le_bytes();
        let r = self.ask(&[wire::OP_STREAM_START, interface, setting, ep, lo, hi])?;
        status(r.bytes(), wire::OP_STREAM_START)
    }

    /// What the stream has sent since the last call. `buf` has room for it, best 64 KiB ([`attach::MAX`](crate::attach::MAX)), and must hold at least one
    /// millisecond of the stream: 8 microframes' packets and 2 bytes for each. Nothing yet is no packets and no error.
    pub fn stream_in<'b>(&self, buf: &'b mut [u8]) -> Result<Streamed<'b>, UsbError> {
        let Some(cap) = self.cap else { return Err(UsbError::BadRequest) };
        let tag = self.tag.get().wrapping_add(1);
        self.tag.set(tag);
        let mut said = [0u8; 11];
        let (n, got) = crate::attach::invoke(self.ctx, crate::cap::Cap(cap), crate::cap::WRITE, &[tag, wire::OP_STREAM_IN], &mut said, &[], buf, HOST_SECS)
            .map_err(|e| if e == crate::Error::Revoked { UsbError::NoDevice } else { UsbError::Host(e) })?;
        let p = said[..n].get(1..).unwrap_or(&[]);
        status(p, wire::OP_STREAM_IN)?;
        let word = |at: usize| p.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes);
        let (Some(lost), Some(damaged)) = (word(2), word(6)) else { return Err(UsbError::Host(crate::Error::Malformed)) };
        Ok(Streamed { lost, damaged, bytes: &buf[..got] })
    }

    /// Stop the stream: the interface goes back to its first setting, in which it sends nothing.
    pub fn stream_stop(&self) -> Result<(), UsbError> {
        let r = self.ask(&[wire::OP_STREAM_STOP])?;
        status(r.bytes(), wire::OP_STREAM_STOP)
    }

    fn transfer_in(&self, op: u8, out: &mut [u8]) -> Result<usize, UsbError> {
        let r = self.ask(&[op])?;
        let p = r.bytes();
        status(p, op)?;
        let n = (p.len() - 2).min(out.len());
        out[..n].copy_from_slice(&p[2..2 + n]);
        Ok(n)
    }

    /// One request, bounded. A notice the host sent in place of the answer is named back with `OP_SYNC`, so the
    /// answer still on its way is the one returned and nothing is left owed (`wire::OP_SYNC`).
    #[inline(never)]
    fn ask(&self, body: &[u8]) -> Result<Answer, UsbError> {
        if let Some(cap) = self.cap { return self.ask_through(cap, body); }
        let ask = |m: &[u8]| crate::call::request_within(self.ctx, self.host, &Message::from_bytes(m), HOST_SECS)
            .map_err(UsbError::Host);
        let mut r = ask(body)?;
        let mut syncs = 0u32;
        while let Some(&note) = r.payload_bytes().first().filter(|&&b| b == wire::NOTE_BULK_IN || b == wire::NOTE_RADIO) {
            if syncs == SYNC_MAX {
                return Err(UsbError::Host(crate::Error::Malformed));
            }
            syncs += 1;
            r = ask(&[wire::OP_SYNC, note])?;
        }
        Ok(Answer(r, 0))
    }

    /// One request through the device's own capability, bounded.
    #[inline(never)]
    fn ask_through(&self, cap: CapHandle, body: &[u8]) -> Result<Answer, UsbError> {
        let ctx = self.ctx;
        let op = body.first().copied().unwrap_or(0);
        let tag = self.tag.get().wrapping_add(1);
        self.tag.set(tag);
        let mut req = Message::from_bytes(&[tag]);
        let n = body.len().min(req.payload.len() - 1);
        req.payload[1..1 + n].copy_from_slice(&body[..n]);
        req.payload_len = 1 + n;
        resource::send(ctx, cap, crate::cap::WRITE, &req).map_err(|e| match e {
            // The host took the device back, or is gone: either way this driver has none.
            crate::Error::Revoked => UsbError::NoDevice,
            e => UsbError::Host(e),
        })?;
        loop {
            // Asked before receiving, so a client's request is left in the queue rather than taken and lost.
            if self.held.borrow().full() { self.owed.set(Some([tag, op])); return Err(UsbError::Host(crate::Error::OutcomeUnknown)); }
            match ctx.recv_abortable_deadline(HOST_SECS) {
                ReqOutcome::Reply(m) => {
                    // The host's answers and notes carry no capability. One that does is a client's request, whatever its bytes say,
                    // and is held with its capability: left behind, that would be taken for the next message's.
                    let r = crate::ipc::Request::of(ctx, m);
                    if r.reply.is_some() || r.badge.is_some() { self.held.borrow_mut().put(ctx, r); continue; }
                    let m = r.msg;
                    let head = m.payload_bytes().get(..2);
                    if head == Some(&[tag, op]) { return Ok(Answer(m, 1)); }
                    // The answer to a request this driver gave up on.
                    if self.owed.get().is_some_and(|o| head == Some(&o)) { self.owed.set(None); continue; }
                    if m.payload_bytes() == [wire::NOTE_BULK_IN] { self.noted.set(true); continue; }
                    self.held.borrow_mut().put(ctx, crate::ipc::Request { msg: m, ..r });
                }
                ReqOutcome::Aborted | ReqOutcome::Timeout => {
                    self.owed.set(Some([tag, op]));
                    return Err(UsbError::Host(crate::Error::OutcomeUnknown));
                }
            }
        }
    }
}

/// What a stream sent ([`UsbDevice::stream_in`]).
pub struct Streamed<'b> {
    /// Packets that were not collected in time, and packets the bus damaged. A picture they belong to is not whole.
    pub lost: u32,
    pub damaged: u32,
    bytes: &'b [u8],
}

impl<'b> Streamed<'b> {
    /// The packets, in the order they came.
    pub fn packets(&self) -> impl Iterator<Item = &'b [u8]> + 'b {
        let mut rest = self.bytes;
        core::iter::from_fn(move || {
            let (head, more) = rest.split_first_chunk::<2>()?;
            let (packet, more) = more.split_at_checked(u16::from_le_bytes(*head) as usize)?;
            rest = more;
            Some(packet)
        })
    }
}

/// The host's status for `op`, as an error where it is not `ST_OK`.
fn status(p: &[u8], op: u8) -> Result<(), UsbError> {
    match (p.first().copied(), p.get(1).copied()) {
        (Some(o), Some(wire::ST_OK)) if o == op => Ok(()),
        (Some(o), Some(wire::ST_NO_DEVICE)) if o == op => Err(UsbError::NoDevice),
        (Some(o), Some(wire::ST_FAILED)) if o == op => Err(UsbError::Failed),
        (Some(o), Some(wire::ST_BAD_REQUEST)) if o == op => Err(UsbError::BadRequest),
        _ => Err(UsbError::Host(crate::Error::Malformed)),
    }
}
