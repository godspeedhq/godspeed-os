// SPDX-License-Identifier: GPL-2.0-only
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! `supervisor` - restart authority + name authority. TCB member (§6.1), but **RESTARTABLE**: the
//! kernel respawns it on death, unconditionally and forever (Path C / Phase 6, §6.2), and the
//! respawned instance RECONCILES - adopting the still-running services by name rather than
//! duplicating them. The only unkillable component is the kernel.
//!
//! What it does, in order:
//!   1. Spawns `events`, then `console` (the display changes hands once, early).
//!   2. In non-bare-metal builds, `pong` on core 1 then `ping` on core 0 (§23.2), then the probes.
//!   3. Spawns the service set: time, control, power, hw-enumerator, the USB hosts, block-driver, fs,
//!      shell, the radio and audio drivers, nic-driver, net-stack - in dependency order
//!      (`services/README.md`).
//!   4. Asks each reporting USB host for its device report, converges, and logs "supervisor: ready". A
//!      USB device's driver - `wifi-usb` - is started on that report and on every later one (`usb_report`),
//!      never in step 3.
//!   5. Runs the main loop - death notices, operator commands, USB device reports - forever.
//!
//! This header said "Non-restartable" and "Yields indefinitely (death-notification restart loop
//! deferred to Phase 6)". Phase 6 shipped: the loop is near the end of `service_main`, and the supervisor is the
//! worked example of §6.2. Someone reading this file to learn the restart model was told the opposite
//! of the system.
//!
//! The kernel wires a spawn request's declared send peers by name at spawn time; where the supervisor
//! already holds a peer's cap it INSTALLS that cap instead (`spawn_wired`, from the name-cap map).

#![no_std]
#![no_main]

use godspeed as gs;
use godspeed_sdk::{ServiceContext, CapHandle, ipc::Message};
use godspeed_sdk::service_context::DeadlineOutcomeInto;
use godspeed_sdk::service_context::{death, supcmd, LastRecv};
use godspeed_usb::{devlist, usbdev};

// The probe parameter table is ONE file, shared by source with the other principal that spawns probes
// (a probe respawns its own victim): `mod probes`, included from `probe/src/table.rs` below. A second
// copy of those parameters would be a second truth (Commandment III).


// ---------------------------------------------------------------------------------------------
// The operator command channel (step C).
//
// The supervisor's endpoint now receives TWO kinds of message, told apart by the first byte:
//
//   death notice   "pong" 0x00 'K' "shell"       <- kernel-generated; a service name, [a-z0-9-], a NUL,
//                  "pong" 0x00 'F' <kind> <addr>    then how it ended (`death`; addr is u64 LE)
//   command        0x01 'R' <core u32 LE> "pong" <- 0x01 cannot begin a name, so this is unambiguous
//
// Why a command channel exists at all: `control` used to do `kill` then `spawn` ITSELF, asking the
// KERNEL to spawn by name. That only ever worked because the kernel held every service image. Once
// an image lives here, only this service can respawn it - which is what 14.4 always said
// (`supervisor.restart(name, placement_override)`); the code was going around it.
// See `docs/service-ownership.md`.
// ---------------------------------------------------------------------------------------------

// The command bytes, the reply status and the wire layout live in `godspeed_sdk::service_context::supcmd`,
// shared with every caller. RESTART kills if alive, then spawns; a `core` of `u32::MAX` means
// "re-evaluate placement" (9.2). SPAWN starts a service that is not running - for the same reason as
// RESTART: once an image lives here the kernel has no row to spawn it from, so the shell's `spawn` must
// come through this channel. The reply status is one byte, so a caller can log the truth rather than
// assume success.

/// `REPLACE` and `BUILTIN` on an image that is not a development one: it can do neither.
#[cfg(not(development))]
fn replace_command(_: &ServiceContext, _: &mut NameCapMap, _: &UsbState, _: &installed::Installed, _: bool, _: &str)
    -> Result<bool, check::Text> { Ok(false) }

/// Start the built-in `name` from its unpacked replacement (`to_file`), or from its own image again (CLAUDE.md 14.1,
/// backlog/fixed/149). Everything that can refuse is asked before the running service is stopped. `Ok(false)`: asked to put
/// back one that is not replaced.
#[cfg(development)]
#[inline(never)]
fn replace_command(ctx: &ServiceContext, map: &mut NameCapMap, usb: &UsbState, inst: &installed::Installed, to_file: bool, name: &str)
    -> Result<bool, check::Text> {
    let say = |args: core::fmt::Arguments<'_>| {
        let mut t = check::Text::new();
        let _ = core::fmt::Write::write_fmt(&mut t, args);
        t
    };
    if name == "supervisor" { return Err(say(format_args!("the supervisor cannot be replaced - it needs a new image"))); }
    if !to_file && !map.replaced.is(name) { return Ok(false); }
    if inst.holds(name) { return Err(say(format_args!("an installed package drives its device, so {} is not running", name))); }
    if to_file { map.replaced.load(ctx, name)?; } else { map.replaced.forget(name); }
    // Recorded while `fs` still serves: it may be the one replaced.
    map.replaced.record(ctx);
    ctx.log_fmt(format_args!("supervisor: {} now starts from {}", name, if to_file { "its REPLACEMENT" } else { "the BUILT-IN" }));
    let running = name_alive(ctx, name);
    // Not running and not kept running (`copier`, a USB device's driver with no device): its next start is the new one.
    if !running && !(is_watched(name) && usb.wanted(name)) { return Ok(true); }
    if running { let _ = ctx.kill(name); }
    if respawn_retry(ctx, map, usb, name) { return Ok(true); }
    if !to_file { return Err(say(format_args!("the built-in did not start"))); }
    map.replaced.forget(name);
    let back = respawn_retry(ctx, map, usb, name);
    map.replaced.record(ctx);
    Err(say(format_args!("it could not be started - {}", if back { "the built-in is running again" } else { "and neither could the built-in" })))
}

/// Handle a command and answer it. Returns false if this was not a command at all.
///
/// The reply is NON-BLOCKING and the reply cap is reclaimed either way: a caller that has gone away
/// must never block the supervisor, which is the one service everything else depends on, and a
/// retained return address burns a cap-table slot per request (the `events` leak, §26.6).
fn handle_command(ctx: &ServiceContext, map: &mut NameCapMap, usb: &UsbState, events: &DevEvents,
                  inst: &mut installed::Installed, payload: &[u8], sender: LastRecv) -> bool {
    if payload.first() != Some(&supcmd::MARKER) { return false; }
    // WHO MAY CHANGE WHAT RUNS (backlog/fixed/118). Every holder of a send capability to this endpoint can send a
    // command, and the questions and USB reports come from tasks with no authority over services at all (`ask`,
    // the USB hosts). So a command that starts, stops or replaces something is done only for a sender the kernel
    // says held SERVICE_CONTROL with WRITE when it sent it (`last_recv`, read in the receive loop): the authority
    // the kernel's own `Kill` asks for (14.4). The questions stay open to every sender.
    //
    // A PACKAGE is narrower: its install, uninstall and handover are also done for a sender that held
    // PACKAGE_CONTROL, which no syscall checks and so cannot `Kill` anything. `godspeed-pm` holds that one, not
    // SERVICE_CONTROL (narrowed 2026-12-13). Restarting or starting a built-in service still needs SERVICE_CONTROL.
    let services = payload.len() > 1 && matches!(payload[1], supcmd::RESTART | supcmd::SPAWN | supcmd::REPLACE | supcmd::BUILTIN
        | supcmd::SWITCH);
    let packages = payload.len() > 1 && matches!(payload[1], supcmd::INSTALL | supcmd::UNINSTALL | supcmd::HANDOVER);
    let refused: Option<&[u8]> = if services && !sender.sender_controls {
        Some(b"refused: the sender does not hold service_control (CLAUDE.md 14.4)")
    } else if packages && !(sender.sender_controls || sender.sender_packages) {
        Some(b"refused: the sender holds neither service_control nor package_control (CLAUDE.md 14.4)")
    } else {
        None
    };

    // `supcmd::DEVICES`, `EVENTS` and `WHY` answer with a body rather than a status byte; everything else
    // leaves it empty.
    let mut body = [0u8; DEVICES_REPLY_MAX];
    let mut body_len = 0usize;

    // The new service's endpoint cap, when the spawn produced one - returned to the caller below.
    let mut spawned_cap: Option<CapHandle> = None;
    // ...and when that cap is one the supervisor does not keep, it is SENT rather than copied (below).
    let mut handed: Option<CapHandle> = None;
    // The reply capability, taken BEFORE the command runs. The kernel keeps one pending capability per task - the
    // one that came with the last message received - and a command that makes requests of its own (an install
    // reads the package from `fs`) receives replies that replace it. Taken after, an install's answer had nowhere
    // to go and `godspeed install` waited out its deadline on a package that had started.
    let reply = gs::ipc::take_sent_cap(ctx);
    let status = if let Some(why) = refused {
        ctx.log_fmt(format_args!("supervisor: command '{}' {}", payload[1] as char,
            core::str::from_utf8(why).unwrap_or("refused")));
        body[0] = supcmd::FAILED;
        body[1..1 + why.len()].copy_from_slice(why);
        body_len = 1 + why.len();
        supcmd::FAILED
    } else if payload.len() == 2 && payload[1] == supcmd::DEVICES {
        body_len = devices_answer(ctx, inst, usb, ctx.soc() != godspeed_sdk::service_context::soc::NONE, &mut body);
        supcmd::OK
    } else if payload.len() > 2 && payload[1] == supcmd::SWITCH {
        match switch_device(ctx, map, usb, &payload[2..]) {
            Ok(()) => supcmd::OK,
            Err(why) => {
                body[0] = supcmd::FAILED;
                body[1..1 + why.len()].copy_from_slice(why.as_bytes());
                body_len = 1 + why.len();
                supcmd::FAILED
            }
        }
    } else if payload.len() == 2 && payload[1] == supcmd::EVENTS {
        body_len = events.answer(&mut body);
        supcmd::OK
    } else if payload.len() > 2 && payload[1] == supcmd::DEATH {
        let name = core::str::from_utf8(&payload[2..]).unwrap_or("");
        body_len = events.death_answer(name, &mut body);
        supcmd::OK
    } else if payload.len() > 2 && payload[1] == supcmd::INSTALL {
        // `publisher/name version`: an installed package, checked from the disk and started (`installed.rs`).
        let spec = core::str::from_utf8(&payload[2..]).unwrap_or("");
        let mut it = spec.split(' ');
        match (it.next(), it.next(), it.next()) {
            (Some(pkg), Some(version), None) => match inst.start(ctx, pkg, version) {
                Ok(()) => supcmd::OK,
                Err(why) => {
                    ctx.log_fmt(format_args!("supervisor: installed {} {} NOT started: {}", pkg, version, why.as_str()));
                    let w = why.as_str().as_bytes();
                    let len = w.len().min(body.len() - 1);
                    body[0] = supcmd::FAILED;
                    body[1..1 + len].copy_from_slice(&w[..len]);
                    body_len = 1 + len;
                    supcmd::FAILED
                }
            },
            _ => supcmd::UNKNOWN,
        }
    } else if payload.len() > 2 && payload[1] == supcmd::HANDOVER {
        // `publisher/name version`: live where both versions can, a restart where they cannot (`installed.rs`).
        let spec = core::str::from_utf8(&payload[2..]).unwrap_or("");
        let mut it = spec.split(' ');
        match (it.next(), it.next(), it.next()) {
            (Some(pkg), Some(version), None) => {
                let live = inst.hand_over(ctx, pkg, version);
                let outcome = match live {
                    Ok(true) => Ok(b'H'),
                    // COLD: checked first, so a version that would not start never stops the one running.
                    Ok(false) => inst.verify(ctx, pkg, version).and_then(|()| {
                        inst.stop(ctx, pkg);
                        inst.start(ctx, pkg, version).map(|()| b'R')
                    }),
                    Err(why) => Err(why),
                };
                match outcome {
                    Ok(how) => { body[0] = supcmd::OK; body[1] = how; body_len = 2; supcmd::OK }
                    Err(why) => {
                        ctx.log_fmt(format_args!("supervisor: installed {} {} NOT started: {}", pkg, version, why.as_str()));
                        let w = why.as_str().as_bytes();
                        let len = w.len().min(body.len() - 1);
                        body[0] = supcmd::FAILED;
                        body[1..1 + len].copy_from_slice(&w[..len]);
                        body_len = 1 + len;
                        supcmd::FAILED
                    }
                }
            }
            _ => supcmd::UNKNOWN,
        }
    } else if payload.len() > 2 && payload[1] == supcmd::UNINSTALL {
        let pkg = core::str::from_utf8(&payload[2..]).unwrap_or("");
        if inst.stop(ctx, pkg) { supcmd::OK } else { supcmd::UNKNOWN }
    } else if payload.len() == 2 && payload[1] == supcmd::INSTALLED {
        body_len = inst.answer(ctx, &mut body);
        supcmd::OK
    } else if cfg!(development) && payload.len() > 2 && matches!(payload[1], supcmd::REPLACE | supcmd::BUILTIN) {
        let name = core::str::from_utf8(&payload[2..]).unwrap_or("");
        match replace_command(ctx, map, usb, inst, payload[1] == supcmd::REPLACE, name) {
            Ok(true) => supcmd::OK,
            Ok(false) => supcmd::UNKNOWN,
            Err(why) => {
                ctx.log_fmt(format_args!("supervisor: {} NOT replaced: {}", name, why.as_str()));
                let w = why.as_str().as_bytes();
                let len = w.len().min(body.len() - 1);
                body[0] = supcmd::FAILED;
                body[1..1 + len].copy_from_slice(&w[..len]);
                body_len = 1 + len;
                supcmd::FAILED
            }
        }
    } else if cfg!(development) && payload.len() == 2 && payload[1] == supcmd::REPLACED {
        #[cfg(development)]
        { body_len = map.replaced.answer(&mut body); }
        supcmd::OK
    } else if payload.len() == 2 && payload[1] == supcmd::MANAGED {
        body_len = managed_answer(map, usb, inst, &mut body);
        supcmd::OK
    } else if payload.len() > 2 && payload[1] == supcmd::WHY {
        let name = core::str::from_utf8(&payload[2..]).unwrap_or("");
        match DEVICE_WHY.iter().find(|(n, _)| *n == name) {
            Some((_, why)) => {
                let w = why.as_bytes();
                let len = w.len().min(body.len() - 1);
                body[0] = supcmd::OK;
                body[1..1 + len].copy_from_slice(&w[..len]);
                body_len = 1 + len;
                supcmd::OK
            }
            None => supcmd::UNKNOWN,
        }
    } else if payload.len() >= 6 && (payload[1] == supcmd::RESTART || payload[1] == supcmd::SPAWN) {
        let core = u32::from_le_bytes([payload[2], payload[3], payload[4], payload[5]]);
        match core::str::from_utf8(&payload[6..]) {
            // `name` may carry a NUL-separated PEER LIST after it, exactly as SpawnRequest's payload
            // does: `producer\0sink` is how a pipe arrives. A pipe is not a special kind of spawn -
            // it is a spawn whose producer is given its downstream as a peer, which is precisely what
            // the kernel's by-name pipe spawn did before it was retired (backlog/fixed/80 K14).
            // A name first. An empty one is UNKNOWN below, not an early return, which would drop the reply cap
            // taken at the top.
            Ok(spec) if !spec.is_empty() && !spec.starts_with('\0') => {
                let mut it = spec.split('\0');
                let name = it.next().unwrap_or("");
                let mut peers: [&str; 6] = [""; 6];
                let mut np = 0usize;
                for pr in it { if !pr.is_empty() && np < peers.len() { peers[np] = pr; np += 1; } }
                let restart = payload[1] == supcmd::RESTART;
                ctx.log_fmt(format_args!("supervisor: {} {} core={}",
                    if restart { "RESTART" } else { "SPAWN" },
                    name, if core == u32::MAX { -1i64 } else { core as i64 }));
                // RESTART kills first; a kill that finds nothing is NOT an error here, because
                // restarting a service that already died is exactly the case the harness drives.
                // SPAWN does not kill - starting something already running must fail, not replace it.
                if restart { let _ = ctx.kill(name); }
                let ok = if inst.is_utility(name) {
                    // An INSTALLED UTILITY, which the shell runs for one command line: checked from the disk and
                    // started now, wired to the shell (`installed.rs`).
                    match inst.run_utility(ctx, name, &peers[..np]) {
                        Ok(()) => true,
                        Err(why) => {
                            ctx.log_fmt(format_args!("supervisor: installed {} NOT run: {}", name, why.as_str()));
                            // The reason goes back too, so the person who typed the command reads it on their
                            // screen and not only on a serial line they may not have.
                            let w = why.as_str().as_bytes();
                            let len = w.len().min(body.len() - 1);
                            body[0] = supcmd::FAILED;
                            body[1..1 + len].copy_from_slice(&w[..len]);
                            body_len = 1 + len;
                            false
                        }
                    }
                } else if restart && inst.has(name) {
                    // An installed package: from the disk, as every start of it.
                    match inst.restart(ctx, name, (core != u32::MAX).then_some(core)) {
                        Ok(()) => true,
                        Err(why) => {
                            ctx.log_fmt(format_args!("supervisor: installed {} NOT restarted as asked: {}", name, why.as_str()));
                            false
                        }
                    }
                } else if let Some(r) = probes::row(name) {
                    // A TEST PROBE, asked for by a probe respawning its own victim. Its parameters
                    // come from the shared table here rather than off the wire - the caller sends a
                    // name, not a configuration, so a probe cannot ask to be something it is not.
                    //
                    // Except WHERE it runs: a core in the request places it, as every other SPAWN's
                    // core does. Placement is not authority (CLAUDE.md 9.2), and P7 needs its checker
                    // on the writer's core one time and on another core the next. A probe that
                    // respawns its own victim sends that row's core, so nothing else moves.
                    let r = if core == u32::MAX { r } else { (r.0, r.1, r.2, r.3, Some(core), r.5) };
                    spawn_probe_row(ctx, r).is_ok()
                } else if peers[..np].contains(&"supervisor") {
                    // A caller does not give a new task a way to command this supervisor (backlog/fixed/118, F2): only
                    // a row's own peers do, as for a package (`installed.rs`).
                    ctx.log_fmt(format_args!("supervisor: {} not started - `supervisor` is never a caller's peer", name));
                    false
                } else if np > 0 {
                    // Peers supplied. INSTALL them from the name-cap map where we have caps, rather
                    // than name-wiring: a provided cap is what makes the child use a CAPABILITY
                    // rather than resolve a name, which is the property Phase 0b exists to prove and
                    // the shape every wired service already gets at boot.
                    //
                    // `spawn_wired` falls back to a name-wired spawn for any peer we have no cap for,
                    // so a pipe whose downstream is not in the map still works.
                    let mut have_caps = false;
                    for p in &peers[..np] { if map.get(p).is_some() { have_caps = true; } }
                    if have_caps {
                        let ok = spawn_wired(ctx, map, name, &peers[..np]);
                        if ok { spawned_cap = map.get(name).map(CapHandle); }
                        ok
                    } else {
                        match spawn_by_image(ctx, map, name, core, &peers[..np], &[]) {
                            Some(Ok(c))  => { spawned_cap = c; true }
                            Some(Err(_)) => false,
                            // No image here means no way to start it: the kernel's by-name pipe spawn
                            // (SpawnPipe) was retired, and could only ever refuse (backlog/fixed/80 K14).
                            None         => {
                                ctx.log_fmt(format_args!("supervisor: no image for '{}' - cannot spawn it", name));
                                false
                            }
                        }
                    }
                } else if core == u32::MAX {
                    // (the wired/mapped paths record the cap in the name map; read it back below)
                    // No core given: the WIRED respawn, so a service with peers (fs -> block-driver)
                    // gets them provided rather than only name-wired.
                    respawn_retry(ctx, map, usb, name)
                } else if usb_class_contract(name).is_some() {
                    spawn_usb_class(ctx, map, usb, name, core)
                } else {
                    spawn_mapped(ctx, map, name, core)
                };
                if ok {
                    // For the kernel-catalogue paths the cap was recorded in the name map by
                    // `spawn_mapped`; read it back so every successful spawn answers the same way.
                    // A program the map does not keep left its cap held for this answer instead.
                    if spawned_cap.is_none() {
                        spawned_cap = map.get(name).map(CapHandle);
                        if spawned_cap.is_none() {
                            handed = map.take_handoff();
                            spawned_cap = handed;
                        }
                    }
                    supcmd::OK
                } else { supcmd::FAILED }
            }
            _ => supcmd::UNKNOWN,
        }
    } else {
        supcmd::UNKNOWN
    };

    // The reply carries a SEND|GRANT cap to the new service, when there is one.
    //
    // This is FORCED by the capability rules, not a convenience. `spawn_image` TRANSFERS a cap
    // into a child, and a transfer requires GRANT (8.5); only a service's SPAWNER is handed
    // SEND|GRANT to it, `acquire_send_cap` yields SEND alone, and rights never widen (7.3). So once
    // the supervisor owns an image, NOTHING else can ever obtain a grantable cap to that service
    // unless the supervisor hands one back. It owns what it spawns, so it is the right principal to
    // delegate access to it.
    //
    // A copy is DERIVED for the caller and the supervisor keeps its own (it needs it to wire
    // dependents later) - for a service the map keeps. One it does not is sent itself (`handed`). If the send fails the derived copy is reclaimed - an orphaned cap is a
    // table slot leaked per request (26.6).
    if let Some(reply_cap) = reply {
        let msg = if body_len > 0 { Message::from_bytes(&body[..body_len]) } else { Message::from_bytes(&[status]) };
        // A cap the supervisor does not keep goes as it is: copying it would leave the supervisor holding
        // the original, which is what `map_keeps` exists to stop.
        let copied = || spawned_cap.and_then(|c| gs::cap::duplicate(ctx, c.into()).ok().map(gs::cap::Cap::handle));
        let sent = match handed.or_else(copied) {
            Some(granted) => {
                let r = gs::ipc::send_granting(ctx, reply_cap, granted.into(), &msg);
                if r.is_err() { gs::cap::remove(ctx, granted.into()); }
                r.is_ok()
            }
            None => false,
        };
        // No cap to send, or sending it failed: still ANSWER, so the caller is never left waiting
        // on a reply that is not coming (invariant 12). It gets the status alone.
        if !sent { let _ = try_send_slot(ctx, reply_cap.handle(), &msg); }
        gs::cap::remove(ctx, reply_cap);
    } else if let Some(c) = handed {
        map.hold_handoff(ctx, c);   // no one to hand it to: let go with the rest, after this message
    }
    true
}

// ---------------------------------------------------------------------------------------------
// Images the SUPERVISOR carries (step C, docs/service-ownership.md)
//
// Every service image is here now: step C is complete, and the kernel's own catalogue holds the
// supervisor alone (CLAUDE.md 14.1). Each image that moved deleted a `service_config` row in the kernel.
//
// The dispatch is in `spawn_by_image`, which every spawn path consults FIRST. That matters more than
// it looks: a service the supervisor carries must be spawnable AND RESTARTABLE through this path,
// because the kernel no longer has a row to spawn it from. Moving an image without routing the
// restart is what broke identity 6A/6B/10A/10B the first time.
// ---------------------------------------------------------------------------------------------

/// The images carried here rather than by the kernel. Each one deleted a `service_config` row.
static PONG_ELF: &[u8] = include_bytes!(env!("SVC_PONG_ELF"));
static PING_ELF: &[u8] = include_bytes!(env!("SVC_PING_ELF"));
static ASKER_ELF: &[u8] = include_bytes!(env!("SVC_ASKER_ELF"));
static RESOURCE_SERVER_ELF: &[u8] = include_bytes!(env!("SVC_RESOURCE_SERVER_ELF"));
static CHAOS_ELF: &[u8] = include_bytes!(env!("SVC_CHAOS_ELF"));
static CONTROL_ELF: &[u8] = include_bytes!(env!("SVC_CONTROL_ELF"));
/// ONE binary, three names. `observe`, `observe-now` and `observe-live` are the same program - the
/// NAME selects the mode, exactly as the kernel's three rows did (all three were
/// `include_bytes!(env!("SVC_OBSERVE_ELF"))`). Worth stating, because a reader seeing three IMAGES
/// rows would otherwise expect three crates.
static OBSERVE_ELF: &[u8] = include_bytes!(env!("SVC_OBSERVE_ELF"));
static GREET_ELF: &[u8] = include_bytes!(env!("SVC_GREET_ELF"));
static COUNTER_ELF: &[u8] = include_bytes!(env!("SVC_COUNTER_ELF"));

// The five examples that nothing else spawns, present only in the `examples-test` build. The env
// vars exist only there (supervisor/build.rs), so the cfg is not decoration - without it this build
// does not compile anywhere else.
#[cfg(feature = "examples-test")]
static HELLO_ELF: &[u8] = include_bytes!(env!("SVC_HELLO_ELF"));
#[cfg(feature = "examples-test")]
static STDLIB_HELLO_ELF: &[u8] = include_bytes!(env!("SVC_STDLIB_HELLO_ELF"));
#[cfg(feature = "examples-test")]
static CAP_GRANT_ELF: &[u8] = include_bytes!(env!("SVC_CAP_GRANT_ELF"));
#[cfg(feature = "examples-test")]
static E1000_ELF: &[u8] = include_bytes!(env!("SVC_E1000_ELF"));
#[cfg(feature = "examples-test")]
static DRIVER_SKELETON_ELF: &[u8] = include_bytes!(env!("SVC_DRIVER_SKELETON_ELF"));
// The deliberate-fault service, present only in the `fault-test` build, for the reason the examples' cfg is.
#[cfg(feature = "remote-test")]
static REMOTE_ELF: &[u8] = include_bytes!(env!("SVC_REMOTE_ELF"));
#[cfg(feature = "fault-test")]
static FAULT_TEST_ELF: &[u8] = include_bytes!(env!("SVC_FAULT_TEST_ELF"));
static SHELL_ELF: &[u8] = include_bytes!(env!("SVC_SHELL_ELF"));
static FS_ELF: &[u8] = include_bytes!(env!("SVC_FS_ELF"));
static BLOCK_DRIVER_ELF: &[u8] = include_bytes!(env!("SVC_BLOCK_DRIVER_ELF"));
static NET_STACK_ELF: &[u8] = include_bytes!(env!("SVC_NET_STACK_ELF"));
static TIME_ELF: &[u8] = include_bytes!(env!("SVC_TIME_ELF"));
static POWER_ELF: &[u8] = include_bytes!(env!("SVC_POWER_ELF"));
static RANDOM_ELF: &[u8] = include_bytes!(env!("SVC_RANDOM_ELF"));
/// Hardware discovery in userspace (step D2), on a board where configuration space is REACHABLE:
/// x86 through the CF8/CFC ports, aarch64 through the Pi 4's memory-mapped INDEX/DATA window,
/// riscv64 through a flat ECAM window. Not the Pi 2, which has no PCI bus at all, so the service
/// would have nothing to read.
///
/// `has_hw_enumerator` comes from `build.rs`, which decides whether to embed this image - so the
/// gate and the embedding cannot disagree. It used to be `any(x86_64, aarch64, riscv64)`, written
/// out at SEVEN sites in this file: here, the IMAGES row, the `req.bdf` block, both helper
/// functions, and both call sites. Seven copies of one board fact, none of which knew about
/// `build.rs`'s copy.
#[cfg(has_hw_enumerator)]
static HW_ENUMERATOR_ELF: &[u8] = include_bytes!(env!("SVC_HW_ENUMERATOR_ELF"));
static EVENTS_ELF: &[u8] = include_bytes!(env!("SVC_EVENTS_ELF"));
static RECORDER_ELF: &[u8] = include_bytes!(env!("SVC_RECORDER_ELF"));
static COPIER_ELF: &[u8] = include_bytes!(env!("SVC_COPIER_ELF"));
static SERVER_ELF: &[u8] = include_bytes!(env!("SVC_SERVER_ELF"));
static ASK_ELF: &[u8] = include_bytes!(env!("SVC_ASK_ELF"));
static GODSPEED_PM_ELF: &[u8] = include_bytes!(env!("SVC_GODSPEED_PM_ELF"));
static UPPER_ELF: &[u8] = include_bytes!(env!("SVC_UPPER_ELF"));
static MEM_PRESSURE_ELF: &[u8] = include_bytes!(env!("SVC_MEM_PRESSURE_ELF"));
static CHAOS_WORK_ELF: &[u8] = include_bytes!(env!("SVC_CHAOS_WORK_ELF"));
static ROSTER_ELF: &[u8] = include_bytes!(env!("SVC_ROSTER_ELF"));
static REPLY_SERVER_ELF: &[u8] = include_bytes!(env!("SVC_REPLY_SERVER_ELF"));
static HOLDER_ELF: &[u8] = include_bytes!(env!("SVC_HOLDER_ELF"));

static CONSOLE_ELF: &[u8] = include_bytes!(env!("SVC_CONSOLE_ELF"));
static NIC_DRIVER_ELF: &[u8] = include_bytes!(env!("SVC_NIC_DRIVER_ELF"));
// The USB host drivers exist only where their controller does: xhci+ehci on a PC, dwc2 on the Pi 2,
// xhci on the Pi 4 and on the VisionFive 2. `build.rs` decides that and sets one cfg per image it
// embedded, so these gates are the same fact rather than a second copy of it - which is what the
// per-arch spelling was, in this file and in the five USB host tables it once had.
#[cfg(has_xhci)]
static XHCI_ELF: &[u8] = include_bytes!(env!("SVC_XHCI_ELF"));
#[cfg(has_ehci)]
static EHCI_ELF: &[u8] = include_bytes!(env!("SVC_EHCI_ELF"));
#[cfg(has_dwc2)]
static DWC2_ELF: &[u8] = include_bytes!(env!("SVC_DWC2_ELF"));
// The onboard radio (the Pi 4's CYW43455, the VisionFive's AIC8800). Same shape as the USB gates above and for the same
// reason: `build.rs` decides what it embedded and sets the cfg, so this is that one fact rather than a
// second copy of it.
#[cfg(has_wifi_driver)]
static WIFI_DRIVER_ELF: &[u8] = include_bytes!(env!("SVC_WIFI_DRIVER_ELF"));
// The USB WiFi dongle's driver, where a USB host serves its function protocol (`build.rs`, `usb_radio`).
#[cfg(has_wifi_usb)]
static WIFI_USB_ELF: &[u8] = include_bytes!(env!("SVC_WIFI_USB_ELF"));
#[cfg(has_audio_driver)]
static AUDIO_DRIVER_ELF: &[u8] = include_bytes!(env!("SVC_AUDIO_DRIVER_ELF"));
#[cfg(has_pwm_audio)]
static PWM_AUDIO_ELF: &[u8] = include_bytes!(env!("SVC_PWM_AUDIO_ELF"));

/// `(name, image, flags, memory limit, preferred core, send peers, privileges, mode, hw class)` for
/// every service whose image the supervisor holds.
///
/// `hw class` names the DEVICE a driver drives (`hwclass::*`); the kernel resolves it to what its own
/// bus scan found. A class rather than an address, because the kernel keeps a permanent physical DMA
/// reservation per device that a respawned driver must be given back.
///
/// `mode` is the `probe_mode` selector. Named for probes, its first user, but general - `observe`,
/// `observe-now` and `observe-live` are ONE binary that reads it to choose one-shot / live /
/// foreground. Leaving it at 0 made `observe-now` run the LIVE LOOP: 100% CPU, flooding the console
/// until the shell blocked on a send.
///
/// It carries everything the service's CONTRACT declares, deliberately. This row, not the contract,
/// is what the kernel grants from (CLAUDE.md 13.6): the contract is the build-time declaration, and
/// `scripts/contract_check.py` (and `IV-contract-authority`) reconcile it against these rows - so a
/// field missing here is authority the contract claims and the service does not have.
///
/// `u32::MAX` as the core means "no preference" (9.2 round-robin); a caller-supplied core overrides it.
/// The board facts the spawn table asks about, named once instead of asked inline as an ISA.
///
/// The rows below used to carry chains like
///
///     if cfg!(target_arch = "arm") { &["dwc2", "events"] }
///     else if cfg!(target_arch = "aarch64") { &["xhci", "events"] } ...
///
/// which is a question about an INSTRUCTION SET standing in for a question about a BOARD - the same
/// wrong axis that left the VisionFive outside the early-host spawn until 2026-09-12. A row is DATA,
/// and the fact it needs is "what does the disk sit behind on this machine", not "what does this
/// machine execute".
///
/// THIS IS A CONCENTRATION, NOT AN ELIMINATION, and saying so matters. The ISA is still named - once
/// per fact, here, where it is reviewable - instead of inline in rows that are otherwise pure data.
/// Removing it outright means making the board a RUNTIME fact: the supervisor asking what host
/// controller exists rather than having it compiled in, which would also let ONE binary serve two
/// boards of the same ISA. That is a design change, recorded rather than half-started (26.7).
mod board {
    // (`block-driver`'s peers were a board constant here until 2026-12-06: the USB host its disk sat
    // behind on each board. Its contract lists every host that can serve the disk, and the supervisor grants the one
    // that REPORTS a disk bound, while it does - `usb_class_hosts`.)

