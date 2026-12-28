// SPDX-License-Identifier: Apache-2.0
//! `remote` - lets somebody log in from another machine over SSH, and serves them to `remote-shell`
//! (`backlog/148`, `lib/remotecmd`).
//!
//! It is off until told otherwise, takes no passwords, and listens only while it has a key to trust. It has no
//! authority over the machine: what a session may do is `remote-shell`'s. What it does have is what is typed there, so
//! it does nothing for a sender that could not restart a service itself (`Request::controls`, CLAUDE.md 14.4).
//!
//! One loop and one caller at a time. Everything it waits for, it looks at in turn, so the `remote` command is
//! answered while somebody is logged in.
#![no_std]
#![no_main]
#![deny(unsafe_code)]
#![feature(extern_item_impls)]
#![allow(incomplete_features)]

mod keys;
mod ssh;

use core::fmt::Write;

use godspeed as gs;
use godspeed_remotecmd as wire;
use gs::cap::Cap;
use gs::driver::wait::{Budget, Since};
use gs::ipc::{Message, Request};
use gs::net::{Conn, Listener, Net};
use gs::ServiceContext;
use sunset::{ed25519_dalek::SigningKey, KeyType, SignKey};

use keys::{Key, Keys};
use ssh::{Ssh, Want};

const DIR: &str = "/system/services/remote";
const SETTINGS: &str = "/system/services/remote/settings";
const KEYS: &str = "/system/services/remote/keys";
/// The machine's own key: its 32 secret bytes. Kept, so a caller is not warned of a changed machine at every login.
const HOST: &str = "/system/services/remote/host-key";

/// How often a waiting caller is looked for, and how long to wait between looks when nothing moved in a session.
const ACCEPT_POLL_MS: u64 = 250;
const QUIET_MS: u64 = 15;
/// How long a caller has to log in, and `remote-shell` to come for one who has.
const LOGIN: Budget = Budget::ms(30_000);
const SHELL_COMES: Budget = Budget::ms(20_000);
/// A session nobody has typed in for this long is ended: a machine that vanished leaves no word, and would keep
/// everybody else out.
const IDLE: Budget = Budget::ms(3600_000);

/// How long an unknown key is kept for the operator after they last asked for one (`remote keys wait`, which asks every second).
const ASKING: Budget = Budget::ms(10_000);

struct Settings { on: bool, port: u16 }

/// The shell's `START`, kept until somebody has logged in.
struct Waiting { cap: Cap, since: Since, wait: Budget }

struct Remote<'c> {
    ctx: &'c ServiceContext,
    /// `None` until `fs` has answered.
    set: Option<Settings>,
    keys: Keys,
    host: Option<SignKey>,
    waiting: Option<Waiting>,
    /// The settings or the keys were changed: listen again if that is what they now say.
    changed: bool,
    /// Who is logged in, and since when.
    inside: Option<([u8; 32], Since)>,
    /// When the operator last asked who is calling: until `ASKING` later it listens with no key trusted.
    asking: Option<Since>,
    /// The first unknown key offered since they began. It stays while the question is on their screen.
    offered: Option<[u8; 32]>,
    /// The last key offered that is not trusted.
    refused: Option<[u8; 32]>,
    /// The last reason it could not listen, so it is said once.
    failed: Option<&'static str>,
}

#[allow(unsafe_code)] // the exported entry symbol; see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    gs::trace::as_name(&ctx, "remote");
    let mut r = Remote { ctx: &ctx, set: None, keys: Keys::none(), host: None, waiting: None, changed: false,
                         inside: None, asking: None, offered: None, refused: None, failed: None };
    loop {
        if r.set.is_none() { r.load(); }
        r.changed = false;
        match r.port() {
            None => { let ms = if r.set.is_none() { 1000 } else { 10_000 }; r.idle(ms); }
            Some(port) => {
                let mut net = Net::new(&ctx);
                let got = net.listen(port);
                match got {
                    Ok(mut lis) => { r.failed = None; r.listening(&mut lis, port); let _ = lis.close_held(|req| r.nobody(req)); }
                    Err(e) => {
                        r.say_failed(e.as_str());
                        // `net-stack` may have been restarted: the port and the capability went with the old one.
                        let _ = gs::cap::reacquire(&ctx, "net-stack");
                        r.idle(2000);
                    }
                }
            }
        }
    }
}

