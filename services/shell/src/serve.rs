// SPDX-License-Identifier: Apache-2.0
//! `serve [secure] <file or folder> [for <time>] [port <number>]` - give it to the machines on the same network
//! (`utilities/71_serve.md`, `services/server`).
//!
//! `server` does the work and keeps what it said; this starts it, shows that, and ends it. It is a job
//! (`KIND_SERVE`) beside `copier`'s, one at a time, so `b`, `jobs` and `foreground` are the same keys and words.

use super::{end_helper, fit, gs, say_backgrounded, slot_of, term, unwind_progress, Cwd, JobRow, Message, ShellCtx, ShellError,
            HIDDEN_ID, JOBS_MAX, KIND_SERVE, PATH_MAX, ST_CANCELLED, ST_DONE, ST_FAILED, ST_LOST, ST_RUNNING, WHY_NETWORK};
use core::fmt::Write as _;
use godspeed_servecmd as wire;
use wire::{Look, Size, Start, Time};

const USAGE: &str = "usage: serve [secure] <file or folder> [for <time>] [port <number>] - `serve help` says more";
/// The keys are read this often, `server` asked, and the line of a file on its way drawn.
const KEYS_MS: u64 = 100;
const ASK_EVERY: u32 = 5;

/// The question's answer, told from a late one by its op. `None` when `server` did not answer.
fn ask(ctx: &ShellCtx, req: &[u8], secs: i64) -> Option<Message> {
    let op = req[0];
    let mine = |m: &Message| m.payload_bytes().get(1) == Some(&op);
    gs::call::request_watched_sifted(ctx, "server", &Message::from_bytes(req), secs, ctx, &mut |m| mine(m)).ok().filter(|m| mine(m))
}

fn is_live(r: &JobRow) -> bool { r.used && r.live && r.kind == KIND_SERVE }

/// Bring the row of what is being served up to date. A shell that was restarted has none: `server` says what it is.
pub(super) fn refresh(ctx: &ShellCtx) {
    let id = ctx.jobs.borrow().rows.iter().find(|r| is_live(r)).map(|r| r.id);
    let Some(id) = id else { return adopt(ctx) };
    if slot_of(ctx, "server").is_none() {
        with_row(ctx, id, |r| { r.state = ST_LOST; r.live = false; });
        return;
    }
    if let Some(m) = ask(ctx, &look_at(u32::MAX), 3) {
        if let Some((l, _, _)) = Look::read(m.payload_bytes()) { note(ctx, id, &l); }
    }
}

fn adopt(ctx: &ShellCtx) {
    if ctx.jobs.borrow().rows.iter().any(|r| r.used && r.kind == KIND_SERVE && !r.collected && r.state != ST_LOST) { return; }
    if slot_of(ctx, "server").is_none() || !gs::cap::reacquire(ctx, "server") { return; }
    let Some(m) = ask(ctx, &[wire::NAME], 3) else { return };
    if let [wire::OK, wire::NAME, what @ ..] = m.payload_bytes() {
        if let Some(what) = Start::read(what) { let _ = new_row(ctx, &what, true); }
    }
}

fn with_row(ctx: &ShellCtx, id: u32, f: impl FnOnce(&mut JobRow)) {
    if let Some(r) = ctx.jobs.borrow_mut().rows.iter_mut().find(|r| r.used && r.id == id) { f(r); }
}

/// What `server` said, in the row.
fn note(ctx: &ShellCtx, id: u32, l: &Look) {
    with_row(ctx, id, |r| {
        r.copied = l.files as u64;
        r.elapsed = l.secs as u64;
        r.state = match l.state { wire::SERVING => ST_RUNNING, wire::TIME_UP => ST_DONE, _ => ST_FAILED };
        if r.state == ST_FAILED { r.why = WHY_NETWORK; }
        r.live = r.state == ST_RUNNING;
    });
}