    /// WHERE THE DISPLACED SERVICES SIT, and the one reason they move together.
    ///
    /// A board whose USB host is a single-channel DWC2 gives that driver core 0 to itself, and
    /// everything else shifts up. The reason is hardware and is recorded at the console row below:
    /// a full-screen repaint is millions of non-cacheable pixel stores in one un-preemptible
    /// stretch, and sharing a core with dwc2's 125 us split-transaction windows produced NYET
    /// storms and a six-second keyboard stall. `shell` and `block-driver` move for the same
    /// contention, one core each (`block-driver` prefers core 2 on every board).
    ///
    /// Asked as `has_dwc2` rather than as `target_arch = "arm"` - which is what all three rows said,
    /// separately, each with its own fragment of this explanation. The ISA was never the reason; the
    /// controller was. An arm32 board with no DWC2 would have paid this shift for nothing, and an
    /// aarch64 board with one would not have paid it at all.
    pub const SHELL_CORE:   u32 = if cfg!(has_dwc2) { 1 } else { 0 };
    /// `console`'s, given over its contract's preference by `BOARD_PLACED`.
    pub const CONSOLE_CORE: u32 = if cfg!(has_dwc2) { 3 } else { 0 };

    // (`dwc2`'s peers were a board constant here until 2026-12-06: its contract names them, granted where this
    // image holds them - `image_holds`.)
    // (`xhci`'s peers were a board constant here until 2026-12-06: its contract names them.)
    // (`ehci`'s peers were a board constant here until 2026-12-06: its contract names them.)
    // (`wifi-usb`'s peers were a board constant here until 2026-12-05. Its contract lists every host it can be
    // served by, and the supervisor grants the ones this image holds - `image_holds`.)

    /// `ask`'s send peers (`docs/ask-design.md`): the shell for its answer, the supervisor for its
    /// read-only questions, `fs` and `block-driver` for storage, then the ONE USB host this board's disk
    /// is behind and the ONE radio driver it runs - six at most, the kernel's `MAX_SEND_PEERS`, which is
    /// why it is chosen per board rather than listing every host and radio. The Pi 2's disk is behind
    /// `dwc2` and its radio is the dongle; the Pi 4's and the VisionFive's are behind `xhci` with an
    /// onboard radio; a PC's disk is AHCI, which `block-driver` drives itself, so it needs no host, and
    /// its radio is the dongle. Where the dongle runs beside an onboard radio (the Pi 4), the onboard one
    /// is the one asked. Flat, because `contract_check.py` reads this chain as text.
    pub const ASK_PEERS: &[&str] = if cfg!(has_dwc2) {
        &["shell", "supervisor", "fs", "block-driver", "dwc2", "wifi-usb"]
    } else if cfg!(has_wifi_driver) {
        &["shell", "supervisor", "fs", "block-driver", "xhci", "wifi-driver"]
    } else {
        &["shell", "supervisor", "fs", "block-driver", "wifi-usb"]
    };

    /// `ask-net`'s send peers: the same program as `ask`, started for a NETWORK question, so it gets the
    /// peers that question needs - the shell, the supervisor, `net-stack`, and the board's radio driver -
    /// instead of the storage chain's. Two rows because the kernel gives a task at most six send peers
    /// (`MAX_SEND_PEERS`) and one row for every question would need seven; `observe`, `observe-now` and
    /// `observe-live` are the same shape. The shell chooses the row by reading the question with `ask`'s
    /// own `know.rs`, so the two cannot disagree about which question it is.
    pub const ASK_NET_PEERS: &[&str] = if cfg!(has_dwc2) {
        &["shell", "supervisor", "net-stack", "wifi-usb"]
    } else if cfg!(has_wifi_driver) && cfg!(has_wifi_usb) {
        // Both radios, where a board has two (the Pi 4 and the VisionFive, with the dongle in): this row has
        // room for both, and was given only the onboard one, so "is the network up?" called the dongle's
        // driver silent - it had never been asked (2026-10-24). `ask`'s own row has no room for a second.
        &["shell", "supervisor", "net-stack", "wifi-driver", "wifi-usb"]
    } else if cfg!(has_wifi_driver) {
        &["shell", "supervisor", "net-stack", "wifi-driver"]
    } else {
        &["shell", "supervisor", "net-stack", "wifi-usb"]
    };

    /// `copier`'s send peers: `fs` for the files it copies, and the board's audio driver for the "done"
    /// sound a finished job makes (`docs/audio.md`, "System sounds") - `audio-driver` on the PCs,
    /// `pwm-audio` on the Pis, none on the VisionFive, which has no audio output. Flat, because
    /// `contract_check.py` reads this chain as text and takes one `cfg!` per branch.
    pub const COPIER_PEERS: &[&str] = if cfg!(has_audio_driver) {
        &["fs", "audio-driver"]
    } else if cfg!(has_pwm_audio) {
        &["fs", "pwm-audio"]
    } else {
        &["fs"]
    };

    // (`nic-driver`'s peers were a board constant here until 2026-12-05. Its contract lists every peer it can
    // have, and the supervisor grants the ones this image holds - `image_holds`.)
}

/// WHY each driver's device is handled as it is, for `hardware why` (`supcmd::WHY`). Kept here, beside
/// the rows that make the decisions, so the explanation is edited where the decision is: a row whose
/// confinement or device changes changes its line here in the same edit. A reason not recorded is
/// said to be not recorded - `nic-driver` - rather than invented.
const DEVICE_WHY: &[(&str, &str)] = &[
    ("xhci", "confined by the IOMMU where the machine has one: every DMA the controller makes is inside its arena, so confinement refuses nothing it does legitimately (CLAUDE.md 6.4)"),
    ("ehci", "IOMMU passthrough, not confined: the controller legitimately reaches firmware and hub regions outside any arena that could be granted (the 0xffffffc0 accesses), so a tight confinement does not fit it (docs/iommu.md 4a)"),
    ("block-driver", "IOMMU passthrough, not confined: the AHCI controller keeps a stale firmware DMA pointer that confinement would fault (CLAUDE.md 6.4)"),
    ("audio-driver", "confined by the IOMMU where the machine has one: the command rings, the buffer list and the ring of sound are all inside its arena (CLAUDE.md 6.4)"),
    ("nic-driver", "confined by the IOMMU where the machine has one, as every driver granted by its contract asks to be: shown in QEMU (docs/driver-library.md) and on the T630's RTL8168 (CLAUDE.md 6.4, note 2026-12-08); on a machine with no IOMMU it is trust-critical (CLAUDE.md 6.4)"),
    ("console", "granted the framebuffer by kind; the kernel takes the screen back if it dies, so the machine is never mute (CLAUDE.md 11.4)"),
    ("wifi-usb", "holds no hardware: the USB host that bound the dongle serves every request it makes, and the supervisor starts it when that host reports the dongle attached (docs/wifi-usb.md)"),
];

const IMAGES: &[(&str, &[u8], u32, u64, u32, &[&str], u32, u32, u32)] = &[
    ("pong", PONG_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 64 * 1024 * 1024, 1, &[], 0, 0, 0),
    ("time", TIME_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 8 * 1024 * 1024, u32::MAX, &["fs", "net-stack", "events"], 0, 0, 0),
    // The power policy (docs/power.md). Carries CPU_CLOCK, which sets the Arm cores to the firmware's
    // minimum or maximum and nothing else; ONE holder, because the clock is one machine-wide setting and
    // a second holder would silently overwrite this one. It does NOT hold POWER_OFF: a shutdown is the
    // operator's, so the shell holds it, and `power` only reads the deadline the kernel keeps (docs/shutdown.md).
    // Peers for the shutdown's tidy-up alone, three seconds before it: `fs` to flush and stop writes, `copier` to stop a copy.
    ("power", POWER_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 8 * 1024 * 1024, u32::MAX, &["fs", "copier"],
     // INTROSPECT (2026-10-21): the per-core busy ticks the governor reads (docs/power.md 15.7); the
     // counters `observe` shows, and nothing it can act on.
     godspeed_sdk::service_context::privbits::CPU_CLOCK | godspeed_sdk::service_context::privbits::INTROSPECT, 0, 0),
    // Random numbers for keys (docs/random-numbers.md). It holds nothing and sends to nobody: every key this machine makes is made from
    // what it gives out.
    ("random", RANDOM_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 8 * 1024 * 1024, u32::MAX, &[], 0, 0, 0),
    // `hw-enumerator` is not here: it comes in through the contributor's door, `BUILTIN` below, with the one
    // system-only privilege `SYSTEM_ONLY` records.
    ("events", EVENTS_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 8 * 1024 * 1024, 2, &[], 0, 0, 0),
    // NOT in the boot set - the shell spawns it on `events persist start` and it idles until told
    // what to capture. Absent from `MANAGED` too, so nothing restarts it: a recorder that came back
    // without its target path would be alive and writing nothing while `status` said running. (The
    // whole persistence feature needed no kernel change.)
    ("recorder", RECORDER_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 16 * 1024 * 1024,
     u32::MAX, &["events", "fs"], 0, 0, 0),
    // NOT in the boot set either - the shell spawns it on `background copy` and it idles until
    // told what to copy. Deliberately not restarted on death: a respawned copier would not know
    // what it was copying, so it would be alive and copying nothing while `jobs` said running.
    ("copier", COPIER_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 16 * 1024 * 1024,
     u32::MAX, board::COPIER_PEERS, 0, 0, 0),
    // Nor is this: the shell starts it for one `serve` and ends it after. Not restarted, as `copier` is not: a new one
    // would not know what it was serving.
    ("server", SERVER_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 16 * 1024 * 1024,
     u32::MAX, &["fs", "net-stack", "random"], 0, 0, 0),
    // NOT in the boot set and not in `MANAGED`: the shell starts it for ONE question and ends it once
    // the answer is in (`docs/ask-design.md`). It reads only - INTROSPECT for the task table, and the
    // board's `ASK_PEERS`. The shell passes no peers of its own, so every grant is this row's, pinned.
    ("ask-net", ASK_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 8 * 1024 * 1024, u32::MAX,
     board::ASK_NET_PEERS, godspeed_sdk::service_context::privbits::INTROSPECT, 0, 0),
    ("ask", ASK_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 8 * 1024 * 1024, u32::MAX,
     board::ASK_PEERS,
     godspeed_sdk::service_context::privbits::INTROSPECT, 0, 0),
    // NOT in the boot set and not in `MANAGED`: the native package manager, started by the shell for ONE
    // command (`godspeed ...`) and ended once its answer is in, as `ask` is
    // (`docs/developer-services-design.md` 10.2). Its peers are exactly what that command uses: the shell
    // for the answer, `fs` for its settings and roots (`/system/services/godspeed/`), `net-stack` for the
    // registry's connection, `time` for the date a certificate is checked against, and this supervisor, which
    // starts and stops an installed package for it (`supcmd::INSTALL`, `UNINSTALL`, `INSTALLED`). PACKAGE_CONTROL,
    // because those commands change what runs and this supervisor does them only for a holder; not SERVICE_CONTROL,
    // which would also let it `Kill` any task (backlog/fixed/118, narrowed 2026-12-13).
    ("godspeed-pm", GODSPEED_PM_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 16 * 1024 * 1024, u32::MAX,
     &["shell", "fs", "net-stack", "time", "supervisor", "random"],
     godspeed_sdk::service_context::privbits::PACKAGE_CONTROL, 0, 0),
    ("asker", ASKER_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 64 * 1024 * 1024, u32::MAX, &["reply-server"], 0, 0, 0),
    // FIRST service to move carrying a PRIVILEGE. RESOURCE_MINT arrives in the spawn request and the
    // kernel refuses it unless the SUPERVISOR holds it too - so this passes authority on, never mints.
    ("resource-server", RESOURCE_SERVER_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 64 * 1024 * 1024, u32::MAX, &["holder"],
     godspeed_sdk::service_context::privbits::RESOURCE_MINT, 0, 0),
    // Four privileges, all delegated by the supervisor from its GRANT-only caps. `chaos` also needs
    // CONSOLE_READ ('q' to abort a storm), which is a spawn FLAG rather than a privilege bit.
    ("chaos", CHAOS_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV
                       | godspeed_sdk::service_context::SPAWN_FLAG_REQ_CONSOLE,
     8 * 1024 * 1024, 0, &["supervisor"],
     godspeed_sdk::service_context::privbits::SPAWN
     | godspeed_sdk::service_context::privbits::INTROSPECT
     | godspeed_sdk::service_context::privbits::SERVICE_CONTROL
     | godspeed_sdk::service_context::privbits::ACQUIRE_ANY, 0, 0),
    // The COM2 operator channel. FIRE_IRQ is the one privilege only this service holds.
    ("control", CONTROL_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV,
     8 * 1024 * 1024, u32::MAX, &["supervisor", "events"],
     godspeed_sdk::service_context::privbits::SPAWN
     | godspeed_sdk::service_context::privbits::INTROSPECT
     | godspeed_sdk::service_context::privbits::SERVICE_CONTROL
     | godspeed_sdk::service_context::privbits::FIRE_IRQ, 0, 0),
    ("observe", OBSERVE_ELF, 0, 8 * 1024 * 1024, u32::MAX, &[],
     godspeed_sdk::service_context::privbits::INTROSPECT, 0, 0),
    ("observe-now", OBSERVE_ELF, 0, 8 * 1024 * 1024, u32::MAX, &[],
     godspeed_sdk::service_context::privbits::INTROSPECT, 1, 0),
    ("observe-live", OBSERVE_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_CONSOLE, 8 * 1024 * 1024, 0, &[],
     godspeed_sdk::service_context::privbits::INTROSPECT, 2, 0),
    // `greet` declares `pong` as a peer so the supervisor INSTALLS pong's cap from its name-cap map
    // (spawn_wired), which is what `spawnwired` proves: the child reaches pong through a capability
    // it was handed, not by resolving a name.
    ("greet", GREET_ELF, 0, 64 * 1024 * 1024, u32::MAX, &["pong"], 0, 0, 0),
    ("counter", COUNTER_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 64 * 1024 * 1024, u32::MAX, &["fs"], 0, 0, 0),

    // ---- examples that nothing else ever ran (examples-test build) ------------------------------
    //
    // `hello` holds log_write and NOTHING else, which is the whole lesson of the example: no send
    // peers, no endpoint, no privileges. If this row ever grows an entry, the example has stopped
    // being what it teaches.
    #[cfg(feature = "examples-test")]
    ("hello", HELLO_ELF, 0, 32 * 1024 * 1024, u32::MAX, &[], 0, 0, 0),
    // `stdlib-hello` writes and reads a file through `gs::fs`, so it is WIRED to fs like `counter`
    // is - and, like `counter`, it needs its OWN endpoint (REQ_RECV) for `fs`'s replies to land on.
    // It had none until 2026-10-10, so every call came back `Unreachable` and the test passed on
    // the program saying `done` (`backlog/fixed/80` E1).
    #[cfg(feature = "examples-test")]
    ("stdlib-hello", STDLIB_HELLO_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 64 * 1024 * 1024, u32::MAX, &["fs"], 0, 0, 0),
    // `cap-grant` needs its OWN endpoint (REQ_RECV) so `gs::cap::self_grant` has something to hand
    // out, and ACQUIRE_ANY so its lookup of "receiver" reaches the name directory. With no such
    // service present the lookup MISSES - which is the documented standalone outcome, and a more
    // useful thing to assert than a privilege denial that would stop it one step earlier.
    #[cfg(feature = "examples-test")]
    ("cap-grant", CAP_GRANT_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV,
     32 * 1024 * 1024, u32::MAX, &[],
     godspeed_sdk::service_context::privbits::ACQUIRE_ANY, 0, 0),
    // `e1000` and `driver-skeleton` are DRIVERS and get NO device here, deliberately: `nic-driver`
    // already owns the NIC by PCI class, and two drivers on one controller is the footgun 6.4's
    // 2026-08-09 amendment records. So these two prove their DEGRADE path - log and idle, never
    // crash (Commandment V) - and not their MMIO path, which `nic-driver` covers on every boot
    // through the same `Registers::read32`.
    #[cfg(feature = "examples-test")]
    ("e1000", E1000_ELF, 0, 32 * 1024 * 1024, u32::MAX, &[], 0, 0, 0),
    #[cfg(feature = "examples-test")]
    ("driver-skeleton", DRIVER_SKELETON_ELF, 0, 32 * 1024 * 1024, u32::MAX, &[], 0, 0, 0),
    // `fault-test` takes one null read and is killed for it: no endpoint, no peers, no privileges, because
    // the only thing it does that matters is the kernel's. Not in `MANAGED`, so not watched or restarted.
    #[cfg(feature = "fault-test")]
    ("fault-test", FAULT_TEST_ELF, 0, 8 * 1024 * 1024, u32::MAX, &[], 0, 0, 0),
    // The user's interface. GPIO is ARM-only in effect but the bit is arch-neutral: the kernel refuses
    // any the supervisor cannot delegate, and on x86 the underlying grant is simply never used. (It held
    // SET_CLOCK_FLOOR as well, until that authority was found to be checked by nothing and removed,
    // backlog/fixed/59: the clock floor is the `time` service's, kept in its own file.) POWER_OFF, beside
    // REBOOT and for the same reason: ending the session is the operator's, and the shell is how the
    // operator speaks (docs/shutdown.md). The only holder; a gate pins that.
    ("shell", SHELL_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV
                       | godspeed_sdk::service_context::SPAWN_FLAG_REQ_CONSOLE,
     8 * 1024 * 1024, board::SHELL_CORE, &["fs", "block-driver", "time", "console", "events", "supervisor"],
     godspeed_sdk::service_context::privbits::SPAWN
     | godspeed_sdk::service_context::privbits::INTROSPECT
     | godspeed_sdk::service_context::privbits::SERVICE_CONTROL
     | godspeed_sdk::service_context::privbits::ACQUIRE_ANY
     | godspeed_sdk::service_context::privbits::REBOOT
     | godspeed_sdk::service_context::privbits::POWER_OFF
     | godspeed_sdk::service_context::privbits::GPIO, 0, 0),
    // The same program serving somebody logged in from another machine (`backlog/148`), in mode 1. The same authority
    // as the local shell, decided 2026-12-27, until there are users. NOT the keyboard: its keys come from `remote`.
    #[cfg(feature = "remote-test")]
    ("remote-shell", SHELL_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV,
     8 * 1024 * 1024, u32::MAX, &["fs", "block-driver", "time", "events", "supervisor", "remote"],
     godspeed_sdk::service_context::privbits::SPAWN
     | godspeed_sdk::service_context::privbits::INTROSPECT
     | godspeed_sdk::service_context::privbits::SERVICE_CONTROL
     | godspeed_sdk::service_context::privbits::ACQUIRE_ANY
     | godspeed_sdk::service_context::privbits::REBOOT
     | godspeed_sdk::service_context::privbits::POWER_OFF
     | godspeed_sdk::service_context::privbits::GPIO, 1, 0),
    #[cfg(feature = "remote-test")]
    ("remote", REMOTE_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 8 * 1024 * 1024, u32::MAX, &["net-stack", "fs"], 0, 0, 0),
    ("fs", FS_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 32 * 1024 * 1024, 2, &["block-driver", "events"],
     // INTROSPECT: `os install` writes the system onto a drive, and only the kernel has the files the machine was started from
     // (InspectKernel query 33). `fs` reads them itself, so that nobody can hand it another system to write (backlog/150).
     godspeed_sdk::service_context::privbits::RESOURCE_MINT | godspeed_sdk::service_context::privbits::INTROSPECT, 0, 0),
    // No `time` peer and no clock authority: the clock left net-stack on 2026-10-01 (`time` asks for its own NTP
    // datagram through net-stack's op 12, and net-stack never calls `time`).
    ("net-stack", NET_STACK_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 16 * 1024 * 1024, 1, &["nic-driver", "events"],
     godspeed_sdk::service_context::privbits::RESOURCE_MINT, 0, 0),
    // `block-driver` is not here: `BUILTIN`, by its contract - the SATA controller by PCI class where the machine has
    // one, unconfined for the reason `UNCONFINED` records; otherwise the USB host that reports a disk bound
    // (`usb_class_hosts`), given only while it does.
    // `console` is not here: `BUILTIN`, by its contract's device kind (`hw_device = "framebuffer"`), and on a board
    // with a `dwc2` on the core `BOARD_PLACED` names, which is why.
    // `nic-driver` is not here: `BUILTIN`, by its contract - a PCI class on a PC and the `nic` kind on a
    // system-on-chip (`installed::DeviceGrant::on`), its peers where this image holds them.
    // `wifi-driver` is not here: `BUILTIN`, by its contract's device kind (`hw_device = "wifi_sdio"`).
    // `audio-driver` is not here: it comes in through the contributor's door, `BUILTIN` below.
    // `pwm-audio` is not here either: `BUILTIN`, by its contract's device kind (`hw_device = "audio_pwm"`).
    // `ping` REQUIRES core 0 (its contract's `core = 0`, the cross-core demo of 23.1), so its row is STRICT: on core 0
    // or refused. Every other row's core is a preference, as its contract's `prefer_core` says.
    ("ping", PING_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV | godspeed_sdk::service_context::SPAWN_FLAG_CORE_STRICT,
     64 * 1024 * 1024, 0, &["pong"], 0, 0, 0),
    ("upper", UPPER_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 64 * 1024 * 1024, u32::MAX, &[], 0, 0, 0),
    ("mem-pressure", MEM_PRESSURE_ELF, 0, 32 * 1024 * 1024, u32::MAX, &[], 0, 0, 0),
    // The work a `chaos max-carnage ... verify` run storms: an ordinary client, with no privilege, started by `chaos`.
    ("chaos-work", CHAOS_WORK_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 8 * 1024 * 1024, u32::MAX,
     &["fs", "net-stack", "time", "chaos"], 0, 0, 0),
    ("roster", ROSTER_ELF, 0, 64 * 1024 * 1024, u32::MAX, &[], 0, 0, 0),
    ("reply-server", REPLY_SERVER_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 64 * 1024 * 1024, u32::MAX, &[], 0, 0, 0),
    ("holder", HOLDER_ELF, godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV, 64 * 1024 * 1024, u32::MAX, &[], 0, 0, 0),
];

// THE USB HOST TABLE IS GONE (2026-12-06). It was five tables once - one per arch and an empty catch-all, which
// is how `spawn xhci FAILED` survived three fixes - then one, each row present exactly where its image was. Now
// each host is a `BUILTIN` row under the same `#[cfg(has_*)]` as its image, so the row and the embedding are still
// one decision, and what a host is given is its contract: its device (`xhci` by PCI class with an interrupt on a
// PC and by kind on a system-on-chip, `ehci` and `dwc2` by kind), its arena, its peers where this image holds them,
// and CONSOLE_PUSH from `SYSTEM_ONLY` - what makes a USB keyboard a keyboard, and so inside the shell's trust
// perimeter (SEC-2); REBOOT is deliberately not granted. None names a vector: the kernel derives it from the
// device, because routing a vector is authority. Cores 2 and 3 for `xhci` and `ehci`: when both busy-polled at
// ~100% CPU, co-locating them on core 1 saturated it on the T630, starving networking and garbling the keyboard.

/// BUILT-IN DRIVERS THROUGH THE CONTRIBUTOR'S DOOR (`docs/driver-library.md`, "The contributor's door").
///
/// Each is its image and its CONTRACT, the `.toml` in its crate, embedded as text and read at spawn by the
/// same reader and the same rules as an installed package's (`check::contract`, `installed::device_grant`,
/// `installed::memory_limit`). Nothing about it is written here: no privilege word, no peer list, no device
/// word, no arena size. So a built-in driver can be given nothing a contributor's driver could not ask for,
/// and its contract is what it is given rather than a copy of it that `contract_check.py` compares.
///
/// What still differs, by design, and the whole of it: the image is in the supervisor rather than on the disk,
/// so it is approved by whoever built the image rather than by an answer at install; and it is in `MANAGED`,
/// so it is restarted for ever rather than [`installed::RESTARTS_MAX`] times.
///
/// The table may only GROW as rows leave `IMAGES`; a driver moves here when its contract can
/// say everything its row said.
const BUILTIN: &[(&str, &[u8], &str)] = &[
    #[cfg(has_audio_driver)]
    ("audio-driver", AUDIO_DRIVER_ELF, include_str!("../../audio-driver/contracts/audio-driver.toml")),
    #[cfg(has_hw_enumerator)]
    ("hw-enumerator", HW_ENUMERATOR_ELF, include_str!("../../hw-enumerator/contracts/hw-enumerator.toml")),
    #[cfg(has_pwm_audio)]
    ("pwm-audio", PWM_AUDIO_ELF, include_str!("../../pwm-audio/contracts/pwm-audio.toml")),
    #[cfg(has_wifi_driver)]
    ("wifi-driver", WIFI_DRIVER_ELF, include_str!("../../wifi-driver/contracts/wifi-driver.toml")),
    #[cfg(has_wifi_usb)]
    ("wifi-usb", WIFI_USB_ELF, include_str!("../../wifi-usb/contracts/wifi-usb.toml")),
    #[cfg(has_dwc2)]
    ("dwc2", DWC2_ELF, include_str!("../../dwc2/contracts/dwc2.toml")),
    #[cfg(has_xhci)]
    ("xhci", XHCI_ELF, include_str!("../../xhci/contracts/xhci.toml")),
    #[cfg(has_ehci)]
    ("ehci", EHCI_ELF, include_str!("../../ehci/contracts/ehci.toml")),
    // The same program for a PC's second USB 2.0 controller, after `ehci`: the order gives each its device ([`nth_of`]).
    #[cfg(has_ehci)]
    ("ehci2", EHCI_ELF, include_str!("../../ehci/contracts/ehci2.toml")),
    ("nic-driver", NIC_DRIVER_ELF, include_str!("../../nic-driver/contracts/nic-driver.toml")),
    ("console", CONSOLE_ELF, include_str!("../../console/contracts/console.toml")),
    ("block-driver", BLOCK_DRIVER_ELF, include_str!("../../block-driver/contracts/block-driver.toml")),
];

/// SYSTEM-ONLY AUTHORITY, and who holds it: the ONLY thing a built-in driver can be given that a contributor's
/// cannot ask for. Its contract still declares it, so the declaration and the grant stay one; this says which
/// built-in the declaration is honoured for. A contract that declares it and is not named here is not started.
///
/// `PCI_CFG` (operator, 2026-12-04): READ one configuration register of ANY PCI device, select-and-fetch
/// indivisibly, never a write. That is bus discovery - the system's job - and `hw-enumerator` is its one holder: a
/// driver for one device is told where its own device is and needs no more. Write access to config space is not
/// granted to anyone, because it would be every BAR and command register on the bus. (It was once a WRITE to 0xCF8
/// and a READ of 0xCFC as two syscalls; the pair is stateful, so two callers read each other's device, and the
/// kernel drives the same registers on its spawn and kill paths - so it is one indivisible read.)
///
/// `CONSOLE_PUSH` (operator, 2026-12-06): push bytes into the console input ring the shell reads as typed commands -
/// what makes a USB keyboard a keyboard, and so the authority to type commands (CLAUDE.md 6.4, SEC-2). Its holders
/// are the USB hosts, which decode the keyboard themselves; a contributor's USB device is served through its host and
/// needs none. A host holds it here when it comes through the door.
///
/// `RESOURCE_MINT` (operator, 2026-12-30): the USB hosts make a capability for each device they bind for a driver, so that a USB driver holds its own device
/// and no other (`docs/usb-device-capability-design.md`).
const SYSTEM_ONLY: &[(&str, u32)] = &[
    ("hw-enumerator", godspeed_sdk::service_context::privbits::PCI_CFG),
    ("dwc2", godspeed_sdk::service_context::privbits::CONSOLE_PUSH
           | godspeed_sdk::service_context::privbits::RESOURCE_MINT),
    ("ehci", godspeed_sdk::service_context::privbits::CONSOLE_PUSH
           | godspeed_sdk::service_context::privbits::RESOURCE_MINT),
    // The same program, on the second controller: a keyboard may be plugged into either.
    ("ehci2", godspeed_sdk::service_context::privbits::CONSOLE_PUSH
            | godspeed_sdk::service_context::privbits::RESOURCE_MINT),
    ("xhci", godspeed_sdk::service_context::privbits::CONSOLE_PUSH
           | godspeed_sdk::service_context::privbits::RESOURCE_MINT),
];

/// THE SUPERVISOR'S PLACEMENT, OVER A BUILT-IN CONTRACT'S PREFERENCE, and the one reason it may: a board whose USB host
/// is a single-channel DWC2 gives that driver core 0 to itself (`board::CONSOLE_CORE` says why: a full-screen repaint
/// sharing dwc2's core produced NYET storms and a six-second keyboard stall). That is a fact about the BOARD, and a
/// contract is one file for every board, so the contract states its preference and this states where the board
/// moves it (operator, 2026-12-06: "the supervisor's dwc2 placement wins over a contract's preference, recorded
/// beside it"). On every other board each core here is the contract's own. Built-in drivers only: an installed
/// package's core is its contract's. A PREFERENCE only (`prefer_core`): a contract that REQUIRES a core (`core`) is
/// never moved, and a built-in that requires one and is named here is not started (`Row::from_contract`).
const BOARD_PLACED: &[(&str, u32)] = &[
    ("console", board::CONSOLE_CORE),
];

/// The PCI class of the EHCI kind's device (USB 2, EHCI): the device a spawn of that kind names (backlog/fixed/129).
pub const EHCI_CLASS: u32 = 0x0C_03_20;
/// The PCI classes of the two kinds that are on a bus on some boards and soldered to the SoC on others: xHCI, ethernet.
pub const XHCI_CLASS: u32 = 0x0C_03_30;
pub const NIC_CLASS: u32 = 0x02_00_00;

/// The PCI class behind a device kind that may be on a bus (`XHCI`, `NIC`), `None` for any other.
pub fn kind_bus_class(hw: u32) -> Option<u32> {
    use godspeed_sdk::service_context::hwclass;
    match hw & !hwclass::PCI_CONFINE {
        hwclass::XHCI => Some(XHCI_CLASS),
        hwclass::NIC => Some(NIC_CLASS),
        _ => None,
    }
}

/// A BUILT-IN DRIVER WHOSE DEVICE THE IOMMU MUST NOT CONFINE, and why: the only drivers a contract's
/// `hw_confine = false` is honoured for (operator, 2026-12-04, option 1 of `docs/driver-library.md`, "a driver the
/// IOMMU must not confine"). A package that asks is refused; a built-in not named here is not started. Without an
/// IOMMU nothing is confined anyway, so this decides one thing: kernel-equivalent reach where a machine could have
/// bounded it (CLAUDE.md 6.4).
const UNCONFINED: &[(&str, &str)] = &[
    ("block-driver", "the AHCI controller keeps a stale DMA pointer from the firmware, and confinement faults it - measured on the T630 (CLAUDE.md 6.4)"),
    ("ehci", "the controller legitimately reaches firmware and hub regions outside any arena that could be granted, and confinement faults the keyboard - the T630 (docs/iommu.md 4a)"),
    ("ehci2", "the same program on a second controller of the same kind (`ehci`, docs/iommu.md 4a)"),
];

/// Who a spawn row's peers are: written in the row, or requested by its contract.
enum RowPeers {
    Table(&'static [&'static str]),
    Contract(check::Contract),
}

/// One program the supervisor can start from an image it holds, whichever table it came from. Every reader of
/// "what can this supervisor start, and with what" goes through [`rows`], so a driver moving to `BUILTIN` is
/// seen the same by all of them.
struct Row {
    name: &'static str,
    image: &'static [u8],
    flags: u32,
    mem: u64,
    core: u32,
    peers: RowPeers,
    privs: u32,
    mode: u32,
    hw: u32,
    /// A device kind given instead of `hw` on a system-on-chip, when a contract names both ([`Row::hw_on`]).
    kind: Option<u32>,
    dma_pages: u32,
}

impl Row {
    /// The device this row is given on this machine: `hw`, or its kind on a system-on-chip (`installed::DeviceGrant::on`).
    fn hw_on(&self, on_soc: bool) -> u32 {
        match self.kind {
            Some(k) if on_soc => k,
            _ => self.hw,
        }
    }

    fn has_peer(&self, p: &str) -> bool {
        match &self.peers {
            RowPeers::Table(t) => t.contains(&p),
            RowPeers::Contract(c) => c.peers().any(|q| q == p),
        }
    }