impl Remote<'_> {
    /// The port to listen on, when it is on and somebody could log in.
    fn port(&self) -> Option<u16> {
        match &self.set { Some(s) if s.on && (self.keys.len() > 0 || self.asking()) && self.host.is_some() => Some(s.port), _ => None }
    }

    /// Whether the operator is waiting at the machine for somebody to call.
    fn asking(&self) -> bool { self.asking.as_ref().is_some_and(|a| !a.passed(self.ctx, ASKING)) }

    /// Say it on the machine's own screen, over whatever is being typed there: who comes and goes is shown, not only logged.
    fn show(&self, what: core::fmt::Arguments) { gs::io::println_fmt(self.ctx, format_args!("\r\x1b[2Kremote: {}", what)); }

    fn say_failed(&mut self, why: &'static str) {
        if self.failed != Some(why) { self.ctx.log_fmt(format_args!("remote: cannot listen - {}", why)); }
        self.failed = Some(why);
    }

    // ---- its files -----------------------------------------------------------------------------------------------

    /// Read the settings, the keys and the machine's key. Leaves `set` empty when `fs` could not say.
    fn load(&mut self) {
        let ctx = self.ctx;
        let mut fs = gs::fs::Fs::new(ctx).patience_secs(5);
        let mut b = [0u8; keys::FILE_MAX];
        let mut set = Settings { on: false, port: wire::PORT };
        match fs.read_into(SETTINGS, &mut b) {
            Ok(n) => for (i, line) in text(&b[..n]).lines().enumerate() {
                let line = line.split('#').next().unwrap_or("").trim();
                if line.is_empty() { continue; }
                match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                    Some(("on", "yes")) => set.on = true,
                    Some(("on", "no")) => set.on = false,
                    Some(("port", p)) if p.parse::<u16>().is_ok_and(|p| p > 0) => set.port = p.parse().unwrap_or(wire::PORT),
                    _ => ctx.log_fmt(format_args!("remote: settings line {} is not `on = yes`, `on = no` or `port = <number>` - ignored", i + 1)),
                }
            },
            Err(gs::Error::NotFound) => {}
            Err(_) => return,
        }
        match fs.read_into(KEYS, &mut b) {
            Ok(n) => self.keys = Keys::read(text(&b[..n]), |line, why| ctx.log_fmt(format_args!("remote: keys line {} is not used: {}", line, why))),
            Err(gs::Error::NotFound) => self.keys = Keys::none(),
            Err(_) => return,
        }
        let mut seed = [0u8; 32];
        self.host = match fs.read_into(HOST, &mut seed) {
            Ok(32) => Some(SignKey::Ed25519(SigningKey::from_bytes(&seed))),
            // None yet, which is no failure: `on` makes it.
            Ok(_) | Err(gs::Error::NotFound) => None,
            Err(_) => return,
        };
        let on = set.on;
        self.set = Some(set);
        // Turned on in the file and not by `remote on`: the key is made here instead.
        if on { if let Err(why) = self.need_host(&mut fs) { ctx.log_fmt(format_args!("remote: on, and cannot listen - {}", why)); } }
        if let Some(p) = self.port() {
            ctx.log_fmt(format_args!("remote: on, port {}, {} trusted key(s)", p, self.keys.len()));
        }
    }

    fn save_settings(&self, fs: &mut gs::fs::Fs) -> Result<(), gs::Error> {
        let Some(s) = &self.set else { return Err(gs::Error::Unavailable) };
        let mut t = Text::new();
        let _ = writeln!(t, "# `remote on` and `remote off` write this. `remote config edit` opens it.\non = {}\nport = {}", if s.on { "yes" } else { "no" }, s.port);
        fs.create_dir_all(DIR)?;
        fs.write(SETTINGS, t.bytes())
    }

    /// Make the machine's key if there is none. The reason, when it cannot.
    fn need_host(&mut self, fs: &mut gs::fs::Fs) -> Result<(), &'static str> {
        if self.host.is_some() { return Ok(()); }
        if gs::task::random_word().is_none() { return Err("this machine has no hardware source of random numbers, and nothing safe can be made without one"); }
        let Ok(SignKey::Ed25519(ref k)) = SignKey::generate(KeyType::Ed25519, None) else { return Err("the machine's own key could not be made") };
        if fs.create_dir_all(DIR).is_err() || fs.write(HOST, &k.to_bytes()).is_err() { return Err("the machine's own key could not be saved"); }
        self.host = Some(SignKey::Ed25519(k.clone()));
        Ok(())
    }

    // ---- what is asked of it -------------------------------------------------------------------------------------

    /// Answer a `remote` command, keep a `START`, and return the rest, which are the session's.
    fn take(&mut self, req: Request) -> Option<(Message, Cap)> {
        let cap = req.reply?;
        if !req.controls {
            self.ctx.log("remote: refused a request from a sender that does not hold service_control (CLAUDE.md 14.4)");
            let _ = gs::ipc::reply(self.ctx, cap, &Message::from_bytes(&[wire::REFUSED]));
            return None;
        }
        match *req.msg.payload_bytes() {
            [wire::ASK, ref what @ ..] => {
                let mut t = Text::new();
                // The first byte is the outcome, filled in after.
                let _ = t.write_char('\0');
                let ok = self.command(text(what), &mut t);
                t.b[0] = if ok { wire::OPEN } else { wire::REFUSED };
                let _ = gs::ipc::reply(self.ctx, cap, &Message::from_bytes(t.bytes()));
                None
            }
            [wire::START, lo, hi, ..] => {
                let old = self.waiting.replace(Waiting { cap, since: Since::now(self.ctx), wait: Budget::ms(u16::from_le_bytes([lo, hi]) as u64) });
                if let Some(w) = old { gs::cap::remove(self.ctx, w.cap); }
                None
            }
            _ => Some((req.msg, cap)),
        }
    }

    /// Look for a request for up to `ms`, with nobody logged in.
    fn idle(&mut self, ms: u64) {
        if let Some(m) = gs::ipc::recv_within_ms(self.ctx, ms) {
            let req = Request::of(self.ctx, m);
            self.nobody(req);
        }
        if self.waiting.as_ref().is_some_and(|w| w.since.passed(self.ctx, w.wait)) {
            if let Some(w) = self.waiting.take() { let _ = gs::ipc::reply(self.ctx, w.cap, &Message::from_bytes(&[wire::NOT_YET])); }
        }
    }

    /// Take one request while nobody is logged in: one of a session's is of a session that is over.
    fn nobody(&mut self, req: Request) {
        if let Some((_, cap)) = self.take(req) { let _ = gs::ipc::reply(self.ctx, cap, &Message::from_bytes(&[wire::OVER])); }
    }

    fn command(&mut self, line: &str, t: &mut Text) -> bool {
        let ctx = self.ctx;
        let (verb, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let rest = rest.trim();
        if self.set.is_none() { self.load(); }
        let mut fs = gs::fs::Fs::new(ctx).patience_secs(5);
        match (verb, rest) {
            // `key: value` lines, which the shell shows or makes records of.
            ("status", "") => {
                let Some(s) = &self.set else { let _ = write!(t, "its settings cannot be read - is there a formatted disk?"); return false };
                let state = if !s.on { "off" } else if self.host.is_none() || self.keys.len() == 0 { "on, not listening: no key is trusted yet" }
                    else if self.failed.is_some() { "on, not listening: the network is not ready" } else { "on" };
                let _ = writeln!(t, "state: {}\nport: {}\ntrusted keys: {}", state, s.port, self.keys.len());
                match &self.inside {
                    Some((who, since)) => { let _ = writeln!(t, "logged in: {}, for {} s", self.keys.find(who).map_or("a key since removed", |k| k.name()), since.elapsed_ms(ctx) / 1000); }
                    None => { let _ = writeln!(t, "logged in: nobody"); }
                }
                if let Some(SignKey::Ed25519(k)) = &self.host { let _ = writeln!(t, "this machine: {}", keys::fingerprint(&k.verifying_key().to_bytes())); }
                if let Some(raw) = &self.refused { let _ = writeln!(t, "last refused: {}", keys::fingerprint(raw)); }
                true
            }
            ("on", port) => {
                let Some(s) = &mut self.set else { let _ = write!(t, "its settings cannot be read - is there a formatted disk?"); return false };
                if !port.is_empty() {
                    match port.strip_prefix("port ").and_then(|p| p.trim().parse::<u16>().ok()) {
                        Some(p) if p > 0 => s.port = p,
                        _ => { let _ = write!(t, "use `remote on`, or `remote on port <number>`"); return false }
                    }
                }
                s.on = true;
                self.changed = true;
                let port = s.port;
                if let Err(why) = self.need_host(&mut fs) { if let Some(s) = &mut self.set { s.on = false; } let _ = write!(t, "{}", why); return false; }
                if let Err(e) = self.save_settings(&mut fs) { let _ = write!(t, "on until the next reboot: the setting could not be saved ({})", e.as_str()); return false; }
                if self.keys.len() == 0 { let _ = write!(t, "on, and it listens once a key is trusted: `remote keys wait <name>` takes the computer that calls next, `remote keys add <file.pub>` a key file. Ed25519 keys only."); }
                else { let _ = write!(t, "on, port {}, {} trusted key(s)", port, self.keys.len()); }
                true
            }
            ("off", "") => {
                let Some(s) = &mut self.set else { let _ = write!(t, "its settings cannot be read - is there a formatted disk?"); return false };
                s.on = false;
                self.changed = true;
                match self.save_settings(&mut fs) {
                    Ok(()) => { let _ = write!(t, "off, and it stays off after a reboot"); true }
                    Err(e) => { let _ = write!(t, "off until the next reboot: the setting could not be saved ({})", e.as_str()); false }
                }
            }
            ("keys", "") => { for k in self.keys.iter() { let _ = writeln!(t, "{} {}", k.name(), k.fingerprint()); } true }
            ("add", line) => self.trust(&mut fs, line, t),
            // `remote keys wait <name>`: `wait` begins, `offer` asks every second, `approve` ends it.
            ("wait", name) => {
                let Some(s) = &self.set else { let _ = write!(t, "its settings cannot be read - is there a formatted disk?"); return false };
                if !s.on { let _ = write!(t, "it is off - `remote on` first"); return false; }
                if !keys::name_fits(name) { let _ = write!(t, "a name is one word of up to {} plain characters", keys::NAME_MAX); return false; }
                if self.keys.named(name).is_some() { let _ = write!(t, "a key named {} is already trusted", name); return false; }
                let port = s.port;
                if let Err(why) = self.need_host(&mut fs) { let _ = write!(t, "{}", why); return false; }
                (self.asking, self.offered, self.failed) = (Some(Since::now(ctx)), None, None);
                let _ = write!(t, "port: {}", port);
                true
            }
            ("offer", "") => {
                if let Some((who, _)) = &self.inside {
                    let _ = write!(t, "{} is logged in, and one computer is served at a time", self.keys.find(who).map_or("somebody", |k| k.name()));
                    return false;
                }
                if let Some(why) = self.failed { let _ = write!(t, "cannot listen - {}", why); return false; }
                self.asking = Some(Since::now(ctx));
                if let Some(raw) = &self.offered { let _ = write!(t, "{}", keys::fingerprint(raw)); }
                true
            }
            // By fingerprint, so what is trusted is what was on the screen.
            ("approve", what) => {
                let (print, name) = what.split_once(' ').unwrap_or((what, ""));
                let mut line = Text::new();
                match self.offered.take() {
                    Some(raw) if same(print, &raw) && keys::write_line(&raw, name, &mut line).is_ok() => {
                        self.asking = None;
                        self.trust(&mut fs, text(line.bytes()), t)
                    }
                    _ => { let _ = write!(t, "that key is no longer being offered - `remote keys wait` again"); false }
                }
            }
            ("remove", name) => {
                if self.keys.named(name).is_none() { let _ = write!(t, "no trusted key is named {}", name); return false; }
                match rewrite(&mut fs, Some(name), None) {
                    Ok(()) => { let _ = write!(t, "{} is no longer trusted", name); self.again(); true }
                    Err(e) => { let _ = write!(t, "not removed ({})", e.as_str()); false }
                }
            }
            ("reload", "") => { self.again(); let _ = write!(t, "read again"); self.set.is_some() }
            _ => { let _ = write!(t, "not a request this version knows"); false }
        }
    }

    #[inline(never)]
    fn trust(&mut self, fs: &mut gs::fs::Fs, line: &str, t: &mut Text) -> bool {
        match Key::parse(line) {
            Err(why) => { let _ = write!(t, "{}", why); false }
            Ok(k) if self.keys.named(k.name()).is_some() => { let _ = write!(t, "a key named {} is already trusted", k.name()); false }
            Ok(k) if self.keys.find(&k.raw).is_some() => { let _ = write!(t, "that key is already trusted"); false }
            Ok(_) if self.keys.len() == keys::MAX => { let _ = write!(t, "{} keys are trusted, which is the most", keys::MAX); false }
            Ok(k) => match rewrite(fs, None, Some(line)) {
                Ok(()) => { let _ = write!(t, "trusted {}, {}", k.name(), k.fingerprint()); self.again(); true }
                Err(e) => { let _ = write!(t, "not saved ({})", e.as_str()); false }
            },
        }
    }

    /// Read the files again after a change.
    fn again(&mut self) { self.set = None; self.load(); self.changed = true; }

    // ---- callers -------------------------------------------------------------------------------------------------

    /// Wait for callers and serve each, until the settings change or the listener is lost.
    fn listening(&mut self, lis: &mut Listener, port: u16) {
        self.ctx.log_fmt(format_args!("remote: listening on port {}", port));
        while !self.changed && self.port() == Some(port) {
            while let Some(req) = lis.take_held() { self.nobody(req); }
            match lis.accept() {
                Ok(Some(conn)) => self.caller(conn),
                Ok(None) => self.idle(ACCEPT_POLL_MS),
                Err(e) => { self.say_failed(e.as_str()); return; }
            }
        }
    }

    /// Log one caller in and serve them.
    #[inline(never)]
    fn caller(&mut self, mut conn: Conn) {
        let ctx = self.ctx;
        let since = Since::now(ctx);
        let (mut i, mut o) = ([0u8; 4096], [0u8; 4096]);
        let mut ssh = Ssh::new(ctx, &mut i, &mut o);
        let why = loop {
            while let Some(req) = conn.take_held() { self.nobody(req); }
            let Some(host) = &self.host else { break "this machine has no key" };
            match ssh.pump(ctx, &mut conn, host, &self.keys) {
                Err(why) => break why,
                Ok(_) if ssh.want.is_some() => {
                    self.inside = Some((ssh.who, Since::now(ctx)));
                    let name = self.keys.find(&ssh.who).map_or("?", |k| k.name());
                    ctx.log_fmt(format_args!("remote: {} logged in, {} ms after calling", name, since.elapsed_ms(ctx)));
                    if ssh.want == Some(Want::Command) {
                        // One line for the whole visit, with nothing in it that could draw on the screen.
                        let mut c = ssh.command;
                        for b in &mut c[..ssh.command_len] { if !(b' '..=b'~').contains(b) { *b = b'?'; } }
                        self.show(format_args!("{} runs `{}`{}", name, text(&c[..ssh.command_len.min(80)]), if ssh.command_len > 80 { ".." } else { "" }));
                    } else { self.show(format_args!("{} has logged in", name)); }
                    let mut left = Text::new();
                    let _ = write!(left, "{} has left", name);
                    let why = self.session(&mut conn, &mut ssh);
                    if ssh.want == Some(Want::Shell) { self.show(format_args!("{}", text(left.bytes()))); }
                    self.inside = None;
                    break why;
                }
                Ok(busy) => if !busy { self.idle(QUIET_MS); },
            }
            if since.passed(ctx, LOGIN) { break "it did not log in within 30 s"; }
            if self.changed { break "remote was turned off or changed"; }
        };
        if let Some(raw) = ssh.refused.filter(|_| !ssh.authed) {
            self.refused = Some(raw);
            if self.asking() && self.offered.is_none() { self.offered = Some(raw); }
            ctx.log_fmt(format_args!("remote: refused a key that is not trusted, {}", keys::fingerprint(&raw)));
        }
        ctx.log_fmt(format_args!("remote: a caller has gone - {}", why));
        // A command given while it closes is answered too.
        let _ = conn.close_held(|req| self.nobody(req));
    }

    /// Serve one logged-in caller to the shell. Returns why it ended.
    fn session(&mut self, conn: &mut Conn, ssh: &mut Ssh) -> &'static str {
        let ctx = self.ctx;
        let mut out = Out { buf: [0; 2 * wire::WRITE_MAX], at: 0, end: 0, last: 0 };
        // The shell's `KEYS`, kept until something is typed or its wait has passed.
        let mut asked: Option<Waiting> = None;
        let mut keys = [0u8; 5 + wire::KEYS_MAX];
        let mut open = false;
        // The shell has finished: let the last of its output go, then end.
        let mut closing: Option<Since> = None;
        // What it finished with. None when the session was ended from here.
        let mut result: Option<u8> = None;
        let mut typed = Since::now(ctx);
        let since = Since::now(ctx);
        let why = 'session: loop {
            let Some(host) = &self.host else { break "this machine has no key" };
            let mut busy = match ssh.pump(ctx, conn, host, &self.keys) { Ok(b) => b, Err(why) => break why };
            if !out.empty() { let n = ssh.write(out.left()); out.at += n; busy |= n > 0; }
            if self.changed && self.keys.find(&ssh.who).is_none() { break "its key is no longer trusted"; }
            if self.changed && self.port().is_none() && closing.is_none() { closing = Some(Since::now(ctx)); }
            if let Some(c) = &closing {
                if (out.empty() && result.is_none_or(|r| ssh.result(r))) || c.passed(ctx, Budget::ms(5_000)) { break "the session ended"; }
            }
            let ([r0, r1], [c0, c1]) = (ssh.size.0.to_le_bytes(), ssh.size.1.to_le_bytes());
            if !open {
                match self.waiting.take() {
                    Some(w) => {
                        let mut m = [0u8; 5 + wire::COMMAND_MAX];
                        m[..5].copy_from_slice(&[wire::OPEN, r0, r1, c0, c1]);
                        let n = if ssh.want == Some(Want::Command) { ssh.command_len } else { 0 };
                        m[5..5 + n].copy_from_slice(&ssh.command[..n]);
                        open = gs::ipc::reply(ctx, w.cap, &Message::from_bytes(&m[..5 + n])).is_ok();
                    }
                    None if since.passed(ctx, SHELL_COMES) => break "no shell came for it",
                    None => {}
                }
            }
            // A second START: the shell this session was with has gone. The next one gets the next caller.
            if open && self.waiting.is_some() { break "its shell ended"; }
            if let Some(w) = &asked {
                let n = ssh.read(&mut keys[5..]);
                // Waiting for a key that cannot come. A command that only looks for one (no wait) runs on.
                if n == 0 && w.wait != Budget::ms(0) && out.empty() && ssh.input_ended() { break "the caller's input ended"; }
                if n > 0 || w.since.passed(ctx, w.wait) {
                    if n > 0 { typed = Since::now(ctx); }
                    keys[..5].copy_from_slice(&[wire::OPEN, r0, r1, c0, c1]);
                    if let Some(w) = asked.take() { let _ = gs::ipc::reply(ctx, w.cap, &Message::from_bytes(&keys[..5 + n])); }
                    busy = true;
                }
            }
            if typed.passed(ctx, IDLE) { break "nothing was typed for an hour"; }
            // One request, or a short wait for one when nothing else is moving.
            let next = match conn.take_held() {
                Some(r) => Some(r),
                None => match if busy { gs::ipc::try_recv(ctx) } else { gs::ipc::recv_within_ms(ctx, QUIET_MS) } {
                    Some(m) => Some(Request::of(ctx, m)),
                    None => None,
                },
            };
            let Some((msg, cap)) = next.and_then(|r| self.take(r)) else { continue 'session };
            let b = msg.payload_bytes();
            let answer: &[u8] = match (b.first().copied().unwrap_or(0), b.get(1..).unwrap_or(&[])) {
                _ if !open => &[wire::OVER],
                (wire::KEYS, [lo, hi, ..]) => {
                    let w = Waiting { cap, since: Since::now(ctx), wait: Budget::ms(u16::from_le_bytes([*lo, *hi]) as u64) };
                    if let Some(old) = asked.replace(w) { gs::cap::remove(ctx, old.cap); }
                    continue 'session;
                }
                (wire::WRITE, text) if out.empty() => { out.take(text, ssh.terminal); &[wire::OPEN, 1] }
                (wire::WRITE, _) => &[wire::OPEN, 0],
                (wire::DONE, [status, ..]) => { result = Some(*status); closing = Some(Since::now(ctx)); &[wire::OPEN] }
                _ => &[wire::OVER],
            };
            let _ = gs::ipc::reply(ctx, cap, &Message::from_bytes(answer));
        };
        ssh.done();
        // The goodbye, if the caller is still there to hear it.
        for _ in 0..20 {
            let Some(host) = &self.host else { break };
            match ssh.pump(ctx, conn, host, &self.keys) { Ok(true) => {} Ok(false) => gs::task::sleep_ms(ctx, QUIET_MS), Err(_) => break }
        }
        if let Some(w) = asked { let _ = gs::ipc::reply(ctx, w.cap, &Message::from_bytes(&[wire::OVER])); }
        why
    }
}

