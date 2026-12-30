// SPDX-License-Identifier: MIT OR Apache-2.0
//! A request with up to 64 KiB beside it, each way (CLAUDE.md 8.5).
//!
//! A message is 4 KiB, and one exchange costs far more than copying one. So a program that moves much data asks less often, with more each time:
//!
//! ```ignore
//! // The one who asks. `buf` holds the request and then the reply; `data` receives what comes beside it.
//! let (n, got) = gs::attach::request(ctx, "store", &req, &mut buf, &[], &mut data, 5)?;
//!
//! // The one who answers, with the reply capability that came with the request, before it replies:
//! let room = gs::attach::room(ctx, reply)?;
//! gs::attach::write(ctx, reply, 0, &block[..room.min(block.len())])?;
//! gs::ipc::reply(ctx, reply, &done)?;
//! ```
//!
//! The kernel copies every byte: nothing is shared, and the one who is asked can touch the bytes only until it replies. The message still says what they are.
//!
//! **[`Error::Busy`] means nothing was sent.** The kernel has eight places for attachments, for the whole machine, and a program can also be given a full queue as an answer
//! for a message. Do the same work in 4 KiB pieces, as [`crate::fs`] does by itself, or ask again.

use godspeed_sdk::ipc::IpcError;
use godspeed_sdk::service_context::{CallTo, ServiceContext};

use crate::cap::Cap;
use crate::error::Error;

/// The most bytes one attachment carries.
pub const MAX: usize = 64 * 1024;

/// Ask `peer`, with `give` beside the request and `take` for what comes back beside the reply. `buf` takes the reply, and must have room for the request
/// too. Returns the lengths of the reply and of what came beside it.
///
/// # Errors
/// - [`Error::Busy`] - nothing was sent (see the module's notes).
/// - [`Error::Unreachable`] - nothing was sent: no such peer, or it is gone.
/// - [`Error::OutcomeUnknown`] - no answer in `secs`, and [`Error::PeerDied`] - it died before answering. **It may have happened.**
pub fn request(
    ctx: &ServiceContext, peer: &str, req: &[u8], buf: &mut [u8], give: &[u8], take: &mut [u8], secs: i64,
) -> Result<(usize, usize), Error> {
    call(ctx, CallTo::Peer(peer), req, buf, give, take, secs)
}

/// [`request`], of the owner of the resource `cap` names (a file, a connection), using `right` of it.
pub fn invoke(
    ctx: &ServiceContext, cap: Cap, right: u8, req: &[u8], buf: &mut [u8], give: &[u8], take: &mut [u8], secs: i64,
) -> Result<(usize, usize), Error> {
    call(ctx, CallTo::Resource(cap.0, right), req, buf, give, take, secs)
}

fn call(
    ctx: &ServiceContext, to: CallTo<'_>, req: &[u8], buf: &mut [u8], give: &[u8], take: &mut [u8], secs: i64,
) -> Result<(usize, usize), Error> {
    if give.len() > MAX || req.len() > buf.len() { return Err(Error::InvalidInput); }
    buf[..req.len()].copy_from_slice(req);
    let room = take.len().min(MAX);
    match ctx.call_attached(to, buf, req.len(), give, &mut take[..room], secs) {
        Ok(Some(n)) => Ok(n),
        Ok(None) => Err(Error::OutcomeUnknown),
        Err(IpcError::ReplyDead) => Err(Error::PeerDied),
        Err(e) => Err(crate::ipc::from_ipc(e)),
    }
}

/// How many bytes came beside the request that `reply` answers. [`Error::PeerDied`] if none can have: it was sent without an attachment, or its call is over.
pub fn sent(ctx: &ServiceContext, reply: Cap) -> Result<usize, Error> {
    ctx.attachment_read(reply.0, 0, &mut []).map_err(over)
}

/// Copy what came beside the request into `buf`, from byte `off` of it. Returns how many bytes, fewer than `buf` holds at the end.
pub fn read(ctx: &ServiceContext, reply: Cap, off: usize, buf: &mut [u8]) -> Result<usize, Error> {
    if buf.is_empty() { return Ok(0); }
    ctx.attachment_read(reply.0, off, buf).map_err(over)
}

/// How many bytes the one who asked has room for beside the reply. Errors as [`sent`].
pub fn room(ctx: &ServiceContext, reply: Cap) -> Result<usize, Error> {
    ctx.attachment_write(reply.0, 0, &[]).map_err(over)
}

/// Copy `data` into what goes back beside the reply, from byte `off` of it. Write from the start and leave no gap: what was not written cannot be sent.
pub fn write(ctx: &ServiceContext, reply: Cap, off: usize, data: &[u8]) -> Result<(), Error> {
    if data.is_empty() { return Ok(()); }
    ctx.attachment_write(reply.0, off, data).map(|_| ()).map_err(over)
}

/// The call being over is the one who asked having gone: no reply will reach it either.
fn over(e: IpcError) -> Error {
    if e == IpcError::ReplyDead { Error::PeerDied } else { crate::ipc::from_ipc(e) }
}