    fn from_table(r: &(&'static str, &'static [u8], u32, u64, u32, &'static [&'static str], u32, u32, u32)) -> Row {
        let &(name, image, flags, mem, core, peers, privs, mode, hw) = r;
        // No hand-written row holds a DMA device any more: every driver is `BUILTIN` (2026-12-06).
        Row { name, image, flags, mem, core, peers: RowPeers::Table(peers), privs, mode, hw, kind: None, dma_pages: 0 }
    }

    /// A built-in driver's row, read from its contract. Refused, with the reason, when the contract does not
    /// read or asks for what no driver is given; [`check_builtin`] says so at boot.
    fn from_contract(&(name, image, text): &(&'static str, &'static [u8], &'static str)) -> Result<Row, check::Text> {
        let (cname, _, c) = check::contract(text)?;
        if cname != name {
            let mut t = check::Text::new();
            let _ = core::fmt::Write::write_fmt(&mut t, format_args!("its contract names `{}`", cname));
            return Err(t);
        }
        let grant = installed::device_grant(&c)?;
        let flags = if c.receives || grant.needs_endpoint { godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV } else { 0 };
        let mut privs = 0;
        use godspeed_sdk::service_context::privbits;
        for (asked, bit, key) in [(c.pci_cfg, privbits::PCI_CFG, "pci_cfg"), (c.console_push, privbits::CONSOLE_PUSH, "console_push"),
                                  (c.resource_mint, privbits::RESOURCE_MINT, "resource_mint")] {
            if !asked { continue; }
            if !SYSTEM_ONLY.iter().any(|&(n, p)| n == name && p & bit != 0) {
                let mut t = check::Text::new();
                let _ = core::fmt::Write::write_fmt(&mut t,
                    format_args!("it asks for {}, which is system-only and not recorded for it (SYSTEM_ONLY)", key));
                return Err(t);
            }
            privs |= bit;
        }
        if !c.confine && !UNCONFINED.iter().any(|&(n, _)| n == name) {
            let mut t = check::Text::new();
            let _ = core::fmt::Write::write_fmt(&mut t,
                format_args!("it asks not to be confined (hw_confine = false), and no reason is recorded for it (UNCONFINED)"));
            return Err(t);
        }
        let board = BOARD_PLACED.iter().find(|&&(n, _)| n == name).map(|&(_, k)| k);
        if let (Some(_), Some(p)) = (board, c.placement) {
            if p.strict() {
                let mut t = check::Text::new();
                let _ = core::fmt::Write::write_fmt(&mut t, format_args!(
                    "it REQUIRES core {} (`core`), and BOARD_PLACED moves it - a board may move a preference (`prefer_core`), never a requirement", p.core()));
                return Err(t);
            }
        }
        let core = board.or(c.placement.map(|p| p.core())).unwrap_or(u32::MAX);
        // A required core travels as STRICT (9.2): started there or refused with `PlacementInvalid`, never moved.
        let flags = flags | if c.placement.is_some_and(|p| p.strict()) { godspeed_sdk::service_context::SPAWN_FLAG_CORE_STRICT } else { 0 };
        Ok(Row { name, image, flags, mem: installed::memory_limit(&c), core,
                 privs, mode: 0, hw: grant.hw_flags, kind: grant.kind, dma_pages: grant.dma_pages, peers: RowPeers::Contract(c) })
    }
}

/// Does this image hold a program called `name` - one it can start, or the supervisor itself? A built-in driver's
/// contract lists every peer it can have on any board, and is granted the ones this image holds
/// (`docs/driver-library.md`, "What differs by board", option A, decided 2026-12-04): a peer with no program here
/// would otherwise be a declared name the driver could acquire if anything ever took it, which is standing authority
/// for nothing (3.1, 26.9).
fn image_holds(name: &str) -> bool {
    name == "supervisor" || rows().any(|r| r.name == name)
}

/// Every program this supervisor holds an image for. A built-in driver whose contract does not read is left
/// out, so nothing treats it as running or startable; [`check_builtin`] names it at boot, and a spawn of it says why.
fn rows() -> impl Iterator<Item = Row> {
    IMAGES.iter().map(Row::from_table)
        .chain(BUILTIN.iter().filter_map(|b| Row::from_contract(b).ok()))
}

/// How many pages of DMA memory the built-in driver `name` is started with.
fn dma_pages_of(name: &str) -> u32 {
    rows().find(|r| r.name == name).map_or(0, |r| r.dma_pages)
}

/// Say at boot, loudly, any built-in driver whose contract the supervisor cannot act on: it is not started.
fn check_builtin(ctx: &ServiceContext) {
    for m in usb_matches().skip(USB_MATCH_MAX) {
        ctx.log_fmt(format_args!("supervisor: built-in {} NOT STARTED for its USB device {:04x}:{:04x} - room for {} (USB_MATCH_MAX)",
            m.driver, m.vid, m.pid, USB_MATCH_MAX));
    }
    for b in BUILTIN {
        if check::contract(b.2).is_ok_and(|(_, _, c)| c.usb.iter().count() > 1) {
            ctx.log_fmt(format_args!("supervisor: built-in {} is started for the first USB device its contract names, and for no other of them", b.0));
        }
        if let Err(why) = Row::from_contract(b) {
            ctx.log_fmt(format_args!("supervisor: built-in {} NOT STARTED - its contract: {}", b.0, why.as_str()));
        }
    }
}


/// The core a spawn is placed on (CLAUDE.md 9.2), the supervisor's choice: the kernel places a spawn on the core it
/// is given, or refuses, and ran the round-robin below itself until 2026-12-14 (26.10, backlog/fixed/130).
///
/// A REQUIRED core (`strict`) is named as it is, up or not, so the kernel refuses it with `PlacementInvalid` when it
/// is not: never moved. A PREFERRED core is named while it is up. Otherwise, or with no core asked for, the next ready
/// core in turn, by position among the ready ids (which need not be `0..count`), and a preference that moved is said.
pub fn place(ctx: &ServiceContext, next: &core::cell::Cell<u32>, name: &str, core: u32, strict: bool) -> u32 {
    let asked = core != u32::MAX && core != 0xFFFF;
    let ready = |c: u32| (0..).map_while(|k| ctx.inspect_ready_core(k)).any(|r| r == c);
    if asked && (strict || ready(core)) {
        return core;
    }
    let k = next.get();
    next.set(k.wrapping_add(1));
    let chosen = ctx.inspect_ready_core(k % ctx.inspect_core_count().max(1)).unwrap_or(0);
    if asked {
        ctx.log_fmt(format_args!(
            "supervisor: {}'s preferred core {} is not ready - placing it on core {} instead (9.2 preference)", name, core, chosen));
    }
    chosen
}

/// Spawn `name` from a supervisor-held image, if we hold one. `None` means no image by that name is
/// held here; the caller then asks the kernel, whose catalogue holds only the supervisor (step C).
fn spawn_by_image(ctx: &ServiceContext, state: &NameCapMap, name: &str, core: u32, peers: &[&str],
                  installs: &[(&str, CapHandle)])
    -> Option<Result<Option<CapHandle>, godspeed_sdk::Error>>
{
    let row = match BUILTIN.iter().find(|b| b.0 == name) {
        Some(b) => match Row::from_contract(b) {
            Ok(r) => r,
            Err(why) => {
                ctx.log_fmt(format_args!("supervisor: built-in {} not started - its contract: {}", name, why.as_str()));
                return Some(Err(godspeed_sdk::Error::InvalidArgument));
            }
        },
        None => Row::from_table(IMAGES.iter().find(|(n, ..)| *n == name)?),
    };
    // `nic-driver` in front of a package that drives its card: no device, and the package as one peer more. The kernel names a peer
    // to a service only while that peer runs, so until it does the start is owed ([`start_owed`]).
    let behind = if name == installed::LINK { state.behind.get() } else { check::Text::new() };
    let fronts = !behind.as_str().is_empty();
    if fronts && !name_alive(ctx, behind.as_str()) {
        state.owed.set(state.owed.get() | owed_bit(name));
        return Some(Err(godspeed_sdk::Error::NotFound));
    }
    let hw = if fronts { godspeed_sdk::service_context::hwclass::NONE }
             else { row.hw_on(ctx.soc() != godspeed_sdk::service_context::soc::NONE) };
    let (image, flags, mem, table_core, privs, mode) = (row.image, row.flags, row.mem, row.core, row.privs, row.mode);
    let mut contract_peers: [&str; check::MAX_PEERS] = [""; check::MAX_PEERS];
    let table_peers: &[&str] = match &row.peers {
        RowPeers::Table(t) => t,
        RowPeers::Contract(c) => {
            let mut n = 0;
            // A USB host of a contract that names `hw_usb_class` is given only by `spawn_usb_class`, which knows what the
            // hosts report: by default it is NOT given, never given unasked.
            let by_report = c.usb_class.is_some();
            for p in c.peers().filter(|p| image_holds(p) && !(by_report && STORAGE_HOSTS.contains(p))) {
                if n < contract_peers.len() { contract_peers[n] = p; n += 1; }
            }
            if fronts && n < contract_peers.len() {
                contract_peers[n] = behind.as_str();
                n += 1;
                ctx.log_fmt(format_args!("supervisor: {} starts in front of the installed {}, which drives the card", name, behind.as_str()));
            }
            &contract_peers[..n]
        }
    };
    // THE PACKAGE THAT DRIVES THE WIFI CARD, for the two that ask a radio: `nic-driver`, which sends the network's frames to it, and
    // `ask`. A radio that does not run cannot be named to anybody, and `note_behind` starts `nic-driver` again when it does.
    let radio = state.radio.get();
    let mut with_radio: [&str; godspeed_supcmd::supcmd::MAX_SEND_PEERS] = [""; godspeed_supcmd::supcmd::MAX_SEND_PEERS];
    let runs = matches!(name, installed::LINK | "ask" | "ask-net") && !radio.as_str().is_empty() && name_alive(ctx, radio.as_str());
    let asks_radio = runs && table_peers.len() < with_radio.len();
    if runs && !asks_radio {
        ctx.log_fmt(format_args!("supervisor: {} has no room for one peer more, so it is not given the WiFi card {} drives", name, radio.as_str()));
    }
    let table_peers: &[&str] = if asks_radio {
        let n = table_peers.len();
        with_radio[..n].copy_from_slice(table_peers);
        with_radio[n] = radio.as_str();
        &with_radio[..n + 1]
    } else { table_peers };
    let mode = if name == installed::LINK {
        use godspeed_supcmd::supcmd::{LINK_CARD, LINK_RADIO};
        // Also when there was no room: ending it again would find no more.
        state.radio_given.set(if runs { radio } else { check::Text::new() });
        mode | if fronts { LINK_CARD } else { 0 } | if asks_radio { LINK_RADIO } else { 0 }
    } else { mode };
    #[cfg(development)]
    let image = state.replaced.image(ctx, name).unwrap_or(image);
    let mut req = godspeed_sdk::service_context::SpawnRequest::new(image, name);
    // An explicit core from the caller wins (a RESTART override, 14.4), and is STRICT. Otherwise the row's, which
    // is what the contract says: STRICT when the contract REQUIRES it (`core`, carried in the row's flags), a
    // preference that falls back to round-robin when it only PREFERS it (`prefer_core`). The two are told apart
    // by the contract's own key, never guessed: sending every preference as strict is what once made `events`
    // and `xhci` fail to spawn at all on a 2-core machine (CLAUDE.md 9.2).
    // The supervisor chooses the core it names ([`place`]); the strict mark is its own and is not sent.
    let caller_chose = !(core == 0xFFFF || core == u32::MAX);
    let strict       = caller_chose || flags & godspeed_sdk::service_context::SPAWN_FLAG_CORE_STRICT != 0;
    req.core         = place(ctx, &state.next_core, name, if caller_chose { core } else { table_core }, strict);
    req.flags        = (flags & !godspeed_sdk::service_context::SPAWN_FLAG_CORE_STRICT)
                     | if is_watched(name) { godspeed_sdk::service_context::SPAWN_FLAG_WATCHED } else { 0 };
    req.memory_limit = mem;
    // Privileges the supervisor asks the child be given. The kernel refuses any bit the SUPERVISOR
    // does not itself hold, so this passes authority on rather than minting it.
    req.privileges   = privs;
    // `mode` is 0 for a driver but `installed::LINK`, which is told by it what it stands in front of and is the one of its class.
    req.probe_mode   = match (mode, &row.peers) { (0, RowPeers::Contract(_)) => nth_of(name) as u32, _ => mode };
    // A device KIND is put behind the IOMMU on the contract's word, as a PCI class is (`hw_confine`, true unless
    // `UNCONFINED` records why not, 6.4): the kernel reads the bit and no longer decides it for a kind (backlog/fixed/129).
    // Added here, at the spawn, and not to `row.hw`, which the device questions compare kinds against.
    let kind_confined = hw != 0 && hw & godspeed_sdk::service_context::hwclass::PCI == 0
        && matches!(&row.peers, RowPeers::Contract(c) if c.confine);
    req.hw_flags     = hw | if kind_confined { godspeed_sdk::service_context::hwclass::PCI_CONFINE } else { 0 };
    // The clock a kind's grant starts (the audio PWM), at the rate its contract names (backlog/fixed/130).
    req.hw_clock_hz  = match &row.peers { RowPeers::Contract(c) => c.clock_hz, _ => 0 };
    // WHICH device this class means (step D3), named by the system's reporter and by nothing else. An identifier,
    // not an address: the kernel reads that device's registers to learn its BAR and IRQ and refuses a device that
    // is not there or not of the class, so this grants nothing naming the class would not. A built-in driver is
    // not special here: like an installed package it is started on the device `hw-enumerator` names, or not at
    // all, loudly. The kernel no longer guesses (it took the first of the class when given none, which is a
    // choice and so policy, 26.10; removed 2026-12-14).
    //
    // A driver whose contract names ANOTHER disk as well (`hw_usb_class`: `block-driver`, whose disk is the AHCI
    // controller on a PC and a USB stick everywhere else) is started without a PCI device where none is named, and
    // given none: no window, no arena, no interrupt. Its contract says it has a second way to its work.
    //
    // THAT IS FOR A DEVICE THAT IS NOT THERE, NOT FOR A QUESTION NOBODY ANSWERED. Until 2026-12-22 the two were one:
    // under a storm the disk's driver was started with no disk because `hw-enumerator` was restarting, and every other
    // PCI driver was not started and never asked for again (backlog/fixed/143). Unanswered, no driver is started and its
    // start is OWED ([`NameCapMap::owed`], [`start_owed`]).
    let owe = || {
        state.owed.set(state.owed.get() | owed_bit(name));
        Some(Err(godspeed_sdk::Error::NotFound))
    };
    // Nor is a driver started while a running package may hold its device and that is not read yet. Said once.
    if held_back(state, name, hw) {
        if state.owed.get() & owed_bit(name) == 0 {
            ctx.log_fmt(format_args!("supervisor: {} waits - an installed package is running, and which device it holds is not read yet", name));
        }
        return owe();
    }
    state.owed.set(state.owed.get() & !owed_bit(name));
    if hw & godspeed_sdk::service_context::hwclass::PCI != 0 {
        let other_way = usb_class_contract(name).is_some();
        let id = match &row.peers { RowPeers::Contract(c) => c.pci_id, _ => check::Ids::NONE };
        match pci_device_for(ctx, name, hw & 0x00FF_FFFF, &id, other_way) {
            Ok(0) => { req.hw_flags = 0; req.dma_pages = 0; }
            Ok(bdf) => req.bdf = bdf,
            Err(Unnamed::Absent) => return Some(Err(godspeed_sdk::Error::NotFound)),
            Err(Unnamed::Unanswered) => return owe(),
        }
    }
    // The EHCI kind is on PCI, and names its device the same way: the one `hw-enumerator` names for the EHCI class
    // (backlog/fixed/129). The kernel took the first EHCI on the bus until 2026-12-14.
    if hw & !godspeed_sdk::service_context::hwclass::PCI_CONFINE == godspeed_sdk::service_context::hwclass::EHCI {
        match pci_device_for(ctx, name, EHCI_CLASS, &check::Ids::NONE, false) {
            Ok(bdf) => req.bdf = bdf,
            Err(Unnamed::Absent) => return Some(Err(godspeed_sdk::Error::NotFound)),
            Err(Unnamed::Unanswered) => return owe(),
        }
    }
    // The xHCI and NIC kinds name a card on the bus where there is one, and otherwise the SoC's controller (0).
    if let Some(class) = kind_bus_class(hw) {
        match kind_device_for(ctx, name, class) {
            Some(bdf) => req.bdf = bdf,
            None => return owe(),
        }
    }
    // The DMA arena, in 4 KiB pages: a SIZE, never an address - the kernel decides WHERE it lives, and refuses a
    // DMA device whose request names none. A `BUILTIN` driver's comes from its contract (`hw_dma`).
    req.dma_pages    = if req.hw_flags == 0 && (hw != 0 || fronts) { 0 } else { row.dma_pages };
    // Peers likewise: a caller that has caps to provide passes them, otherwise the declared list.
    let use_peers = if peers.is_empty() { table_peers } else { peers };
    // Caller-provided peer caps, when there are any. The kernel checks each holds GRANT, so passing
    // them is non-escalating (7.3) - the supervisor could transfer them outright - and installs each
    // WITHOUT GRANT unless the spawn is PEERS_GRANT (`narrow_installed`, backlog/fixed/122): a wired peer
    // can send to its peer, not hand it on.
    let mut ibuf = [0u8; 256];
    if !installs.is_empty() && !req.set_installs(&mut ibuf, installs) { return Some(Err(godspeed_sdk::Error::InvalidArgument)); }
    let mut buf = [0u8; 128];
    let r = ctx.spawn_image(&mut req, &mut buf, use_peers);
    if let (Ok(cap), true) = (&r, usb_match_of(name).is_some()) {
        state.usb_started.set(state.usb_at.get());
        if let Some((h, gen)) = state.usb_by_cap(name) {
            let to = cap.and_then(|c| gs::cap::duplicate(ctx, c.into()).ok());
            installed::give_usb(ctx, name, usbdev::host_name(h).unwrap_or("?"), gen, to);
        }
    }
    Some(r)
}

#[path = "../../probe/src/table.rs"]
mod probes;

// The checks `godspeed verify` runs on a fetched package, by `#[path]`, so the supervisor judges an installed
// package by the same code before it starts one (`installed.rs`). `meta` and `toml_lines` carry readers it does
// not use (the registry's index), hence the allowances.
#[allow(dead_code)]
#[path = "../../godspeed-pm/src/toml_lines.rs"]
mod toml_lines;
#[allow(dead_code)]
#[path = "../../godspeed-pm/src/meta.rs"]
mod meta;
#[path = "../../godspeed-pm/src/check.rs"]
mod check;
mod installed;
#[cfg(development)]
mod replace;

/// The built-in driver of a USB device, by its vendor and product (`usb_matches`), if this image has one - and, given
/// the host the device is on, only one that host serves ([`usb_serves`]). `None` for the host when none has said, which
/// matches on any.
fn in_tree_usb_driver_of(vid: u16, pid: u16, host: Option<u8>) -> Option<&'static str> {
    usb_matches()
        .find(|m| m.vid == vid && m.pid == pid
            && host.is_none_or(usb_serves))
        .map(|m| m.driver)
}

/// The first of this board's USB hosts that bind a device for a driver of its own (`USB_HOSTS`), `None` where there
/// is none. Asked only whether there is one: a package's peer is the host that reports its device
/// (`Installed::host_of`).
fn usb_host() -> Option<&'static str> {
    USB_HOSTS.first().copied()
}

/// The in-tree drivers whose spawn rows name PCI class `class`, the driver of its first device first: a package that names
/// that class takes its device over from the one that drives it (`installed.rs`, `Installed::driver_of`).
///
/// `nic_on_bus`: a PCI ethernet controller is on this machine's bus. A `NIC`-kind row is started on a card on the bus
/// where there is one (`kind_device_for`), so it drives class 0x020000 too, and a package that takes that class over
/// must stand it down. Without this the two would share the device. Asked of `hw-enumerator` once (`Installed::new`), never assumed from the ISA.
fn in_tree_drivers_of(class: u32, nic_on_bus: bool) -> impl Iterator<Item = &'static str> {
    use godspeed_sdk::service_context::hwclass;
    rows()
        .filter(move |row| class_of(row) == Some(class)
            || (nic_on_bus && class == 0x02_00_00 && row.hw == hwclass::NIC))
        .map(|row| row.name)
}

/// The built-in driver of the FIXED device kind `kind` on this machine: the row that names the kind. A package that
/// names it takes the device over from that driver, as it does for a PCI class (`installed::device_key`).
fn in_tree_driver_of_kind(kind: u32) -> Option<&'static str> {
    use godspeed_sdk::service_context::hwclass;
    rows().find(|row| ((row.hw & hwclass::PCI == 0 && row.hw == kind) || row.kind == Some(kind))
        && kind != hwclass::NONE && kind != hwclass::TEST_IRQ)
        .map(|row| row.name)
}

/// The test-probe image - 195 test modes in one binary (docs/probe-params-design.md).
///
/// NOT PRESENT IN A BARE-METAL BUILD, and that is the point of it living here rather than in the
/// kernel. It used to be `include_bytes!` in `kernel/src/task/mod.rs` with no cfg at all, so every
/// shipped kernel carried ~105 KiB of adversary - code that deliberately page-faults, hogs cores and
/// brute-forces cap slots - reachable at runtime by any SPAWN holder, on a machine that has no test
/// harness to run it. §4.4 says the kernel holds no developer tooling; this is how that becomes true
/// rather than aspirational.
#[cfg(not(feature = "bare-metal"))]
static PROBE_ELF: &[u8] = include_bytes!(env!("SVC_PROBE_ELF"));

/// Start one probe from its table row. The supervisor holds the image, so it spawns directly.
///
/// Everything that used to be keyed by NAME inside the kernel now travels in the request: the mode,
/// the memory limit, the core, the peers, the PRIVILEGES (`probes::privileges_of`), the test-IRQ
/// class (`hw_class_of`) and the grantable-peers flag (`peers_grant_of`). The kernel refuses any
/// privilege the supervisor cannot itself delegate, so this passes authority on rather than minting.
#[cfg(not(feature = "bare-metal"))]
pub fn spawn_probe_row(ctx: &ServiceContext, r: probes::Row) -> Result<(), godspeed_sdk::Error> {
    let (name, mode, recv, mem_mib, core, peers) = r;
    let mut req = godspeed_sdk::service_context::SpawnRequest::new(PROBE_ELF, name);
    req.flags = if recv { godspeed_sdk::service_context::SPAWN_FLAG_REQ_RECV } else { 0 };
    if probes::peers_grant_of(name) { req.flags |= godspeed_sdk::service_context::SPAWN_FLAG_PEERS_GRANT; }
    // A probe's core is a PREFERENCE: a machine with fewer cores must still run the suite rather than lose the
    // probes that name a core it lacks. Except where requiring it is the test (`core_strict_of`, §22 Test 10C).
    // A probe is a test row, outside the spawn state, so a probe with no core starts its turn from its own name:
    // the probes with no core spread over the ready cores, and the same suite places them the same way each run.
    let next = core::cell::Cell::new(name.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)));
    req.core         = place(ctx, &next, name, core.unwrap_or(u32::MAX), probes::core_strict_of(name));
    req.memory_limit = if mem_mib == 0 { 64 * 1024 * 1024 } else { (mem_mib as u64) * 1024 * 1024 };
    req.privileges   = probes::privileges_of(name);
    req.probe_mode   = mode;
    req.hw_flags     = probes::hw_class_of(name);
    let mut buf = [0u8; 128];
    // Nothing wires to a probe through the supervisor, so the endpoint cap the spawn hands back is let go
    // at once. `.map(|_| ())` dropped the HANDLE and kept the slot: one leaked cap per probe with an
    // endpoint, and a full `osdev run` filled the 64-slot table part-way through its probes, after which
    // every spawn the supervisor made with an endpoint - a restart of `shell` or `fs` included - came back
    // as a failure, though the kernel had started the child (backlog/90 D27).
    ctx.spawn_image(&mut req, &mut buf, peers).map(|cap| let_go(ctx, cap))
}

/// Bare-metal carries no probe image, so there is nothing to start. Loud rather than silent: a probe
/// that quietly did not run reads as a passing suite (invariant 12).
#[cfg(feature = "bare-metal")]
pub fn spawn_probe_row(ctx: &ServiceContext, r: probes::Row) -> Result<(), godspeed_sdk::Error> {
    ctx.log_fmt(format_args!("supervisor: no probe image in a bare-metal build - '{}' not spawned", r.0));
    Err(godspeed_sdk::Error::InvalidArgument)
}

// ───────────────────────────────────────────────────────────────────────────────
// The name-cap map (docs/naming-design.md; Phase 1 introduced it, Phases 0b-3c made it load-bearing).
//
// As the supervisor spawns the real services it records, in a bounded no-heap map, the SEND|GRANT
// endpoint cap each spawn hands back. It is what wires dependents: `spawn_wired` installs a peer's
// cap from here (the kernel takes GRANT off the child's copy, backlog/fixed/122), and a restart refreshes
// the entry in place. Only what `map_keeps` names is kept -
// watched services, USB device drivers, and peers some row names - so on-demand programs never fill
// it. The 195 test probes are test infra (out of scope) and are spawned with their parameters from
// `probe/src/table.rs` - the table that used to be 193 rows of the kernel service catalogue
// (docs/probe-params-design.md).
// ───────────────────────────────────────────────────────────────────────────────
// Bounded (§26.6) - real services, not the test probes. 16 until 2026-10-10, which was EXACTLY full on
// the Pi 4 and on x86 with the WiFi dongle attached, so the next service a board gained would have been
// dropped from the map and never rewired after a restart (`backlog/fixed/80` V8). 24 gives that headroom;
// `record_name` still says so loudly if it is ever reached.
const NAME_MAP_MAX:      usize = 24;
const NAME_MAP_NAME_MAX: usize = 16;

struct NameCapMap {
    names: [[u8; NAME_MAP_NAME_MAX]; NAME_MAP_MAX],
    lens:  [u8; NAME_MAP_MAX],
    caps:  [u32; NAME_MAP_MAX],       // endpoint cap slot; u32::MAX = empty
    count: usize,
    /// The cap to a program the map does NOT keep (`map_keeps`), held only until whoever asked for the
    /// spawn is answered: a `SPAWN` command hands it to its caller, and every other path lets it go
    /// (`release_handoff`, once per message). One slot - a new one frees the old - so the supervisor
    /// never holds more than one cap to an on-demand program, and none between messages.
    handoff: u32,
    /// The round-robin cursor for a spawn whose core is the supervisor's to choose ([`place`]): kept with the
    /// spawn state, never a static (Commandment VI), and lost with a supervisor restart like the map itself.
    next_core: core::cell::Cell<u32>,
    /// DRIVERS OWED A START, a bit per `BUILTIN` index: asked for while `hw-enumerator` could not say which device
    /// they drive ([`Unnamed::Unanswered`]). The next spawn that gets an answer, whichever it is, clears the bit; until
    /// then the main loop wakes on a bound and [`start_owed`] asks again. Kept with the spawn state, as `next_core` is.
    owed: core::cell::Cell<u64>,
    /// Which built-in drivers wait because a running package may hold their device ([`HeldBack`]).
    held: core::cell::Cell<HeldBack>,
    /// The package `nic-driver` stands in front of (`installed::LINK`), by name: it is then started without its card and with that
    /// package as a peer. Read from the installed list on every pass, as `held` is, and empty for none.
    behind: core::cell::Cell<check::Text>,
    /// The package that drives the WiFi card (`installed::Installed::radio_package`), by name, kept as `behind` is. `nic-driver` and
    /// `ask` are given it as a peer.
    radio: core::cell::Cell<check::Text>,
    /// ...and the one `nic-driver` was started with.
    radio_given: core::cell::Cell<check::Text>,
    /// Where the device of the built-in USB driver is, by its host and binding, as the hosts last said ([`UsbState::place_of`]); and
    /// where it was when this supervisor started that driver, `None` for one it did not start.
    usb_at: core::cell::Cell<Option<(u8, u32)>>,
    usb_started: core::cell::Cell<Option<(u8, u32)>>,
    /// `fs` was started again, and the files it had given to installed packages are to be given once more (`Installed::fs_restarted`).
    fs_again: core::cell::Cell<bool>,
    /// Which built-ins start from an image on the disk, on a development image (`replace.rs`).
    #[cfg(development)]
    replaced: replace::Replaced,
}

impl NameCapMap {
    /// The host that gives the built-in USB driver `name` its device by a capability, and that binding; `None` where none has said,
    /// and for every other name.
    fn usb_by_cap(&self, name: &str) -> Option<(u8, u32)> {
        self.usb_at.get().filter(|_| usb_match_of(name).is_some())
    }
}

/// Write down which package `nic-driver` stands in front of ([`NameCapMap::behind`]). After every message handled, since one may
/// have installed it or taken it away, and the next may be `nic-driver`'s own death.
///
/// And which package is the radio. A program's peers are fixed when it starts, so a `nic-driver` that was started without this radio
/// is ended here, once, and its death starts it with the radio: the network is away for a moment.
fn note_behind(ctx: &ServiceContext, map: &NameCapMap, inst: &installed::Installed) {
    let named = |name: Option<&str>| {
        let mut t = check::Text::new();
        let _ = core::fmt::Write::write_str(&mut t, name.unwrap_or(""));
        t
    };
    map.behind.set(named(inst.network_package()));
    let radio = named(inst.radio_package());
    map.radio.set(radio);
    let radio = radio.as_str();
    if !radio.is_empty() && radio != map.radio_given.get().as_str() && name_alive(ctx, radio) && name_alive(ctx, installed::LINK) {
        ctx.log_fmt(format_args!("supervisor: {} starts again, to be given the WiFi card that {} drives", installed::LINK, radio));
        let _ = ctx.kill(installed::LINK);
    }
}

/// THE BUILT-IN DRIVERS A SUPERVISOR DOES NOT START YET. One that was respawned finds packages already running, and
/// which devices they hold is on the disk, not in it. Until it has read that, a driver of its own started on a
/// package's device would reset it, and its death would take the device's bus mastering and its confinement away
/// (backlog/fixed/147). So its start is owed ([`NameCapMap::owed`]) and [`start_owed`] settles it: started once no package
/// is found to hold the device, dropped when one is.
#[derive(Clone, Copy, PartialEq)]
pub enum HeldBack {
    /// None: no package was running, or what each holds has been read.
    Nobody,
    /// Every driver of a device: `fs` answers, so the reading needs none of them.
    Drivers,
    /// Every one but those the disk itself is reached through ([`reaches_the_disk`]), because `fs` does not answer.
    AllButStorage,
}

/// The PCI class `row` drives by its contract: its own, or the one its kind is on. The kinds that a card or the SoC may be
/// (`kind_bus_class`) have one driver each, and are not asked about here.
fn class_of(row: &Row) -> Option<u32> {
    use godspeed_sdk::service_context::hwclass;
    if row.hw & hwclass::PCI != 0 { return Some(row.hw & 0x00FF_FFFF); }
    (row.hw == hwclass::EHCI).then_some(EHCI_CLASS)
}

/// WHICH DEVICE OF ITS CLASS the built-in driver `name` has, from 0: drivers of one class have its devices in the order
/// `BUILTIN` lists them, so `ehci` has the first EHCI and `ehci2` the second. 0 for a package, whose contract names a chip
/// where the first of the class is not the one it means. The program is told it as its mode (`gs::program::mode`).
fn nth_of(name: &str) -> u8 {
    let Some(class) = rows().find(|r| r.name == name).and_then(|r| class_of(&r)) else { return 0 };
    rows().take_while(|r| r.name != name).filter(|r| class_of(r) == Some(class)).count() as u8
}

/// Is `name` a driver the system's disk may be reached through: the storage driver, or a USB host that serves disks?
fn reaches_the_disk(name: &str) -> bool {
    usb_class_contract(name).is_some() || STORAGE_HOSTS.contains(&name)
}