/// Whether this text is that key's fingerprint.
fn same(print: &str, raw: &[u8; 32]) -> bool {
    let mut t = Text::new();
    write!(t, "{}", keys::fingerprint(raw)).is_ok() && t.bytes() == print.as_bytes()
}

/// Add a line to the file of keys, or take a named key's line out. The rest of the file is kept as it is.
fn rewrite(fs: &mut gs::fs::Fs, without: Option<&str>, add: Option<&str>) -> Result<(), gs::Error> {
    let mut b = [0u8; keys::FILE_MAX];
    let n = match fs.read_into(KEYS, &mut b) { Ok(n) => n, Err(gs::Error::NotFound) => 0, Err(e) => return Err(e) };
    let mut t = Text::new();
    for line in text(&b[..n]).lines() {
        if without.is_some() && Key::parse(line.trim()).is_ok_and(|k| Some(k.name()) == without) { continue; }
        writeln!(t, "{}", line).map_err(|_| gs::Error::InvalidInput)?;
    }
    if let Some(a) = add { writeln!(t, "{}", a.trim()).map_err(|_| gs::Error::InvalidInput)?; }
    if t.n > keys::FILE_MAX { return Err(gs::Error::InvalidInput); }
    fs.create_dir_all(DIR)?;
    fs.write(KEYS, t.bytes())
}

