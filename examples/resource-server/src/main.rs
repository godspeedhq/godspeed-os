// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! resource-server - MINT a delegated resource capability a service OWNS (§7.10, P2).
//!
//! This is the third capability operation the examples teach. Capability USE is in
//! examples/00-hello + examples/ping; capability TRANSFER is in examples/cap-grant;
//! capability MINT is here. It is the "a file is a capability" mechanism: a service asks
//! the kernel to allocate a fresh, opaque resource it owns, mints a real kernel cap for it,
//! and hands a copy to a client. The kernel mints/validates/routes/revokes the cap exactly
//! as for an endpoint cap - but it never learns what the resource MEANS. Only this service
//! does (Commandment III, §4.4). `services/fs` is this pattern grown up: its resource IS a
//! file, minted on Open and revoked on delete.
//!
//! Minting is GATED (Commandment VII, §7.10): `resource_mint` needs the RESOURCE_MINT
//! authority, which arrives in the SPAWN REQUEST - the `privbits::RESOURCE_MINT` in this
//! service's row in the supervisor's spawn table, as `fs`'s row carries it - and which the
//! kernel refuses unless the supervisor may itself delegate it. Nothing is granted by name.
//! Only the `resource-test` build (`osdev test resource-server`) spawns this service. There
//! this example is REAL and QEMU-PROVEN: it mints a resource, narrows a READ-ONLY copy, grants
//! it to its client `examples/holder`, and serves holder's invocations - holder then proves
//! use / non-escalation / revoke. Spawned without the grant, `gs::resource::mint` returns
//! `Err(PermissionDenied)` and the service idles (loud, bounded degradation - Commandment V). `fs` is the production proof of the same pattern (shell `fcap`, §22 Test 14).

#![no_std]
#![no_main]

use godspeed::{self as gs, ipc::Message, ServiceContext};


// Resource operations - the FIRST payload byte of a badged invocation (mirrors fs's FOP_*).
// The kernel has already validated the cap holds the invoked right; this service additionally
// enforces that the op needs <= that right (the non-escalation check, §7.3).
const OP_READ:  u8 = 1; // needs gs::cap::READ
const OP_WRITE: u8 = 2; // needs gs::cap::WRITE
const OP_CLOSE: u8 = 4; // retire the resource: revoke it (any holder may close their handle)