/// Does `name`, a built-in given the hardware `hw`, wait now ([`HeldBack`])?
fn held_back(state: &NameCapMap, name: &str, hw: u32) -> bool {
    let drives = owed_bit(name) != 0 && (hw != 0 || usb_match_of(name).is_some());
    match state.held.get() {
        HeldBack::Nobody => false,
        HeldBack::Drivers => drives,
        HeldBack::AllButStorage => drives && !reaches_the_disk(name),
    }
}
/// [`NameCapMap::owed`]'s bit for `name`; 0 for a name that is not a built-in.
fn owed_bit(name: &str) -> u64 {
    const _: () = assert!(BUILTIN.len() <= 64, "NameCapMap::owed must have a bit for every built-in");
    BUILTIN.iter().position(|b| b.0 == name).map_or(0, |i| 1u64 << i)
}
impl NameCapMap {
    const fn new() -> Self {
        NameCapMap {
            names: [[0u8; NAME_MAP_NAME_MAX]; NAME_MAP_MAX],
            lens:  [0u8; NAME_MAP_MAX],
            caps:  [u32::MAX; NAME_MAP_MAX],
            count: 0,
            handoff: u32::MAX,
            next_core: core::cell::Cell::new(0),
            owed: core::cell::Cell::new(0),
            held: core::cell::Cell::new(HeldBack::Nobody),
            behind: core::cell::Cell::new(check::Text::new()),
            radio: core::cell::Cell::new(check::Text::new()),
            radio_given: core::cell::Cell::new(check::Text::new()),
            usb_at: core::cell::Cell::new(None),
            usb_started: core::cell::Cell::new(None),
            fs_again: core::cell::Cell::new(false),
            #[cfg(development)]
            replaced: replace::Replaced::new(),
        }
    }
    /// Hold `cap` for the caller of the spawn that produced it, freeing any cap held before.
    fn hold_handoff(&mut self, ctx: &ServiceContext, cap: CapHandle) {
        self.release_handoff(ctx);
        self.handoff = cap.0;
    }
    /// The held cap, now the taker's to send or remove.
    fn take_handoff(&mut self) -> Option<CapHandle> {
        let c = core::mem::replace(&mut self.handoff, u32::MAX);
        (c != u32::MAX).then_some(CapHandle(c))
    }
    /// Let go of a held cap nobody took.
    fn release_handoff(&mut self, ctx: &ServiceContext) {
        let_go(ctx, self.take_handoff());
    }
    /// Record `name → cap_slot`, **updating in place** if `name` is already mapped (so a restart
    /// refreshes the cap - and a kill-storm can't grow the map past its bound, §26.6). Returns
    /// false (loud, never a silent drop) only if the name is new AND the map is full / too long.
    fn record(&mut self, name: &str, cap_slot: u32) -> bool {
        let nb = name.as_bytes();
        if nb.len() > NAME_MAP_NAME_MAX { return false; }
        // Update an existing entry (restart refresh).
        for i in 0..self.count {
            if self.lens[i] as usize == nb.len() && &self.names[i][..nb.len()] == nb {
                self.caps[i] = cap_slot;
                return true;
            }
        }
        // Append a new entry.
        if self.count >= NAME_MAP_MAX { return false; }
        let i = self.count;
        self.names[i][..nb.len()].copy_from_slice(nb);
        self.lens[i]  = nb.len() as u8;
        self.caps[i]  = cap_slot;
        self.count   += 1;
        true
    }
    /// The recorded endpoint cap slot for `name`, if mapped.
    fn get(&self, name: &str) -> Option<u32> {
        let nb = name.as_bytes();
        (0..self.count).find(|&i| self.lens[i] as usize == nb.len() && &self.names[i][..nb.len()] == nb)
            .map(|i| self.caps[i])
    }
}

/// Phase 2/3 (docs/naming-design.md): spawn `name`, **providing the listed `peers` from the
/// supervisor's name→cap map** (the caps recorded when those services were spawned) instead of the
/// kernel name table. Any declared peer NOT listed here is still name-wired by the kernel (the
/// merge) - peers flip one at a time. Records the new service's own endpoint cap. If none of the
/// requested peers are mapped yet, falls back to a fully name-wired spawn (loud). The flipped
/// wiring is proven functionally (e.g. fs←block-driver by real disk I/O; shell←fs by file commands).
/// Returns true if the service spawned (used by the restart loop).
fn spawn_wired(ctx: &ServiceContext, map: &mut NameCapMap, name: &str, peers: &[&str]) -> bool {
    let mut installs: [(&str, CapHandle); 4] = [("", CapHandle(0)); 4];
    let mut n = 0usize;
    for &p in peers.iter().filter(|p| image_holds(p)) {
        if n >= installs.len() { break; }
        match map.get(p) {
            Some(slot) => { installs[n] = (p, CapHandle(slot)); n += 1; }
            None => ctx.log_fmt(format_args!(
                "supervisor: {} peer '{}' not in name-cap map - kernel will name-wire it", name, p)),
        }
    }
    if n == 0 {
        return spawn_mapped(ctx, map, name, 0xFFFF); // nothing to provide - plain name-wired spawn
    }
    // A supervisor-held image goes down SpawnImage, carrying the same provided caps. Without this
    // a wired service could not move at all: `fs` is spawned with `block-driver`'s cap PROVIDED
    // rather than name-resolved, and the kernel has no row to spawn it from once its image is here.
    if let Some(r) = spawn_by_image(ctx, map, name, 0xFFFF, &[], &installs[..n]) {
        return match r {
            Ok(Some(cap)) => {
                record_name(ctx, map, name, cap);
                ctx.log_fmt(format_args!(
                    "supervisor: {} wired from the name-cap map ({} peer(s) provided; image supplied here)", name, n));
                true
            }
            Ok(None) => true,
            Err(_) => {
                // Same recovery as the kernel path below: a provided cap went stale because its peer
                // respawned, so retry fully name-wired rather than leaving the service dead.
                ctx.log_fmt(format_args!(
                    "supervisor: {} cached peer cap stale (peer restarted) - name-wiring instead", name));
                spawn_mapped(ctx, map, name, 0xFFFF)
            }
        };
    }
    // No image for it: nothing can start it. The kernel's by-name spawn with installs (SpawnWithCaps)
    // was retired - its catalogue holds only `supervisor`, so it could only refuse (backlog/fixed/80 K14).
    ctx.log_fmt(format_args!("supervisor: no image for '{}' - cannot spawn it", name));
    false
}

/// Record `name -> cap` in the map, replacing any previous entry, and REPORT the outcome.
///
/// Every path that records a name goes through here. Three call sites had grown their own copy of
/// this, and they had already drifted: two logged the recording and one did not (so 22 Test 11's
/// assertion depended on WHICH path ran), and two discarded `record`'s return value entirely - a full
/// map would drop the name with nobody told, which is the silent failure invariant 12 forbids.
///
/// The line is the observable for a real property: the name is re-recorded, so the kernel directory
/// resolves the NEW instance after a restart.
fn record_name(ctx: &ServiceContext, map: &mut NameCapMap, name: &str, cap: CapHandle) {
    if record_name_quiet(ctx, map, name, cap) {
        ctx.log_fmt(format_args!("supervisor: name-map + {} (endpoint cap slot {})", name, cap.0));
    }
}

/// `record_name` for callers that announce the recording THEMSELVES (an adopt, a wired spawn), so the
/// map operation stays silent on success and the caller's own line is the only one. Returns whether
/// the name was recorded.
///
/// A FULL map is still reported HERE rather than left to the caller, because every one of these sites
/// used to discard this and then print "adopted running X" - a line that was not true if the record
/// had just been dropped. Announcing the outcome is optional; hiding a failure is not (invariant 12).
fn record_name_quiet(ctx: &ServiceContext, map: &mut NameCapMap, name: &str, cap: CapHandle) -> bool {
    // For a name the map keeps, the old instance's cap is let go here. For a name it does not, the new
    // one is held until the caller is answered (below) and then let go. An on-demand program - `upper`,
    // `recorder`, a selfcheck's `greet` - is restarted by nothing and wired to nothing, so the supervisor
    // holds no capability to it once that message is done, and it is never in the map, so there is no old
    // one to free as well. The map is bounded at `NAME_MAP_MAX`, and these used to stay in
    // it for the life of the machine: on the Pi 4 a `selfcheck` filled it, and the USB dongle's driver
    // arriving after was dropped (`docs/wifi-usb.md` 49).
    //
    // Let go AFTER the caller is answered, not here: a `SPAWN` command's caller is owed a cap to what it
    // started (`handle_command`), and dropping it here left `spawncap upper` with nothing to send on
    // (`osdev test shell`, 2026-10-08). So it is held for that one answer (`hold_handoff`).
    if !map_keeps(name) {
        map.hold_handoff(ctx, cap);
        return false;
    }
    let_go(ctx, map.get(name).map(CapHandle));
    if map.record(name, cap.0) { return true; }
    ctx.log_fmt(format_args!("supervisor: name-map FULL - dropped {}", name));
    false
}

/// Spawn `name` on `core` (0xFFFF = round-robin) AND record its endpoint cap in `map` (Phase 1).
/// The spawn itself is identical to `ctx.spawn` - the new syscall just also hands back a cap.
/// Returns true if the service spawned with an endpoint cap (used by the restart loop).
fn spawn_mapped(ctx: &ServiceContext, map: &mut NameCapMap, name: &str, core: u32) -> bool {
    spawn_mapped_with(ctx, map, name, core, &[])
}

/// [`spawn_mapped`] with its peers given (none: the row's own).
fn spawn_mapped_with(ctx: &ServiceContext, map: &mut NameCapMap, name: &str, core: u32, peers: &[&str]) -> bool {
    // A supervisor-held image goes down the SpawnImage path; the kernel has no row for it.
    if let Some(r) = spawn_by_image(ctx, map, name, core, peers, &[]) {
        return match r {
            Ok(Some(cap)) => { record_name(ctx, map, name, cap); true }
            Ok(None) => true,            // spawned; no endpoint to record
            Err(e) => {
                ctx.log_fmt(format_args!("supervisor: spawn '{}' from image FAILED ({:?})", name, e));
                false
            }
        };
    }
    // No image for it: nothing can start it. The kernel's by-name spawn (SpawnReturningEndpoint) was
    // retired - its catalogue holds only `supervisor`, so it could only refuse (backlog/fixed/80 K14).
    ctx.log_fmt(format_args!("supervisor: no image for '{}' - cannot spawn it", name));
    false
}

/// The contract of a built-in that names `hw_usb_class` (`block-driver`), `None` for every other name.
fn usb_class_contract(name: &str) -> Option<check::Contract> {
    let b = BUILTIN.iter().find(|b| b.0 == name)?;
    let (_, _, c) = check::contract(b.2).ok()?;
    c.usb_class.is_some().then_some(c)
}

/// THE USB HOSTS A STORAGE DRIVER IS GIVEN NOW (operator, 2026-12-06, option B of `docs/driver-library.md`,
/// "`block-driver`'s USB host from the device report"): each host its contract names that this image holds and that
/// last reported a disk bound (`usbdev::STORAGE`) - and none at all where this machine has the PCI device its
/// contract also names, because that device is its disk there and a USB host would be standing authority it never
/// uses (3.1, 26.9). So the PCs' `block-driver` is never given `xhci`, and a board's is given its host only while the
/// stick is in it. `pci_absent` is asked by the caller, once ([`pci_class_absent`]).
fn usb_class_hosts(c: &check::Contract, usb: &UsbState, pci_absent: bool) -> ([&'static str; 2], usize) {
    let mut out = [""; 2];
    let mut n = 0;
    if !pci_absent { return (out, 0); }
    for &h in STORAGE_HOSTS {
        let reported = (0..usbdev::HOSTS).any(|i| usbdev::host_name(i as u8) == Some(h) && usb.storage[i]);
        if reported && image_holds(h) && c.peers().any(|p| p == h) && n < out.len() {
            out[n] = h;
            n += 1;
        }
    }
    (out, n)
}

/// Is there NO device of the contract's PCI class on this machine? `Some(true)` for a contract naming none, and where
/// there is no configuration space to scan (no `hw-enumerator`: the Pi 2). Asked of `hw-enumerator`, as a driver's BDF
/// is. `None` when it does not answer (killed, or still starting): NOT taken as absent, so a USB host is never granted
/// on a guess, and NOT taken as present either, because a driver started on that answer would keep it for its whole
/// life. A caller given `None` sets `UsbState::storage_unsure`, and [`storage_recheck`] asks again until it can say.
fn pci_class_absent(ctx: &ServiceContext, c: &check::Contract) -> Option<bool> {
    let Some(class) = c.pci_class else { return Some(true) };
    #[cfg(has_hw_enumerator)]
    {
        ask_bdf_answer(ctx, class, &c.pci_id, 0).map(|bdf| bdf == 0)
    }
    #[cfg(not(has_hw_enumerator))]
    {
        let _ = (ctx, class);
        Some(true)
    }
}

/// Spawn a built-in that names `hw_usb_class` with the USB hosts it is given now ([`usb_class_hosts`]) beside its
/// other peers, and record it in the map. `core` as [`spawn_mapped`] takes it.
fn spawn_usb_class(ctx: &ServiceContext, map: &mut NameCapMap, usb: &UsbState, name: &str, core: u32) -> bool {
    let Some(c) = usb_class_contract(name) else { return spawn_mapped(ctx, map, name, core) };
    let absent = pci_class_absent(ctx, &c);
    if absent.is_none() {
        ctx.log_fmt(format_args!(
            "supervisor: {} started with no USB host - hw-enumerator could not say whether this machine has its PCI disk controller; asked again until it can", name));
        usb.storage_unsure.set(true);
    }
    let (hosts, nh) = usb_class_hosts(&c, usb, absent == Some(true));
    let mut peers: [&str; check::MAX_PEERS] = [""; check::MAX_PEERS];
    let mut n = 0;
    for p in c.peers().filter(|p| image_holds(p) && !STORAGE_HOSTS.contains(p)) {
        if n < peers.len() { peers[n] = p; n += 1; }
    }
    for &h in &hosts[..nh] {
        if n < peers.len() { peers[n] = h; n += 1; }
    }
    if nh > 0 {
        ctx.log_fmt(format_args!("supervisor: {} given {} - it reports a USB disk bound", name, hosts[0]));
    }
    // An empty list would mean "the row's own", which for this contract is the same minus the hosts.
    let ok = spawn_mapped_with(ctx, map, name, core, &peers[..n]);
    // What this instance holds, so [`storage_recheck`] can tell whether it holds what it should.
    if let Some(i) = BUILTIN.iter().position(|b| b.0 == name) {
        if i < usb.given.len() { usb.given[i].set(if ok { Some((hosts, nh)) } else { None }); }
    }
    ok
}

/// A STORAGE DRIVER STARTED ON AN UNANSWERED QUESTION IS STARTED AGAIN ONCE IT IS ANSWERED. Whether `block-driver`
/// is given a USB host depends on `hw-enumerator` saying the machine has no PCI disk controller
/// ([`pci_class_absent`]). Under a storm both die together; asked while `hw-enumerator` was restarting, the answer
/// was `None`, the driver was started with no host, and nothing looked again: the host's disk report had not CHANGED,
/// so [`storage_report`] never acted, and the driver's own self-heal needs a host it was never given. Storage stayed
/// down after `chaos max-carnage` on the VisionFive (2026-12-11). So: while `UsbState::storage_unsure` is set, the
/// main loop wakes on a bound and asks here; once the answer comes, a driver this supervisor started (`given`) whose
/// hosts differ from what it should hold is restarted, by a kill the ordinary restart path answers. For one adopted
/// from a previous supervisor (`given` is `None`) the kernel says what it holds ([`usb_hosts_held`]).
fn storage_recheck(ctx: &ServiceContext, usb: &UsbState) {
    if !usb.storage_unsure.get() { return; }
    for (i, b) in BUILTIN.iter().enumerate() {
        let Some(c) = usb_class_contract(b.0) else { continue };
        let Some(absent) = pci_class_absent(ctx, &c) else { return };   // still cannot say; the next pass asks
        if !name_alive(ctx, b.0) { continue; }
        let had = usb_hosts_held(ctx, usb, i, b.0);
        let want = usb_class_hosts(&c, usb, absent);
        if want == had { continue; }
        ctx.log_fmt(format_args!(
            "supervisor: {} is restarted to hold the USB host(s) it should ({} now, {} given) - hw-enumerator answers again",
            b.0, want.1, had.1));
        if let Err(e) = ctx.kill(b.0) {
            ctx.log_fmt(format_args!("supervisor: {} could not be restarted ({:?}) - it keeps the hosts it has", b.0, e));
        }
    }
    usb.storage_unsure.set(false);
}

/// The USB hosts the running storage driver `name` (`BUILTIN` index `i`) holds: what this supervisor gave it, or, for
/// one it ADOPTED, what the kernel says is in its capability table - a SEND capability to a storage host that is
/// running now. Never assumed. Until 2026-12-22 an adopted driver was taken to hold its host already, given by the
/// supervisor before from the same report; that supervisor could have died between starting the driver and hearing
/// the report, and storage then stayed down for good (backlog/fixed/144). An adopted driver whose host has itself been
/// replaced holds a capability to the dead one, and reads as holding none: it is restarted once more than it needed.
fn usb_hosts_held(ctx: &ServiceContext, usb: &UsbState, i: usize, name: &str) -> ([&'static str; 2], usize) {
    if let Some(given) = usb.given.get(i).and_then(|g| g.get()) { return given; }
    let mut out = [""; 2];
    let mut n = 0;
    let Some(slot) = live_slot(ctx, name) else { return (out, 0) };
    let mut caps = [gs::cap::CapInfo::default(); 64];
    let k = ctx.task_caps(slot, &mut caps);
    for &h in STORAGE_HOSTS {
        let Some(ep) = live_slot(ctx, h).and_then(|s| ctx.task_own_endpoint(s)).filter(|&e| e != 0) else { continue };
        // Rights: SEND is 4 (the SDK's `CapInfo`).
        if n < out.len() && caps[..k].iter().any(|c| c.rights & 4 != 0 && c.resource_id == ep) {
            out[n] = h;
            n += 1;
        }
    }
    (out, n)
}

/// Why no PCI device was named for a driver. The two call for opposite things, so they are never one answer.
enum Unnamed {
    /// This machine has none, which is final: the driver is not for this machine.
    Absent,
    /// `hw-enumerator` could not say (killed, or still starting), which passes: ask again.
    #[cfg_attr(not(has_hw_enumerator), allow(dead_code))]
    Unanswered,
}

/// A contract's `hw_pci_id` as a log line says it after the class: ` with ID 10ec:8139`, or nothing.
pub struct WithId<'a>(pub &'a check::Ids);

impl core::fmt::Display for WithId<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        if self.0.is_empty() { Ok(()) } else { write!(f, " with ID {}", self.0) }
    }
}

/// The `hw_pci_id` of the built-in driver `name`'s contract, if it names one.
#[cfg(has_hw_enumerator)]
fn pci_id_of(name: &str) -> check::Ids {
    rows().find(|r| r.name == name).map_or(check::Ids::NONE, |r| match &r.peers { RowPeers::Contract(c) => c.pci_id, _ => check::Ids::NONE })
}

/// The device a PCI driver `name` drives: the one `hw-enumerator` names for `class`, narrowed to the chip `id` when
/// its contract names one (`hw_pci_id`) - and then never another device of the class (backlog/fixed/127). An error when it names none, or
/// cannot be asked - and then the driver is not started, and this says which and why (invariant 12). Where there is
/// no reporter (no PCI on this board) no PCI device can be named.
///
/// `other_way`: its contract names a second device it can do its work through (`hw_usb_class`). Then a device that is
/// ABSENT is `Ok(0)`, start it with no PCI device, said - never a guess at one, and never on no answer.
fn pci_device_for(ctx: &ServiceContext, name: &str, class: u32, id: &check::Ids, other_way: bool) -> Result<u32, Unnamed> {
    #[cfg(has_hw_enumerator)]
    let why = match ask_bdf_answer(ctx, class, id, nth_of(name)) {
        Some(0) if nth_of(name) > 0 => "every device of it that hw-enumerator reports has a driver before this one",
        Some(0) => "hw-enumerator reports no device of it on this machine",
        Some(bdf) => return Ok(bdf),
        None => {
            ctx.log_fmt(format_args!(
                "supervisor: {} not started - it drives PCI class {:#08x}{} and hw-enumerator did not say which device carries it", name, class, WithId(id)));
            return Err(Unnamed::Unanswered);
        }
    };
    #[cfg(not(has_hw_enumerator))]
    let why = "this board has no hw-enumerator to name a PCI device";
    if other_way {
        ctx.log_fmt(format_args!(
            "supervisor: {} started with no PCI device of class {:#08x}{} - {}; its contract's other device (hw_usb_class) is its way to its work", name, class, WithId(id), why));
        Ok(0)
    } else {
        ctx.log_fmt(format_args!(
            "supervisor: {} not started - it drives PCI class {:#08x}{} and {}, and a driver is started only on a device the system named", name, class, WithId(id), why));
        Err(Unnamed::Absent)
    }
}

/// START THE DRIVERS THAT ARE OWED IT ([`NameCapMap::owed`]): asked for while `hw-enumerator` could not say which
/// device they drive. [`reconcile`] does not reach them - one never started has no place in the map, which it reads
/// as a driver this machine has no hardware for - so nothing did (backlog/fixed/143). A spawn that is answered clears the bit
/// itself; one still unanswered sets it again, for the next pass. Owed too, and settled here: a driver that waited for
/// what the running packages hold ([`HeldBack`]). Paced by the main loop's bounded wait, and ended
/// by an answer: `hw-enumerator` is in `MANAGED`, so it is brought back like any service.
fn start_owed(ctx: &ServiceContext, map: &mut NameCapMap, usb: &UsbState, inst: &installed::Installed) {
    let owed = map.owed.get();
    if owed == 0 { return; }
    for (i, b) in BUILTIN.iter().enumerate().filter(|(i, _)| owed & (1u64 << i) != 0) {
        // Not wanted now, or already started by another path: nothing is owed.
        if name_alive(ctx, b.0) || !usb.wanted(b.0) || inst.holds(b.0) {
            map.owed.set(map.owed.get() & !(1u64 << i));
            continue;
        }
        if respawn_managed(ctx, map, usb, b.0) {
            ctx.log_fmt(format_args!("supervisor: {} started - it was owed a start, and what it waited for is known now", b.0));
        }
    }
}

/// The device a spawn of the `XHCI` or `NIC` kind names: the one `hw-enumerator` names for the kind's class on the
/// bus, or 0 for the controller soldered to this board's SoC when the bus has none. A card on the bus is preferred
/// to the SoC's controller, and that preference is the supervisor's: the kernel searched the bus first itself until
/// 2026-12-14, a choice between two devices (backlog/fixed/130). `None`: no answer, and the driver is not started.
pub fn kind_device_for(ctx: &ServiceContext, name: &str, class: u32) -> Option<u32> {
    #[cfg(has_hw_enumerator)]
    {
        let answer = ask_bdf_answer(ctx, class, &check::Ids::NONE, 0);
        if answer.is_none() {
            ctx.log_fmt(format_args!(
                "supervisor: {} not started - hw-enumerator did not say whether a device of class {:#08x} is on the bus, so the device it drives cannot be named", name, class));
        }
        answer
    }
    #[cfg(not(has_hw_enumerator))]
    {
        // No bus to report on this board: the kind means the SoC's controller.
        let _ = (ctx, name, class);
        Some(0)
    }
}

/// The `nth` device of a class: of the whole class when the contract names no ID, else of those it names, in its order.
/// `Some(0)` for none of them, `None` when `hw-enumerator` did not say. It answers one ID at a time, so this asks once for
/// each until one is here: a list is at most `check::IDS_MAX`, and is walked to its end only where the machine has none.
#[cfg(has_hw_enumerator)]
fn ask_bdf_answer(ctx: &ServiceContext, class: u32, ids: &check::Ids, nth: u8) -> Option<u32> {
    if ids.is_empty() { return ask_one(ctx, class, None, nth); }
    let mut left = nth;
    for id in ids.iter() {
        for k in 0..=nth {
            match ask_one(ctx, class, Some(id), k)? {
                0 => break,
                bdf if left == 0 => return Some(bdf),
                _ => left -= 1,
            }
        }
    }
    Some(0)
}

/// Ask `hw-enumerator` which device carries this class code, and this vendor and device ID when `id` names them, the `nth` of them from 0: `Some(bdf)`, `Some(0)` when it has none, `None` when
/// it gave no answer - and then the driver asking is not started yet ([`pci_device_for`], [`start_owed`]).
///
/// **ASKED AT SPAWN TIME, NOT CACHED, and that is deliberate.** A cached table would be a SNAPSHOT,
/// and the thing it describes changes: `hw-enumerator` restarts like any service, and a driver
/// respawned after it must get the bus as it is NOW rather than as it was at boot. "Assignment once,
/// re-read always" is the rule the rest of D is built on, and a cache here would break it in the one
/// place it matters most - the restart path.
///
/// It also owns no state, which is what a service may not do casually: an earlier version of this kept
/// a `static mut` table of what the reporter said, which is `unsafe` in a service (§18.2, mechanically
/// forbidden) and unowned global mutable state (§3.9, Commandment VI). Both, in one helper, to avoid
/// one IPC round trip per driver spawn. The checker refused it, correctly.
///
/// Any failure is `None`, said, and the driver is not started: a driver is never handed a device by guess.
///
/// **AN ANSWER IS TAKEN ONLY FOR THE QUESTION IT NAMES.** The reply comes back on this service's
/// mailbox, where an answer that missed its deadline is still waiting - and the next question takes it.
/// On the T630 on 2026-10-08 that put a restarted supervisor one answer behind for a whole spawn round:
/// the NIC was handed `0x0016`, the SATA controller the NIC's address, `xhci` the SATA controller's,
/// the audio driver `xhci`'s; the kernel logged each disagreement with its own scan, used the supplied
/// address, and confined the SATA controller to `xhci`'s arena and `xhci` to the audio driver's. So
/// `hw-enumerator` echoes the class it was asked about, and an answer for another class is said and
/// discarded: the question is asked again, which takes the answer that is now waiting, up to
/// `TRIES` times. Still no matching answer is `None` - the driver is not started - never a wrong device.
#[cfg(has_hw_enumerator)]
fn ask_one(ctx: &ServiceContext, class_code: u32, id: Option<(u16, u16)>, nth: u8) -> Option<u32> {
    use godspeed_sdk::service_context::hwclass::{BY_CLASS as OP_BY_CLASS, PREFER_OWN};
    // A driver drives a device that stands for itself, not a display's companion function: the T630
    // has two HD Audio controllers, the HDMI one at 00:01.1 beside its GPU and the analog one at
    // 00:09.2, and the first of the class is the HDMI one (docs/audio.md, "Found while preparing", 2).
    // The reporter says which device is a companion; preferring the other is this decision.
    const ANSWER_SECS: i64 = 2;
    // One stale answer costs one more ask; more than that in a row is a reporter that is not answering
    // this question, and the driver waits for a reporter that does rather than take a guess.
    const TRIES: u32 = 3;
    // `bus-unanswered-test`: the window a storm opens by chance, held open (backlog/fixed/143). Test builds only.
    #[cfg(feature = "bus-unanswered-test")]
    if gs::task::uptime_secs(ctx) < 20 {
        ctx.log_fmt(format_args!("supervisor: TEST - class {:#08x} asked and taken as unanswered", class_code));
        return None;
    }
    let c = class_code.to_le_bytes();
    let (v, d) = id.unwrap_or((0, 0));
    let (vb, db) = (v.to_le_bytes(), d.to_le_bytes());
    let ask = [OP_BY_CLASS, c[0], c[1], c[2], PREFER_OWN, vb[0], vb[1], db[0], db[1], nth];
    let mut buf = [0u8; 16];
    // A RESTARTED `hw-enumerator` is reached by looking its name up again, once. The request resolves the peer
    // through the SDK's send-cap cache, which still holds the dead instance's cap: every ask after a restart
    // answered `SendFailed`, for ever (298 times in one QEMU storm, 2026-12-11), and the storage driver spawned
    // on those asks never got its USB host. `SendFailed` says the send never left, and `PeerDied` that it left
    // for an instance that died: a class question is safe to ask again either way.
    let mut reacquired = false;
    for _ in 0..TRIES {
        match ctx.request_with_reply_deadline_outcome_into(
            "hw-enumerator", &ask, &mut buf, ANSWER_SECS)
        {
            DeadlineOutcomeInto::Reply(n) if n >= 13 => {
                let bdf = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                let answered = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
                let which = (u16::from_le_bytes([buf[8], buf[9]]), u16::from_le_bytes([buf[10], buf[11]]));
                // Which of them too: the first EHCI's address, come late, would put two drivers on one controller.
                if answered == class_code && which == (v, d) && buf[12] == nth {
                    return Some(bdf);
                }
                let (wv, wd) = which;
                ctx.log_fmt(format_args!(
                    "supervisor: hw-enumerator's answer was for device {} of class {:#08x} ID {:04x}:{:04x}, not {} of {:#08x} ID {:04x}:{:04x} (a late answer to an earlier question) - discarded, asking again",
                    buf[12], answered, wv, wd, nth, class_code, v, d));
            }
            DeadlineOutcomeInto::Reply(n) => {
                // Too short to name its question: the device count (4 bytes) or an unknown-op `?` (1).
                // Not this question's, so not used. (A late 17-byte device record never gets here: the
                // reply buffer is 16 bytes, the kernel refuses a reply larger than the buffer it was
                // told of, and that refusal ends the asking below - no answer, and no driver.)
                ctx.log_fmt(format_args!(
                    "supervisor: hw-enumerator answered {} byte(s) where a class answer is 13 (an answer to another question) - discarded, asking again",
                    n));
            }
            DeadlineOutcomeInto::SendFailed | DeadlineOutcomeInto::PeerDied if !reacquired => {
                reacquired = true;
                if !gs::cap::reacquire(ctx, "hw-enumerator") {
                    ctx.log_fmt(format_args!(
                        "supervisor: hw-enumerator could not be reacquired by name to ask class {:#08x} - not running", class_code));
                    return None;
                }
            }
            other => {
                // SAID, not swallowed: a caller that reads this `None` as "no answer" decides something on it
                // (`pci_class_absent` leaves a storage driver without its USB host until it can ask again).
                ctx.log_fmt(format_args!(
                    "supervisor: hw-enumerator did not answer class {:#08x} ({:?})", class_code, other));
                return None;
            }
        }
    }
    ctx.log_fmt(format_args!(
        "supervisor: no answer from hw-enumerator named class {:#08x} in {} asks",
        class_code, TRIES));
    None
}

/// Ask `hw-enumerator` for its device list and log what came back.
///
/// BEST EFFORT, AND IT MUST STAY THAT WAY. Boot does not depend on the answer, so every failure path
/// here logs and returns rather than retrying into a hang - a supervisor that blocks on a reporter is
/// a supervisor that cannot spawn the services the machine actually needs.
///
/// The peer cap comes from `reacquire_by_name`, NOT from the handle `ensure_mapped` already holds.
/// `acquire_send_grant_cap` returns a handle without recording it in the SDK's send-cap cache, and
/// `request_with_reply` resolves peers through that cache - so a request made on the strength of the
/// map's handle finds no slot and fails INSTANTLY rather than talking to anyone. That exact trap cost
/// a silent `0 sectors` from `dwc2` once already.
#[cfg(has_hw_enumerator)]
fn probe_hw_enumerator(ctx: &ServiceContext) {
    const OP_COUNT: u8 = 1;
    const OP_DEVICE: u8 = 2;
    const ANSWER_SECS: i64 = 2;
    /// Devices to read back. The reporter's own table is 32; this is the log's bound, not its.
    const MAX_REPORT: u32 = 32;

    if !gs::cap::reacquire(ctx, "hw-enumerator") {
        ctx.log("supervisor: hw-enumerator not reachable by name - skipping the device probe");
        return;
    }

    let mut buf = [0u8; 64];
    let n = match ctx.request_with_reply_deadline_outcome_into(
        "hw-enumerator", &[OP_COUNT], &mut buf, ANSWER_SECS)
    {
        DeadlineOutcomeInto::Reply(len) if len >= 4 =>
            u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
        DeadlineOutcomeInto::Reply(len) => {
            ctx.log_fmt(format_args!(
                "supervisor: hw-enumerator answered the count with {} bytes, wanted 4", len));
            return;
        }
        // Named, not collapsed: the reporter scans the bus at startup, so a probe issued while it is
        // still walking times out rather than failing to send, and those want different readings.
        other => {
            ctx.log_fmt(format_args!(
                "supervisor: hw-enumerator did not answer the device count ({:?}) - continuing", other));
            return;
        }
    };

    ctx.log_fmt(format_args!(
        "supervisor: hw-enumerator reports {} device(s) over IPC", n));

    for i in 0..n.min(MAX_REPORT) {
        match ctx.request_with_reply_deadline_outcome_into(
            "hw-enumerator", &[OP_DEVICE, i as u8], &mut buf, ANSWER_SECS)
        {
            DeadlineOutcomeInto::Reply(len) if len >= 17 => {
                let bdf = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                let class = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
                let bar0 = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
                ctx.log_fmt(format_args!(
                    "supervisor:   {:02x}:{:02x}.{} class {:#08x} bar0 {:#x} irq {}",
                    (bdf >> 8) & 0xFF, (bdf >> 3) & 0x1F, bdf & 0x7, class, bar0, buf[16]));
            }
            other => {
                ctx.log_fmt(format_args!(
                    "supervisor: hw-enumerator device {} unreadable ({:?}) - stopping the probe",
                    i, other));
                return;
            }
        }
    }
}