/// A row for it: its id. `None` when all are running jobs'.
fn new_row(ctx: &ShellCtx, what: &Start, shown: bool) -> Option<u32> {
    let i = free_row(ctx)?;
    let mut t = ctx.jobs.borrow_mut();
    let seq = t.next_seq;
    t.next_seq += 1;
    let id = if shown { t.next_id += 1; t.next_id - 1 } else { HIDDEN_ID | seq };
    let mut words = Words { b: [0; PATH_MAX], n: 0 };
    if what.secs != 0 { let _ = write!(words, " for {}", Short(what.secs)); }
    if what.port != usual(what.secure) { let _ = write!(words, " port {}", what.port); }
    let row = &mut t.rows[i];
    *row = JobRow::empty();
    (row.used, row.live, row.hidden, row.seq, row.kind, row.id, row.state) = (true, true, !shown, seq, KIND_SERVE, id, ST_RUNNING);
    row.secure = what.secure;
    row.slen = what.path.len().min(PATH_MAX);
    row.src[..row.slen].copy_from_slice(&what.path[..row.slen]);
    (row.dst, row.dlen) = (words.b, words.n);
    Some(id)
}

/// The port used when none is named.
fn usual(secure: bool) -> u16 { if secure { wire::PORT_SECURE } else { wire::PORT } }

/// The row a new job takes: a free one, or else the oldest finished one's.
pub(super) fn free_row(ctx: &ShellCtx) -> Option<usize> {
    let t = ctx.jobs.borrow();
    debug_assert!(t.rows.len() == JOBS_MAX);
    t.rows.iter().position(|r| !r.used)
        .or_else(|| t.rows.iter().enumerate().filter(|(_, r)| !r.live).min_by_key(|(_, r)| r.seq).map(|(i, _)| i))
}

struct Words { b: [u8; PATH_MAX], n: usize }

impl core::fmt::Write for Words {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &c in s.as_bytes() { if self.n < self.b.len() { self.b[self.n] = c; self.n += 1; } }
        Ok(())
    }
}

/// A time as it is typed: `90s`, `5m`, `2h`.
struct Short(u32);

impl core::fmt::Display for Short {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            s if s % 86_400 == 0 => write!(f, "{}d", s / 86_400),
            s if s % 3600 == 0 => write!(f, "{}h", s / 3600),
            s if s % 60 == 0 => write!(f, "{}m", s / 60),
            s => write!(f, "{}s", s),
        }
    }
}

fn look_at(from: u32) -> [u8; 5] {
    let f = from.to_le_bytes();
    [wire::LOOK, f[0], f[1], f[2], f[3]]
}