// Reply codes (this service's tiny protocol; a real one is richer - see fs's FS_OK/FS_ERR).
const OK:     u8 = 0;
const DENIED: u8 = 1; // op required a right the validated cap lacked (non-escalation)

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    ctx.log("resource-server: starting");

    // Mint a delegated resource this service OWNS. The kernel registers a fresh opaque
    // ResourceId at generation 0, records THIS service's endpoint as its owner, and returns
    // a real cap carrying the rights we asked for. We mint it READ-ONLY (plus GRANT so we can
    // derive a copy to hand to a client - mirrors fs's `want | gs::cap::GRANT`): the copy `holder`
    // gets therefore CANNOT widen to WRITE (§7.3), which is what makes holder's write-denial a
    // REAL non-escalation rather than an arbitrary refusal. Minting is gated: without the
    // RESOURCE_MINT authority (carried in the spawn request, as for fs), this returns an Err
    // and we degrade gracefully.
    let (resource_id, cap) = match gs::resource::mint(&ctx, gs::cap::READ | gs::cap::GRANT) {
        Ok(minted) => minted,
        Err(_) => {
            ctx.log("resource-server: no RESOURCE_MINT cap (gated, §7.10) - idling. It arrives as a privilege bit in the supervisor's spawn row for this service; fs is the real resource server.");
            gs::ipc::park(&ctx)
        }
    };
    ctx.log_fmt(format_args!(
        "resource-server: minted resource {} (we own it; the kernel tracks only the id + owner)",
        resource_id
    ));

    // Hand the client (`holder`) a copy of the cap. `gs::cap::duplicate` copies it into a fresh slot;
    // rights can only NARROW on transfer, never widen (§7.3) - the copy carries exactly our
    // READ | GRANT and can never out-reach the original, so holder genuinely cannot WRITE. We keep
    // the owned resource (we serve it via the kernel-set badge, not the cap) and drop our copy of
    // the handed-out cap on success - authority MOVES, it does not silently duplicate. `holder` is a
    // send peer our spawn request names, so `gs::cap::acquire` is allowed (not ambient, §3.1); the
    // supervisor spawns holder BEFORE us, so by here it is registered in the kernel directory.
    if let Ok(copy) = gs::cap::duplicate(&ctx, cap) {
        match gs::cap::acquire(&ctx, "holder") {
            Ok(holder) => {
                let note = Message::from_bytes(b"a cap to a resource I own");
                match gs::ipc::send_granting(&ctx, holder, copy, &note) {
                    Ok(())  => ctx.log("resource-server: granted a resource cap to holder"),
                    Err(_)  => gs::cap::remove(&ctx, copy), // send failed: reclaim the untransferred copy (no leak)
                }
            }
            Err(_) => {
                ctx.log("resource-server: no 'holder' to grant to (expected when run standalone)");
                gs::cap::remove(&ctx, copy);
            }
        }
    }
    // The id of the resource whose holder we are waiting to see go (the last part of this example, below).
    let mut watched: Option<u64> = None;
    let mut said_held = false;

    // fs drops its own minted cap after handing the client a copy - it serves the resource
    // through the unforgeable badge, never the cap. We do the same.
    gs::cap::remove(&ctx, cap);

    // Serve the resource. A holder USES its cap by invoking it (`resource_invoke`); the kernel
    // validates the cap (generation + the invoked right) and routes the message HERE, badged
    // with (resource_id, right). The badge is set ONLY by the kernel after that check, so its
    // presence is unforgeable proof of a real, live cap on a resource we own.
    ctx.log("resource-server: serving resource API");
    loop {
        // While a client holds the watched resource, wake each second and ASK whether it still does. The kernel wakes
        // nobody when a last capability goes, so an owner asks when it matters: here on a clock, in `net-stack` when
        // its table is full.
        let msg = match watched {
            None => gs::ipc::recv(&ctx),
            Some(rid) => match gs::ipc::recv_within(&ctx, 1) {
                Some(m) => m,
                None => {
                    match gs::resource::held(&ctx, rid) {
                        Ok(true) if !said_held => {
                            ctx.log_fmt(format_args!("resource-server: resource {} is still held (the kernel says so, not who)", rid));
                            said_held = true;
                        }
                        Ok(true) => {}
                        // Final: only we could make another capability to it, and we have not. Let it go.
                        Ok(false) => {
                            let freed = gs::resource::revoke(&ctx, rid);
                            ctx.log_fmt(format_args!(
                                "resource-server: nobody holds resource {} any more - its client ended without closing it; released: {}", rid, freed));
                            watched = None;
                        }
                        Err(_) => {
                            ctx.log("resource-server: the kernel says we do not own the resource we are watching");
                            watched = None;
                        }
                    }
                    continue;
                }
            },
        };
        // The reply cap the holder embedded in the invocation (so we can answer it). It is
        // ONE-SHOT and holds a slot in our table until removed, so every answer below goes through
        // `gs::ipc::reply`, which answers without blocking and gives the slot back. Answering with a
        // plain send kept the slot: one leaked per invocation until the table was full (CLAUDE.md
        // 8.5) - the same leak the `console` service had, found by the 2026-10-09 audit.
        let reply = gs::ipc::take_sent_cap(&ctx);

        match gs::resource::last_badge(&ctx) {
            Some((rid, right)) => {
                // A kernel-validated invocation. Learn the op, then enforce op <= right: a
                // READ-validated cap must NEVER drive a WRITE (the load-bearing non-escalation
                // check, §7.3). The kernel already blocked a cap that lacked the invoked right;
                // this is the owner's matching check on the operation it is about to perform.
                let op = msg.payload_bytes().first().copied().unwrap_or(0);
                let needed = match op {
                    OP_READ  => gs::cap::READ,
                    OP_WRITE => gs::cap::WRITE,
                    _        => 0,
                };
                if op != OP_CLOSE && needed & right == 0 {
                    ctx.log("resource-server: denied - op needs a right the cap lacks (non-escalation)");
                    if let Some(r) = reply { let _ = gs::ipc::reply(&ctx, r, &Message::from_bytes(&[DENIED])); }
                    continue;
                }

                match op {
                    OP_READ | OP_WRITE => {
                        // ... act on the resource `rid` here (fs reads/writes the file it maps
                        // this id to). The kernel never learns what `rid` means - we do.
                        if let Some(r) = reply { let _ = gs::ipc::reply(&ctx, r, &Message::from_bytes(&[OK])); }
                    }
                    OP_CLOSE => {
                        // Revoke the resource: a generation bump makes EVERY outstanding cap to
                        // it go stale, so the holder's next use returns CapRevoked (§7.5/§7.10).
                        // Owner-gated by the kernel - ownership is the check. fs does this on
                        // delete/close.
                        gs::resource::revoke(&ctx, rid);
                        if let Some(r) = reply { let _ = gs::ipc::reply(&ctx, r, &Message::from_bytes(&[OK])); }
                        // A client that closes tells us it is done. One that DIES does not, so hand it a second
                        // resource and watch what happens when it is killed holding it.
                        if watched.is_none() { watched = grant_second(&ctx); }
                    }
                    _ => {
                        if let Some(r) = reply { let _ = gs::ipc::reply(&ctx, r, &Message::from_bytes(&[DENIED])); }
                    }
                }
            }
            None => {
                // No badge: an ordinary name-addressed message (not a cap invocation). A real
                // server would handle its plain protocol here (fs serves Open this way).
                ctx.log("resource-server: ignoring non-badged message (no resource cap invoked)");
                // Nothing to answer, but a cap that arrived with it still holds a slot.
                if let Some(r) = reply { gs::cap::remove(&ctx, r); }
            }
        }
    }
}

/// Mint a second resource and hand `holder` the capability to it, with the resource's id in the message. The id is a
/// number and confers nothing: `holder` asks the kernel about it and is refused, because only an owner may ask.
/// Returns the id to watch. Our own copy is removed, or it would count as a holder for ever.
fn grant_second(ctx: &ServiceContext) -> Option<u64> {
    let holder = gs::cap::acquire(ctx, "holder").ok()?;
    let (rid, cap) = gs::resource::mint(ctx, gs::cap::READ | gs::cap::GRANT).ok()?;
    let sent = match gs::cap::duplicate(ctx, cap) {
        Ok(copy) => {
            let ok = gs::ipc::send_granting(ctx, holder, copy, &Message::from_bytes(&rid.to_le_bytes())).is_ok();
            if !ok { gs::cap::remove(ctx, copy); }
            ok
        }
        Err(_) => false,
    };
    gs::cap::remove(ctx, cap);
    if !sent {
        ctx.log("resource-server: the second resource could not be handed over - released");
        gs::resource::revoke(ctx, rid);
        return None;
    }
    Some(rid)
}
