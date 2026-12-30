// SPDX-License-Identifier: GPL-2.0-only
//! The places a call's attachment waits in (CLAUDE.md 8.5, `docs/attachment-design.md`).
//!
//! A `Call` may carry up to [`ATTACH_MAX`] bytes beside its message, each way. The kernel copies them into a PLACE, one of
//! [`PLACES`] fixed at build, and out of it. This file decides who may touch a place and when; it holds no byte of one and
//! copies nothing (`memory/attach.rs` does, given a [`Claim`] made here).
//!
//! The rules, each held by this file alone:
//! - A place belongs to one call, named by the endpoint the call awaits on and the call's number.
//! - One program at a time holds the claim to it. A call that ends while somebody copies leaves the place taken until that
//!   copy is over, so a place is never given to another call with a copy into it still running.
//! - What was sent can be read up to its length, and an answer is written from its start without gaps, so nobody is ever
//!   shown bytes an earlier call left behind. A place is therefore never cleared.
//! - A dead task's calls and claims are given back when no core runs it any more ([`task_gone`]).

use super::message::IpcError;
use crate::smp::SpinLock;

/// The most bytes one attachment carries.
pub const ATTACH_MAX: usize = 64 * 1024;

/// Places for the whole machine. A task has one call in flight, so it holds at most one.
pub const PLACES: usize = 8;

#[derive(Clone, Copy)]
struct Place {
    /// The task whose call this is, by slot. `None`: free.
    owner: Option<usize>,
    /// The call: the endpoint it awaits on and its number. 0 until the request is about to leave.
    ep: u64,
    call: u32,
    /// Bytes sent with the request, room the caller has for an answer, and how much of an answer has been written.
    sent: usize,
    room: usize,
    answered: usize,
    /// The task copying in or out right now.
    user: Option<usize>,
    /// The call is over and its place waits only for `user`.
    ended: bool,
}

const FREE: Place = Place { owner: None, ep: 0, call: 0, sent: 0, room: 0, answered: 0, user: None, ended: false };

static TABLE: SpinLock<[Place; PLACES]> = SpinLock::new([FREE; PLACES]);

/// Which half of an attachment the program that was asked wants.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Half {
    /// What came with the request.
    Sent,
    /// What goes back with the reply.
    Answer,
}

/// The right to copy `len` bytes at `off` of one place, held by one task. Only this file makes one, it cannot be copied, and it
/// must be given back with [`Claim::done`] - or is, when its holder dies.
#[derive(Debug)]
pub struct Claim {
    place: usize,
    off: usize,
    len: usize,
    /// How much of the answer is there once this copy is made. `None` for a copy out.
    makes: Option<usize>,
}

impl Claim {
    pub fn place(&self) -> usize { self.place }
    pub fn off(&self) -> usize { self.off }
    pub fn len(&self) -> usize { self.len }

    /// The copy is over. `copied` is false if it could not be made, and then nothing of it counts as written.
    pub fn done(self, copied: bool) {
        let mut t = TABLE.lock_irq();
        let p = &mut t[self.place];
        if let (true, Some(n)) = (copied, self.makes) {
            p.answered = p.answered.max(n);
        }
        p.user = None;
        if p.ended { *p = FREE; }
    }
}

/// One call's place, from before its request leaves until the call is over. Dropping it ends the call's hold.
#[derive(Debug)]
pub struct Held {
    place: usize,
}

/// Take a place for a call of the task in `owner`: `sent` bytes to go with the request and `room` for an answer. The claim to copy the
/// `sent` bytes in comes with it. `QueueFull` when every place is taken: nothing has happened.
pub fn take(owner: usize, sent: usize, room: usize) -> Result<(Held, Claim), IpcError> {
    if sent > ATTACH_MAX || room > ATTACH_MAX { return Err(IpcError::MessageTooLarge); }
    let mut t = TABLE.lock_irq();
    let i = t.iter().position(|p| p.owner.is_none()).ok_or(IpcError::QueueFull)?;
    t[i] = Place { owner: Some(owner), sent, room, user: Some(owner), ..FREE };
    Ok((Held { place: i }, Claim { place: i, off: 0, len: sent, makes: None }))
}