fn text(b: &[u8]) -> &str { core::str::from_utf8(b).unwrap_or("") }

/// An answer or a file being written. One message at the most.
struct Text { b: [u8; 4096], n: usize }
impl Text {
    fn new() -> Text { Text { b: [0; 4096], n: 0 } }
    fn bytes(&self) -> &[u8] { &self.b[..self.n] }
}
impl Write for Text {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let to = self.b.get_mut(self.n..self.n + s.len()).ok_or(core::fmt::Error)?;
        to.copy_from_slice(s.as_bytes());
        self.n += s.len();
        Ok(())
    }
}

/// Output on its way out: what the shell wrote, with each line's end made the two bytes a terminal needs.
struct Out { buf: [u8; 2 * wire::WRITE_MAX], at: usize, end: usize, last: u8 }

impl Out {
    /// Take one write of the shell's. Called only when empty.
    fn take(&mut self, b: &[u8], terminal: bool) {
        (self.at, self.end) = (0, 0);
        for &c in b.iter().take(wire::WRITE_MAX) {
            if terminal && c == b'\n' && self.last != b'\r' { self.buf[self.end] = b'\r'; self.end += 1; }
            self.buf[self.end] = c;
            self.end += 1;
            self.last = c;
        }
    }
    fn left(&self) -> &[u8] { &self.buf[self.at..self.end] }
    fn empty(&self) -> bool { self.at == self.end }
}
