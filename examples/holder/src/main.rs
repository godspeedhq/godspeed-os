// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! `holder` - the CLIENT half of delegated resource capabilities (§7.10, P2). The use-side
//! counterpart to `examples/resource-server` (the owner/mint side), exactly as `ping` is to `pong`.
//!
//! resource-server MINTS a resource it owns, narrows a **READ-ONLY** copy of the cap, and GRANTs it
//! to holder over IPC (an embedded cap, §8.5). holder receives that cap and proves the three
//! properties that make it a GENUINE capability (§7.3), not a service-level token:
//!
//!   1. USE            - invoke READ  -> the owner serves it -> `holder: read OK`.
//!   2. NON-ESCALATION - invoke WRITE on the READ-ONLY cap -> the KERNEL refuses it
//!                       (`CapInsufficientRights`: rights cannot widen, §7.3) ->
//!                       `holder: write denied (non-escalation)`.
//!   3. REVOCABLE      - tell the owner to revoke (OP_CLOSE), then invoke again -> the cap is stale
//!                       (`CapRevoked`, the generation bump of §7.5) -> `holder: revoked (CapRevoked)`.
//!
//! A `resource_invoke` is the "send" of a resource cap: holder never name-addresses resource-server.
//! The KERNEL validates the cap (generation + the invoked right) and routes the message to the
//! resource's OWNER, badged with the opaque resource id - authority by capability, not by identity
//! (Commandments VII/IX). holder embeds a per-invoke reply cap (a SEND copy of its OWN endpoint) so
//! the owner can answer; that is the only channel the owner has back to holder.
//!
//! Commandments this teaches (the use half of mint/use):
//!   VI   - it talks over IPC + a capability, never shared memory.
//!   VII  - it acts ONLY through the cap it was granted; it holds no ambient authority and names no
//!          one. A read-only cap that cannot write is non-escalation made mechanical.
//!   VIII - it waits on the owner's REPLY (truth), never a fixed sleep; a denial/revoke is a returned
//!          error it reads, not a timeout it guesses (§8.6).
//!   IX   - it assumes the granted cap can be pulled out from under it: after revoke, the next use
//!          fails loudly with CapRevoked rather than silently succeeding (§7.5, §26.7).
//!   X    - the resource's MEANING is policy in resource-server; the kernel only mints/validates/
//!          routes/revokes the cap and never learns what it is (§4.4, §26.10).

#![no_std]
#![no_main]

use godspeed::{self as gs, ServiceContext};
use gs::ipc::Message;
// The kernel's EXACT refusals, for the hand-rolled `invoke` below ONLY: this example exists to show that
// a read-only cap is refused as `CapInsufficientRights` and a revoked one as revoked, so it is the kind of
// program `gs::ipc::exact` is for. An ordinary program reads `gs::Error`.
use gs::ipc::exact::{CapError, IpcError};


// Resource operations - the FIRST payload byte of a badged invocation (mirrors resource-server's
// OP_* / fs's FOP_*). The kernel validates the cap holds the invoked RIGHT; the owner additionally
// enforces op <= right. These OP codes are this example's tiny protocol, not kernel constants.
const OP_READ:  u8 = 1; // owner needs gs::cap::READ
const OP_WRITE: u8 = 2; // owner needs gs::cap::WRITE
const OP_CLOSE: u8 = 4; // retire the resource: the owner revokes it