impl Held {
    /// The call has its number: from here on the holder of its reply capability may use the place.
    pub fn open(&self, ep: u64, call: u32) {
        let mut t = TABLE.lock_irq();
        t[self.place].ep = ep;
        t[self.place].call = call;
    }

    /// The reply is here: the claim to copy its attachment out. The reply capability is spent by then, so nobody else can hold
    /// a claim; if one is held all the same the answer is not whole, and the call is told so.
    pub fn collect(&self) -> Result<Claim, IpcError> {
        let mut t = TABLE.lock_irq();
        let p = &mut t[self.place];
        if p.user.is_some() { return Err(IpcError::ReplyDead); }
        p.user = p.owner;
        Ok(Claim { place: self.place, off: 0, len: p.answered, makes: None })
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut t = TABLE.lock_irq();
        end(&mut t[self.place]);
    }
}

fn end(p: &mut Place) {
    if p.user.is_some() { p.ended = true; } else { *p = FREE; }
}

/// What the holder of a reply capability may still use: the bytes that were sent, or the room for an answer.
/// `ReplyDead`: the call is over, or it never had an attachment.
pub fn size(ep: u64, call: u32, half: Half) -> Result<usize, IpcError> {
    let t = TABLE.lock_irq();
    let p = &t[find(&t, ep, call)?];
    Ok(match half { Half::Sent => p.sent, Half::Answer => p.room })
}

/// The claim to copy `len` bytes at `off`, for the task in `who`, which the caller of this has checked to hold the reply capability of call
/// `call` awaited on `ep`. Reading stops at the end of what was sent, so the claim may be for less. `MessageTooLarge`: a read that starts
/// past the end, a write that would leave a gap, or one the caller has no room for.
pub fn claim(ep: u64, call: u32, who: usize, half: Half, off: usize, len: usize) -> Result<Claim, IpcError> {
    let mut t = TABLE.lock_irq();
    let i = find(&t, ep, call)?;
    let p = &mut t[i];
    if p.user.is_some() { return Err(IpcError::QueueFull); }
    let (len, makes) = match half {
        Half::Sent if off <= p.sent => (len.min(p.sent - off), None),
        Half::Answer if off <= p.answered && len <= p.room.saturating_sub(off) => (len, Some(off + len)),
        _ => return Err(IpcError::MessageTooLarge),
    };
    p.user = Some(who);
    Ok(Claim { place: i, off, len, makes })
}

/// The place of a call that is not over. 0 is no call's number (`routing::begin_call`), so a place not yet opened is never found.
fn find(t: &[Place; PLACES], ep: u64, call: u32) -> Result<usize, IpcError> {
    if call == 0 { return Err(IpcError::ReplyDead); }
    t.iter().position(|p| p.owner.is_some() && !p.ended && p.ep == ep && p.call == call).ok_or(IpcError::ReplyDead)
}

/// The task in `slot` is dead and no core runs it any more: its call is over, and a copy it was making has stopped.
pub fn task_gone(slot: usize) {
    let mut t = TABLE.lock_irq();
    for p in t.iter_mut().filter(|p| p.owner.is_some()) {
        let mine = p.owner == Some(slot);
        if p.user == Some(slot) {
            p.user = None;
            if p.ended { *p = FREE; continue; }
        }
        if mine && !p.ended { end(p); }
    }
}

/// Places taken now. For the host tests, which build this file into a library of their own; the kernel does not call it.
#[allow(dead_code)]
pub fn taken() -> usize {
    TABLE.lock_irq().iter().filter(|p| p.owner.is_some()).count()
}
