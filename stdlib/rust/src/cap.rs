// SPDX-License-Identifier: MIT OR Apache-2.0
//! Capabilities: the rights a capability carries, and the operations on one.
//!
//! # What a capability is here
//!
//! An unforgeable token naming a resource, the rights you hold over it, and the generation it was
//! minted at (CLAUDE.md 7.2). Holding one is necessary and sufficient authority for what it permits.
//! There is no other way to act: no ambient authority, no privilege inherited from who you are.
//!
//! # What this module is, and what it replaced
//!
//! `gs::cap` used to be the FILE module - 256 lines whose doc opened "a file as a capability" and
//! which held [`File`](crate::file::File) and nothing else. So a program needing to acquire, derive
//! or drop an ordinary capability found nothing here and reached into `godspeed_sdk`, which is the
//! layer a program is not supposed to need. The file half now lives in [`crate::file`].
//!
//! The rights constants stayed, because they were never file-specific: [`READ`] and [`WRITE`] are
//! capability rights (CLAUDE.md 7.4), and `cap::READ` at an `fs.open` call site reads correctly.
//!
//! # The three properties worth knowing before you use one
//!
//! **Rights only narrow.** A copy never carries more than its source, and there is no path back up.
//! [`duplicate`] makes an identical copy to hand away; narrowing happens where a capability is
//! minted or granted (CLAUDE.md 7.3), not on the copy.
//!
//! **A capability can go stale.** Every one carries a generation, and the resource bumps its own when
//! it dies or is replaced. The next use of a stale capability fails with
//! [`Error::Unreachable`](crate::Error) or [`Error::Revoked`](crate::Error) rather than reaching the
//! new instance - `gs::Error` has no `EndpointDead` variant, so there is nothing else to match. That
//! is not a fault to route around: it is the system telling you the thing you held is gone, and
//! [`reacquire`] is how you answer it.
//!
//! **Transfer MOVES.** Sending a capability with [`send_granting`](crate::ipc) removes it from your
//! table. If the send fails it stayed, and it is yours to reclaim; if it succeeded it is not yours
//! any more. Either way the outcome of the send decides what you may do next, so it is never
//! ignorable (CLAUDE.md 8.5).

/// The kernel's slot number for a capability, which [`Cap`] wraps. Already in this module's interface -
/// [`Cap::handle`] returns one and a `Cap` is made `From` one - and re-exported so it can be named. A number
/// confers nothing: the kernel checks every use against the caller's own table, so a slot this task does not
/// hold is refused (`fcap`'s forged-handle check asks it exactly that). The SDK's.
pub use godspeed_sdk::capability::CapHandle;
use godspeed_sdk::service_context::ServiceContext;

use crate::error::Error;

/// Read from the resource (CLAUDE.md 7.4) - a file's contents, a socket's datagrams.
pub const READ: u8 = 1 << 0;

/// Write to the resource (CLAUDE.md 7.4) - a file's contents, a socket's datagrams.
pub const WRITE: u8 = 1 << 1;

/// Ask `fs` for an append-only capability: writes through it may only move FORWARD.
///
/// **A flag in `fs`'s OPEN request, not a kernel right** - the kernel's rights are bits 0-5, and
/// this bit never reaches it: `fs` mints an ordinary WRITE capability and records the restriction
/// against the resource. Do not pass it where a kernel right is expected.
///
/// Enforced by `fs` against a HIGH-WATER MARK - the furthest offset written through this
/// capability - not against the file's size: a write below the mark is refused
/// ([`Error::PermissionDenied`](crate::Error)). The first write may land anywhere, so this does not
/// protect content that existed before the open, and a fresh open starts a fresh mark.
pub const APPEND: u8 = 1 << 6;

/// Transfer this capability onward (CLAUDE.md 7.4).
///
/// A capability handed out WITHOUT this right cannot be passed on by its holder. Grant it only when
/// the receiver is meant to re-delegate: rights narrow on transfer and never widen, so the floor you
/// set here is the floor for every copy that follows.
pub const GRANT: u8 = 1 << 4;

