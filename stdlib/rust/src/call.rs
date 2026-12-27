// SPDX-License-Identifier: MIT OR Apache-2.0
//! One way to ask a service for something, and get an honest answer.
//!
//! # Why this exists
//!
//! The SDK offers twelve `request_with_reply*` functions across three outcome enums. They are all
//! correct; the problem is which one is shortest to type. `request_with_reply_deadline` returns
//! `Option<Message>`, so "the request never left" and "the deadline passed" arrive as the same
//! `None` - and those two demand opposite responses. Services that needed the distinction used to
//! reach for the longer `_call_err` variant to get it back; since every service moved onto this
//! library (2026-10-09), none calls `_call_err` directly - they call [`request_within`], which rides it.
//!
//! This module offers ONE way to ask, in four shapes: [`request`] and [`request_within`] (the default,
//! and the one to reach for), [`request_once`] (the same with no retry, for a caller that owns its own
//! recovery) and [`request_within_notice`] (for a person waiting at a prompt). The default keeps the
//! distinction and does the one retry that is provably safe, so that the easy path and the correct
//! path are the same path.
//!
//! # What it does on your behalf, and what it refuses to
//!
//! ```text
//!   send ──▶ Reply          you get the message
//!        │
//!        ├─▶ SendFailed ──▶ REACQUIRE the peer by name, send ONCE more
//!        │                  (§14.3: a cap to a restarted service is stale forever,
//!        │                   and the obligation to notice is the client's)
//!        │                     └─▶ still failing: Err(Unreachable)  nothing happened
//!        │
//!        ├─▶ QueueFull ────▶ Err(Busy)            nothing happened; pace yourself
//!        │
//!        ├─▶ ReplyDead ────▶ Err(PeerDied)        IT MAY HAVE HAPPENED; the peer is gone
//!        │
//!        └─▶ Timeout ──────▶ Err(OutcomeUnknown)  IT MAY HAVE HAPPENED
//! ```
//!
//! **It never retries a timeout, or a peer that died holding the request.** That is not caution, it
//! is correctness: a slow service is a live service, and re-sending a `delete` to one is not a retry,
//! it is a second delete whose failure looks like success. `ReplyDead` says the request was DELIVERED
//! (CLAUDE.md 8.6), so it is the same case with a dead peer instead of a slow one.
//!
//! This diagram is [`request_within`]. [`request_within_notice`] with a callback follows it with two
//! differences - a peer that died holding the request reads as `OutcomeUnknown`, and a person can
//! press `q` - which its own documentation explains.
//!
//! # ONE OF THESE IS SAFE FOR A SERVING CALLER, AND THE OTHER IS NOT
//!
//! Read this before picking. The difference is not ergonomic, it decides whether a task that also
//! SERVES clients can lose one of their requests (CLAUDE.md 8.2).
//!
//! - [`request_within`] rides `CallDeadline`. The kernel matches the reply to this call's own
//!   one-shot reply capability and leaves every other message queued. **Safe for a serving task.**
//! - [`request_within_notice`] rides the SDK's `_qhint` variant, which DRAINS the endpoint before
//!   sending (`while self.try_recv().is_some() {}`) and then waits with a plain timed receive, taking
//!   whatever lands next. **NOT safe for a serving task**: a client request arriving mid-wait is
//!   consumed and dropped.
//!
//! That is deliberate rather than an oversight, and the SDK says so where it lives: `_qhint`
//! interleaves ON PURPOSE so it can notice a `q` keypress while waiting, and making it dequeue only
//! the reply would delete that. The honest fix is a bounded stash, which is real work and is not
//! done - so the limitation is recorded here (26.7) instead of being implied away.
//!
//! **It reaches further than this module.** Every `Fs::call` goes through
//! [`request_within_notice`](request_within_notice), and so does every `Net` call, so a handle built
//! with `Fs::with_notice` or `Net::with_notice` is on that path too. Use the plain constructors in a
//! service that serves; `with_notice` is for a foreground command where a person is waiting and may
//! want to press `q`.
//!
//! # Authority
//!
//! Every call takes `&ServiceContext`. There is no global and no ambient handle. When this task holds
//! no send capability for `peer`, [`request_within`] asks the kernel's name directory for one
//! (`AcquireSendCap`), exactly as it does for a stale one - and the kernel grants that only to a task
//! whose spawn request declared `peer` as a send peer, or that holds `ACQUIRE_ANY` (the shell, the
//! probes). Anyone else gets `Unreachable`. So this library widens nothing, but it is not true that
//! it never acquires: a task holding `ACQUIRE_ANY` can reach any named service through it.