/// Ensure `name` is running and recorded in the map (Path C / Phase 6 - unifies boot and recovery).
///
/// On a **fresh boot** nothing is running yet, so this spawns (via `spawn_mapped`/`spawn_wired`). On a
/// **supervisor respawn** the real services are still alive (only the supervisor died), so this
/// ADOPTS each - reacquires its endpoint cap by name from the kernel directory and records it -
/// instead of re-spawning a duplicate (which the kernel would reject as AlreadyRunning anyway). The
/// kernel re-points death notifications to the respawned supervisor via the directory, so after this
/// reconciliation the restart loop works exactly as on a fresh boot.
///
/// ADOPTION IS GATED ON REAL LIVENESS, and that gate is not optional.
///
/// This used to adopt whenever `acquire_send_grant_cap` succeeded - but the kernel directory keeps a
/// name after its service dies, so that call KEEPS SUCCEEDING for a dead endpoint. A service that died
/// during the supervisor's own downtime was therefore "adopted" as a dead cap and never respawned, and
/// the dead cap was recorded in the map and handed to its clients at their spawn. Those clients then
/// could not send, and could not recover by reacquiring either, because the directory hands out the
/// same dead entry. Permanent, and only cleared by restarting everything.
///
/// It was written down as a "narrow race ... follow-up". It is not narrow under load: one 100-round
/// `chaos max-carnage` produced 61 block-driver respawns against 57 name records, and the four gaps
/// took storage down for the rest of the run. `name_alive` is the same `task_stat` discipline
/// `managed_alive` already uses, and its comment says exactly why a cap-acquire cannot serve here.
///
/// (Note 2026-10-09: the kernel now clears a dying task's name when it reclaims it -
/// `ipc::names::unregister_endpoint`, called from the death path in `kernel/src/task/scheduler.rs` - so
/// "the directory keeps a name after its service dies" describes the defect this gate was written
/// against. `name_alive` stays the check, because it does not depend on that clear having run yet.)
fn ensure_mapped(ctx: &ServiceContext, map: &mut NameCapMap, name: &str, core: u32) -> bool {
    if name_alive(ctx, name) {
        if let Ok(cap) = gs::cap::acquire_grantable(ctx, name) {
            let cap = cap.handle();
            record_name_quiet(ctx, map, name, cap);
            ctx.log_fmt(format_args!("supervisor: adopted running {} (slot {})", name, cap.0));
            return true;
        }
    }
    spawn_mapped(ctx, map, name, core)
}

/// `ensure_mapped` for a service with peers - adopt if already running, else `spawn_wired`.
fn ensure_wired(ctx: &ServiceContext, map: &mut NameCapMap, name: &str, peers: &[&str]) -> bool {
    // Same liveness gate as `ensure_mapped` - see its header for why a successful cap-acquire is not
    // evidence the service is alive.
    if name_alive(ctx, name) {
        if let Ok(cap) = gs::cap::acquire_grantable(ctx, name) {
            let cap = cap.handle();
            record_name_quiet(ctx, map, name, cap);
            ctx.log_fmt(format_args!("supervisor: adopted running {} (slot {})", name, cap.0));
            return true;
        }
    }
    spawn_wired(ctx, map, name, peers)
}

/// The restartable services the supervisor is responsible for (§6.1). Hoisted so the scan, `reconcile`,
/// and `converge` share ONE roster. Order matters: block-driver before fs before shell (each wires to
/// the previous); nic-driver before net-stack.
const MANAGED_N: usize = 20;
const MANAGED: [&str; MANAGED_N] =
    ["block-driver", "fs", "shell", "xhci", "ehci", "ehci2", "events", "console", "nic-driver", "net-stack",
     // C1-6: both moved OUT of the kernel and so must be started BY someone. `time` owns the wall
     // clock the shell and net-stack now ask for; `control` owns the COM2 operator channel the test
     // harness drives. A service that is embedded and configured but never spawned is the C5-1 shape
     // one step earlier - not "unwatched", but never started at all.
     // dwc2 is arm32-only and absent elsewhere; reconcile skips any name absent from the map, so
     // listing it costs other ports nothing. It was in the kernel's death-notification set but in no
     // reconcile list at all - so a DROPPED notification left the Pi's storage, keyboard and network
     // down with no backstop to notice.
     "time", "control", "dwc2",
     // Hardware discovery in userspace (step D2). Embedded where configuration space is reachable
     // (x86_64, aarch64, riscv64 - `enumerator` in build.rs), and reconcile skips any name absent from
     // the map, so listing it unconditionally costs the Pi 2 nothing, exactly as `dwc2` costs x86 nothing.
     "hw-enumerator",
     // The onboard radio. Listed unconditionally for the reason `dwc2` and `hw-enumerator` above are:
     // reconcile skips any name absent from the name-cap map, so a service only one board spawns costs
     // the others nothing - and being absent from this list is what left arm32's storage, keyboard and
     // network down with no backstop when a death notification was dropped.
     "wifi-driver",
     // The USB WiFi dongle's driver: listed unconditionally for the same reason.
     "wifi-usb",
     // The power policy (docs/power.md). A respawn knows of no lease and puts the clock at its minimum,
     // which is why its absence from this list would matter: dead, nothing would answer a lease at all.
     "power",
     // Random numbers for keys: a respawn gathers afresh, which takes some milliseconds.
     "random",
     // The audio drivers (docs/audio.md): HD Audio on x86, the PWM jack on the Pis. Listed
     // unconditionally for the reason above.
     "audio-driver", "pwm-audio"];

/// Does this supervisor want the kernel to report `name`'s death and count it as a restart? Every service
/// it MANAGES, and `counter` (an example with its own death-loop arm). Said in the spawn request as
/// `SPAWN_FLAG_WATCHED`, so this roster is the ONLY list of watched services in the system: the kernel's
/// two copies of it (death notification, restart count) are gone, and with them the drift that cost `time`
/// and `control` their restarts (`docs/audio.md`, "No service names in the kernel").
fn is_watched(name: &str) -> bool {
    MANAGED.contains(&name) || name == "counter" || name == "remote" || name == "remote-shell"
}

/// WHAT HAS HAPPENED TO THE DEVICES THIS SUPERVISOR DRIVES - for `hardware events` (`supcmd::EVENTS`).
///
/// Only events this supervisor itself sees and acts on: a device driver's death and its restart, a USB
/// device reported attached or gone. What the KERNEL does on those occasions - granting, confining,
/// releasing, resetting - is not seen here and not recorded (`hardware` makes no kernel change).
///
/// Bounded (26.6): the newest `DEV_EVENTS` are kept, `recorded` counts every one, so a reader knows how
/// many were overwritten. Volatile: a respawned supervisor starts an empty record, and says from when.
///
/// The same struct also keeps `deaths`, which is NOT device-only: the newest death notice of every
/// watched service, for `supcmd::DEATH` (2026-10-11). It shares `since`, so both answers say from when.
const DEV_EVENTS: usize = 32;

#[derive(Clone, Copy)]
struct DevEvent {
    secs: u32,
    what: u8,
    vid: u16,
    pid: u16,
    name: [u8; godspeed_sdk::service_context::NAME_MAX],
    nlen: u8,
}

struct DevEvents {
    ring: [DevEvent; DEV_EVENTS],
    recorded: u32,
    since: u32,
    /// How each watched service last ended, as the kernel said in its death notice - the newest per
    /// name, for `supcmd::DEATH`. Bounded (26.6): `DEATHS` names; when full, the oldest entry goes.
    deaths: [Death; DEATHS],
}

/// How many services' last deaths are kept - more than the `MANAGED` roster, so it does not cycle.
const DEATHS: usize = 32;

/// One service's newest death notice: when, how many, and how (the kernel's words, `death`).
#[derive(Clone, Copy)]
struct Death {
    /// The whole name, never cut: an installed package runs as `publisher/name`, and two cut short can collide.
    name: [u8; godspeed_sdk::service_context::NAME_MAX],
    nlen: u8,
    count: u32,
    secs: u32,
    how: u8,
    kind: u8,
    addr: u64,
    by: [u8; godspeed_sdk::service_context::NAME_MAX],
    blen: u8,
}

impl DevEvents {
    fn new(ctx: &ServiceContext) -> Self {
        let blank = DevEvent { secs: 0, what: 0, vid: 0, pid: 0, name: [0; godspeed_sdk::service_context::NAME_MAX], nlen: 0 };
        let none = Death { name: [0; godspeed_sdk::service_context::NAME_MAX], nlen: 0, count: 0, secs: 0, how: 0, kind: 0, addr: 0, by: [0; godspeed_sdk::service_context::NAME_MAX], blen: 0 };
        DevEvents { ring: [blank; DEV_EVENTS], recorded: 0, since: gs::task::uptime_secs(ctx).max(0) as u32,
                    deaths: [none; DEATHS] }
    }

    /// Keep how `name` ended: `how` is the notice after its NUL - `K` and the killer's name, or `F`, a
    /// fault kind and the address. A notice without it (none should arrive) is kept as `how` 0.
    fn note_death(&mut self, ctx: &ServiceContext, name: &str, how: &[u8]) {
        let nb = name.as_bytes();
        let nl = nb.len().min(godspeed_sdk::service_context::NAME_MAX);
        let secs = gs::task::uptime_secs(ctx).max(0) as u32;
        // This name's entry, else an empty one, else the oldest.
        let i = match self.deaths.iter().position(|d| d.nlen as usize == nl && d.name[..nl] == nb[..nl]) {
            Some(i) => i,
            None => match self.deaths.iter().position(|d| d.nlen == 0) {
                Some(i) => i,
                None => {
                    let mut o = 0usize;
                    for (k, d) in self.deaths.iter().enumerate() { if d.secs < self.deaths[o].secs { o = k; } }
                    self.deaths[o].count = 0;
                    o
                }
            },
        };
        let d = &mut self.deaths[i];
        d.name = [0; godspeed_sdk::service_context::NAME_MAX];
        d.name[..nl].copy_from_slice(&nb[..nl]);
        d.nlen = nl as u8;
        d.count = d.count.wrapping_add(1);
        d.secs = secs;
        d.how = 0; d.kind = 0; d.addr = 0; d.blen = 0;
        match how.first() {
            Some(&death::KILLED) => {
                d.how = death::KILLED;
                let b = &how[1..];
                let bl = b.len().min(godspeed_sdk::service_context::NAME_MAX);
                d.by = [0; godspeed_sdk::service_context::NAME_MAX];
                d.by[..bl].copy_from_slice(&b[..bl]);
                d.blen = bl as u8;
            }
            Some(&death::FAULT) if how.len() >= 10 => {
                d.how = death::FAULT;
                d.kind = how[1];
                let mut a = [0u8; 8];
                a.copy_from_slice(&how[2..10]);
                d.addr = u64::from_le_bytes(a);
            }
            // An exit's status rides in `addr`, the one numeric field: `how` says which it is.
            Some(&death::EXITED) if how.len() >= 5 => {
                d.how = death::EXITED;
                d.addr = u32::from_le_bytes([how[1], how[2], how[3], how[4]]) as u64;
            }
            _ => {}
        }
    }

    /// `[OK, since, deaths, secs, how, kind, addr, by_len, by...]`, as `supcmd::DEATH` documents.
    fn death_answer(&self, name: &str, out: &mut [u8; DEVICES_REPLY_MAX]) -> usize {
        let nb = name.as_bytes();
        let nl = nb.len().min(godspeed_sdk::service_context::NAME_MAX);
        let none = Death { name: [0; godspeed_sdk::service_context::NAME_MAX], nlen: 0, count: 0, secs: 0, how: 0, kind: 0, addr: 0, by: [0; godspeed_sdk::service_context::NAME_MAX], blen: 0 };
        let d = self.deaths.iter().find(|d| d.nlen != 0 && d.nlen as usize == nl && d.name[..nl] == nb[..nl])
            .copied().unwrap_or(none);
        out[0] = supcmd::OK;
        out[1..5].copy_from_slice(&self.since.to_le_bytes());
        out[5..9].copy_from_slice(&d.count.to_le_bytes());
        out[9..13].copy_from_slice(&d.secs.to_le_bytes());
        out[13] = d.how;
        out[14] = d.kind;
        out[15..23].copy_from_slice(&d.addr.to_le_bytes());
        out[23] = d.blen;
        out[24..24 + d.blen as usize].copy_from_slice(&d.by[..d.blen as usize]);
        24 + d.blen as usize
    }

    /// Note an event for `name`, if `name` drives a device - every other service's life is not a
    /// hardware event, and the record is short.
    fn note(&mut self, ctx: &ServiceContext, what: u8, name: &str, vid: u16, pid: u16) {
        if !drives_device(name) { return; }
        let mut e = DevEvent { secs: gs::task::uptime_secs(ctx).max(0) as u32, what, vid, pid, name: [0; godspeed_sdk::service_context::NAME_MAX], nlen: 0 };
        let n = name.len().min(e.name.len());
        e.name[..n].copy_from_slice(&name.as_bytes()[..n]);
        e.nlen = n as u8;
        self.ring[self.recorded as usize % DEV_EVENTS] = e;
        self.recorded = self.recorded.wrapping_add(1);
    }

    /// `[OK, since, recorded, count, entries...]`, oldest first, as `supcmd::EVENTS` documents.
    fn answer(&self, out: &mut [u8; DEVICES_REPLY_MAX]) -> usize {
        out[0] = supcmd::OK;
        out[1..5].copy_from_slice(&self.since.to_le_bytes());
        out[5..9].copy_from_slice(&self.recorded.to_le_bytes());
        let held = (self.recorded as usize).min(DEV_EVENTS);
        let first = self.recorded as usize - held;
        let mut n = 10usize;
        let mut count = 0u8;
        for k in first..self.recorded as usize {
            let e = &self.ring[k % DEV_EVENTS];
            let need = 4 + 1 + 4 + 1 + e.nlen as usize;
            if n + need > out.len() { break; }
            out[n..n + 4].copy_from_slice(&e.secs.to_le_bytes());
            out[n + 4] = e.what;
            out[n + 5..n + 7].copy_from_slice(&e.vid.to_le_bytes());
            out[n + 7..n + 9].copy_from_slice(&e.pid.to_le_bytes());
            out[n + 9] = e.nlen;
            out[n + 10..n + 10 + e.nlen as usize].copy_from_slice(&e.name[..e.nlen as usize]);
            n += need;
            count += 1;
        }
        out[9] = count;
        n
    }
}

/// The `MANAGED` services this supervisor keeps running now: `[OK, count, (len, name)*]`
/// (`supcmd::MANAGED`). Exactly the set the reconcile sweep restarts - a name it has an image and a cap
/// for, and wants (a USB device's driver only while its device is attached) - so `ask` calls a service
/// down by the same rule the supervisor would bring it back by.
fn managed_answer(map: &NameCapMap, usb: &UsbState, inst: &installed::Installed, out: &mut [u8; DEVICES_REPLY_MAX]) -> usize {
    out[0] = supcmd::OK;
    let mut n = 2usize;
    let mut count = 0u8;
    for name in MANAGED.iter() {
        if map.get(name).is_none() || !usb.wanted(name) || inst.holds(name) { continue; }
        let b = name.as_bytes();
        if n + 1 + b.len() > out.len() { break; }
        out[n] = b.len() as u8;
        out[n + 1..n + 1 + b.len()].copy_from_slice(b);
        n += 1 + b.len();
        count += 1;
    }
    out[1] = count;
    n
}

/// Does `name` drive a device - a spawn row that names one, or a USB device's driver?
fn drives_device(name: &str) -> bool {
    use godspeed_sdk::service_context::hwclass;
    rows()
        .any(|row| row.name == name && row.hw != hwclass::NONE && row.hw != hwclass::TEST_IRQ)
        || usb_matches().any(|m| m.driver == name)
}