/// The longest name the kernel holds - a task's, a send peer's, a name-directory entry's - and so the
/// longest name [`acquire`] can reach and a program can run under: 128 bytes, the bound a `publisher/name`
/// package needs. For a program that keeps names in fixed arrays rather than borrowing them, so that
/// every array is exactly as long as a name can be (CLAUDE.md 26.6.1). The SDK's, re-exported.
pub use godspeed_sdk::service_context::NAME_MAX;

/// A capability this service holds, by the slot the kernel put it in.
///
/// Thin on purpose: the value is an index into this task's capability table, and the kernel is what
/// gives it meaning. Wrapping it in a type stops it being confused with the resource ids, endpoint
/// ids and file descriptors it is NOT.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cap(pub(crate) CapHandle);

impl Cap {
    /// A capability that names nothing: every call refuses it, because no task's table has a slot this
    /// high (the kernel holds 64). For an argument that must be a `Cap` on a path that will not use it -
    /// `fs` serving its own self-check, where no reply is sent - so that a mistake there is a refusal,
    /// not a send through whatever happens to sit in slot 0.
    pub const NONE: Cap = Cap(CapHandle(u32::MAX));

    /// The raw slot, for the rare call that still needs the SDK.
    ///
    /// Present so that reaching the lower layer is a visible, deliberate step rather than a reason to
    /// abandon this module. If you find yourself calling this often, the missing thing belongs here.
    pub fn handle(self) -> CapHandle {
        self.0
    }

    /// Wrap a handle the SDK produced.
    pub(crate) fn from_handle(h: CapHandle) -> Self {
        Cap(h)
    }
}

/// Adopt a handle an SDK call outside this library returned - a spawn that hands back an endpoint, a
/// minted resource, a capability looked up by contract name - so the rest of its life is spent here.
///
/// This grants nothing and forges nothing. A handle is a slot number anyone can type; what makes a
/// capability unforgeable is the kernel, which checks the slot, its generation and its rights on every
/// use (CLAUDE.md 7.3). Wrapping a number that is not a capability yields a `Cap` every call refuses.
impl From<CapHandle> for Cap {
    fn from(h: CapHandle) -> Self {
        Cap(h)
    }
}

/// Why [`reacquire_detail`] could not reacquire a name: it does not resolve right now (transient), this
/// task's capability table is full (terminal until it restarts), or the request was refused. Its
/// `reason()` is one clause for a log line. The SDK's, re-exported.
pub use godspeed_sdk::service_context::AcquireFailure;

/// One capability as the kernel's inspection reports it: its slot, resource, rights and generation, filled in by
/// `ServiceContext::task_caps`. For a program that shows what a task holds (`caps`, `ask`); it confers nothing.
/// The SDK's, re-exported.
pub use godspeed_sdk::CapInfo;

/// [`reacquire`], saying WHY it failed. The two common failures want opposite readings - a name between
/// instances heals on the next attempt, a full table never does - and a caller that reports an outage
/// should name the right one (`fs` does, once per outage).
pub fn reacquire_detail(ctx: &ServiceContext, name: &str) -> Result<(), AcquireFailure> {
    ctx.reacquire_cap_detail(name).map(|_| ())
}

/// Acquire a SEND capability to a service, by name, from the kernel's name directory.
///
/// This is how a client finds a service it was not wired to at spawn, and how it finds the NEW
/// instance after one died (CLAUDE.md 14.2). It is gated: the kernel answers only for a name that
/// was among the send peers in this task's spawn request, or for a task holding the broad
/// `ACQUIRE_ANY` authority (the shell, the supervisor, test probes). That is what stops name
/// resolution being an ambient back door around the spawn grant.
///
/// [`Error::NotFound`] covers every refusal alike: a name this task may not acquire, a name not
/// (yet, or currently) registered - a peer mid-restart is the common case - and a full capability
/// table. The SDK call returns no reason to tell them apart.
pub fn acquire(ctx: &ServiceContext, name: &str) -> Result<Cap, Error> {
    match ctx.acquire_send_cap(name) {
        Some(h) => Ok(Cap(h)),
        None => Err(Error::NotFound),
    }
}

