// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a USB host gave away of one device it bound: a capability to that device, and to whom.
//!
//! The one place it is made and ended (`docs/usb-device-capability-design.md`). A device has one driver: giving it again
//! ends what the last one held, and a device that leaves takes its driver's capability with it.
use gs::cap::{self, Cap};
use gs::driver::bus::wire;
use gs::ipc::Message;
use gs::ServiceContext;

/// One device's capability and its driver's endpoint; neither, until its driver was started.
#[derive(Clone, Copy)]
pub struct Grant {
    res: Option<u64>,
    driver: Option<Cap>,
}

impl Grant {
    pub const NONE: Grant = Grant { res: None, driver: None };

    /// Did a message the kernel stamped `badge` come through this capability, from a holder that may use it?
    pub fn is(&self, badge: (u64, u8)) -> bool {
        self.res == Some(badge.0) && badge.1 & cap::WRITE != 0
    }

    /// Has it a driver to tell things?
    pub fn driven(&self) -> bool { self.driver.is_some() }

    /// End it: every use of the capability is refused from here, and the driver is told nothing more.
    pub fn end(&mut self, ctx: &ServiceContext, host: &str) {
        if let Some(id) = self.res.take() {
            if !gs::resource::revoke(ctx, id) { ctx.log_fmt(format_args!("{}: a device's capability could not be revoked", host)); }
        }
        if let Some(c) = self.driver.take() { cap::remove(ctx, c); }
    }

    /// Give the device to `driver`, ending what the last one held. True when `driver` is kept; the caller gives it back otherwise.
    pub fn give(&mut self, ctx: &ServiceContext, host: &str, driver: Cap, (vid, pid): (u16, u16)) -> bool {
        self.end(ctx, host);
        let mut note = [0u8; 16];
        let name = &host.as_bytes()[..host.len().min(15)];
        note[0] = wire::NOTE_DEVICE;
        note[1..1 + name.len()].copy_from_slice(name);
        let note = Message::from_bytes(&note[..1 + name.len()]);
        // Sending a capability waits for room in the receiver's queue, and a driver that never receives must not hold
        // this host. So the note goes once without waiting first, and carries nothing.
        if gs::ipc::try_send_to(ctx, driver, &note).is_err() {
            ctx.log_fmt(format_args!("{}: the driver of {:04x}:{:04x} could not be given its device - its queue is full, or it is gone", host, vid, pid));
            return false;
        }
        let (id, device) = match gs::resource::mint(ctx, cap::WRITE | cap::GRANT) {
            Ok(x) => x,
            Err(e) => {
                ctx.log_fmt(format_args!("{}: no capability could be made for {:04x}:{:04x} ({:?}) - its driver has no device", host, vid, pid, e));
                return false;
            }
        };
        self.res = Some(id);
        if let Err(e) = gs::ipc::send_granting(ctx, driver, device, &note) {
            cap::remove(ctx, device);
            self.end(ctx, host);
            ctx.log_fmt(format_args!("{}: the driver of {:04x}:{:04x} could not be given its device ({:?})", host, vid, pid, e));
            return false;
        }
        self.driver = Some(driver);
        ctx.log_fmt(format_args!("{}: {:04x}:{:04x} given to its driver, and to nobody else", host, vid, pid));
        true
    }

    /// Tell the driver something, never waiting. True when it was told. A driver that is gone is forgotten here, so a host that
    /// keeps trying sends nothing to a dead one; the supervisor starts the next, which is given the device afresh.
    pub fn tell(&mut self, ctx: &ServiceContext, note: u8) -> bool {
        let Some(c) = self.driver else { return false };
        match gs::ipc::try_send_to(ctx, c, &Message::from_bytes(&[note])) {
            Ok(()) => true,
            Err(e) => {
                if e != gs::Error::Busy { cap::remove(ctx, c); self.driver = None; }
                false
            }
        }
    }
}

/// Answer a request sent without a device's capability: it is no driver's, and has no device.
/// `said` is the host's, so that it is said once.
pub fn refuse(ctx: &ServiceContext, host: &str, op: u8, reply: Option<Cap>, said: &mut bool) {
    if !core::mem::replace(said, true) {
        ctx.log_fmt(format_args!("{}: refused a USB request from a program that was given no device (said once)", host));
    }
    let Some(reply) = reply else { return };
    // `wire::OP_SYNC` is never answered.
    if op == wire::OP_SYNC { cap::remove(ctx, reply); return; }
    let _ = gs::ipc::reply(ctx, reply, &Message::from_bytes(&[op, wire::ST_NO_DEVICE]));
}