use godspeed_sdk::ipc::{IpcError, Message};
use godspeed_sdk::service_context::{DeadlineOutcome, DeadlineOutcomeInto, ServiceContext};

use crate::error::Error;

/// What a watched request ended in - its reply, a `q` from the person at the console, or no answer in time - as
/// `ServiceContext::request_watched` and its relatives return it. Most programs want [`request_watched`]'s
/// [`Error`] instead; this is for one that drives those calls itself. The SDK's, re-exported.
pub use godspeed_sdk::service_context::ReqOutcome;

/// How long to wait before calling an answer late, when the caller does not say.
///
/// Five seconds is the figure `services/copier` uses for a single filesystem chunk, chosen because
/// it is comfortably longer than any healthy answer and short enough that a wedged peer does not
/// hold a utility forever. An operation that legitimately takes longer (a whole-volume scrub) must
/// say so with [`request_within`] rather than raising this for everyone.
pub const DEFAULT_SECS: i64 = 5;

// EVERY REQUEST HERE IS `#[inline]`, as the SDK calls under them are, and for their reason: a `Message`
// is 4 KiB by value, so a request that is its own frame costs its caller a second copy of the reply on
// the stack. The shell, whose stack is tight on pipe paths, calls these.

/// Ask `peer` for something and wait up to [`DEFAULT_SECS`] for the answer.
///
/// See [`request_within`]; this is that, with the common deadline.
#[inline]
pub fn request(ctx: &ServiceContext, peer: &str, msg: &Message) -> Result<Message, Error> {
    request_within(ctx, peer, msg, DEFAULT_SECS)
}

/// How long a wait must last before the caller is told it is lasting.
///
/// Two seconds is the shell's own figure. Short enough that a person does not decide the machine is
/// dead; long enough that an ordinary answer never triggers it.
pub const NOTICE_AFTER_SECS: i64 = 2;

