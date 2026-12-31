// SPDX-License-Identifier: MIT OR Apache-2.0
//! Random numbers nobody can guess, for keys (`docs/random-numbers.md`).
//!
//! The `random` service makes them from every source the machine has: the processor's generator where there is one, the timing of its own
//! work, and what drivers of hardware generators [`offer`]. So a machine whose processor has none can make keys too.
//!
//! **When there is not enough, you are told, and there is no fallback.** A key made from a clock works as well as a good one until
//! somebody guesses it, so a program that needs a key and gets [`Error::Failed`] must stop there.
//!
//! **Authority:** a send capability to `random` (`ipc_send = ["random"]`).
//!
//! ```ignore
//! let key: [u8; 32] = gs::random::bytes(&ctx)?;
//! ```
use crate::error::Error;
use godspeed_sdk::ipc::Message;
use godspeed_sdk::service_context::ServiceContext;

/// What the service is asked and answers. A program uses the functions below.
pub mod wire {
    /// `[GIVE, how many]`, answered `[OK, the bytes]`.
    pub const GIVE: u8 = 1;
    /// `[OFFER, bytes]`, answered `[OK]`.
    pub const OFFER: u8 = 2;
    /// `[STATUS]`, answered `[OK, ready, has the processor a generator, is the timing good, u32 hundredths of a bit a sample, u32 offers,
    /// u32 requests answered]`.
    pub const STATUS: u8 = 3;
    pub const STATUS_LEN: usize = 16;
    pub const OK: u8 = 0;
    /// Too little has been gathered to make anything from.
    pub const NOT_ENOUGH: u8 = 1;
    pub const REFUSED: u8 = 2;
    /// The most bytes one request is given.
    pub const GIVE_MAX: usize = 64;
}

const SERVICE: &str = "random";
/// The service answers in under a millisecond; a machine under load gets this long.
const SECS: i64 = 5;

fn ask(ctx: &ServiceContext, what: &[u8]) -> Result<Message, Error> {
    let msg = Message::from_bytes(what);
    let got = match crate::call::request_within(ctx, SERVICE, &msg, SECS) {
        // It was replaced while it held the request. Asking again costs nothing: nobody was given those numbers.
        Err(Error::PeerDied) => {
            let _ = crate::cap::reacquire(ctx, SERVICE);
            crate::call::request_within(ctx, SERVICE, &msg, SECS)?
        }
        r => r?,
    };
    match got.payload_bytes().first() {
        Some(&wire::OK) => Ok(got),
        Some(&wire::NOT_ENOUGH) => Err(Error::Failed),
        Some(&wire::REFUSED) => Err(Error::InvalidInput),
        _ => Err(Error::Malformed),
    }
}

/// Fill `out`. On an error none of it may be used.
///
/// [`Error::Failed`] when the machine has not gathered enough to make anything from, which some machines never do.
pub fn fill(ctx: &ServiceContext, out: &mut [u8]) -> Result<(), Error> {
    for c in out.chunks_mut(wire::GIVE_MAX) {
        let m = ask(ctx, &[wire::GIVE, c.len() as u8])?;
        c.copy_from_slice(m.payload_bytes().get(1..1 + c.len()).ok_or(Error::Malformed)?);
    }
    Ok(())
}

/// `N` random bytes: a key, a nonce. See [`fill`].
pub fn bytes<const N: usize>(ctx: &ServiceContext) -> Result<[u8; N], Error> {
    let mut out = [0; N];
    fill(ctx, &mut out)?;
    Ok(out)
}

/// Give the service numbers from a hardware generator this program drives. They are mixed into what everybody is given, and can only make
/// it better: the service counts them for nothing, since it cannot tell a generator from a program that says it has one.
pub fn offer(ctx: &ServiceContext, bytes: &[u8]) -> Result<(), Error> {
    let mut m = [0u8; 1 + wire::GIVE_MAX];
    for c in bytes.chunks(wire::GIVE_MAX) {
        m[0] = wire::OFFER;
        m[1..1 + c.len()].copy_from_slice(c);
        ask(ctx, &m[..1 + c.len()])?;
    }
    Ok(())
}

/// Where the numbers come from on this machine.
#[derive(Clone, Copy, Debug)]
pub struct Status {
    /// Is there enough to give anybody anything?
    pub ready: bool,
    /// Has the processor, or the chip it is in, a generator the kernel can ask?
    pub processor: bool,
    /// Did the timing of the service's own work pass its check?
    pub timing: bool,
    /// How hard one timing is to guess, by the check's measure, in hundredths of a bit.
    pub timing_hundredths: u32,
    /// How many times a driver has offered numbers.
    pub offers: u32,
    /// How many requests were answered.
    pub answered: u32,
}

/// Ask the service where its numbers come from.
pub fn status(ctx: &ServiceContext) -> Result<Status, Error> {
    let m = ask(ctx, &[wire::STATUS])?;
    let p = m.payload_bytes();
    if p.len() < wire::STATUS_LEN { return Err(Error::Malformed); }
    let word = |at: usize| u32::from_le_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]]);
    Ok(Status { ready: p[1] != 0, processor: p[2] != 0, timing: p[3] != 0, timing_hundredths: word(4), offers: word(8), answered: word(12) })
}