/// `serve ...` and `background serve ...`.
pub(super) fn cmd(ctx: &ShellCtx, cwd: &Cwd, args: &[&str], detached: bool) -> Result<(), ShellError> {
    let refuse = |a: core::fmt::Arguments<'_>| { term::println_fmt(ctx, format_args!("serve: {}", a)); Err(ShellError::Unknown) };
    let secure = args.first() == Some(&"secure");
    let Some((what, rest)) = args[secure as usize..].split_first() else { term::println(ctx, USAGE); return Err(ShellError::Unknown) };
    let (mut secs, mut port) = (0u32, usual(secure));
    for pair in rest.chunks(2) {
        match pair {
            ["for", t] => match super::parse_duration(t) {
                Some(n) if n > 0 => secs = n as u32,
                _ => return refuse(format_args!("`{}` is not a time - try 30s, 5m, 2h or 1d", t)),
            },
            ["port", p] => match p.parse() {
                Ok(n) if n > 0 => port = n,
                _ => return refuse(format_args!("`{}` is not a port - a number from 1 to 65535", p)),
            },
            [w, ..] => {
                term::println_fmt(ctx, format_args!("serve: `{}` is not understood here", w));
                term::println(ctx, USAGE);
                return Err(ShellError::Unknown);
            }
            [] => {}
        }
    }
    let mut buf = [0u8; PATH_MAX];
    let Some(path) = super::resolve_or_err(ctx, cwd, what, &mut buf) else { return Err(ShellError::Unknown) };

    // One at a time.
    refresh(ctx);
    let serving = ctx.jobs.borrow().rows.iter().find(|r| is_live(r)).map(|r| (r.id, r.src, r.slen));
    if let Some((id, src, n)) = serving {
        return refuse(format_args!("already serving {} as job {} - `jobs quit {}` ends that, and one is served at a time",
            super::str_of(&src[..n]), id, id));
    }
    // One that finished and was not read back: the new one takes its place.
    if slot_of(ctx, "server").is_some() { end_helper(ctx, "server", "another is to be served"); }
    for r in ctx.jobs.borrow_mut().rows.iter_mut().filter(|r| r.kind == KIND_SERVE) { r.collected = true; }
    if free_row(ctx).is_none() { return refuse(format_args!("all {} jobs are running - `jobs` lists them", JOBS_MAX)); }
    if ctx.spawn("server").is_err() { return refuse(format_args!("could not start `server`")); }
    let mut tries = 0;
    while !gs::cap::reacquire(ctx, "server") && tries < 20 { gs::task::sleep_ms(ctx, 50); tries += 1; }

    let what = Start { secure, port, secs, path };
    let mut req = [wire::START; 1 + wire::START_MAX];
    let n = what.write().map_or(0, |(b, n)| { req[1..1 + n].copy_from_slice(&b[..n]); n });
    let answer = ask(ctx, &req[..1 + n], 15);
    let said = answer.as_ref().map_or(&[][..], |m| m.payload_bytes());
    if said.first() != Some(&wire::OK) {
        end_helper(ctx, "server", "it is serving nothing");
        if ctx.quit.get() { term::println(ctx, "serve: stopped before it began"); return Ok(()); }
        return match said { [_, _, why @ ..] => refuse(format_args!("{}", super::str_of(why))),
                            _ => refuse(format_args!("`server` did not answer - nothing is served")) };
    }
    let Some(id) = new_row(ctx, &what, detached) else {
        end_helper(ctx, "server", "no row was left for its job");
        return Err(ShellError::Unknown);
    };
    lines(ctx, &said[2..]);
    if detached { say_backgrounded(ctx, id); return Ok(()); }
    follow(ctx, id)
}

fn lines(ctx: &ShellCtx, text: &[u8]) {
    for l in text.split(|&c| c == b'\n').filter(|l| !l.is_empty()) { term::println(ctx, super::str_of(l)); }
}

/// `foreground <job>`: how to fetch it, what it said so far, and what it says from now on - or, once over, how it went.
pub(super) fn foreground(ctx: &ShellCtx, id: u32) -> Result<(), ShellError> {
    let row = ctx.jobs.borrow().rows.iter().find(|r| r.used && r.id == id).map(|r| (r.state, r.collected));
    if let Some((state, true)) = row {
        term::println_fmt(ctx, format_args!("job {} is {} - what it said was shown when it was read back, and is not kept after that",
            id, super::state_word(state)));
        return Ok(());
    }
    if slot_of(ctx, "server").is_some() {
        if let Some(m) = ask(ctx, &[wire::HEAD], 5) { lines(ctx, m.payload_bytes().get(2..).unwrap_or(&[])); }
    }
    follow(ctx, id)
}