/// A bounded request with a callback fired once if the wait drags on - and, with a callback, NOT the
/// same machinery as [`request_within`].
///
/// With `notice` set to `None` this IS [`request_within`]. With a callback it rides the SDK's `_qhint`
/// request, which reads its outcomes differently, so:
///
/// - **A request that never left is retried once, as in [`request_within`]**, after reacquiring the
///   peer by name; if it still cannot be sent the answer is [`Error::Unreachable`]. What differs is how
///   the failed send is recognised: `_qhint` reports a failed send and a passed deadline as the same
///   `Timeout`, but it reports the deadline only once it has passed, so a `Timeout` sooner than `secs`
///   is the send that never left (as [`request_watched`] reads it). A deadline that passed is
///   [`Error::OutcomeUnknown`] and is never re-sent. (Until 2026-10-16 there was no retry at all, and a
///   peer that started after the caller could not be reached until something else reacquired it.)
/// - **A peer that died holding the request is [`Error::OutcomeUnknown`]**, never
///   [`Error::PeerDied`]: the wait is a timed receive, so no `ReplyDead` reaches it.
///
/// It also adds [`Error::Cancelled`], for a person who pressed `q` - and it is not safe for a task
/// that serves clients; see the module header.
///
/// # Why this exists, given the rest of this module is about not being clever
///
/// `services/shell` prints `[q] quit` when a network request lingers, so a person waiting on an
/// unreachable host can stop it rather than wonder. That is an interactive affordance and it is
/// exactly the sort of thing a standard library should NOT own - which is why the callback takes no
/// arguments and returns nothing. It means only **"you have been waiting a while"**. What to do
/// about it - print, poll a key, set a flag - stays entirely with the caller, and this module keeps
/// knowing nothing about consoles.
///
/// Without it the shell cannot move onto this library without losing that affordance, which would
/// have been a real regression dressed up as a migration.
#[inline]
///
/// `keep`, when given, receives every key the wait reads that is not a quit key, in order. A wait
/// that watches for `q` has to read the console, and without it whatever the operator typed ahead
/// is lost (`backlog/fixed/80` H16).
pub fn request_within_notice(
    ctx: &ServiceContext, peer: &str, msg: &Message, secs: i64, notice: Option<&dyn Fn()>,
    keep: Option<&dyn Fn(u8)>,
) -> Result<Message, Error> {
    let notice = match notice {
        None => return request_within(ctx, peer, msg, secs),
        Some(f) => f,
    };
    let secs = secs.max(1);
    for attempt in 0..2 {
        let t0 = ctx.epoch_secs_monotonic();
        let out = match keep {
            Some(k) => ctx.request_with_reply_qhint_keeping(peer, msg, NOTICE_AFTER_SECS, secs, || notice(), k),
            None => ctx.request_with_reply_qhint(peer, msg, NOTICE_AFTER_SECS, secs, || notice()),
        };
        // Name the outcome before acting on it, as `request_watched` does. `ReqOutcome` answers a passed
        // deadline and a send that never left with the same `Timeout`, but it reports the deadline only once
        // it has passed - so a `Timeout` sooner than `secs` is the send that never left, and nothing else.
        let outcome = match out {
            ReqOutcome::Reply(r) => DeadlineOutcome::Reply(r),
            // The caller stopped waiting. Reported as ITSELF, not folded into the timeout: a person
            // pressing `q` and a service going silent are different facts and a caller will say
            // different things about them. Collapsing those two would be the same mistake this module
            // exists to stop the SDK's `Option` making.
            ReqOutcome::Aborted => return Err(Error::Cancelled),
            ReqOutcome::Timeout if ctx.epoch_secs_monotonic().saturating_sub(t0) >= secs => DeadlineOutcome::Timeout,
            ReqOutcome::Timeout => DeadlineOutcome::SendFailed,
        };
        match outcome {
            DeadlineOutcome::Reply(r) => return Ok(r),
            // A live peer that is slow: the request may have happened, so it is never re-sent.
            DeadlineOutcome::Timeout => return Err(Error::OutcomeUnknown),
            // THE SEND NEVER LEFT: no live capability to the peer - it restarted, or it started after the
            // caller and was never acquired. Nothing happened, so the one safe retry: reacquire by name and
            // send again. Until 2026-10-16 this answered `OutcomeUnknown` at once, and on the Wyse, where the
            // shell starts before `net-stack`, the first `tcp` of a boot said "net-stack did not answer
            // within 20s" after a few seconds, having never reached it.
            DeadlineOutcome::SendFailed => {
                if attempt == 0 && ctx.reacquire_cap(peer).is_ok() {
                    continue;
                }
                return Err(Error::Unreachable);
            }
            DeadlineOutcome::QueueFull => return Err(Error::Busy),
        }
    }
    Err(Error::Unreachable)
}

/// A COMMAND's watch over its waits, lent by the program the operator is typing at (the shell).
///
/// **Why the watch belongs to the caller and not to the wait** (`audits/2026-10-13-quit-audit.md` 7a). A
/// person waits on a COMMAND, not on one request: a `copy` of a large file is hundreds of requests that each
/// answer in milliseconds, and a notice timed per request never fires for it, however long the copy runs. So
/// the clock, the `[q] quit` words and the record of whether the operator has quit live in the shell, once per
/// command, and every wait the command makes reads them. A program that is not at a prompt lends no watch and
/// gets the plain bounded wait.
///
/// The library still knows nothing about consoles: these are questions, and the answers are the caller's.
pub trait Watch {
    /// A command is running. When it is not (between commands, before the first prompt), a wait is plain:
    /// nothing is shown and no key is read.
    fn active(&self) -> bool;
    /// The operator has asked to stop. Asked before every request, so a command made of many fast
    /// requests stops at the next one - nothing further is sent.
    fn stopped(&self) -> bool;
    /// Seconds until the command's notice is due: 0 once it is due or has been shown.
    fn notice_due_in(&self) -> i64;
    /// The notice is due. The watch shows it once per command; a wait may call this more than once.
    fn notice(&self);
    /// The next key the operator has typed, if any. The console's, unless this watch's operator is elsewhere.
    fn key(&self, ctx: &ServiceContext) -> Option<u8> { ctx.try_console_read() }
    /// A key a wait read that is not a quit key, kept for the command line that follows.
    fn keep(&self, key: u8);
    /// A wait was ended by the operator's quit key.
    fn quit(&self);
}