const REPLY_OK: u8 = 0; // resource-server's "ok" reply byte

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    ctx.log("holder: starting");

    // 1. Receive the GRANTED resource cap. resource-server sent us a message carrying an embedded
    //    cap (§8.5); the kernel placed the cap in OUR table and `gs::ipc::take_sent_cap` hands it to us.
    //    We block until it arrives - wait on truth, not a sleep (Commandment VIII). Any plain message
    //    with no embedded cap is not what we want; loop until we actually hold the cap.
    let cap = loop {
        let _ = gs::ipc::recv(&ctx);
        if let Some(c) = gs::ipc::take_sent_cap(&ctx) {
            ctx.log("holder: received a resource cap (granted by resource-server)");
            break c;
        }
        ctx.log("holder: message had no embedded cap - waiting for the grant");
    };

    // 2. USE (§7.3 - a real cap is usable for what it permits). Invoke READ: the kernel validates our
    //    cap holds gs::cap::READ and routes the op to the owner, which serves it and replies OK.
    match invoke(&ctx, cap, gs::cap::READ, OP_READ) {
        Ok(reply) if reply.payload_bytes().first() == Some(&REPLY_OK) =>
            ctx.log("holder: read OK"),
        Ok(_)  => ctx.log("holder: read FAIL - owner did not reply OK"),
        Err(_) => ctx.log("holder: read FAIL - the cap could not be used"),
    }

    // 3. NON-ESCALATION (§7.3 - rights cannot widen). Our cap is READ-ONLY. Invoke WRITE: the KERNEL
    //    rejects it with CapInsufficientRights because the cap lacks gs::cap::WRITE - the request never
    //    even reaches the owner. This is the load-bearing proof that a narrowed cap cannot out-reach
    //    its rights; a read-only cap is read-only, mechanically.
    match invoke(&ctx, cap, gs::cap::WRITE, OP_WRITE) {
        Err(IpcError::CapError(CapError::CapInsufficientRights)) =>
            ctx.log("holder: write denied (non-escalation)"),
        Ok(_)  => ctx.log("holder: write FAIL - a READ-ONLY cap WROTE (escalation!)"),
        Err(e) => { let _ = e; ctx.log("holder: write FAIL - denied, but not for the expected reason"); }
    }

    // 4. REVOCABLE (§7.5 / §7.10 - a generation bump invalidates every outstanding cap). Ask the
    //    owner to revoke the resource (OP_CLOSE; the owner alone may revoke what it owns), then use
    //    the cap once more. It is now stale, so the kernel's generation check fails with CapRevoked -
    //    the same mechanism fs uses to revoke a file cap on delete/close. A revoked cap fails LOUDLY,
    //    never silently succeeds (Commandment IX / §26.7).
    let _ = invoke(&ctx, cap, gs::cap::READ, OP_CLOSE);   // trigger the owner's revoke
    match invoke(&ctx, cap, gs::cap::READ, OP_READ) {
        // The kernel's generation check on the revoked resource returns CapRevoked (the resource was
        // marked Revoked, §7.5). The SDK surfaces that generation-mismatch family as EndpointDead, so
        // in practice it arrives here as EndpointDead - the cap is gone, which is exactly the revoke
        // property under test. We accept either spelling; both mean "stale, no longer usable".
        Err(IpcError::EndpointDead) | Err(IpcError::CapError(CapError::CapRevoked)) =>
            ctx.log("holder: revoked (CapRevoked)"),
        Ok(_)  => ctx.log("holder: revoke FAIL - the cap is still usable after revoke"),
        Err(e) => { let _ = e; ctx.log("holder: revoke FAIL - failed, but not as revoked"); }
    }

    ctx.log("holder: done (use / non-escalation / revoke all checked)");

    // 5. AN OWNER'S QUESTION IS THE OWNER'S (CLAUDE.md 7.10). resource-server now sends a second capability, with the
    //    resource's id as the payload. We hold it, and we know its id, and neither lets us ask who else holds it:
    //    the kernel answers `ResourceHeld` to the owner alone. Then we keep it until we are killed, closing nothing,
    //    and the owner learns we are gone by asking.
    loop {
        let msg = gs::ipc::recv(&ctx);
        if gs::ipc::take_sent_cap(&ctx).is_none() { continue; }
        let mut id = [0u8; 8];
        let p = msg.payload_bytes();
        if p.len() != id.len() { continue; }
        id.copy_from_slice(p);
        match gs::resource::held(&ctx, u64::from_le_bytes(id)) {
            Err(gs::Error::PermissionDenied) => ctx.log("holder: refused an answer about a resource it does not own"),
            _ => ctx.log("holder: held FAIL - the kernel answered a task that is not the owner"),
        }
        ctx.log("holder: holding a second capability, and will not close it");
        break;
    }

    // Nothing left to do - park rather than spin (Commandment V: bounded, quiet idle).
    gs::ipc::park(&ctx)
}