/// Acquire a SEND capability that may itself be passed on ([`GRANT`]).
///
/// Separate from [`acquire`] rather than a flag on it, because handing out a re-delegatable
/// capability is a different decision from using one and should read differently at the call site.
pub fn acquire_grantable(ctx: &ServiceContext, name: &str) -> Result<Cap, Error> {
    match ctx.acquire_send_grant_cap(name) {
        Some(h) => Ok(Cap(h)),
        None => Err(Error::NotFound),
    }
}

/// Re-acquire a service by name after its previous instance died.
///
/// The answer to an [`Error::Unreachable`](crate::Error): the name is stable, the instance is not
/// (CLAUDE.md invariant 11). Returns `true` if a fresh capability was installed.
///
/// **Re-acquiring the endpoint is necessary and not sufficient.** Anything you derived from the DEAD
/// instance - an open file, a socket, a connection id, a cached copy of its state - was issued by a
/// service that no longer exists and the new one has never heard of. Re-establish those too, or you
/// are holding a handle the new instance will refuse (CLAUDE.md 14.3).
pub fn reacquire(ctx: &ServiceContext, name: &str) -> bool {
    ctx.reacquire_by_name(name)
}

/// Duplicate a capability you hold, to hand the copy away while keeping the original.
///
/// The copy carries the SAME resource, generation and rights - this does not narrow, and there is no
/// rights argument because the kernel's `DeriveCap` does not take one. Narrowing is real (CLAUDE.md
/// 7.3) and happens where a capability is minted or granted, not here.
///
/// Requires the source to hold [`GRANT`]: a capability you may not pass on is also one you may not
/// copy for passing on. Fails if it lacks GRANT, has gone stale, is a reply capability (one message,
/// never copied), or the table is full - and those four are not distinguished, because the SDK's
/// `derive_cap` answers `None` for all of them.
pub fn duplicate(ctx: &ServiceContext, cap: Cap) -> Result<Cap, Error> {
    match ctx.derive_cap(cap.0) {
        Some(h) => Ok(Cap(h)),
        None => Err(Error::PermissionDenied),
    }
}

/// [`duplicate`] for a reply capability: the copy carries ONE message and cannot be copied (CLAUDE.md
/// 8.2). Use this for a capability you hand to someone who must answer you; `duplicate` is for one they
/// keep. Once used it is spent but still holds its slot, so its holder removes it as usual. Fails as
/// `duplicate` does.
pub fn duplicate_once(ctx: &ServiceContext, cap: Cap) -> Result<Cap, Error> {
    match ctx.derive_reply_cap(cap.0) {
        Some(h) => Ok(Cap(h)),
        None => Err(Error::PermissionDenied),
    }
}

/// Drop a capability from this service's table.
///
/// Authority you no longer need is authority you should not hold. This is also how a table slot is
/// returned after a transfer failed and left the capability with you (CLAUDE.md 8.5).
pub fn remove(ctx: &ServiceContext, cap: Cap) {
    ctx.remove_cap(cap.0);
}

/// A grantable capability to THIS service's own endpoint, to hand to someone who must reply.
///
/// The shape behind request/reply: the caller sends one of these so the replier has somewhere to
/// answer, and the kernel wakes the caller with `ReplyDead` if the replier dies holding it, so a
/// reply that will never come is reported rather than waited for (CLAUDE.md 8.6).
pub fn self_grant(ctx: &ServiceContext) -> Result<Cap, Error> {
    match ctx.self_grant_handle() {
        Some(h) => Ok(Cap(h)),
        None => Err(Error::PermissionDenied),
    }
}