/// A bounded request under a command's [`Watch`]: [`request_within`] when the watch is not active, and
/// otherwise a request that shows the command's `[q] quit` and honours it.
///
/// - **[`Error::Cancelled`]** - the operator quit. If the watch had already stopped, NOTHING was sent; if the
///   quit came during the wait, the request was delivered and **it may have happened** - a caller reporting a
///   mutation says so.
/// - The rest are [`request_within`]'s, including its one safe retry: the quittable SDK wait answers a passed
///   deadline and a send that never left with the same `Timeout`, but it can only report the deadline once the
///   deadline has passed, so a `Timeout` sooner than `secs` is a send that never left - nothing happened -
///   and is retried once after reacquiring the peer.
/// - Like every noticing wait, it takes the next reply rather than a reply matched to this request, so it is
///   for a caller that tags its requests (`gs::fs`, `gs::net` do) and does not serve clients of its own.
pub fn request_watched(
    ctx: &ServiceContext, peer: &str, msg: &Message, secs: i64, watch: &dyn Watch,
) -> Result<Message, Error> {
    request_watched_sifted(ctx, peer, msg, secs, watch, &mut |_| true)
}

/// [`request_watched`] that takes only the reply `mine` accepts, and drops any other while it waits. When the
/// watch is not active it is [`request_within`], which does not sift.
///
/// **Why a quittable wait needs this.** Quitting abandons a request whose reply is still on its way. The
/// next request's wait would take that late reply as its own, and the next command fails for nothing -
/// found by `osdev test quit` on a slow `fs`, where every command after a `q` failed ("storage
/// unavailable", "see fs's log"). A caller that tags its requests passes a test for its own tag, so a late
/// answer to a question already given up on is recognised and dropped.
pub fn request_watched_sifted(
    ctx: &ServiceContext, peer: &str, msg: &Message, secs: i64, watch: &dyn Watch,
    mine: &mut dyn FnMut(&Message) -> bool,
) -> Result<Message, Error> {
    if !watch.active() {
        return request_within(ctx, peer, msg, secs);
    }
    let secs = secs.max(1);
    for attempt in 0..2 {
        if watch.stopped() {
            return Err(Error::Cancelled);
        }
        let due = watch.notice_due_in().max(0);
        if due == 0 {
            watch.notice();
        }
        let t0 = ctx.epoch_secs_monotonic();
        let out = ctx.request_with_reply_keyhint_sifted_keeping(
            peer, msg, due, secs, ServiceContext::QUIT_KEYS, || watch.notice(), |m| mine(m),
            &|| watch.key(ctx), &|k| watch.keep(k));
        // Name the outcome before acting on it. The quittable SDK wait answers a passed deadline and a send
        // that never left with the same `Timeout`, but it reports the deadline only once it has passed - so a
        // `Timeout` sooner than `secs` is a send that never left, and nothing else.
        let outcome = match out {
            ReqOutcome::Reply(r) => DeadlineOutcome::Reply(r),
            ReqOutcome::Aborted => {
                watch.quit();
                return Err(Error::Cancelled);
            }
            ReqOutcome::Timeout if ctx.epoch_secs_monotonic().saturating_sub(t0) >= secs => DeadlineOutcome::Timeout,
            ReqOutcome::Timeout => DeadlineOutcome::SendFailed,
        };
        match outcome {
            DeadlineOutcome::Reply(r) => return Ok(r),
            // A live peer that is slow: never re-sent (it may have happened).
            DeadlineOutcome::Timeout => return Err(Error::OutcomeUnknown),
            // The send never left: the one safe retry, as `request_within`.
            DeadlineOutcome::SendFailed => {
                if attempt == 0 && ctx.reacquire_cap(peer).is_ok() {
                    continue;
                }
                return Err(Error::Unreachable);
            }
            DeadlineOutcome::QueueFull => return Err(Error::Busy),
        }
    }
    Err(Error::Unreachable)
}