/// How long `holder` waits for an owner to answer an invocation before calling it dead.
///
/// A number rather than "forever". The owner is a local service answering a one-byte operation, so
/// seconds is already generous; what matters is that the bound EXISTS (26.6).
const INVOKE_SECS: i64 = 5;

/// Invoke the resource cap `cap` for operation `op`, asking the kernel to validate `right`.
///
/// This is the client's "send" of a delegated resource cap (the mirror of the shell's `fc_invoke`,
/// `services/shell`): derive a per-invoke reply cap from our OWN endpoint (a SEND|GRANT copy), then
/// `resource_invoke`. On `Ok` the kernel routed the op to the owner and embedded our reply cap, so we
/// block for the owner's reply. On `Err` the kernel REJECTED the invocation (the cap lacks `right` -
/// non-escalation - or is stale/revoked), so no reply will come: we reclaim the reply slot (no leak,
/// §26.6) and return the error for the caller to read. We NEVER recv after a rejected invoke (that
/// would block forever waiting for a reply the owner was never asked to send).
/// **This is the protocol by hand, on purpose - it is not how you should write one.**
///
/// The standard library does this in `resource::invoke`, and does it better: it also STASHES a
/// reply that is not ours, which is what makes the same code safe in a service that also serves
/// clients. A plain wait takes whatever lands next and can swallow a client request (CLAUDE.md
/// 8.2). That wrapper is crate-internal today because its signature carries the stash, and
/// making it public is an API decision rather than a rename; `gs::file::File` is the wrapped
/// form for files. This example keeps the long hand so the protocol is visible.
fn invoke(ctx: &ServiceContext, cap: gs::cap::Cap, right: u8, op: u8) -> Result<Message, IpcError> {
    // Our endpoint's own SEND|GRANT handle, then a fresh one-message copy to embed as the reply cap.
    let self_grant = match gs::cap::self_grant(ctx) {
        Ok(h)  => h,
        Err(_) => return Err(IpcError::EndpointDead), // no endpoint to reply on (should not happen)
    };
    let reply = match gs::cap::duplicate_once(ctx, self_grant) {
        Ok(r)  => r,
        Err(_) => return Err(IpcError::EndpointDead), // cap table full (should not happen)
    };
    match ctx.resource_invoke(cap.handle(), right, reply.handle(), &Message::from_bytes(&[op])) {
        // Routed. Now WAIT ON TRUTH INCLUDING FAILURE (Commandment VIII).
        //
        // This was `ctx.recv()` - unbounded - and it is the reason this example is being corrected:
        // an owner that received the invocation and then died would never reply, and `holder` would
        // block until the machine was rebooted. The kernel cannot rescue us here the way it rescues
        // a named-peer `Call`: a `resource_invoke` is a SEND, so the kernel is never told a reply is
        // awaited and `ReplyDead` (8.6) does not reach this path (`backlog/46`).
        //
        // The bound is therefore ours to set: a plain deadline wait, `gs::ipc::recv_within`. (This
        // used the SDK's abortable wait, which reads the console's quit keys; a service with no
        // console foreground never sees input, so that was this same deadline wait.)
        //
        // The reply cap is NOT reclaimed on any path below: the send embedded it, and 8.5 removes an
        // embedded cap from the sender's table, so the slot is already the kernel's. Removing it
        // again removes whatever has since been put there.
        Ok(()) => match gs::ipc::recv_within(ctx, INVOKE_SECS) {
            Some(m) => Ok(m),
            // The owner never answered within the bound. Say which failure this is rather than
            // returning something vague: from a holder's side it is indistinguishable from the
            // replier dying, which is exactly what `ReplyDead` names.
            None => Err(IpcError::ReplyDead),
        },
        Err(e)  => { gs::cap::remove(ctx, reply); Err(e) } // rejected: reclaim the unused reply slot, report
    }
}