/// A USB device whose driver this supervisor starts when a USB host reports it attached, and stops when
/// the host reports it gone (`docs/usb-device-drivers.md`). The policy half of "a device that appears gets
/// its driver": the host reports facts (`usbdev`) and never names a driver, so which image runs for a
/// device is decided here, by the service that decides what runs.
///
/// BY CONTRACT (2026-12-06): a row is a built-in driver whose contract names its USB device (`hw_usb`), exactly as an
/// installed package names one - its device by vendor and product, its peers (the hosts that can serve it, and the
/// rest) as its contract lists them, granted where this image holds a program. Until then the row was written here,
/// the one driver decision left in the supervisor's own text (`wifi-usb`'s dongle, `0bda:8176`).
#[derive(Clone, Copy)]
struct UsbMatch {
    vid: u16,
    pid: u16,
    driver: &'static str,
    peers: [&'static str; check::MAX_PEERS],
    np: usize,
}

impl UsbMatch {
    fn peers(&self) -> &[&'static str] {
        &self.peers[..self.np]
    }
}

/// The rows: every built-in whose contract names a USB device, in `BUILTIN`'s order, its peers those this image holds
/// (`image_holds`, by the name its row has). Read from the contracts each time, as `rows` reads them.
fn usb_matches() -> impl Iterator<Item = UsbMatch> {
    BUILTIN.iter().filter_map(|b| {
        let (_, _, c) = check::contract(b.2).ok()?;
        // One device a built-in driver: `check_builtin` says so of one that names more.
        let (vid, pid) = c.usb.first()?;
        let mut peers = [""; check::MAX_PEERS];
        let mut np = 0;
        for p in c.peers() {
            let held = if p == "supervisor" { Some("supervisor") } else { rows().find(|r| r.name == p).map(|r| r.name) };
            if let Some(h) = held {
                if np < peers.len() { peers[np] = h; np += 1; }
            }
        }
        Some(UsbMatch { vid, pid, driver: b.0, peers, np })
    })
}

/// The row of the driver called `name`, with its index.
fn usb_match_of(name: &str) -> Option<(usize, UsbMatch)> {
    usb_matches().enumerate().find(|(_, m)| m.driver == name)
}

/// Is `h` a USB host of this machine? Each gives a driver its device by a capability.
fn usb_serves(h: u8) -> bool { usbdev::host_name(h).is_some_and(|n| USB_HOSTS.contains(&n)) }

/// What `UsbState` has room for. A built-in past it is said at boot and not started for its device (`check_builtin`).
const USB_MATCH_MAX: usize = 1;
/// The USB hosts that report, asked for their report when this supervisor starts (`usbdev::ASK`).
/// A PC has `xhci`, and `ehci` for the sockets wired to the USB 2.0 controller (the T630's back ones), or two of those (`ehci2`).
const USB_HOSTS: &[&str] = if cfg!(has_dwc2) {
    &["dwc2"]
} else if cfg!(has_ehci) {
    &["xhci", "ehci", "ehci2"]
} else {
    &["xhci"]
};

/// The hosts that serve a USB disk and report it (`usbdev::STORAGE`): `dwc2` and `xhci`. `ehci` binds no disk.
const STORAGE_HOSTS: &[&str] = &["dwc2", "xhci"];

/// Whether each `usb_matches` row's device is attached, worked out from what each host last reported (`by_host`,
/// `recompute`). A new supervisor knows
/// nothing - false until a host says otherwise, which it is asked to do at once. Owned by the main loop.
struct UsbState {
    present: [bool; USB_MATCH_MAX],
    /// What each host last reported bound (`usbdev::HOST_*`): `present` is worked out from these, so one host
    /// saying it has nothing never marks absent a device the other has.
    by_host: [usbdev::Report; usbdev::HOSTS],
    /// Which hosts have reported to this supervisor: until a host has, `by_host` says nothing about it (`gone`).
    reported: [bool; usbdev::HOSTS],
    /// A host has reported at least once. Until then `present` is only this supervisor's starting value,
    /// and "absent" must not be told to anyone (`tell_radio_of_dongle`).
    heard: bool,
    /// When each host's first list came, in seconds of uptime; `None` until it does, and again once the host has died. What is there in the
    /// [`USB_SETTLE_SECS`] after it was plugged in before, and makes no sound (`plug_sound`).
    since: [Option<i64>; usbdev::HOSTS],
    /// Whether each host (`usbdev::HOST_*`) last reported a USB DISK bound (`usbdev::STORAGE`). False until a host
    /// says otherwise, as `by_host` is.
    storage: [bool; usbdev::HOSTS],
    /// Every device on each host's sockets, as it last said (`devlist`). For `hardware usb` and the plug sounds: nothing is
    /// started, stopped or granted from it.
    devices: [devlist::List; usbdev::HOSTS],
    /// A storage driver was started, or a disk report weighed, while `hw-enumerator` could not say whether this
    /// machine has the driver's PCI disk controller ([`pci_class_absent`] gave `None`). While set, the main loop
    /// wakes on a bound and [`storage_recheck`] asks again. A `Cell` because the spawn paths hold `&UsbState`.
    storage_unsure: core::cell::Cell<bool>,
    /// The USB hosts each built-in storage driver (by `BUILTIN` index) was given when THIS supervisor last started
    /// it; `None` for one it did not start (adopted: [`usb_hosts_held`] asks the kernel) or whose start failed.
    given: [core::cell::Cell<Option<([&'static str; 2], usize)>>; BUILTIN_MAX],
    /// `report-lost-test` only: this supervisor started the storage driver rather than adopting it.
    #[cfg(feature = "report-lost-test")]
    started_storage: bool,
}

/// At least `BUILTIN.len()`: the size of `UsbState::given`, checked below.
const BUILTIN_MAX: usize = 64;
const _: () = assert!(BUILTIN.len() <= BUILTIN_MAX, "UsbState::given must have a place for every built-in");

impl UsbState {
    const fn new() -> Self {
        UsbState { present: [false; USB_MATCH_MAX], by_host: installed::NO_USB, reported: [false; usbdev::HOSTS],
                   heard: false, since: [None; usbdev::HOSTS], storage: [false; usbdev::HOSTS],
                   devices: [devlist::List::new(); usbdev::HOSTS],
                   storage_unsure: core::cell::Cell::new(false),
                   given: [const { core::cell::Cell::new(None) }; BUILTIN_MAX],
                   #[cfg(feature = "report-lost-test")]
                   started_storage: false }
    }

    /// Each row's device is present when a host its driver is wired to has it bound.
    fn recompute(&mut self) {
        for i in 0..usb_matches().count().min(USB_MATCH_MAX) {
            self.present[i] = self.host_of(i).is_some();
        }
    }

    /// The host that has row `i`'s device bound, among those its driver is wired to; `None` when none has.
    fn host_of(&self, i: usize) -> Option<&'static str> {
        self.place_of(i).and_then(|(h, _)| usbdev::host_name(h))
    }

    /// ...by its number, and which binding of the device it is.
    fn place_of(&self, i: usize) -> Option<(u8, u32)> {
        let m = usb_matches().nth(i)?;
        self.by_host.iter().enumerate().find_map(|(h, d)| d.of((m.vid, m.pid)).filter(|_| usb_serves(h as u8)).map(|b| (h as u8, b.gen)))
    }

    /// Is row `i`'s device known to have gone? Absent from `present`, and every running host that serves its driver has
    /// reported. A respawned supervisor knows nothing and the hosts answer in no fixed order, so without the second
    /// half `ehci`'s empty report, arriving before `xhci`'s, stopped a running `wifi-usb` whose dongle had not moved:
    /// 10 of 63 supervisor respawns on the T630, 2026-11-02.
    fn gone(&self, ctx: &ServiceContext, i: usize) -> bool {
        let Some(m) = usb_matches().nth(i) else { return false };
        !self.present.get(i).copied().unwrap_or(false) && self.reported.iter().enumerate().all(|(h, said)| {
            *said || !usb_serves(h as u8) || !usbdev::host_name(h as u8).is_some_and(|name| name_alive(ctx, name))
        })
    }

    /// Should `name` be running? A device's driver only while its device is attached; everything else,
    /// always. What keeps the restart paths (the death arm, `reconcile`, `converge`) from bringing back a
    /// driver that was stopped because its device left.
    fn wanted(&self, name: &str) -> bool {
        match usb_match_of(name) {
            Some((i, _)) => self.present.get(i).copied().unwrap_or(false),
            None => true,
        }
    }
}

/// `supcmd::SWITCH`: tell a USB host to switch one of its devices off or on. The caller's authority was checked already.
/// Only passed on, never waited for: the host says what came of it in its next list (`devlist`).
fn switch_device(ctx: &ServiceContext, map: &NameCapMap, usb: &UsbState, p: &[u8]) -> Result<(), &'static str> {
    let &[host, on, at0, at1, v0, v1, p0, p1] = p else { return Err("the request was not understood") };
    let s = devlist::Switch { on: on == 1, port: u16::from_le_bytes([at0, at1]), vid: u16::from_le_bytes([v0, v1]), pid: u16::from_le_bytes([p0, p1]) };
    let dev = usb.devices.get(host as usize).and_then(|l| l.get(s.port, s.vid, s.pid)).ok_or("it is no longer there")?;
    if dev.kind == devlist::SOLDERED { return Err("it is soldered to the board, so it has no socket to switch"); }
    if (dev.state == devlist::ON) == s.on { return Err(if s.on { "it is already on" } else { "it is already off" }); }
    let slot = usbdev::host_name(host).and_then(|h| map.get(h)).ok_or("its USB host is not running")?;
    if !try_send_slot(ctx, CapHandle(slot), &Message::from_bytes(&devlist::encode_switch(&s))) {
        return Err("its USB host did not take the request - try again");
    }
    Ok(())
}

/// The longest answer: `supcmd::DEVICES` has room in it for every spawn row with a device and every USB match, and `supcmd::INSTALLED`,
/// the longer, for every package.
const DEVICES_REPLY_MAX: usize = installed::ANSWER_MAX;

/// `supcmd::DEVICES`: which devices this supervisor drives, for the `hardware` utility's DRIVER column
/// (`docs/hardware-design.md`). Read only - it reports the spawn table and the USB match table, which
/// are this service's own decisions about what runs for which device, and changes nothing. Whether
/// each named service is running is the asker's to read (`task_stat`); whether a PCI device is
/// present is `hw-enumerator`'s. Bounded: an entry that does not fit is left out and the count says
/// what was sent.
fn devices_answer(ctx: &ServiceContext, inst: &installed::Installed, usb: &UsbState, on_soc: bool, out: &mut [u8; DEVICES_REPLY_MAX]) -> usize {
    use godspeed_sdk::service_context::hwclass;
    out[0] = supcmd::OK;
    let mut n = 2usize;
    let mut count = 0u8;
    let put = |bytes: &[&[u8]], out: &mut [u8; DEVICES_REPLY_MAX], n: &mut usize| -> bool {
        let need: usize = bytes.iter().map(|b| b.len()).sum();
        if *n + need > out.len() { return false; }
        for b in bytes { out[*n..*n + b.len()].copy_from_slice(b); *n += b.len(); }
        true
    };
    // EVERY row (`rows`): the USB hosts were once in a table of their own, and reading only the main one left every
    // host controller reported as having no driver while it ran (the Wyse, 2026-10-08).
    for row in rows() {
        let hw = row.hw_on(on_soc);
        // No device, or the test vector that is not a device at all.
        if hw == hwclass::NONE || hw == hwclass::TEST_IRQ { continue; }
        let name = row.name.as_bytes();
        if put(&[b"H", &hw.to_le_bytes(), &[name.len() as u8], name], out, &mut n) { count += 1; }
    }
    // The host named on each row is the one that has the device bound, among those its driver is wired to; one not
    // attached is named by this board's first host. Today every row is wired to one host, so the two agree; a driver
    // wired to two (a PC has `xhci` and `ehci`) would otherwise be shown on the first whichever had it.
    let first = USB_HOSTS.first().copied().unwrap_or("");
    for (i, m) in usb_matches().enumerate().take(USB_MATCH_MAX) {
        let attached = usb.present.get(i).copied().unwrap_or(false) as u8;
        let host = usb.host_of(i).unwrap_or(first);
        if put(&[b"U", &m.vid.to_le_bytes(), &m.pid.to_le_bytes(), &[attached],
                 &[host.len() as u8], host.as_bytes(), &[m.driver.len() as u8], m.driver.as_bytes()], out, &mut n) {
            count += 1;
        }
    }
    for (name, held, dev) in inst.drivers(ctx) {
        let len = [name.len() as u8];
        if let Some((key, bdf)) = held {
            if put(&[b"K", &key.to_le_bytes(), &bdf.unwrap_or(u32::MAX).to_le_bytes(), &len, name.as_bytes()], out, &mut n) { count += 1; }
        }
        if let Some((vid, pid)) = dev {
            if put(&[b"V", &vid.to_le_bytes(), &pid.to_le_bytes(), &len, name.as_bytes()], out, &mut n) { count += 1; }
        }
    }
    for (h, list) in usb.devices.iter().enumerate() {
        let Some(host) = usbdev::host_name(h as u8) else { continue };
        for d in list.iter() {
            if put(&[b"P", &d.port.to_le_bytes(), &[d.kind, d.state], &d.vid.to_le_bytes(), &d.pid.to_le_bytes(),
                     &[host.len() as u8], host.as_bytes()], out, &mut n) {
                count += 1;
            }
        }
    }
    out[1] = count;
    n
}

/// A host's report (`usbdev::Report`): start the driver of each device that was not there before, or was bound afresh, and stop
/// one whose device is gone. Each host reports only what IT has bound, and a PC has two (`xhci`, `ehci`), so a row is
/// absent only when no host its driver is wired to has its device (`UsbState::recompute`).
fn usb_report(ctx: &ServiceContext, map: &mut NameCapMap, usb: &mut UsbState, events: &mut DevEvents,
              inst: &mut installed::Installed, r: usbdev::Report) {
    usb.heard = true;
    let host = usbdev::host_name(r.host).unwrap_or("?");
    let Some(slot) = usb.by_host.get_mut(r.host as usize) else { return };
    let before = core::mem::replace(slot, r);
    if let Some(said) = usb.reported.get_mut(r.host as usize) {
        *said = true;
    }
    usb.recompute();
    map.usb_at.set(usb.place_of(0)); // one row (`USB_MATCH_MAX`)
    inst.usb_report(ctx, r);
    // The device is on another host than its running driver was started for, or was bound afresh:
    // what that driver holds reaches nothing. Ended here, and its death starts it with what is there now.
    if let (Some((_, m)), Some(at), Some(was)) = (usb_matches().enumerate().next(), map.usb_at.get(), map.usb_started.get()) {
        if at != was && name_alive(ctx, m.driver) && !inst.holds(m.driver) {
            match ctx.kill(m.driver) {
                Ok(()) => ctx.log_fmt(format_args!("supervisor: {} stopped, to be given its USB device again - it is bound afresh, on {}", m.driver, usbdev::host_name(at.0).unwrap_or("?"))),
                Err(e) => ctx.log_fmt(format_args!("supervisor: {} could not be stopped to be given its USB device again ({:?})", m.driver, e)),
            }
        }
    }
    // A row whose device no host it is wired to has bound any more: its driver stopped. On one host's report only that
    // host's device can have gone - the other's is still counted in `present`, or not yet heard from (`gone`).
    for (i, m) in usb_matches().enumerate().take(USB_MATCH_MAX) {
        if usb.gone(ctx, i) && name_alive(ctx, m.driver) && !inst.holds(m.driver) {
            match ctx.kill(m.driver) {
                Ok(()) => {
                    events.note(ctx, supcmd::EV_DETACHED, m.driver, m.vid, m.pid);
                    ctx.log_fmt(format_args!(
                        "supervisor: {} stopped - its USB device {:04x}:{:04x} is not attached", m.driver, m.vid, m.pid))
                }
                Err(e) => ctx.log_fmt(format_args!(
                    "supervisor: {} could not be stopped ({:?}) - its device is not attached", m.driver, e)),
            }
        }
    }
    if r.iter().next().is_none() {
        // Said once per report, which is rare: a host reports at its boot, on a plug or unplug, and when a
        // new supervisor asks.
        ctx.log_fmt(format_args!("supervisor: USB host reports no device with a driver here attached ({})", host));
        return;
    }
    // Only what is new: a device that was there already has its driver, or was left without one for a reason said then. Of two
    // alike the first has the driver, so the second is new again when the first leaves.
    for b in r.iter().filter(|b| !before.has(b.gen) || (r.of((b.vid, b.pid)) == Some(b) && before.of((b.vid, b.pid)) != Some(b))) {
        usb_arrived(ctx, map, usb, events, inst, r.host, *b);
    }
}

/// One device a host has bound since its last report: its driver started, if there is one here for it and it is not running.
fn usb_arrived(ctx: &ServiceContext, map: &mut NameCapMap, usb: &UsbState, events: &mut DevEvents,
               inst: &mut installed::Installed, on: u8, r: usbdev::Bound) {
    let host = usbdev::host_name(on).unwrap_or("?");
    // An installed driver package of this device comes first: it is started, and no built-in driver is (`holds`).
    if inst.usb_arrived(ctx, on, r) {
        ctx.log_fmt(format_args!("supervisor: USB {:04x}:{:04x} attached on {} (binding {}) - an installed package drives it",
            r.vid, r.pid, host, r.gen));
        return;
    }
    let Some((i, m)) = usb_matches().enumerate().take(USB_MATCH_MAX).find(|(_, m)| m.vid == r.vid && m.pid == r.pid) else {
        ctx.log_fmt(format_args!("supervisor: USB device {:04x}:{:04x} attached on {} - no driver for it here", r.vid, r.pid, host));
        // Best effort: what is lost with it is a line on the screen, and `hardware usb` has the same.
        if let Some(slot) = map.get(host) {
            let (b, n) = usbdev::encode_driver(r.gen, None);
            let _ = try_send_slot(ctx, CapHandle(slot), &Message::from_bytes(&b[..n]));
        }
        return;
    };
    if !usb.present[i] {
        // Bound by a host that does not serve its driver: said, never started on the wrong one.
        ctx.log_fmt(format_args!(
            "supervisor: USB {:04x}:{:04x} attached on {}, which {} is not wired to - not started; plug it into a socket {} serves",
            r.vid, r.pid, host, m.driver, m.peers().iter().find(|p| USB_HOSTS.contains(p)).copied().unwrap_or("?")));
        return;
    }
    if name_alive(ctx, m.driver) {
        // Already running - a repeated report, or a supervisor respawn finding it. Adopted into the map if
        // this supervisor does not hold it yet, so its restarts are wired like any other.
        if map.get(m.driver).is_none() { ensure_wired(ctx, map, m.driver, m.peers()); }
        ctx.log_fmt(format_args!("supervisor: USB {:04x}:{:04x} attached (binding {}) - {} running",
            r.vid, r.pid, r.gen, m.driver));
        return;
    }
    ctx.log_fmt(format_args!("supervisor: USB {:04x}:{:04x} attached (binding {}) - starting {}",
        r.vid, r.pid, r.gen, m.driver));
    if spawn_wired(ctx, map, m.driver, m.peers()) {
        events.note(ctx, supcmd::EV_ATTACHED, m.driver, m.vid, m.pid);
    } else {
        events.note(ctx, supcmd::EV_START_FAILED, m.driver, m.vid, m.pid);
        ctx.log_fmt(format_args!("supervisor: {} could not be started for its device", m.driver));
    }
}

/// A host's report on the USB disk it serves: recorded, said when it changes, and acted on. Nothing is started for a
/// disk - the host binds it and serves its blocks - but the system's storage driver is given that host only while it
/// has one ([`usb_class_hosts`]). When what it should be given changes, it is RESTARTED, by a kill whose death the
/// ordinary restart path answers with the hosts as they are now: a capability is given at spawn, so a new peer is a
/// new instance. `fs` reacquires it by name and mounts the disk on its next request (14.3). A driver that already
/// holds what it should ([`usb_hosts_held`]) is left running: every respawned supervisor hears the disk reported
/// again, and restarting the driver then would take `fs`'s disk away for nothing.
fn storage_report(ctx: &ServiceContext, usb: &mut UsbState, present: bool, host: u8) {
    let h = host as usize;
    if h >= usbdev::HOSTS { return; }
    if usb.storage[h] == present { return; }
    let befores: [Option<([&'static str; 2], usize)>; BUILTIN.len()] =
        core::array::from_fn(|i| usb_class_contract(BUILTIN[i].0).map(|c| usb_class_hosts(&c, usb, true)));
    usb.storage[h] = present;
    let hname = usbdev::host_name(host).unwrap_or("?");
    ctx.log_fmt(format_args!("supervisor: {} reports {}", hname, if present { "a USB disk bound" } else { "no USB disk" }));
    for (i, b) in BUILTIN.iter().enumerate() {
        let (Some(c), Some(before)) = (usb_class_contract(b.0), befores[i]) else { continue };
        if usb_class_hosts(&c, usb, true) == before { continue; }
        // The host set changed - unless this machine has the PCI device, where no host is ever given. Not known
        // (`hw-enumerator` did not answer): asked again by `storage_recheck`, not decided on a guess.
        match pci_class_absent(ctx, &c) {
            Some(true) => {}
            Some(false) => continue,
            None => {
                ctx.log_fmt(format_args!(
                    "supervisor: {} - hw-enumerator could not say whether it has a PCI disk controller; asked again until it can", b.0));
                usb.storage_unsure.set(true);
                continue;
            }
        }
        if !name_alive(ctx, b.0) { continue; }   // its next spawn reads the hosts as they are
        if usb_hosts_held(ctx, usb, i, b.0) == usb_class_hosts(&c, usb, true) {
            ctx.log_fmt(format_args!("supervisor: {} already holds the USB host(s) it should - left running", b.0));
            continue;
        }
        ctx.log_fmt(format_args!("supervisor: {} is restarted to be {} {} - {}", b.0,
            if present { "given" } else { "relieved of" }, hname,
            if present { "it reports a USB disk bound" } else { "its USB disk has gone" }));
        if let Err(e) = ctx.kill(b.0) {
            ctx.log_fmt(format_args!("supervisor: {} could not be restarted ({:?}) - it keeps the hosts it has", b.0, e));
        }
    }
}

/// A USB device arrived or left: the system sound for it (`docs/audio.md`, "System sounds"), to this
/// board's audio driver through the cap the name map holds for it. Sent with no reply capability, by
/// `try_send`, and never waited for - the supervisor is the last thing that may block on a sound. No
/// audio driver, a full queue, or sounds switched off all mean no sound.
fn usb_sound(ctx: &ServiceContext, map: &NameCapMap, kind: u8) {
    use godspeed_audio::wire;
    let msg = Message::from_bytes(&[wire::TAGGED, 0, wire::OP_SOUND, kind]);
    for driver in ["audio-driver", "pwm-audio"] {
        if let Some(slot) = map.get(driver) {
            let _ = try_send_slot(ctx, CapHandle(slot), &msg);
            return;
        }
    }
}

/// How long after a host's first list what turns up was there all along: a dock's hub gives its sockets power when it is set up, and a stick in
/// one took 4 s to appear (`ehci` waits 8 before it says anything on the screen, and the list's first is a little after its start).
const USB_SETTLE_SECS: i64 = 10;

/// What is in a host's sockets changed: the sound of it, for any device and not only one this supervisor starts a driver for. Worked out from the
/// whole lists, so a lost one costs its sound and nothing else. A host restarting makes none (`UsbState::since`).
fn plug_sound(ctx: &ServiceContext, map: &NameCapMap, usb: &mut UsbState, host: u8, now: &devlist::List) {
    let h = host as usize;
    let (Some(before), Some(since)) = (usb.devices.get(h), usb.since.get_mut(h)) else { return };
    let uptime = gs::task::uptime_secs(ctx);
    if uptime - *since.get_or_insert(uptime) < USB_SETTLE_SECS { return; }
    let (kind, what) = if now.gained(before) { (godspeed_audio::wire::SOUND_PLUGGED, "plugged in") }
        else if before.gained(now) { (godspeed_audio::wire::SOUND_UNPLUGGED, "pulled out") }
        else { return };
    ctx.log_fmt(format_args!("supervisor: a USB device was {} ({})", what, usbdev::host_name(host).unwrap_or("?")));
    usb_sound(ctx, map, kind);
}

/// TELL THE ONBOARD RADIO WHETHER THE DONGLE IS ATTACHED (`godspeed_wifi::wire::NOTE_USB_RADIO`, 0x2D -
/// a literal here, as `nic-driver` writes the wire's ops, since this crate does not link `lib/wifi`).
/// The fact a radio that `/system/shared/wifi/radio` does not choose stands in on, for a chosen dongle that is not
/// there, and stands down on when it arrives (`docs/wifi-usb.md` 49).
///
/// Said when the pair (the onboard driver's endpoint, the dongle attached) differs from the last one told,
/// so it reaches a respawned driver - a new endpoint - and every attach and detach, whichever spawn or
/// report path made the change. Nothing is told before a host has reported (`UsbState::heard`): before
/// that "absent" is only a starting value, and acting on it would stand the onboard radio in at every
/// boot, ahead of the dongle's driver. Only where both radios exist: the onboard driver and a USB device
/// driver for the dongle.
fn tell_radio_of_dongle(ctx: &ServiceContext, map: &NameCapMap, usb: &UsbState, inst: &installed::Installed,
                        told: &mut Option<(u32, bool)>) {
    if !cfg!(has_wifi_driver) || !usb.heard {
        return;
    }
    let Some((row, _)) = usb_match_of("wifi-usb") else { return };
    let Some(slot) = map.get("wifi-driver") else { return };
    // A dongle an installed package drives is not `wifi-usb`'s radio: the onboard one is told it is absent.
    let now = (slot, usb.present.get(row).copied().unwrap_or(false) && !inst.holds("wifi-usb"));
    if *told == Some(now) {
        return;
    }
    if try_send_slot(ctx, CapHandle(slot), &Message::from_bytes(&[0x2D, now.1 as u8])) {
        *told = Some(now);
    }
    // Not delivered (its queue full, or it is mid-respawn): left untold, so the next pass tries again -
    // the loop runs on every message, and a driver's death is one.
}

/// Whether the name map keeps `name`: a service this supervisor RESTARTS (`is_watched`), starts for a USB
/// device (`usb_matches`), or wires other services to (a peer in some image row - `pong`, which `ping` and
/// `greet` name). Every other spawn is on demand, and is not kept (`record_name_quiet`).
fn map_keeps(name: &str) -> bool {
    is_watched(name)
        || usb_matches().any(|m| m.driver == name)
        || rows().any(|row| row.has_peer(name))
}

/// The supervisor letting go of a cap it held in the name map, or held for a caller: one site.
fn let_go(ctx: &ServiceContext, cap: Option<CapHandle>) {
    if let Some(c) = cap { gs::cap::remove(ctx, c.into()); }
}

/// The supervisor's one non-blocking send on a capability it holds in hand - a reply capability, or a
/// service's cap from the name map. One site: the map keeps raw slots because they flow into the spawn
/// calls `gs` does not wrap (`spawn_image`, `set_installs`), so the slot is adopted as a `Cap` here.
fn try_send_slot(ctx: &ServiceContext, cap: CapHandle, msg: &Message) -> bool {
    gs::ipc::try_send_to(ctx, cap.into(), msg).is_ok()
}

/// Ask every reporting USB host for its report (`usbdev::ASK`): how a supervisor that has just started -
/// at boot, or respawned by the kernel (6.2) - learns which devices are attached. No reply: the answer is
/// the host's ordinary report, read by the main loop. A host not in the map yet is skipped; it reports on
/// its own when its boot enumeration ends.
fn ask_usb_hosts(ctx: &ServiceContext, map: &NameCapMap) {
    let msg = Message::from_bytes(&[usbdev::ASK]);
    // The hosts that report a disk (`usbdev::STORAGE`) are asked too, where this image holds them and they do not
    // also report a device for a driver: one ASK is answered with both reports.
    let storage_only = STORAGE_HOSTS.iter().filter(|h| image_holds(h) && !USB_HOSTS.contains(h));
    for h in USB_HOSTS.iter().chain(storage_only) {
        if let Some(slot) = map.get(h) {
            if !try_send_slot(ctx, CapHandle(slot), &msg) {
                ctx.log_fmt(format_args!("supervisor: could not ask {} for its USB devices", h));
            }
        }
    }
}

/// Scan REAL liveness via `task_stat` (NOT a cap-acquire, which the kernel directory keeps succeeding
/// for a dead name - the stale-cap-adopt race `ensure_mapped`'s header records): which MANAGED services have a live
/// task (valid AND not Dead) right now. Index-aligned to `MANAGED`.
fn managed_alive(ctx: &ServiceContext) -> [bool; MANAGED_N] {
    let mut alive = [false; MANAGED_N];
    for slot in 0..256u32 {
        let st = ctx.task_stat(slot);
        if !st.valid || st.state == 4 { continue; } // 4 = Dead
        let nm = st.name_str();
        for i in 0..MANAGED_N { if nm == MANAGED[i] { alive[i] = true; } }
    }
    alive
}

/// Single-service liveness for the death-loop's race guard: is a LIVE task with exactly this name up
/// right now? Same `task_stat` discipline as `managed_alive` (valid AND not Dead=4), for one arbitrary
/// name - covers non-MANAGED names like `counter` too - so the death-loop and the convergence agree on
/// what "alive" means. Early-exits on the first match.
fn name_alive(ctx: &ServiceContext, name: &str) -> bool { live_slot(ctx, name).is_some() }

/// The task slot of the LIVE task called `name`, by [`name_alive`]'s rule.
fn live_slot(ctx: &ServiceContext, name: &str) -> Option<u32> {
    for slot in 0..256u32 {
        let st = ctx.task_stat(slot);
        if !st.valid || st.state == 4 { continue; } // 4 = Dead
        if st.name_str() == name { return Some(slot); }
    }
    None
}

/// Respawn one managed service WIRED to its peers (block-driver before fs before shell; nic before net).
fn respawn_managed(ctx: &ServiceContext, map: &mut NameCapMap, usb: &UsbState, name: &str) -> bool {
    match name {
        "fs"        => { map.fs_again.set(true); spawn_wired(ctx, map, "fs", &["block-driver"]) }
        "shell"     => spawn_wired(ctx, map, "shell", &["fs"]),
        "net-stack" => spawn_wired(ctx, map, "net-stack", &["nic-driver"]),
        "counter"   => spawn_wired(ctx, map, "counter", &["fs"]),
        // The system's disk driver: given the USB host that reports a disk, if any (`usb_class_hosts`).
        other if usb_class_contract(other).is_some() => spawn_usb_class(ctx, map, usb, other, 0xFFFF),
        other       => spawn_mapped(ctx, map, other, 0xFFFF),
    }
}

/// Respawn `name` with a small BOUNDED retry (audit M5). A steady-state respawn can hit a TRANSIENT
/// failure - NoMemory / CapTableFull the instant another service is mid-reclaim (frames/kstack/caps not
/// yet returned). A single attempt then logs "restart FAILED" and strands the service until the NEXT
/// death notification, which for an ISOLATED death may never arrive. Retry a few times with a yield
/// between - letting the transient shortage clear - before giving up loudly. Bounded (invariant 12): it
/// can never hang; a persistently-failing service still returns false and is reported by the caller. In
/// the common case the first attempt succeeds, so this costs exactly one try. (A STORM is separately
/// covered by the `reconcile` backstop riding the next notification; this closes the isolated case.)
fn respawn_retry(ctx: &ServiceContext, map: &mut NameCapMap, usb: &UsbState, name: &str) -> bool {
    const TRIES: u32 = 5;
    for _ in 0..TRIES {
        if respawn_managed(ctx, map, usb, name) { return true; }
        gs::task::yield_now(ctx);   // let a transient resource shortage (mid-reclaim) clear before retrying
    }
    false
}

/// Reconcile to desired state: respawn any managed restartable service that is NOT actually alive. A
/// death notification can be DROPPED under a storm - our endpoint is 16-deep, so a burst overflows it
/// and a dropped name is silently never restarted (the "fs gone from observe after a storm" bug).
/// `acquire_*_cap` cannot detect this (the kernel directory keeps a dead name), so we scan REAL liveness
/// via `task_stat`. Returns how many it respawned. (One pass; the death-loop backstop.)
fn reconcile(ctx: &ServiceContext, map: &mut NameCapMap, usb: &UsbState, inst: &mut installed::Installed, events: &mut DevEvents) -> u32 {
    let alive = managed_alive(ctx);
    let mut n = 0;
    for i in 0..MANAGED_N {
        // Skip a service this build never spawned (absent from the map) - e.g. a driver whose hardware
        // the PCI scan did not find (ehci/nic-driver/net-stack, below). Without this, reconcile would
        // "resurrect" a deliberately-skipped driver on the first death notification, undoing the skip.
        // Mirrors converge's `map.get(...).is_none()` guard.
        // A built-in driver an installed package took the device from stays down until the package gives it back.
        // Given back, it is started even if this supervisor never started it: one respawned while a package held the
        // device has no place for it in the map (backlog/fixed/147).
        let unmapped = map.get(MANAGED[i]).is_none() && !inst.gave_back(MANAGED[i]);
        if alive[i] || unmapped || !usb.wanted(MANAGED[i]) || inst.holds(MANAGED[i]) { continue; }
        // respawn_RETRY, not a single respawn_managed: the reconcile backstop recovers a service whose
        // death NOTIFICATION was dropped (endpoint overflow under a storm), so a transient respawn
        // failure here has no later death to ride - it must retry to satisfaction like the death arms
        // do (§IX, audit U3; the M5 fix reached the arms but not this backstop).
        if respawn_retry(ctx, map, usb, MANAGED[i]) {
            n += 1;
            if inst.returned(MANAGED[i]) {
                ctx.log_fmt(format_args!("supervisor: {} started again - an installed package gave its device back", MANAGED[i]));
            } else {
                ctx.log_fmt(format_args!("supervisor: reconcile respawned {} (missed death notification)", MANAGED[i]));
            }
            events.note(ctx, supcmd::EV_SWEPT, MANAGED[i], 0, 0);
        }
    }
    n
}

/// Reconverge to consistency after the supervisor's OWN death (Path C / Phase 6). `all-services` (and
/// any nuke that includes the supervisor) is the ONE case the notification path cannot cover: a LIVE
/// supervisor never drops a death notification, but while the supervisor is itself dead+respawning a
/// death arriving then finds a dead endpoint and is lost - the shell, killed last, was orphaned exactly
/// this way. So on coming back, before it drops into the blocking recv loop and starts trusting
/// notifications again, the supervisor reconverges its managed set to TRUTH: every service it manages is
/// actually non-Dead. Wait for the roster to be satisfied, NOT for a timer - the re-check catches a
/// service that dies mid-convergence (a cascade). A NO-OP on a fresh boot (`ensure_*` already brought
/// everything up, so the first scan is all-alive) and scoped to the services THIS build manages
/// (recorded in `map`), so it never spawns one the build never had. Bounded (invariant 12): a service
/// that will not come up after `MAX_TRIES` is given up LOUDLY, so this can never hang on an impossible
/// truth. Once consistent it returns to the recv loop and the live-supervisor notification path carries
/// every future death.
fn converge(ctx: &ServiceContext, map: &mut NameCapMap, usb: &UsbState) {
    const MAX_TRIES: u32 = 7;
    let mut attempts = [0u32; MANAGED_N];
    let mut given_up = [false; MANAGED_N];
    loop {
        let alive = managed_alive(ctx);
        let mut all_settled = true;
        for i in 0..MANAGED_N {
            // Only reconverge a service this build actually manages (`ensure_*` recorded it in the map).
            if given_up[i] || alive[i] || map.get(MANAGED[i]).is_none() || !usb.wanted(MANAGED[i]) { continue; }
            // Waiting on purpose ([`HeldBack`]): `start_owed`'s to start, not a service that will not come up.
            if map.held.get() != HeldBack::Nobody && map.owed.get() & owed_bit(MANAGED[i]) != 0 { continue; }
            all_settled = false;
            attempts[i] += 1;
            if attempts[i] > MAX_TRIES {
                ctx.log_fmt(format_args!(
                    "supervisor: could not bring up {} after {} tries - run 'spawn {}'",
                    MANAGED[i], MAX_TRIES, MANAGED[i]));
                given_up[i] = true;
                continue;
            }
            respawn_managed(ctx, map, usb, MANAGED[i]);
        }
        if all_settled { break; }
        gs::task::yield_now(ctx); // let respawns/reclaims settle before the next truth check
    }
}

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    // So that `events log | where owner=supervisor` finds its lines.
    gs::trace::as_name(&ctx, "supervisor");
    // Naming migration (docs/naming-design.md): `name → cap` map, built as we spawn the real
    // services. The supervisor wires dependents from it; clients resolve/reacquire names via the
    // kernel name-directory (Path C, §3.7).
    #[allow(unused_mut)]
    let mut name_map = NameCapMap::new();

    // A built-in driver whose contract this cannot act on is named now, before anything is started, rather than
    // discovered as a driver that never came up (`BUILTIN`).
    check_builtin(&ctx);

    // PACKAGES ALREADY RUNNING mean this is a respawn, and they may hold devices. Settled before any driver is started.
    name_map.held.set(installed::held_at_start(&ctx));

    // A service this supervisor keeps already running means the same: what its predecessor had replaced is read back
    // now, before anything is started, when `fs` can answer, and after the boot set otherwise.
    #[cfg(development)]
    {
        let respawned = managed_alive(&ctx).iter().any(|&a| a);
        name_map.replaced.at_start(respawned);
        if respawned && name_alive(&ctx, "fs") { name_map.replaced.settle(&ctx); }
    }

    // Path C / Phase 5: the kernel boots the supervisor directly (init is removed), so the
    // supervisor now spawns `events` - moved here from init. events is not TCB (§11.3): retry
    // once on failure and continue without it (logging never depended on it: `ctx.log()` writes the
    // kernel ring and serial directly, CLAUDE.md 11.4).
    ctx.log("supervisor: spawning events...");
    // On a supervisor RESPAWN `events` is usually still alive, and is ADOPTED rather than spawned a
    // second time. Through `ensure_mapped`, so the adoption has its `name_alive` gate: this adopted
    // whatever cap the name directory handed back, so an `events` that died while the supervisor was
    // down was adopted dead and recovered only later, by `converge` (`backlog/fixed/80` V8).
    if !ensure_mapped(&ctx, &mut name_map, "events", 0xFFFF) {
        // Through the image table: the supervisor carries events's image now, and it does not route
        // through itself (no supervisor-peer), so `ctx.spawn` would take the kernel path and find
        // nothing. Same shape as pong/ping.
        ctx.log("supervisor: events spawn failed, retrying");
        let _ = spawn_mapped(&ctx, &mut name_map, "events", 0xFFFF);
    }

    // The terminal (docs/console-service.md §9). Spawned right after `events` and before anything
    // that produces console output, so the display changes hands once, early, rather than mid-boot.
    // Like `events` it is not TCB: if it fails to spawn, console output still reaches serial (which
    // is the source of truth) and the kernel's boot floor keeps the display - degraded, never silent.
    ctx.log("supervisor: spawning console...");
    // Adopted or spawned through `ensure_mapped`, with its liveness gate, as `events` is above.
    if !ensure_mapped(&ctx, &mut name_map, "console", 0xFFFF) {
        ctx.log("supervisor: console spawn failed - display stays on the kernel boot floor");
    }

    // Spawn pong and ping first so IPC between them is established well before
    // probe services compete for scheduler quanta.  Pong must precede ping:
    // ping's SEND cap to pong is wired by the kernel at spawn time.
    // Skipped in idle-only builds (S8): no active workload by design.
    // Skipped in bp2-only: that mode isolates the BP2 cross-core round-trip
    // (perf-bp2 on core 0 ⇄ perf-bp2-echo on core 1) so echo is not starved by
    // the ping→pong flood on core 1 - gives clean, fast BP2 latency numbers.
    // Skipped in perf-iso: per-probe isolation builds run one benchmark alone.
    // Skipped in bare-metal: the USB-boot image settles at a quiet `gsh>` prompt.
    // ping/pong are demo services (examples/) - spawn them on demand from the
    // shell (`spawn pong` then `spawn ping`) when you want the cross-core demo.
    #[cfg(not(any(feature = "bare-metal", feature = "idle-only", feature = "bp2-only", feature = "perf-iso")))]
    {
        ctx.log("supervisor: spawning pong...");
        if !spawn_mapped(&ctx, &mut name_map, "pong", 1) {
            ctx.log("supervisor: WARN: failed to spawn pong on core 1, trying core 0");
            let _ = spawn_mapped(&ctx, &mut name_map, "pong", 0);
        }
        // Through `spawn_mapped`, like pong: this service's image is carried HERE, so the kernel has
        // no row to spawn it from. `ctx.spawn_on` would fall back to the kernel path - correctly, since
        // the supervisor has no supervisor-peer to route through - and find nothing.
        ctx.log("supervisor: spawning ping...");
        if !spawn_mapped(&ctx, &mut name_map, "ping", 0) {
            ctx.log("supervisor: WARN: failed to spawn ping");
        }
        ctx.log("supervisor: pong+ping done");
    }

    // Identity probe services are harness-driven (QEMU control port sends kill
    // commands in response to sentinel serial strings).  Skip them in bare-metal,
    // perf-only, and perf-brutal-only builds: probe-hog tight-loops on core 0,
    // probe-4b-send blocks waiting for a harness kill that never arrives on HW,
    // and the combined 16-task load starves IPC benchmarks of scheduler quanta.
    #[cfg(not(any(feature = "bare-metal", feature = "perf-only", feature = "perf-brutal-only", feature = "stress-only", feature = "adv-only", feature = "chaos-only", feature = "fuzz-only", feature = "b2-only", feature = "bp2-only", feature = "perf-iso")))]
    {
        // --- Probe services (§22 Group A identity tests) ---
        // Recv-endpoint probes must come first so their endpoints are registered
        // before sender probes are spawned (caps are wired at spawn time).
        let _ = probes::probe(&ctx, "probe-recv");    // Test 3A receiver
        let _ = probes::probe(&ctx, "probe-victim");  // Test 4A kill target
        let _ = probes::probe(&ctx, "probe-4b-recv"); // Test 4B kill target
        let _ = probes::probe(&ctx, "probe-3b");      // Test 3B (has recv slot for wrong-right probe)
        // Sender / active probes - need SEND caps to the services above.
        let _ = probes::probe(&ctx, "probe-sender");  // Test 3A sender; SEND cap to probe-recv
        let _ = probes::probe(&ctx, "probe-4a");      // Test 4A; SEND cap to probe-victim
        let _ = probes::probe(&ctx, "probe-4b-send"); // Test 4B; SEND cap to probe-4b-recv
        // Cap-transfer probes (Tests 5A and 5B) - receiver first so its endpoint
        // is registered before the senders' SEND|GRANT caps are wired.
        let _ = probes::probe(&ctx, "probe-5a-recv"); // Test 5A/5B receiver
        let _ = probes::probe(&ctx, "probe-5a-send"); // Test 5A sender (SEND|GRANT cap)
        let _ = probes::probe(&ctx, "probe-5b-send"); // Test 5B negative (SEND-only cap)
        // Probes with no send peers.
        let _ = probes::probe(&ctx, "probe-yielder"); // Test 8A
        let _ = probes::probe(&ctx, "probe-hog");     // Test 8B (tight loop; preemption via ping)
        let _ = probes::probe(&ctx, "probe-9b");      // Test 9B
        // Test 10C: a REQUIRED core that is not up is refused (PlacementInvalid), never moved. Said here as well as
        // by the kernel, so a probe that started anyway is a visible failure.
        match probes::probe(&ctx, "probe-10c") {
            Err(_) => ctx.log_fmt(format_args!("supervisor: probe-10c not started - it requires core 15")),
            Ok(()) => ctx.log_fmt(format_args!("supervisor: probe-10c STARTED though it requires core 15 - 10C FAIL")),
        }
        // Memory-limit probes - Tests 7A and 7B.
        let _ = probes::probe(&ctx, "probe-7a");
        let _ = probes::probe(&ctx, "probe-7b");
        // Interrupt-routing probe - Test IR1A (§12.2, §12.3).
        let _ = probes::probe(&ctx, "probe-11a");
    }

    // Property, fuzz, stress, perf, adversarial, chaos probes.
    // Excluded in identity-only builds so supervisor: ready appears in < 10 s on
    // TCG, giving WithRestart tests plenty of deadline margin (§22 flakiness fix).
    // Also excluded in bare-metal builds (no harness present).
    #[cfg(not(any(feature = "bare-metal", feature = "idle-only")))]
    spawn_extended_probes(&ctx);

    // observe: spawn in full (osdev run) builds only. Excluded from test-specific
    // builds (its 224-slot scan every 500 yields adds timing noise) and from
    // bare-metal - its periodic table dump would keep the display scrolling, but
    // the USB image rests at `gsh>`. Run `observe` from the shell on demand.
    #[cfg(not(any(feature = "bare-metal", feature = "identity-only", feature = "perf-only",
                  feature = "perf-brutal-only", feature = "stress-only",
                  feature = "adv-only", feature = "chaos-only", feature = "fuzz-only",
                  feature = "b2-only", feature = "bp2-only", feature = "perf-iso")))]
    // From its own image, as every other service is: `ctx.spawn` asks the supervisor - this task - or
    // the kernel, whose catalogue holds only the supervisor, and its result was discarded, so this line
    // started nothing and said nothing (`backlog/fixed/80` V6).
    if !spawn_mapped(&ctx, &mut name_map, "observe", 0xFFFF) {
        ctx.log("supervisor: observe did not start - see the spawn line above");
    }

    // Persistence (v2; docs/persistence.md) - block-driver + fs, spawned further down. block-driver
    // MUST precede fs (fs's send-peer cap to it is installed from the name-cap map at fs's spawn), and
    // BOTH must precede the shell (whose `fs` cap is installed the same way). On a machine with no disk
    // both come up and idle gracefully (block-driver: "no disk"; fs: raw-tolerant). block-driver's
    // peers are its contract's: `events`, and the USB host that reports a disk, once one does (`storage_report`);
    // fs's `block-driver` cap is provided from the map. Clients reacquire names via the kernel directory.
    // `ensure_*` (Phase 6): spawn on a fresh boot, ADOPT the running instance on a supervisor respawn.
    //
    // A `#[cfg(any(bare-metal, blockdev, identity-only))]` sat here until 2026-10-10, written for
    // block-driver. An attribute applies to the next STATEMENT and comments do not end it, so it gated
    // `time` instead: the full QEMU build and the perf, stress, adversarial, chaos and fuzz builds never
    // started the clock. It was removed rather than moved, because every build has started block-driver
    // all along and its suites run with it (`backlog/fixed/77`, `backlog/fixed/80` V5). block-driver's placement is
    // its contract's core, moved by `BOARD_PLACED` on a `dwc2` board, read by both the boot and the restart paths.
    //
    // time + control: started BEFORE the shell, because the shell asks `time` for the clock source on
    // its first prompt. Neither holds hardware, so neither can delay the prompt the way a driver
    // bring-up would. (`time` asks net-stack for its own NTP datagram; net-stack never calls `time`.)
    ensure_mapped(&ctx, &mut name_map, "time", 0xFFFF);
    ensure_mapped(&ctx, &mut name_map, "control", 0xFFFF);
    // power: the clock policy (docs/power.md). Early, and before every service that leases the clock -
    // `wifi-driver` wires to it at spawn, and a peer not yet in the name-cap map costs a failed lease.
    ensure_mapped(&ctx, &mut name_map, "power", 0xFFFF);
    // Before every installed package: one that can hand over its state is started with a key.
    ensure_mapped(&ctx, &mut name_map, "random", 0xFFFF);
    // hw-enumerator: hardware discovery in userspace (step D2). Started here because it holds no
    // device and blocks nothing - it reads PCI config space once, reports, then answers questions.
    //
    // Embedded where configuration space is reachable (x86, aarch64, riscv64; `has_hw_enumerator`), and
    // the cfg is load-bearing rather than tidiness. The Pi 2 has no PCI, so the image is not embedded there - and asking to spawn a name the kernel has no image for
    // does NOT quietly do nothing: the kernel embeds an empty placeholder and the spawn fails with
    // `LoadFailed(TooSmall)`. An earlier version of this line was unconditional with a comment
    // asserting it was "a no-op on ARM", which was simply untrue; `scripts/service_embed_check.py`
    // refused the arm build and said so before any board booted. (That was when the kernel held the
    // images. Today the IMAGES row is absent there too, and the spawn falls through to a kernel whose
    // catalogue holds only the supervisor - a failure still, and still loud.)
    //
    // Spawned EXPLICITLY rather than left to the MANAGED list, because MANAGED is the watch and
    // reconcile set - it says what to RESTART, not what to START. A service in MANAGED and nowhere
    // else is embedded, configured, watched, and never runs; that is the shape the comment above
    // MANAGED warns about, and this service hit it on its first boot.
    #[cfg(has_hw_enumerator)]
    ensure_mapped(&ctx, &mut name_map, "hw-enumerator", 0xFFFF);
    // ASK IT WHAT IT FOUND. This is the first CLIENT `hw-enumerator` has ever had: its request/reply
    // loop was written before anything called it, which is the speculative-feature mistake (§26.2),
    // and dead code cannot be trusted to work when something finally needs it.
    //
    // Non-load-bearing on purpose. Nothing here decides anything yet - the kernel still resolves
    // every driver's device from its own scan. What this buys is the THIRD cross-check the D3
    // switch-over depends on: the kernel's scan and the userspace walk already print their lists, and
    // this proves the supervisor can actually OBTAIN that list over IPC, which is the step that has to
    // work before any of it can be load-bearing. Record, cross-check, and only then switch over.
    #[cfg(has_hw_enumerator)]
    probe_hw_enumerator(&ctx);
    // dwc2 (arm32): the Pi 2's ENTIRE USB stack - storage, keyboard and networking all ride on this
    // one service. Spawned BEFORE block-driver and nic-driver because both name it as a send_peer: a
    // peer that does not exist yet costs them their direct cap and forces a name-wire later.
    //
    // This was MISSING from arm32 slice 5, which deleted the in-kernel DWC2 driver without starting
    // its replacement. The board booted with no USB at all and was rescued only by a human typing
    // `spawn dwc2`. The log said so five different ways and none of them said "nobody started it".
    //
    // `ensure_mapped` adopts a running instance rather than spawning a second: the supervisor is
    // restartable (Phase 6), so this line runs again on every respawn, and two drivers on one
    // controller is a worse failure than the one being fixed.
    // Gated on the board having a DWC2 (`has_dwc2`) only, deliberately. The test-build feature list that guards `xhci`
    // below buys nothing here: on this board `dwc2` is not one driver among several, it is the only
    // path to storage, keyboard and network, so every arm32 build that boots at all wants it. Fewer
    // conditions also means fewer ways for this spawn to silently not happen - which is the exact
    // failure being fixed.
    #[cfg(has_dwc2)]
    ensure_mapped(&ctx, &mut name_map, "dwc2", 0xFFFF);