/// [`request_within`] with NO retry: one send, one bounded wait, and the reason it failed.
///
/// For a caller that owns its own recovery - one that reacquires and says so in its log, or that does
/// pace and retry a full queue because it knows its peer drains fast. The four failures are the ones
/// [`request_within`] tells apart, and nothing is done about any of them:
///
/// - [`Error::Unreachable`] - the request never left (a stale capability, a peer mid-restart). Nothing
///   happened; reacquire the name ([`crate::cap::reacquire`]) and ask again if you want to.
/// - [`Error::Busy`] - the peer's queue was full. Nothing happened.
/// - [`Error::OutcomeUnknown`] - no reply in time. **It may have happened.**
/// - [`Error::PeerDied`] - it arrived and the peer died before answering. **It may have happened**;
///   reacquire before asking again, and ask again only if the operation is safe to repeat.
///
/// Prefer [`request_within`], which does the one safe retry for you. This exists so that a caller with
/// a different, deliberate policy does not have to leave the library to keep it.
#[inline]
pub fn request_once(
    ctx: &ServiceContext, peer: &str, msg: &Message, secs: i64,
) -> Result<Message, Error> {
    match ctx.request_with_reply_call_err(peer, msg, secs) {
        Ok(Some(r))              => Ok(r),
        Ok(None)                 => Err(Error::OutcomeUnknown),
        Err(IpcError::ReplyDead) => Err(Error::PeerDied),
        Err(IpcError::QueueFull) => Err(Error::Busy),
        Err(_)                   => Err(Error::Unreachable),
    }
}

/// [`request_once`] over a plain send and a bounded wait that takes only the reply `mine` accepts, for a
/// SERVING task that must not lose a client's request while it waits on a peer of its own.
///
/// [`request_once`] waits with the kernel's `Call`, which matches the reply to its reply capability and
/// leaves everything else queued; prefer it. This one exists for the caller that cannot use `Call` on a
/// path and has a test of its own for which message is the answer - `net-stack` toward `nic-driver`, where
/// `Call` stopped Pi 2 networking for a reason not yet established (its `nic_req_inner` records it). `mine`
/// is asked about every message that arrives during the wait; one it refuses is the caller's to keep, and
/// the wait goes on. No retry; the failures are [`request_once`]'s, less [`Error::PeerDied`], which a plain
/// wait cannot see - a peer that dies holding the request is [`Error::OutcomeUnknown`] here:
///
/// - [`Error::Unreachable`] - the request never left. Nothing happened.
/// - [`Error::Busy`] - the peer's queue was full. Nothing happened.
/// - [`Error::OutcomeUnknown`] - no accepted reply in time. **It may have happened.**
pub fn request_once_sifted(
    ctx: &ServiceContext, peer: &str, msg: &Message, secs: i64,
    mine: impl FnMut(&Message) -> bool,
) -> Result<Message, Error> {
    match ctx.request_with_reply_deadline_sifted(peer, msg, secs, mine) {
        DeadlineOutcome::Reply(r)  => Ok(r),
        DeadlineOutcome::SendFailed => Err(Error::Unreachable),
        DeadlineOutcome::QueueFull  => Err(Error::Busy),
        DeadlineOutcome::Timeout    => Err(Error::OutcomeUnknown),
    }
}

/// [`request_once`] with the request and the reply as bytes: `req` is sent, the reply lands in `buf`, and
/// the answer is how many bytes of `buf` it filled. For a caller that keeps a reply buffer of its own
/// rather than taking a `Message` - `fs` toward `block-driver`, once per block. Every failure is
/// [`request_once`]'s, with nothing retried:
///
/// - [`Error::Unreachable`] - the request never left. Nothing happened.
/// - [`Error::Busy`] - the peer's queue was full. Nothing happened.
/// - [`Error::OutcomeUnknown`] - delivered, and no reply in time. **It may have happened.**
/// - [`Error::PeerDied`] - delivered, and the peer died before answering. **It may have happened.**
pub fn request_once_into(
    ctx: &ServiceContext, peer: &str, req: &[u8], buf: &mut [u8], secs: i64,
) -> Result<usize, Error> {
    match ctx.request_with_reply_deadline_outcome_into(peer, req, buf, secs) {
        DeadlineOutcomeInto::Reply(n)  => Ok(n),
        DeadlineOutcomeInto::SendFailed => Err(Error::Unreachable),
        DeadlineOutcomeInto::QueueFull  => Err(Error::Busy),
        DeadlineOutcomeInto::Timeout    => Err(Error::OutcomeUnknown),
        DeadlineOutcomeInto::PeerDied   => Err(Error::PeerDied),
    }
}