/// Show what `server` says as it says it, until `q`, `b` or its end.
fn follow(ctx: &ShellCtx, id: u32) -> Result<(), ShellError> {
    term::println(ctx, "[q] quit   [b] background");
    ctx.quit_shown();
    let (mut from, mut drawn, mut last, mut missed, mut turn) = (0u32, 0u8, Look::default(), 0u32, 0u32);
    let mut headed = false;
    loop {
        let mut key = if ctx.quit.get() { Some(b'q') } else { None };
        while key.is_none() {
            match ctx.try_console_read() {
                Some(b'b' | b'B') => key = Some(b'b'),
                Some(b) if gs::ServiceContext::QUIT_KEYS.contains(&b) => key = Some(b'q'),
                Some(_) => {}
                None => break,
            }
        }
        if key == Some(b'b') {
            unwind_progress(ctx, drawn);
            say_backgrounded(ctx, super::reveal_job(ctx, id));
            return Ok(());
        }
        if key.is_some() {
            unwind_progress(ctx, drawn);
            return stop(ctx, id, &last);
        }
        if turn % ASK_EVERY == 0 {
            let answer = ask(ctx, &look_at(from), 3);
            let Some((l, now, said)) = answer.as_ref().and_then(|m| Look::read(m.payload_bytes())) else {
                if ctx.quit.get() { continue; }
                missed += 1;
                if slot_of(ctx, "server").is_some() && missed < 10 { gs::task::sleep_ms(ctx, KEYS_MS); continue; }
                unwind_progress(ctx, drawn);
                with_row(ctx, id, |r| { r.state = ST_LOST; r.live = false; r.collected = true; });
                end_helper(ctx, "server", "it stopped answering");
                term::println(ctx, "serve: `server` stopped by itself, and nothing is served now - its log says why (`events log`)");
                return Err(ShellError::Unknown);
            };
            missed = 0;
            last = l;
            note(ctx, id, &l);
            if !said.is_empty() || (drawn > 0 && now.is_empty()) { unwind_progress(ctx, drawn); drawn = 0; }
            if l.start > from { term::println(ctx, "... earlier lines are no longer held"); }
            if !headed && !(said.is_empty() && now.is_empty()) { term::println(ctx, wire::COLUMNS); headed = true; }
            lines(ctx, said);
            from = l.start + said.len() as u32;
            // More than one answer carries: the rest at once.
            if from < l.end { continue; }
            if l.state != wire::SERVING {
                over(ctx, id, &l);
                return if l.state == wire::TIME_UP { Ok(()) } else { Err(ShellError::Unknown) };
            }
            // Redrawn in place, once a second: a line longer than the screen could not be taken back.
            if !now.is_empty() && (drawn == 0 || turn % (2 * ASK_EVERY) == 0) {
                unwind_progress(ctx, drawn);
                term::print(ctx, fit::cut(super::str_of(now), (ctx.console_dims().1 as usize).saturating_sub(1)));
                drawn = 1;
            }
        }
        turn = turn.wrapping_add(1);
        gs::task::sleep_ms(ctx, KEYS_MS);
    }
}

/// `q`, and `jobs quit`. `server` only reads, so ending it leaves nothing half done here.
pub(super) fn stop_job(ctx: &ShellCtx, id: u32) -> Result<(), ShellError> {
    let last = ask(ctx, &look_at(u32::MAX), 3).and_then(|m| Look::read(m.payload_bytes()).map(|(l, _, _)| l)).unwrap_or_default();
    stop(ctx, id, &last)
}

fn stop(ctx: &ShellCtx, id: u32, last: &Look) -> Result<(), ShellError> {
    end_helper(ctx, "server", "it was told to stop serving");
    if slot_of(ctx, "server").is_some() {
        term::println(ctx, "serve: `server` could not be ended - it may still be serving; `jobs` says");
        return Err(ShellError::Unknown);
    }
    with_row(ctx, id, |r| { r.state = ST_CANCELLED; r.live = false; r.collected = true; });
    summary(ctx, "stopped", last);
    Ok(())
}

/// It ended by itself, and what it said has been shown.
fn over(ctx: &ShellCtx, id: u32, l: &Look) {
    with_row(ctx, id, |r| r.collected = true);
    end_helper(ctx, "server", "it has finished, and what it said has been read");
    summary(ctx, if l.state == wire::TIME_UP { "the time is up" } else { "the network took the port away" }, l);
}

fn summary(ctx: &ShellCtx, why: &str, l: &Look) {
    let mut t = Words { b: [0; PATH_MAX], n: 0 };
    let _ = write!(t, "{} file{} sent, {}, to {} machine{}", l.files, s(l.files), Size(l.bytes), l.machines, s(l.machines));
    if l.stopped > 0 { let _ = write!(t, "; {} not finished", l.stopped); }
    if l.refused > 0 { let _ = write!(t, "; {} refused", l.refused); }
    term::println_fmt(ctx, format_args!("serve: {} after {} - {}", why, Time(l.secs as u64), super::str_of(&t.b[..t.n])));
}

fn s(n: u32) -> &'static str { if n == 1 { "" } else { "s" } }