    // (The USB host was started here, ahead of `block-driver`, until 2026-12-06, so the disk's first probe found it.
    // `block-driver` is no longer given a host at boot: it is given the one that REPORTS a disk, when it does
    // (`storage_report`), and starts with none. So there is nothing to order.)
    //
    // Started with no USB host - none has reported yet - and restarted with one when it does. A running instance is
    // ADOPTED, and a host's report then restarts it only if it does not hold that host (`usb_hosts_held`).
    #[cfg(feature = "report-lost-test")]
    let storage_adopted = name_alive(&ctx, "block-driver");
    ensure_mapped(&ctx, &mut name_map, "block-driver", 0xFFFF);
    // fs needs a disk → bare-metal / blockdev only.
    #[cfg(any(feature = "bare-metal", feature = "blockdev"))]
    ensure_wired(&ctx, &mut name_map, "fs", &["block-driver"]);

    // The dongle's driver (`wifi-usb`) is NOT started here. Both of its hosts, `dwc2` and `xhci`, report
    // the dongle (`usbdev`), and the supervisor starts it when one is attached and stops it when it leaves
    // (`usb_report`, docs/usb-device-drivers.md).

    // shell: the interactive prompt. Spawned in bare-metal (the USB image rests here) and full builds;
    // excluded from test-specific builds. Its `fs` peer is wired from the supervisor's map.
    // Phase 6: ensure_wired adopts a running shell on a supervisor respawn instead of duplicating it.
    //
    // Spawned EARLY - before the network services - and that ordering is deliberate: **the user's prompt
    // must never wait on hardware bring-up.** It was briefly moved last (so the boot log would finish
    // before the prompt painted, a cosmetic win); on real hardware, once the Pi's NIC actually came up,
    // net-stack's DHCP -> ARP -> ICMP dance ran its full ~45 s of budgets with nothing answering, and the
    // prompt sat behind it. A tidy boot log is not worth a 45-second wait for the shell: the shell comes
    // up first and net-stack configures itself in the background (it already self-configures on link-up).
    #[cfg(not(any(feature = "identity-only", feature = "perf-only",
                  feature = "perf-brutal-only", feature = "stress-only",
                  feature = "adv-only", feature = "chaos-only", feature = "fuzz-only",
                  feature = "b2-only", feature = "bp2-only", feature = "perf-iso")))]
    ensure_wired(&ctx, &mut name_map, "shell", &["fs"]);

    // counter (examples/counter): a STATEFUL example that survives its OWN restart by persisting its
    // running count to `fs` and reconstructing it on spawn (§14 restart, §15 persistence). Spawned
    // ONLY in the `counter-test` build (`osdev test counter`) - its per-tick writes to /counter.dat
    // would be disk-write noise in the daily-driver image and identity build. Wired from the map
    // like the shell (its `fs` send peer); on a supervisor respawn ensure_wired adopts the running
    // instance instead of duplicating it. block-driver + fs are spawned above (bare-metal set).
    #[cfg(feature = "remote-test")]
    for name in ["remote", "remote-shell"] { ensure_mapped(&ctx, &mut name_map, name, 0xFFFF); }

    #[cfg(feature = "counter-test")]
    ensure_wired(&ctx, &mut name_map, "counter", &["fs"]);

    // The five examples nothing else ran (`osdev test examples`). `stdlib-hello` is WIRED to fs
    // because it reads a file; the rest need only the log capability their row grants.
    //
    // Spawned here, AFTER fs and the shell, for the reason `counter` is: an example that reads a
    // file before the filesystem is mounted would report a missing file and be telling the truth
    // about the wrong thing.
    #[cfg(feature = "examples-test")]
    {
        ensure_wired(&ctx, &mut name_map, "stdlib-hello", &["fs"]);
        ensure_mapped(&ctx, &mut name_map, "hello", 0xFFFF);
        ensure_mapped(&ctx, &mut name_map, "cap-grant", 0xFFFF);
        ensure_mapped(&ctx, &mut name_map, "e1000", 0xFFFF);
        ensure_mapped(&ctx, &mut name_map, "driver-skeleton", 0xFFFF);
    }

    // The deliberate fault (`pi4_build.py --el0-fault-test`). Last, so every service this boot needs is
    // already up when the kernel shows it kills a faulting task and carries on.
    #[cfg(feature = "fault-test")]
    ensure_mapped(&ctx, &mut name_map, "fault-test", 0xFFFF);

    // reply-server + asker (examples/): the request/reply (RPC) pair. Spawned ONLY in the
    // `reply-test` build (`osdev test reply-server`); idle/absent everywhere else. reply-server owns
    // its endpoint and has no send peer (it replies over each request's embedded reply cap), so it is
    // recorded in the name-cap map (ensure_mapped) and MUST precede asker - asker's SEND cap to
    // reply-server is wired from the map at asker's spawn (like ping after pong). asker sends a
    // request, reply-server replies, asker checks the echo (§8/§8.9). On a supervisor respawn
    // ensure_* adopts the running instances instead of duplicating them.
    #[cfg(feature = "reply-test")]
    {
        ensure_mapped(&ctx, &mut name_map, "reply-server", 0xFFFF);
        ensure_wired(&ctx, &mut name_map, "asker", &["reply-server"]);
    }

    // holder + resource-server (examples/): the delegated-resource-capability pair (§7.10). Spawned
    // ONLY in the `resource-test` build (`osdev test resource-server`); idle/absent everywhere else.
    // `holder` owns its endpoint and is the GRANT target, so it is recorded in the name-cap map
    // (ensure_mapped) and MUST precede resource-server - resource-server's SEND cap to `holder` is
    // wired from the map at its spawn (it GRANTs holder the minted resource cap). resource-server then
    // mints a resource, narrows a READ-ONLY copy, grants it to holder, and serves holder's invocations;
    // holder proves use / non-escalation / revoke. This is the REVERSE order of reply/asker (here the
    // server sends to the client). On a supervisor respawn ensure_* adopts the running instances.
    #[cfg(feature = "resource-test")]
    {
        ensure_mapped(&ctx, &mut name_map, "holder", 0xFFFF);
        ensure_wired(&ctx, &mut name_map, "resource-server", &["holder"]);
    }

    // xhci: USB host-controller driver (§12). Spawned in bare-metal + full builds; the kernel maps its
    // controller's MMIO BAR at spawn (Stage 2). ALWAYS spawned (unlike ehci below): xhci is
    // the near-universal primary USB controller, and even with no controller its idle path signals
    // input-ready - the boot-screen clear that lets the shell show `gsh>`. Skipping it would leave the
    // serial shell waiting for a prompt forever, so the idle-core cost on a (rare) xHCI-less machine is
    // the right trade.
    #[cfg(not(any(feature = "identity-only", feature = "perf-only",
                  feature = "perf-brutal-only", feature = "stress-only",
                  feature = "adv-only", feature = "chaos-only", feature = "fuzz-only",
                  feature = "b2-only", feature = "bp2-only", feature = "perf-iso")))]
    // Not on the arm32 port: its controller is a DWC2, not an xHCI - a different driver (`dwc2`,
    // spawned above), and `has_xhci` is unset there, because `build.rs` embeds no xHCI image.
    //
    // aarch64 and riscv64 spawn the SAME service x86 always has: the in-kernel aarch64 driver is
    // DELETED (CLAUDE.md 6.4, 2026-08-09) and the feature flags that once chose between the two are
    // gone, so this service is the only thing that can drive the controller - same binary, same
    // CONSOLE_PUSH, same MMIO/DMA grant path. A second xHCI implementation would be the duplication
    // Commandment III forbids. (Until 2026-12-06 it was started earlier on those boards, ahead of `block-driver`,
    // and this line adopted it; `block-driver` is now given its host when the host reports a disk.)
    #[cfg(has_xhci)]
    // Adopt if already running - the same omission `nic-driver` and `net-stack` had. Both USB
    // drivers are in MANAGED, so the supervisor watches them for death; on its own respawn a bare
    // `spawn_*` is refused with "already running" and the driver is left out of the name-cap map.
    ensure_mapped(&ctx, &mut name_map, "xhci", 0xFFFF);

    // ehci: USB 2.0 host-controller driver (§12) for the back ports. Same builds
    // as xhci; the kernel grants its MMIO/DMA at spawn (E1b+). Skipped if the PCI
    // scan found no EHCI controller (e.g. the Wyse 5070 has none), freeing the core
    // an idle ehci would busy-hold.
    #[cfg(not(any(feature = "identity-only", feature = "perf-only",
                  feature = "perf-brutal-only", feature = "stress-only",
                  feature = "adv-only", feature = "chaos-only", feature = "fuzz-only",
                  feature = "b2-only", feature = "bp2-only", feature = "perf-iso")))]
    // `has_ehci`, not `not(any(arm, aarch64))` - which was TRUE ON RISCV64, a board that has never
    // had an EHCI image embedded. The runtime `ehci_present()` check below is what saved it; the cfg
    // was simply wrong, and wrong in the direction that spawns a driver for a controller that is not
    // there. Asking whether the image exists cannot be wrong that way.
    #[cfg(has_ehci)]
    if ctx.ehci_present() {
        // Adopt if already running, as above. `ehci_present()` still gates whether it should exist
        // at all; this only decides spawn-versus-adopt once it should.
        ensure_mapped(&ctx, &mut name_map, "ehci", 0xFFFF);
        // The second controller, where there is one (an Intel PC of the USB 2.0 years has two). Asked here only so that a
        // machine with one says so in a line; no answer is taken as neither, and the start is owed as any driver's is.
        if ask_bdf_answer(&ctx, EHCI_CLASS, &check::Ids::NONE, nth_of("ehci2")) == Some(0) {
            ctx.log("supervisor: one EHCI controller on this machine - not starting ehci2");
        } else {
            ensure_mapped(&ctx, &mut name_map, "ehci2", 0xFFFF);
        }
    } else {
        ctx.log("supervisor: no EHCI controller (PCI scan) - not starting ehci (frees a core)");
    }

    // nic-driver: the userspace NIC driver (§12, docs/networking.md). The kernel grants its device by
    // what its contract names - PCI class 0x020000 on a PC, the `NIC` kind on a system-on-chip (`Row::hw_on`)
    // - and it drives e1000 / RTL8168 / GENET / smsc95xx / dwmac by port. It is in `MANAGED`, so a
    // death is restarted like any other.
    //
    // ALWAYS spawned (unlike ehci above): a NIC exists on nearly all hardware, so a presence-gated skip
    // (`ctx.nic_present()`, query 18 bit2) was parked as low-value. The SDK accessor stays for an easy
    // resume. On a NIC-less / unsupported-NIC box nic-driver + net-stack come up and idle gracefully
    // (nic-driver serves empty replies; net-stack degrades, no hang).
    // A `#[cfg(not(any(identity-only, perf-only, ...)))]` sat here until 2026-10-10, meant for
    // nic-driver; it gated the next STATEMENT, which was the `wifi-driver` spawn far below. Removed: no
    // x86 test build embeds `wifi-driver`, so it changed nothing there, and `nic-driver` has started in
    // every build all along (`backlog/fixed/80` V5).
    //
    // ADOPT if already running, like every other managed service. These two used `spawn_*`
    // directly, which always tries to SPAWN - so on a supervisor respawn the kernel refused
    // ("spawn 'net-stack' rejected: already running"), the supervisor got no endpoint cap back, and
    // the still-running services ended up in neither branch: not adopted, not respawned, and absent
    // from the name-cap map. Networking was dead from that moment (`net tx 0/0`, `0 to us`) and the
    // selfcheck lease case failed twenty minutes later, which is how it surfaced.
    //
    // They were simply missed when adoption came in with Path C / Phase 6; `fs`, `shell`, `dwc2`,
    // `block-driver`, `time` and `control` were all converted. Nothing else about them is special.

    // wifi-driver: the onboard radio (docs/wifi.md). Gated on the IMAGE being embedded and nothing
    // else - the kernel is the one that decides whether this board actually has the controller, and it
    // refuses the MMIO grant where its census found none. So on a radioless aarch64 machine this
    // service starts, reports "no radio to drive on this machine", and serves; it does not die on a
    // register read, and it does not need a second presence question here that could disagree with the
    // kernel's.
    //
    // Not in the test-build feature list that guards `xhci`: those builds are x86 harness images and
    // never carry this image at all, so the cfg above already excludes them.
    //
    // `ensure_mapped` ADOPTS a running instance rather than spawning a second. The supervisor is
    // restartable (Phase 6), so this line runs again on every respawn, and two drivers on one SD host
    // controller is a worse failure than the one it would be fixing.
    //
    // BEFORE nic-driver, because nic-driver declares this service as a peer (the radio is the link's
    // fifth backend, docs/wifi.md 2) and a peer already in the name-cap map wires at spawn; one that is
    // not costs a round of failure and reacquire (services/README.md, the spawn order is a dependency
    // order). The radio's own bring-up runs in its task and holds nobody up.
    // Wired to `fs` for `/system/shared/wifi/keys` (the storage chain is up by here, so the cap wires at spawn).
    #[cfg(has_wifi_driver)]
    ensure_wired(&ctx, &mut name_map, "wifi-driver", &["fs", "power"]);

    // audio-driver (docs/audio.md). MANAGED: the kernel stops a dead driver's bus mastering by the
    // device it was given (not by name), so a death is quiesced and restarted like any other driver's.
    // Wired to `fs` for `/system/services/<driver>/settings` (the storage chain is up by here, so the cap wires at spawn);
    // `ensure_wired` adopts a running instance on a supervisor respawn.
    #[cfg(has_audio_driver)]
    ensure_wired(&ctx, &mut name_map, "audio-driver", &["fs"]);
    // The Pis' jack, the same way (docs/audio.md).
    #[cfg(has_pwm_audio)]
    ensure_wired(&ctx, &mut name_map, "pwm-audio", &["fs"]);

   ensure_mapped(&ctx, &mut name_map, "nic-driver", 0xFFFF);

    // net-stack: the model-agnostic half of networking (docs/networking.md). Speaks ARP/IP over raw
    // frames THROUGH nic-driver's frame interface, so it is spawned right AFTER nic-driver and WIRED
    // to it (its SEND cap to nic-driver comes from the name-cap map). With no link, net-stack stays
    // unconfigured and responsive (no hang). It is in `MANAGED`, so a death is restarted like any other.
    #[cfg(not(any(feature = "identity-only", feature = "perf-only",
                  feature = "perf-brutal-only", feature = "stress-only",
                  feature = "adv-only", feature = "chaos-only", feature = "fuzz-only",
                  feature = "b2-only", feature = "bp2-only", feature = "perf-iso")))]
    // `ensure_wired` adopts a running net-stack rather than duplicating it. On the adopt path the
    // peers are deliberately NOT re-installed: the running service still holds the caps its original
    // spawn gave it - they live in its own table and a supervisor restart does not touch them.
    ensure_wired(&ctx, &mut name_map, "net-stack", &["nic-driver"]);

    // Report the name-cap map (docs/naming-design.md): the endpoint caps the supervisor holds to the
    // services it keeps (`map_keeps`), from which it wires dependents at spawn and on restart.
    ctx.log_fmt(format_args!("supervisor: name-cap map holds {} service(s)", name_map.count));

    // Reconverge to consistency before trusting the notification stream (Path C / Phase 6). A no-op on a
    // fresh boot (everything above just came up); on a supervisor RESPAWN (`kill all-services`) this
    // catches any managed service still Dead/settling in the churn - including a shell that `ensure_*`
    // adopted as a stale cap - and only returns once the roster is truly satisfied. From here the recv
    // loop plus the live-supervisor notification path carry every future death.
    // Which USB devices are attached is the hosts' to say. Asked before the convergence, which leaves a
    // device's driver alone until its host has answered (`UsbState::wanted`).
    let mut usb = UsbState::new();
    #[cfg(feature = "report-lost-test")]
    { usb.started_storage = !storage_adopted; }
    // What happens to the devices from here on (`hardware events`). Started before the hosts are asked,
    // so the attaches their answers cause are in it.
    let mut events = DevEvents::new(&ctx);
    ask_usb_hosts(&ctx, &name_map);
    converge(&ctx, &mut name_map, &usb);
    // What the onboard radio was last told about the dongle (`tell_radio_of_dongle`).
    let mut told_radio: Option<(u32, bool)> = None;

    ctx.log("supervisor: ready");
    // The packages installed on this machine, started from the disk once everything they could name is up. A
    // respawned supervisor adopts the ones still running rather than starting a second (`installed.rs`).
    let mut inst = installed::Installed::new(&ctx);
    inst.boot(&ctx);
    inst.give_settings(&ctx);
    // The installed list was read, so `fs` answers (or never will): the same moment serves the replacements' record.
    #[cfg(development)]
    if !inst.boot_pending() { name_map.replaced.settle(&ctx); }
    name_map.held.set(inst.held_back(&ctx));
    note_behind(&ctx, &name_map, &inst);

    // Death-notification restart loop (H11 ph6; extended for fs + block-driver in Phase D).
    // The kernel enqueues the name of a dead restartable service to our endpoint; we respawn
    // it. `recv` BLOCKS, so the core still reaches the idle/halt path and runs cool between
    // deaths (no polling). Every task spawned `SPAWN_FLAG_WATCHED` (`is_watched`: `MANAGED` and
    // `counter`) is routed here. The supervisor itself is restartable too (Phase 6) but by the KERNEL - a
    // dead task can't respawn itself; the only death that is unrecoverable is the kernel's. Operator
    // RESTART/SPAWN commands arrive on this same endpoint as `supcmd` messages (from `control`, the
    // shell, `chaos`), and USB hosts' device reports as `usbdev` messages.
    //
    // If this build gave us no endpoint (minimal test manifests), fall back to park.
    if ctx.recv_handle().is_none() {
        gs::ipc::park(&ctx);
    }
    loop {
        // While the installed list is still owed (`fs` had not answered at boot), the wait is BOUNDED so the
        // list is asked for again; once read, this blocks as it always did.
        // So is it while a storage driver waits on an answer `hw-enumerator` could not give (`storage_recheck`), or
        // any driver on being told its device (`start_owed`).
        let msg = if inst.boot_pending() || usb.storage_unsure.get() || name_map.owed.get() != 0 || inst.settings_owed() { gs::ipc::recv_within(&ctx, 2) }
                  else { Some(gs::ipc::recv(&ctx)) };
        if let Some(msg) = msg {
            // Read at once, before anything else is received: the next message replaces it.
            let sender = ctx.last_recv();
            handle_message(&ctx, &mut name_map, &mut usb, &mut events, &mut inst, &msg, sender);
            name_map.release_handoff(&ctx);
            note_behind(&ctx, &name_map, &inst);
        }
        inst.try_boot(&ctx);
        #[cfg(development)]
        if !inst.boot_pending() { name_map.replaced.settle(&ctx); }
        name_map.held.set(inst.held_back(&ctx));
        note_behind(&ctx, &name_map, &inst);
        // DRAIN WHAT IS ALREADY QUEUED, THEN SWEEP. The sweep ran after every single message, so after a
        // multi-kill it found the services whose notifications were still QUEUED behind this one, respawned
        // them, and logged "missed death notification" for each - and then each notification arrived and
        // logged that it had already recovered. On the T630 a 50-round storm printed 174 of
        // the first and 293 of the second, with the kernel reporting no notification lost at all. Handling
        // the queue first makes the sweep what it says it is: a backstop for a death nobody was told about.
        //
        // BOUNDED, because a flood can keep this endpoint full: after DRAIN_MAX the sweep runs anyway, so
        // a storm cannot starve the backstop (26.6). 64 is four queue-fulls.
        const DRAIN_MAX: u32 = 64;
        let mut drained = 0;
        while drained < DRAIN_MAX {
            let Some(next) = gs::ipc::try_recv(&ctx) else { break };
            let sender = ctx.last_recv();
            handle_message(&ctx, &mut name_map, &mut usb, &mut events, &mut inst, &next, sender);
            name_map.release_handoff(&ctx);
            note_behind(&ctx, &name_map, &inst);
            drained += 1;
        }
        // Reconcile backstop: catch any managed service whose death notification never reached us - our
        // 16-deep endpoint overflowed under a storm, or we were ourselves dead and respawning when it was
        // sent (the kernel says which, `UNHEARD` / dropped). It would otherwise stay dead forever (the "fs
        // gone from observe after a storm" bug). Cheap when nothing is dead.
        reconcile(&ctx, &mut name_map, &usb, &mut inst, &mut events);
        start_owed(&ctx, &mut name_map, &usb, &inst);
        if name_map.fs_again.take() { inst.fs_restarted(); }
        inst.give_settings(&ctx);
        storage_recheck(&ctx, &usb);
        tell_radio_of_dongle(&ctx, &name_map, &usb, &inst, &mut told_radio);
        name_map.release_handoff(&ctx);
    }
}

/// How a task ended, for the "died, restarting" line: ` - killed by <task>` or ` - <kind> fault at <addr>`.
struct How<'a>(&'a [u8]);
impl core::fmt::Display for How<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self.0.first() {
            Some(&death::KILLED) => write!(f, " - killed by {}", core::str::from_utf8(&self.0[1..]).unwrap_or("?")),
            Some(&death::EXITED) if self.0.len() >= 5 =>
                write!(f, " - exited with status {}", u32::from_le_bytes([self.0[1], self.0[2], self.0[3], self.0[4]])),
            Some(&death::FAULT) if self.0.len() >= 10 => {
                let mut a = [0u8; 8];
                a.copy_from_slice(&self.0[2..10]);
                let kind = match self.0[1] {
                    death::F_MEMORY => "memory", death::F_INSTRUCTION => "instruction fetch",
                    death::F_ILLEGAL => "illegal instruction", death::F_PROTECTION => "protection",
                    death::F_ALIGNMENT => "alignment", _ => "CPU",
                };
                write!(f, " - {} fault at {:#x}", kind, u64::from_le_bytes(a))
            }
            _ => Ok(()),
        }
    }
}

/// One message on the supervisor's endpoint: an operator command, or a death notification. Taken out of
/// the main loop so the loop can drain its queue before the reconcile sweep (see there).
fn handle_message(ctx: &ServiceContext, name_map: &mut NameCapMap, usb: &mut UsbState, events: &mut DevEvents,
                  inst: &mut installed::Installed, msg: &Message, sender: LastRecv) {
    // A USB host's device report, before the commands it shares `supcmd::MARKER` with: it carries no reply
    // capability and is never answered.
    if let Some(r) = usbdev::decode(msg.payload_bytes()) {
        usb_report(ctx, name_map, usb, events, inst, r);
        return;
    }
    // ...and its report on the disk it serves (`usbdev::STORAGE`), the same way.
    if let Some((present, host)) = usbdev::decode_storage(msg.payload_bytes()) {
        // `report-lost-test`: this supervisor started the storage driver, and dies before it hears (backlog/fixed/144).
        #[cfg(feature = "report-lost-test")]
        if usb.started_storage {
            ctx.log("supervisor: TEST - a USB disk report taken as never received");
            return;
        }
        storage_report(ctx, usb, present, host);
        return;
    }
    // ...and the list of what is on its sockets (`devlist`), kept for `hardware usb`.
    if let Some((host, list)) = devlist::decode(msg.payload_bytes()) {
        plug_sound(ctx, name_map, usb, host, &list);
        if let Some(kept) = usb.devices.get_mut(host as usize) { *kept = list; }
        return;
    }
    // A command, or a death notification? The first byte decides (see supcmd::MARKER).
    if handle_command(ctx, name_map, usb, events, inst, msg.payload_bytes(), sender) { return; }
    // The notice is the name, a NUL, and how the task ended (`death`): the kernel says how; this keeps the
    // newest per name for `supcmd::DEATH`, whatever happens to the restart below.
    let p = msg.payload_bytes();
    let (nb, how) = match p.iter().position(|&b| b == 0) { Some(z) => (&p[..z], &p[z + 1..]), None => (p, &p[p.len()..]) };
    let name = core::str::from_utf8(nb).unwrap_or("");
    for (h, since) in usb.since.iter_mut().enumerate() {
        if usbdev::host_name(h as u8) == Some(name) { *since = None; }
    }
    if !name.is_empty() && (is_watched(name) || inst.has(name)) { events.note_death(ctx, name, how); }
    // An installed package's death is that module's: it restarts it from the disk, a bounded number of times.
    if !name.is_empty() && inst.has(name) { inst.on_death(ctx, name, &How(how), how.first() == Some(&death::EXITED)); return; }
    // Two recovery paths race after a mass-kill: the convergence (converge()/reconcile()) may have
    // ALREADY respawned this service before its queued death notification reached us. If it is
    // already alive, a restart here hits the kernel singleton guard ("already running") and logs a
    // FALSE "restart FAILED" - a loud non-failure that erodes trust in the signal (§26.4). Skip the
    // doomed restart quietly (log that it was already respawned); the main loop still runs the reconcile backstop so a
    // genuinely-dropped OTHER death is caught this iteration. Same `task_stat` liveness the
    // convergence uses, so the two paths agree on "alive".
    if !name.is_empty() && name_alive(ctx, name) {
        // WHO won is said honestly: since the loop drains its queue before sweeping, the sweep almost
        // never gets here first. What does is a NEW supervisor's startup convergence, which restores
        // every dead service before it reads the notices that queued for it while it was down - on the
        // T630 all 152 of these in a 50-round storm followed one of its 27 respawns, and none other.
        ctx.log_fmt(format_args!("supervisor: {} already respawned when its death notice was read", name));
        return;
    }
    // Restartable services (§6.1): fs + block-driver (Phase D). Phase 3c/4 (docs/naming-design.md):
    // respawn WIRED FROM THE MAP - same peers as at boot - and the spawn refreshes the map with
    // the new instance's cap (record updates in place, so a kill-storm can't grow the map). The
    // restarted service is supervisor-wired just like at boot; clients reacquire it by name via
    // the kernel directory (§14.3). The "died/restarted" log lines are kept (tests gate on them).
    // ONE ARM FOR EVERY WATCHED SERVICE. This was fourteen arms, each the same three lines, and so a
    // third copy of the `MANAGED` roster - which drifted exactly as the kernel's two copies did:
    // `console`, `control`, `time` and `hw-enumerator` had none. Their notification ARRIVED, matched
    // nothing, and the reconcile sweep below respawned them and logged "missed death notification",
    // which was false - the T630 showed it for a single `kill console` with nothing else happening.
    // The roster is `is_watched` now, the same answer the spawn request gives the kernel.
    //
    // What the respawn does is the service's, not this arm's, and is the same for every one: the
    // kernel re-grants what the spawn row names (MMIO, DMA arena, IRQ, display, power control), the
    // fresh instance re-initialises its device or reconstructs its state (fs replays its journal,
    // counter re-reads /counter.dat, net-stack re-runs DHCP, a USB host re-enumerates, the shell
    // gives a fresh prompt), and clients reacquire it by name and retry (14.2, 14.3). An in-flight
    // operation is lost, never resumed (25). The "died/restarted" lines are what tests gate on.
    // A device's driver whose device has gone: stopped on purpose (`usb_report`), so not restarted. It
    // comes back when its host reports the device attached again.
    if !name.is_empty() && !usb.wanted(name) {
        ctx.log_fmt(format_args!("supervisor: {} ended - not restarted, its USB device is not attached", name));
        return;
    }
    // A built-in driver stood down for an installed package (`installed::Installed::holds`): not restarted beside it.
    if !name.is_empty() && inst.holds(name) {
        ctx.log_fmt(format_args!("supervisor: {} ended - not restarted, an installed package drives its device", name));
        return;
    }
    if !name.is_empty() && is_watched(name) {
        ctx.log_fmt(format_args!("supervisor: {} died, restarting{}", name, How(how)));
        #[cfg(development)]
        let gave_up = how.first() != Some(&death::KILLED) && name_map.replaced.ended(ctx, name);
        if respawn_retry(ctx, name_map, usb, name) {
            ctx.log_fmt(format_args!("supervisor: {} restarted", name));
            events.note(ctx, supcmd::EV_RESTARTED, name, 0, 0);
        } else {
            ctx.log_fmt(format_args!("supervisor: {} restart FAILED", name));
            events.note(ctx, supcmd::EV_RESTART_FAILED, name, 0, 0);
        }
        #[cfg(development)]
        if gave_up { name_map.replaced.record(ctx); }
    }
}

// ---------------------------------------------------------------------------
// Extended probes - all non-identity test categories.
//
// Feature-gated variants (in priority order):
//   identity-only     → spawn nothing (fastest boot, used by `osdev test identity`)
//   perf-only         → spawn only regular perf-b* probes (used by `osdev test perf`)
//   perf-brutal-only  → spawn only brutal perf-bp* probes (used by `osdev test perf-brutal`)
//   (none)            → spawn everything (used by `osdev build` / `osdev run`)
// ---------------------------------------------------------------------------

// bare-metal: no probes at all - spawn_extended_probes is never called, but
// the function must exist so the linker is happy.
#[cfg(feature = "bare-metal")]
#[inline(always)]
fn spawn_extended_probes(_ctx: &ServiceContext) {}

// idle-only (S8): no probes, no pong/ping.
#[cfg(feature = "idle-only")]
#[inline(always)]
fn spawn_extended_probes(_ctx: &ServiceContext) {}

// identity-only: skip all extended probes.
#[cfg(all(not(feature = "bare-metal"), feature = "identity-only"))]
#[inline(always)]
fn spawn_extended_probes(_ctx: &ServiceContext) {}

// perf-only: spawn only the regular performance benchmark probe services.
// Cuts spawn wait from ~18-120 s (184 probes) to ~2-5 s (~30 services) on TCG.
#[cfg(all(not(feature = "bare-metal"), not(feature = "identity-only"), feature = "perf-only"))]
fn spawn_extended_probes(ctx: &ServiceContext) {
    // Sender/controller before echo/recv so the sender's endpoint is registered
    // when the echo partner's SEND cap is wired at spawn time.
    // perf-b5-victim must be registered before perf-b5 starts cycling.
    let _ = probes::probe(&ctx, "perf-b1");
    let _ = probes::probe(&ctx, "perf-b1-echo");
    let _ = probes::probe(&ctx, "perf-b2");
    let _ = probes::probe(&ctx, "perf-b2-echo");
    let _ = probes::probe(&ctx, "perf-b3");
    let _ = probes::probe(&ctx, "perf-b4");
    let _ = probes::probe(&ctx, "perf-b5-victim");
    let _ = probes::probe(&ctx, "perf-b5");
    let _ = probes::probe(&ctx, "perf-b7");
    let _ = probes::probe(&ctx, "perf-b8");
    let _ = probes::probe(&ctx, "perf-b9-recv");
    let _ = probes::probe(&ctx, "perf-b9");
    let _ = probes::probe(&ctx, "perf-b10");
}