/// Ask `peer` for something and wait up to `secs` for the answer.
///
/// **Blocks** until the reply arrives or the deadline passes. **Not cancellable**: the deadline is
/// the only bound, which is why it is a parameter rather than a constant.
///
/// **Authority:** uses this task's send capability for `peer`. When it holds none, or a stale one, it
/// asks the kernel's name directory for a fresh one (`AcquireSendCap`), which the kernel grants only
/// to a task whose spawn request declared `peer` or that holds `ACQUIRE_ANY` - see the module header.
///
/// **If the peer restarts** while the request is in flight, the send fails rather than vanishing,
/// and this reacquires the peer by name and sends once more - so an ordinary restart is invisible
/// to the caller, which is what §14.3 asks of every client. If the peer dies AFTER receiving the
/// request, the kernel wakes this call with `ReplyDead` and you get [`Error::PeerDied`], not
/// re-sent, because the work may have been done.
///
/// # Errors
///
/// - [`Error::Unreachable`] - the request never left, twice, or the name could not be reacquired
///   between the two. Nothing happened.
/// - [`Error::Busy`] - the peer's queue is full. Nothing happened.
/// - [`Error::OutcomeUnknown`] - no reply in time. **It may have happened.**
/// - [`Error::PeerDied`] - the request reached the peer and it died before answering (`ReplyDead`).
///   **It may have happened.** Not retried here; a caller whose operation is safe to repeat
///   reacquires and asks again itself.
#[inline]
pub fn request_within(
    ctx: &ServiceContext, peer: &str, msg: &Message, secs: i64,
) -> Result<Message, Error> {
    // `CallDeadline`, NOT a send followed by a plain recv.
    //
    // The kernel matches the reply to the one-shot reply capability this carries and leaves every
    // other message queued. That is the difference between a library a SERVING task can call and one
    // it cannot: a plain recv takes whatever lands next, so a client request that arrives mid-wait is
    // consumed, misparsed, and lost. CLAUDE.md 8.2's amendment adds the primitive for exactly this,
    // and `services/recorder` demonstrated the gap the day it stopped using it - a capture that died
    // because the shell asked it a question at the wrong moment.
    //
    // There is nothing to hand back to the caller afterwards, either: the unrelated message was
    // never taken, so it is still in the queue for the caller's own loop.
    match ctx.request_with_reply_call_err(peer, msg, secs) {
        Ok(Some(r)) => Ok(r),

        // NEVER retried. See the module header.
        Ok(None) => Err(Error::OutcomeUnknown),

        // THE REQUEST ARRIVED AND THE REPLIER DIED. NEVER retried, for the same reason a timeout is
        // not: `ReplyDead` is the kernel saying the request was delivered and its replier died holding
        // the reply capability (CLAUDE.md 8.6), so the work may have been done. This used to fall into
        // the arm below with every send failure and be re-sent - the one thing this module exists to
        // refuse, done silently whenever a peer died mid-request. Found moving every service onto this
        // library (2026-10-09).
        Err(IpcError::ReplyDead) => Err(Error::PeerDied),

        // NOT retried, deliberately. Congestion clears on its own and the caller knows its own
        // pacing; a library that retries a full queue on your behalf turns one late request into
        // two and calls it help.
        Err(IpcError::QueueFull) => Err(Error::Busy),

        // THE ONE RETRY THAT IS SAFE. The send did not happen, so re-sending is the same
        // operation rather than a second one. `reacquire_cap` is what makes the retry worth
        // doing: without it the second send uses the same stale handle and fails identically.
        Err(_) => {
            if ctx.reacquire_cap(peer).is_err() {
                return Err(Error::Unreachable);
            }
            match ctx.request_with_reply_call_err(peer, msg, secs) {
                Ok(Some(r))              => Ok(r),
                Ok(None)                 => Err(Error::OutcomeUnknown),
                Err(IpcError::ReplyDead) => Err(Error::PeerDied),
                Err(IpcError::QueueFull) => Err(Error::Busy),
                Err(_)                   => Err(Error::Unreachable),
            }
        }
    }
}