// perf-brutal-only: spawn only the brutal performance benchmark probe services.
#[cfg(all(not(feature = "bare-metal"), not(feature = "identity-only"), not(feature = "perf-only"), feature = "perf-brutal-only"))]
fn spawn_extended_probes(ctx: &ServiceContext) {
    let _ = probes::probe(&ctx, "perf-bp1");
    let _ = probes::probe(&ctx, "perf-bp1-echo");
    let _ = probes::probe(&ctx, "perf-bp2");
    let _ = probes::probe(&ctx, "perf-bp2-echo");
    let _ = probes::probe(&ctx, "perf-bp3");
    let _ = probes::probe(&ctx, "perf-bp4");
    let _ = probes::probe(&ctx, "perf-bp5-victim");
    let _ = probes::probe(&ctx, "perf-bp5");
    let _ = probes::probe(&ctx, "perf-bp7");
    let _ = probes::probe(&ctx, "perf-bp8");
    let _ = probes::probe(&ctx, "perf-bp9-recv");
    let _ = probes::probe(&ctx, "perf-bp9");
    let _ = probes::probe(&ctx, "perf-bp10");
}

// stress-only: spawn only the S1-S10 stress probe services.
// All stress probes are self-contained (use ctx.kill/ctx.spawn internally);
// no QEMU control port required - safe for real hardware.
#[cfg(all(not(feature = "bare-metal"), not(feature = "identity-only"), not(feature = "perf-only"), not(feature = "perf-brutal-only"), feature = "stress-only"))]
fn spawn_extended_probes(ctx: &ServiceContext) {
    // Receivers/victims must register before their controllers so endpoints
    // exist when sender SEND caps are wired at spawn time.
    let _ = probes::probe(&ctx, "stress-s1-recv");
    let _ = probes::probe(&ctx, "stress-s1");
    let _ = probes::probe(&ctx, "stress-s2-victim");
    let _ = probes::probe(&ctx, "stress-s2");
    let _ = probes::probe(&ctx, "stress-s3-recv");    // core 1 - cross-core thrash receiver
    let _ = probes::probe(&ctx, "stress-s3-send");    // core 0 - cross-core thrash sender
    let _ = probes::probe(&ctx, "stress-s4-victim");
    let _ = probes::probe(&ctx, "stress-s4");
    let _ = probes::probe(&ctx, "stress-s5-victim");
    let _ = probes::probe(&ctx, "stress-s5");
    let _ = probes::probe(&ctx, "stress-s6");         // self-referential; endpoint registered at spawn
    let _ = probes::probe(&ctx, "stress-s7");
    let _ = probes::probe(&ctx, "stress-s8");
    let _ = probes::probe(&ctx, "stress-s9-recv");    // core 2 - IPI storm receiver
    let _ = probes::probe(&ctx, "stress-s9-send-a"); // core 0 → core 2
    let _ = probes::probe(&ctx, "stress-s9-send-b"); // core 1 → core 2
    let _ = probes::probe(&ctx, "stress-s10-victim"); // core 1 - cascading revocation target
    let _ = probes::probe(&ctx, "stress-s10");        // core 0 - kills victim cross-core
}

// chaos-only: spawn only the C2-C7 chaos probe services.
// C1 (degraded SMP boot) and C4 (minimal RAM) use bare-metal + hardware
// reconfiguration instead of probes.  All probes here are self-contained.
#[cfg(all(not(feature = "bare-metal"), not(feature = "identity-only"), not(feature = "perf-only"), not(feature = "perf-brutal-only"), not(feature = "stress-only"), not(feature = "adv-only"), feature = "chaos-only"))]
fn spawn_extended_probes(ctx: &ServiceContext) {
    // BC7/C7 victims must be registered before their controllers so endpoints
    // exist when the controller's SEND caps are wired at spawn time.
    let _ = probes::probe(&ctx, "chaos-c2");          // non-TCB page fault, system continues
    let _ = probes::probe(&ctx, "chaos-c2-monitor");  // witness - alive after c2 faults
    let _ = probes::probe(&ctx, "chaos-c3");          // alloc-deny pressure cycles
    let _ = probes::probe(&ctx, "chaos-c5");          // recursive yields (kernel stack depth)
    let _ = probes::probe(&ctx, "chaos-c6-hog");      // tight-loop hog on core 3
    let _ = probes::probe(&ctx, "chaos-c6-monitor");  // witness on core 0
    let _ = probes::probe(&ctx, "chaos-c7-victim");   // passive recv target on core 2
    let _ = probes::probe(&ctx, "chaos-c7");          // TLB shootdown controller on core 1
}

// adv-only: spawn only the A1-A20 adversarial probe services (A14/A15 are the adv-fault-* probes).
// All adversarial probes are self-contained - no QEMU control port required.
#[cfg(all(not(feature = "bare-metal"), not(feature = "identity-only"), not(feature = "perf-only"), not(feature = "perf-brutal-only"), not(feature = "stress-only"), feature = "adv-only"))]
fn spawn_extended_probes(ctx: &ServiceContext) {
    // adv-a11 first: it is self-contained (no peers, no IPC) and logs its pass
    // line within the first second, so it completes even when the CPU-heavy
    // attackers (A1's 10k-iteration loop, A2 brute-force) would otherwise starve
    // a TCG-throttled boot. Order is functionally irrelevant for it.
    let _ = probes::probe(&ctx, "adv-a11"); // introspection gated - denied without INTROSPECT cap
    let _ = probes::probe(&ctx, "adv-a12"); // reboot gated - denied without REBOOT cap (self-contained)
    let _ = probes::probe(&ctx, "adv-a13"); // AcquireSendCap gated - denied without ACQUIRE_ANY (self-contained)
    let _ = probes::probe(&ctx, "adv-a16"); // CallDeadline bounded on the send leg (self-contained)
    let _ = probes::probe(&ctx, "adv-a17"); // a reply cap carries one message
    let _ = probes::probe(&ctx, "adv-a18"); // no restart for a sender without SERVICE_CONTROL
    let _ = probes::probe(&ctx, "adv-a18p"); // PACKAGE_CONTROL: a package command, never a restart
    let _ = probes::probe(&ctx, "adv-a19"); // the keyboard controller's driver cannot reset the machine
    let _ = probes::probe(&ctx, "adv-a20-srv"); // what adv-a20 asks
    let _ = probes::probe(&ctx, "adv-a20"); // a call's attachment opens for that call alone
    // Passive/victim services before their attackers so endpoints exist when
    // attacker SEND caps are wired at spawn time.
    let _ = probes::probe(&ctx, "adv-a1");
    let _ = probes::probe(&ctx, "adv-a2");
    let _ = probes::probe(&ctx, "adv-a3");
    let _ = probes::probe(&ctx, "adv-a4");
    let _ = probes::probe(&ctx, "adv-a5-victim"); // passive - killed by adv-a5
    let _ = probes::probe(&ctx, "adv-a5");
    let _ = probes::probe(&ctx, "adv-a6");
    let _ = probes::probe(&ctx, "adv-a7-recv");   // passive recv - registered before sender
    let _ = probes::probe(&ctx, "adv-a7");
    let _ = probes::probe(&ctx, "adv-a8");        // tight-loop attacker
    let _ = probes::probe(&ctx, "adv-a8-witness");
    let _ = probes::probe(&ctx, "adv-a9");
    let _ = probes::probe(&ctx, "adv-a10");
    // A14 (kernel-audit C1/C2 regression): four ring-3 faulters (#GP, #DE, #DB, and the trap flag across
    // `syscall`) that must be KILLED by the kernel, and a monitor that witnesses the system surviving them.
    // Self-contained, no peers. The last two show a #DB halts only for a ring-0 watch hit (backlog/fixed/134).
    let _ = probes::probe(&ctx, "adv-fault-gp");
    let _ = probes::probe(&ctx, "adv-fault-de");
    let _ = probes::probe(&ctx, "adv-fault-db");
    let _ = probes::probe(&ctx, "adv-fault-tf");
    let _ = probes::probe(&ctx, "adv-fault-mon");
    // A15 (kernel-audit V1 regression): a bad user pointer to a syscall must kill the CALLER, not halt
    // the machine. A faulter (bad ptr to `log`) + a monitor that witnesses the system surviving.
    let _ = probes::probe(&ctx, "adv-fault-usercopy");
    let _ = probes::probe(&ctx, "adv-fault-usercopy-mon");
}

// fuzz-only: spawn only the §22 fuzz probe services (F1/F2/F5/F6/F7/F8 + brutal
// BF1/BF2/BF5/BF6/BF7/BF8). All self-run and print "fuzz: F* pass (n/n)" over
// serial - no QEMU control port required, safe for real hardware. Recv-endpoint
// victims/targets are spawned before their controllers so endpoints are registered
// when the controllers' SEND caps are wired at spawn time (same ordering rule as
// every other category). F3/BF3 (ELF-loader fuzz) need a separate test-bad-elf
// kernel build that halts after fuzzing; F4 is host-side contract validation only.
#[cfg(all(not(feature = "bare-metal"), not(feature = "idle-only"), not(feature = "identity-only"), not(feature = "perf-only"), not(feature = "perf-brutal-only"), not(feature = "stress-only"), not(feature = "adv-only"), not(feature = "chaos-only"), feature = "fuzz-only"))]
fn spawn_extended_probes(ctx: &ServiceContext) {
    // Regular fuzz probes (Milestone 10 Phase 1).
    let _ = probes::probe(&ctx, "fuzz-f1");
    let _ = probes::probe(&ctx, "fuzz-f2");
    let _ = probes::probe(&ctx, "fuzz-f5-recv");
    let _ = probes::probe(&ctx, "fuzz-f5");
    let _ = probes::probe(&ctx, "fuzz-f6-recv");
    let _ = probes::probe(&ctx, "fuzz-f6");
    let _ = probes::probe(&ctx, "fuzz-f7-victim");
    let _ = probes::probe(&ctx, "fuzz-f7");
    let _ = probes::probe(&ctx, "fuzz-f8");
    // Brutal fuzz probes (Milestone 17) - heavier iteration counts; run fast on
    // real silicon (no TCG throttling). Recv/victim partners first.
    let _ = probes::probe(&ctx, "fuzz-bf5-recv");
    let _ = probes::probe(&ctx, "fuzz-bf5");
    let _ = probes::probe(&ctx, "fuzz-bf6-recv");
    let _ = probes::probe(&ctx, "fuzz-bf6");
    let _ = probes::probe(&ctx, "fuzz-bf7-victim");
    let _ = probes::probe(&ctx, "fuzz-bf7");
    let _ = probes::probe(&ctx, "fuzz-bf1");
    let _ = probes::probe(&ctx, "fuzz-bf2");
    let _ = probes::probe(&ctx, "fuzz-bf8");
}

// b2-only: spawn only the regular B2 cross-core IPC probe pair (isolation build).
// No other benchmarks running - eliminates concurrent IPI noise from B5 spawn/kill
// and B6 restart cycles so the blocking round-trip can complete on Goldmont+.
#[cfg(all(not(feature = "bare-metal"), not(feature = "identity-only"), not(feature = "perf-only"), not(feature = "perf-brutal-only"), not(feature = "stress-only"), not(feature = "adv-only"), not(feature = "chaos-only"), feature = "b2-only"))]
fn spawn_extended_probes(ctx: &ServiceContext) {
    let _ = probes::probe(&ctx, "perf-b2");      // B2 sender (core 0) - registers endpoint first
    let _ = probes::probe(&ctx, "perf-b2-echo"); // B2 echo  (core 1) - wires SEND cap to perf-b2
}

// bp2-only: spawn only the brutal BP2 cross-core IPC probe pair (isolation build).
// Brutal equivalent of b2-only - higher iteration count, same isolation rationale.
#[cfg(all(not(feature = "bare-metal"), not(feature = "identity-only"), not(feature = "perf-only"), not(feature = "perf-brutal-only"), not(feature = "stress-only"), not(feature = "adv-only"), not(feature = "chaos-only"), not(feature = "b2-only"), feature = "bp2-only"))]
fn spawn_extended_probes(ctx: &ServiceContext) {
    let _ = probes::probe(&ctx, "perf-bp2");      // BP2 sender (core 0) - registers endpoint first
    let _ = probes::probe(&ctx, "perf-bp2-echo"); // BP2 echo  (core 1) - wires SEND cap to perf-bp2
}

// perf-iso: isolate ONE brutal perf probe (+ its partners) - no ping/pong, no
// other probes - for clean uncontended per-op latency on hardware. The probe is
// selected by an iso-bpN sub-feature (each pulls in perf-iso). bp5 covers both
// BP5 (spawn) and BP6 (restart) - same probe. Partners are spawned first
// (victim before perf-bp5; recv before perf-bp9) so endpoints/caps are wired.
#[cfg(feature = "perf-iso")]
fn spawn_extended_probes(ctx: &ServiceContext) {
    #[cfg(feature = "iso-bp3")]  { let _ = probes::probe(&ctx, "perf-bp3"); }
    #[cfg(feature = "iso-bp5")]  { let _ = probes::probe(&ctx, "perf-bp5-victim"); let _ = probes::probe(&ctx, "perf-bp5"); }
    #[cfg(feature = "iso-bp7")]  { let _ = probes::probe(&ctx, "perf-bp7"); }
    #[cfg(feature = "iso-bp9")]  { let _ = probes::probe(&ctx, "perf-bp9-recv"); let _ = probes::probe(&ctx, "perf-bp9"); }
    #[cfg(feature = "iso-bp10")] { let _ = probes::probe(&ctx, "perf-bp10"); }
    // Cross-core STRESS isolation (recv/partners first so endpoints are registered).
    #[cfg(feature = "iso-s3")]   { let _ = probes::probe(&ctx, "stress-s3-recv"); let _ = probes::probe(&ctx, "stress-s3-send"); }
    // iso-s5: victim first so its endpoint exists when stress-s5's caps are wired.
    #[cfg(feature = "iso-s5")]   { let _ = probes::probe(&ctx, "stress-s5-victim"); let _ = probes::probe(&ctx, "stress-s5"); }
    // iso-c7: victim (core 2) first so its endpoint exists when chaos-c7's (core 1)
    // SEND cap is wired; controller then drives 30 cross-core kill/respawn cycles.
    #[cfg(feature = "iso-c7")]   { let _ = probes::probe(&ctx, "chaos-c7-victim"); let _ = probes::probe(&ctx, "chaos-c7"); }
    // iso-xsend: receiver (core 2) first so its endpoint exists when xsend's (core 1)
    // SEND cap is wired; sender then times bare cross-core try_sends to a LIVE receiver.
    #[cfg(feature = "iso-xsend")] { let _ = probes::probe(&ctx, "xsend-recv"); let _ = probes::probe(&ctx, "xsend"); }
    // iso-xlife: both victims first so they exist when the controller's first kill
    // fires; controller (core 1) then times kill/spawn of near (core 1) and far (core 2).
    #[cfg(feature = "iso-xlife")] { let _ = probes::probe(&ctx, "xlife-near"); let _ = probes::probe(&ctx, "xlife-far"); let _ = probes::probe(&ctx, "xlife"); }
    #[cfg(feature = "iso-s9")]   {
        let _ = probes::probe(&ctx, "stress-s9-recv");
        let _ = probes::probe(&ctx, "stress-s9-send-a");
        let _ = probes::probe(&ctx, "stress-s9-send-b");
    }
    let _ = ctx; // used by every sub-feature arm; silences the no-arm case
}

// Full build: spawn all non-identity probe categories.
#[cfg(not(any(feature = "bare-metal", feature = "idle-only", feature = "identity-only", feature = "perf-only", feature = "perf-brutal-only", feature = "stress-only", feature = "adv-only", feature = "chaos-only", feature = "fuzz-only", feature = "b2-only", feature = "bp2-only", feature = "perf-iso")))]
fn spawn_extended_probes(ctx: &ServiceContext) {
    // --- Brutal adversarial test probes - Milestone 20 ---
    // Spawned EARLY, before property/stress kill-respawn loops start, so the
    // supervisor's spawn calls land while the system is still lightly loaded.
    // Victims/passive services must be registered before their attackers so
    // their endpoints exist when the attacker's SEND caps are wired at spawn.
    let _ = probes::probe(&ctx, "adv-ba1");
    let _ = probes::probe(&ctx, "adv-ba2");
    let _ = probes::probe(&ctx, "adv-ba3");
    let _ = probes::probe(&ctx, "adv-ba4");
    let _ = probes::probe(&ctx, "adv-ba5-victim"); // registered before adv-ba5
    let _ = probes::probe(&ctx, "adv-ba5");
    let _ = probes::probe(&ctx, "adv-ba6");        // recv endpoint registered so self-fill works
    let _ = probes::probe(&ctx, "adv-ba7-recv");   // passive recv registered before sender
    let _ = probes::probe(&ctx, "adv-ba7");
    let _ = probes::probe(&ctx, "adv-ba8");        // tight-loop hog
    let _ = probes::probe(&ctx, "adv-ba8-witness");
    let _ = probes::probe(&ctx, "adv-ba9");
    let _ = probes::probe(&ctx, "adv-ba10");

    // --- Brutal chaos-test probes - Milestone 21 ---
    // Spawned EARLY before property/stress kill-respawn loops start.
    // BC2: 5 simultaneous faulters registered before the monitor so all 5
    // fault concurrently before the monitor starts counting yields.
    // BC7: victim registered before controller so its endpoint exists when
    // the controller's SEND cap is wired at spawn time.
    let _ = probes::probe(&ctx, "chaos-bc2-a");
    let _ = probes::probe(&ctx, "chaos-bc2-b");
    let _ = probes::probe(&ctx, "chaos-bc2-c");
    let _ = probes::probe(&ctx, "chaos-bc2-d");
    let _ = probes::probe(&ctx, "chaos-bc2-e");
    let _ = probes::probe(&ctx, "chaos-bc2-monitor");
    let _ = probes::probe(&ctx, "chaos-bc3");
    let _ = probes::probe(&ctx, "chaos-bc5");
    let _ = probes::probe(&ctx, "chaos-bc6-hog-a"); // hog on core 2
    let _ = probes::probe(&ctx, "chaos-bc6-hog-b"); // hog on core 3
    let _ = probes::probe(&ctx, "chaos-bc6-monitor"); // witness on core 0
    let _ = probes::probe(&ctx, "chaos-bc7-victim"); // passive target on core 2
    let _ = probes::probe(&ctx, "chaos-bc7");        // controller on core 1

    // Property-test probes - Milestone 9 Phase 1.
    // prop-p9-victim must register its endpoint before prop-p9 is spawned
    // (SEND caps to prop-p9-victim are wired at prop-p9 spawn time).
    let _ = probes::probe(&ctx, "prop-p9-victim");
    let _ = probes::probe(&ctx, "prop-p9");
    let _ = probes::probe(&ctx, "prop-p1");
    let _ = probes::probe(&ctx, "prop-p10");
    // Property-test probes - Milestone 9 Phase 2.
    // P3 and P6 are spawned BEFORE the kill/respawn controllers (P2, P8) so they
    // are already running by the time P2 and P8 begin their kill/respawn loops.
    // P2 and P8 each do rapid kill/respawn cycles that compete for kernel resources;
    // spawning the self-contained probes first prevents CPU starvation of P3/P6.
    let _ = probes::probe(&ctx, "prop-p3");        // P3: self-referential cap bounce (no victims)
    let _ = probes::probe(&ctx, "prop-p6");        // P6: self-referential queue depth test (no victims)
    // Kill/respawn victims must be registered before their controller probes start.
    let _ = probes::probe(&ctx, "prop-p2-victim"); // P2: kill/respawn generation target
    let _ = probes::probe(&ctx, "prop-p2");        // P2 controller - starts cycling immediately
    let _ = probes::probe(&ctx, "prop-p8-victim"); // P8: kill/respawn generation target
    let _ = probes::probe(&ctx, "prop-p8");        // P8 controller - starts cycling immediately

    // Property-test probes - Milestone 9 Phase 3.
    // P4 has no victim. P5's victim must be registered before its controller so the endpoint
    // exists when it starts cycling. P7 spawns its own victims, one at a time, on the cores it
    // chooses, and tells each what to be (`mode_prop_p7`).
    let _ = probes::probe(&ctx, "prop-p4");
    let _ = probes::probe(&ctx, "prop-p5-victim");
    let _ = probes::probe(&ctx, "prop-p5");
    let _ = probes::probe(&ctx, "prop-p7");

    // --- Brutal property test probes - Milestone 16 ---
    // Victims before controllers within each pair.
    // Self-referential probes (BP3, BP6) can go in any order.
    let _ = probes::probe(&ctx, "prop-bp1");
    let _ = probes::probe(&ctx, "prop-bp2-victim");
    let _ = probes::probe(&ctx, "prop-bp2");
    let _ = probes::probe(&ctx, "prop-bp3");       // self-referential
    let _ = probes::probe(&ctx, "prop-bp4");
    let _ = probes::probe(&ctx, "prop-bp5-victim");
    let _ = probes::probe(&ctx, "prop-bp5");
    let _ = probes::probe(&ctx, "prop-bp6");       // self-referential
    let _ = probes::probe(&ctx, "prop-bp7-victim");
    let _ = probes::probe(&ctx, "prop-bp7");
    let _ = probes::probe(&ctx, "prop-bp8-victim");
    let _ = probes::probe(&ctx, "prop-bp8");
    let _ = probes::probe(&ctx, "prop-bp9-victim");
    let _ = probes::probe(&ctx, "prop-bp9");
    let _ = probes::probe(&ctx, "prop-bp10");

    // --- Fuzz-test probes - Milestone 10 Phase 1 ---
    // Recv-endpoint victims/targets must be spawned before their controllers.
    let _ = probes::probe(&ctx, "fuzz-f1");
    let _ = probes::probe(&ctx, "fuzz-f2");
    let _ = probes::probe(&ctx, "fuzz-f5-recv");
    let _ = probes::probe(&ctx, "fuzz-f5");
    let _ = probes::probe(&ctx, "fuzz-f6-recv");
    let _ = probes::probe(&ctx, "fuzz-f6");
    let _ = probes::probe(&ctx, "fuzz-f7-victim");
    let _ = probes::probe(&ctx, "fuzz-f7");
    let _ = probes::probe(&ctx, "fuzz-f8");

    // --- Brutal fuzz test probes - Milestone 17 ---
    // Recv-endpoint victims must be spawned before controllers so their
    // endpoints are registered when the controllers' SEND caps are wired.
    let _ = probes::probe(&ctx, "fuzz-bf5-recv");
    let _ = probes::probe(&ctx, "fuzz-bf5");
    let _ = probes::probe(&ctx, "fuzz-bf6-recv");
    let _ = probes::probe(&ctx, "fuzz-bf6");
    let _ = probes::probe(&ctx, "fuzz-bf7-victim");
    let _ = probes::probe(&ctx, "fuzz-bf7");
    let _ = probes::probe(&ctx, "fuzz-bf1");
    let _ = probes::probe(&ctx, "fuzz-bf2");
    let _ = probes::probe(&ctx, "fuzz-bf8");

    // --- Stress-test probes - Milestone 11 Phase 1 ---
    // Recv-endpoint victims must be spawned before their controllers so their
    // endpoints are registered before the controllers' SEND caps are wired.
    let _ = probes::probe(&ctx, "stress-s1-recv");
    let _ = probes::probe(&ctx, "stress-s1");
    let _ = probes::probe(&ctx, "stress-s2-victim");
    let _ = probes::probe(&ctx, "stress-s2");
    let _ = probes::probe(&ctx, "stress-s3-recv");   // core 1 - cross-core thrash receiver
    let _ = probes::probe(&ctx, "stress-s3-send");   // core 0 - cross-core thrash sender
    let _ = probes::probe(&ctx, "stress-s4-victim");
    let _ = probes::probe(&ctx, "stress-s4");
    let _ = probes::probe(&ctx, "stress-s7");
    let _ = probes::probe(&ctx, "stress-s10-victim"); // core 1 - cascading revocation target
    let _ = probes::probe(&ctx, "stress-s10");        // core 0 - kills victim cross-core
    // Stress Phase 2 - S5, S6, S8, S9.
    // s5-victim must register before s5 starts cycling.
    // s9-recv must register before s9-send-a/b are wired with SEND caps.
    let _ = probes::probe(&ctx, "stress-s5-victim");
    let _ = probes::probe(&ctx, "stress-s5");
    let _ = probes::probe(&ctx, "stress-s6");        // self-referential; endpoint registered at spawn time
    let _ = probes::probe(&ctx, "stress-s8");
    let _ = probes::probe(&ctx, "stress-s9-recv");   // core 2 - concurrent IPI storm receiver
    let _ = probes::probe(&ctx, "stress-s9-send-a"); // core 0 → core 2
    let _ = probes::probe(&ctx, "stress-s9-send-b"); // core 1 → core 2

    // --- Brutal stress-test probes - Milestone 18 ---
    // Ordering: recv-endpoint victims before their controllers.
    let _ = probes::probe(&ctx, "stress-bs1-recv");   // passive saturation target
    let _ = probes::probe(&ctx, "stress-bs1");        // 50k try_send
    let _ = probes::probe(&ctx, "stress-bs2-victim"); // passive restart victim
    let _ = probes::probe(&ctx, "stress-bs2");        // 200 kill/respawn cycles
    let _ = probes::probe(&ctx, "stress-bs3-recv");   // core 1 - cross-core thrash receiver
    let _ = probes::probe(&ctx, "stress-bs3-send");   // core 0 - 2000 blocking sends
    let _ = probes::probe(&ctx, "stress-bs4-victim"); // passive churn victim
    let _ = probes::probe(&ctx, "stress-bs4");        // 50 churn cycles; 2 cap slots
    let _ = probes::probe(&ctx, "stress-bs5-victim"); // passive generation victim
    let _ = probes::probe(&ctx, "stress-bs5");        // 5000 kill/respawn; generation monotonic
    let _ = probes::probe(&ctx, "stress-bs6");        // self-referential; 20000 self-ping rounds
    let _ = probes::probe(&ctx, "stress-bs7");        // 500 alloc passes
    let _ = probes::probe(&ctx, "stress-bs8");        // 3000 yields
    let _ = probes::probe(&ctx, "stress-bs9-recv");   // core 2 - IPI storm receiver
    let _ = probes::probe(&ctx, "stress-bs9-send-a"); // core 0 → core 2; 2500 sends
    let _ = probes::probe(&ctx, "stress-bs9-send-b"); // core 1 → core 2; 2500 sends
    let _ = probes::probe(&ctx, "stress-bs10-victim"); // core 1 - cascading revocation victim
    let _ = probes::probe(&ctx, "stress-bs10");        // core 0; 50 cycles; 3 cap slots

    // --- Chaos-test probes - Milestone 14 ---
    // c7-victim must be registered on core 2 before chaos-c7 is spawned on core 1
    // so its endpoint exists when chaos-c7's SEND cap is wired at spawn time.
    let _ = probes::probe(&ctx, "chaos-c2");
    let _ = probes::probe(&ctx, "chaos-c2-monitor");
    let _ = probes::probe(&ctx, "chaos-c3");
    let _ = probes::probe(&ctx, "chaos-c5");
    let _ = probes::probe(&ctx, "chaos-c6-hog");
    let _ = probes::probe(&ctx, "chaos-c6-monitor");
    let _ = probes::probe(&ctx, "chaos-c7-victim"); // passive recv target - spawned before controller
    let _ = probes::probe(&ctx, "chaos-c7");

    // --- Adversarial-test probes - Milestone 13 ---
    // Passive/victim services must be spawned before their attackers so their
    // endpoints are registered when the attackers' SEND caps are wired.
    let _ = probes::probe(&ctx, "adv-a1");
    let _ = probes::probe(&ctx, "adv-a2");
    let _ = probes::probe(&ctx, "adv-a3");
    let _ = probes::probe(&ctx, "adv-a4");
    let _ = probes::probe(&ctx, "adv-a5-victim"); // passive - killed by adv-a5
    let _ = probes::probe(&ctx, "adv-a5");
    let _ = probes::probe(&ctx, "adv-a6");
    let _ = probes::probe(&ctx, "adv-a7-recv");   // passive - recv target before sender wired
    let _ = probes::probe(&ctx, "adv-a7");
    let _ = probes::probe(&ctx, "adv-a8");
    let _ = probes::probe(&ctx, "adv-a8-witness");
    let _ = probes::probe(&ctx, "adv-a9");
    let _ = probes::probe(&ctx, "adv-a10");
    let _ = probes::probe(&ctx, "adv-a11"); // introspection gated - denied without INTROSPECT cap
    let _ = probes::probe(&ctx, "adv-a12"); // reboot gated - denied without REBOOT cap
    let _ = probes::probe(&ctx, "adv-a13"); // AcquireSendCap gated - denied without ACQUIRE_ANY
    let _ = probes::probe(&ctx, "adv-a16"); // CallDeadline bounded on the send leg (self-contained)
    let _ = probes::probe(&ctx, "adv-a17"); // a reply cap carries one message
    let _ = probes::probe(&ctx, "adv-a18"); // no restart for a sender without SERVICE_CONTROL
    let _ = probes::probe(&ctx, "adv-a18p"); // PACKAGE_CONTROL: a package command, never a restart
    let _ = probes::probe(&ctx, "adv-a19"); // the keyboard controller's driver cannot reset the machine
    let _ = probes::probe(&ctx, "adv-a20-srv"); // what adv-a20 asks
    let _ = probes::probe(&ctx, "adv-a20"); // a call's attachment opens for that call alone

    // --- Brutal performance-benchmark probes - Milestone 19 ---
    // Sender/controller BEFORE echo/recv so endpoints register first.
    // bp5-victim before bp5; bp9-recv before bp9.
    let _ = probes::probe(&ctx, "perf-bp1");         // BP1 sender (core 0) - registers endpoint first
    let _ = probes::probe(&ctx, "perf-bp1-echo");    // BP1 echo (core 0)
    let _ = probes::probe(&ctx, "perf-bp2");         // BP2 sender (core 0)
    let _ = probes::probe(&ctx, "perf-bp2-echo");    // BP2 echo (core 1)
    let _ = probes::probe(&ctx, "perf-bp3");
    let _ = probes::probe(&ctx, "perf-bp4");
    let _ = probes::probe(&ctx, "perf-bp5-victim");  // spawned before perf-bp5 so it exists to be killed
    let _ = probes::probe(&ctx, "perf-bp5");
    let _ = probes::probe(&ctx, "perf-bp7");
    let _ = probes::probe(&ctx, "perf-bp8");
    let _ = probes::probe(&ctx, "perf-bp9-recv");    // recv registered before sender is wired
    let _ = probes::probe(&ctx, "perf-bp9");
    let _ = probes::probe(&ctx, "perf-bp10");

    // --- Performance-benchmark probes - Milestone 12 ---
    // Spawn sender/controller probes BEFORE their echo/recv partners so the
    // sender's endpoint is registered when the echo partner wires its SEND cap.
    // perf-b5-victim must be registered before perf-b5 starts cycling.
    let _ = probes::probe(&ctx, "perf-b1");         // B1 sender (core 0) - registers endpoint first
    let _ = probes::probe(&ctx, "perf-b1-echo");    // B1 echo (core 0)   - wires SEND cap to perf-b1
    let _ = probes::probe(&ctx, "perf-b2");         // B2 sender (core 0) - registers endpoint first
    let _ = probes::probe(&ctx, "perf-b2-echo");    // B2 echo  (core 1)  - wires SEND cap to perf-b2
    let _ = probes::probe(&ctx, "perf-b3");
    let _ = probes::probe(&ctx, "perf-b4");
    let _ = probes::probe(&ctx, "perf-b5-victim");  // spawned before perf-b5 so it exists to be killed
    let _ = probes::probe(&ctx, "perf-b5");
    let _ = probes::probe(&ctx, "perf-b7");
    let _ = probes::probe(&ctx, "perf-b8");
    let _ = probes::probe(&ctx, "perf-b9-recv");    // recv partner registered before sender is wired
    let _ = probes::probe(&ctx, "perf-b9");
    let _ = probes::probe(&ctx, "perf-b10");

    // --- Brutal identity test probes - Milestone 15 ---
    // T12 chain: spawn C and B (recv-endpoint) before A (sender), so their
    // endpoints are registered when A's SEND cap to B is wired at spawn time.
    let _ = probes::probe(&ctx, "brutal-id-12-c"); // chain endpoint: registered first
    let _ = probes::probe(&ctx, "brutal-id-12-b"); // chain middle: registered before 12-a's SEND cap
    let _ = probes::probe(&ctx, "brutal-id-12-a"); // chain source: acquires cap to 12-c, sends to 12-b
    // T13 cross-core blocked send: recv must exist before sender's SEND cap is wired.
    // Kill runs independently on core 1 and yields before killing.
    let _ = probes::probe(&ctx, "brutal-id-13-recv"); // passive target on core 2
    let _ = probes::probe(&ctx, "brutal-id-13-kill"); // kills recv after brief delay on core 1
    let _ = probes::probe(&ctx, "brutal-id-13-send"); // fills queue then blocks on core 0
    // T11 self-referential queue: brutal-id-11 sends to itself; any spawn order.
    let _ = probes::probe(&ctx, "brutal-id-11");
}
