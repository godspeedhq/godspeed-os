// SPDX-License-Identifier: Apache-2.0
//! One caller's SSH connection: the library (`sunset`) speaks the protocol and touches no device, and this moves its
//! bytes to and from the network (`backlog/148`).
//!
//! No passwords. The key exchange is X25519 with ML-KEM-768, the keys are Ed25519 and the cipher ChaCha20-Poly1305.

use godspeed as gs;
use godspeed_remotecmd as wire;
use gs::driver::wait::{Budget, Since};
use gs::net::Conn;
use gs::ServiceContext;
use sunset::{ChanData, ChanFail, ChanHandle, Event, PubKey, Runner, ServEvent, Server, SignKey};

use crate::keys::Keys;

/// The library's hook for random bytes: the machine's own source, or a refusal. Nothing weaker stands in.
#[getrandom::implementation::fill_uninit]
fn from_hardware(dest: &mut [core::mem::MaybeUninit<u8>]) -> Result<(), getrandom::Error> {
    for c in dest.chunks_mut(4) {
        let w = gs::task::random_word().ok_or(getrandom::Error::UNSUPPORTED)?.to_le_bytes();
        for (d, b) in c.iter_mut().zip(w) { d.write(b); }
    }
    Ok(())
}

/// How often a quiet connection is asked whether the other end has gone.
const GONE_POLL_MS: u64 = 500;
/// A caller that takes none of the output waiting for it for this long has gone.
const STALLED: Budget = Budget::ms(60_000);
/// The largest piece given to the network at once.
const PIECE: usize = 1024;

/// What a logged-in caller asked for.
#[derive(Clone, Copy, PartialEq)]
pub enum Want { Shell, Command }

pub struct Ssh<'a> {
    run: Runner<'a, Server>,
    chan: Option<ChanHandle>,
    /// Bytes from the network the library has not taken yet.
    inb: [u8; PIECE],
    have: usize,
    pub want: Option<Want>,
    /// Whether the caller has a terminal, which needs each line's end as two bytes.
    pub terminal: bool,
    /// Rows and columns of that terminal, as it is now.
    pub size: (u16, u16),
    pub command: [u8; wire::COMMAND_MAX],
    pub command_len: usize,
    /// The last trusted key offered: the one a login was made with, once `authed`.
    pub who: [u8; 32],
    pub authed: bool,
    /// Keys offered that are not trusted, and the last of them.
    pub refused: Option<[u8; 32]>,
    over: bool,
    asked: Since,
    /// When output last moved, or there was none waiting.
    moved: Since,
}

/// A terminal that gives no size, or one nothing can be drawn in, leaves it as it was.
fn fit(size: &mut (u16, u16), rows: u32, cols: u32) {
    if let (Ok(r @ 5..), Ok(c @ 20..)) = (u16::try_from(rows), u16::try_from(cols)) { *size = (r, c); }
}

impl<'a> Ssh<'a> {
    pub fn new(ctx: &ServiceContext, i: &'a mut [u8], o: &'a mut [u8]) -> Self {
        Ssh { run: Runner::new_server(i, o), chan: None, inb: [0; PIECE], have: 0, want: None, terminal: false, size: (24, 80),
              command: [0; wire::COMMAND_MAX], command_len: 0, who: [0; 32], authed: false, refused: None, over: false,
              asked: Since::now(ctx), moved: Since::now(ctx) }
    }

    fn step(&mut self, host: &SignKey, keys: &Keys) -> Result<(), sunset::Error> {
        // Bounded: one call answers what one read of the network can ask.
        for _ in 0..64 {
            match self.run.progress()? {
                Event::None => break,
                Event::Serv(ServEvent::Hostkeys(h)) => h.hostkeys(&[host])?,
                Event::Serv(ServEvent::FirstAuth(mut a)) => { a.set_auth_methods(false, true)?; a.reject()? }
                Event::Serv(ServEvent::PasswordAuth(a)) => a.reject()?,
                Event::Serv(ServEvent::PubkeyAuth(a)) => {
                    let raw = match a.pubkey()? { PubKey::Ed25519(k) => Some(k.key.0), _ => None };
                    match raw {
                        Some(r) if keys.find(&r).is_some() => { self.who = r; a.allow()? }
                        r => { if r.is_some() { self.refused = r; } a.reject()? }
                    }
                }
                Event::Serv(ServEvent::Authenticated) => self.authed = true,
                Event::Serv(ServEvent::OpenSession(s)) => {
                    if self.chan.is_none() { self.chan = Some(s.accept()?) } else { s.reject(ChanFail::SSH_OPEN_RESOURCE_SHORTAGE)? }
                }
                Event::Serv(ServEvent::SessionPty(p)) => { self.terminal = true; let s = p.size()?; fit(&mut self.size, s.rows, s.cols); p.succeed()? }
                Event::Serv(ServEvent::SessionWinChange(w)) => { let s = w.size()?; fit(&mut self.size, s.rows, s.cols) }
                Event::Serv(ServEvent::SessionShell(s)) => {
                    if self.want.is_none() { self.want = Some(Want::Shell); s.succeed()? } else { s.fail()? }
                }
                Event::Serv(ServEvent::SessionExec(e)) => {
                    let n = match e.command() {
                        Ok(c) if self.want.is_none() && c.len() <= self.command.len() => {
                            self.command[..c.len()].copy_from_slice(c.as_bytes());
                            Some(c.len())
                        }
                        _ => None,
                    };
                    match n { Some(n) => { self.command_len = n; self.want = Some(Want::Command); e.succeed()? } None => e.fail()? }
                }
                Event::Serv(ServEvent::SessionSubsystem(e)) => e.fail()?,
                Event::Serv(ServEvent::SessionEnv(e)) => e.fail()?,
                Event::Serv(ServEvent::Defunct) => { self.over = true; break }
                _ => {}
            }
        }
        Ok(())
    }

    /// Move the connection on. `Ok(true)` when something moved, so there may be more at once; `Err` says why it is over.
    pub fn pump(&mut self, ctx: &ServiceContext, conn: &mut Conn, host: &SignKey, keys: &Keys) -> Result<bool, &'static str> {
        let mut busy = false;
        if self.step(host, keys).is_err() { return Err("the SSH exchange failed"); }
        loop {
            let out = self.run.output_buf();
            if out.is_empty() { self.moved = Since::now(ctx); break; }
            let n = conn.send(&out[..out.len().min(PIECE)]).map_err(|_| "the connection was lost")?;
            if n == 0 {
                if self.moved.passed(ctx, STALLED) { return Err("the caller stopped taking output"); }
                break;
            }
            self.moved = Since::now(ctx);
            self.run.consume_output(n);
            busy = true;
        }
        if self.over { return Err("the caller left"); }
        if self.have < self.inb.len() {
            let n = conn.recv(&mut self.inb[self.have..]).map_err(|_| "the connection was lost")?;
            self.have += n;
            if n == 0 && self.have == 0 && self.asked.passed(ctx, Budget::ms(GONE_POLL_MS)) {
                self.asked = Since::now(ctx);
                if conn.peer_done() != Ok(false) { return Err("the caller left"); }
            }
        }
        if self.have > 0 {
            let n = self.run.input(&self.inb[..self.have]).map_err(|_| "the SSH exchange failed")?;
            self.inb.copy_within(n..self.have, 0);
            self.have -= n;
            busy |= n > 0;
            if self.step(host, keys).is_err() { return Err("the SSH exchange failed"); }
        }
        if let Some(c) = &self.chan {
            if self.run.is_channel_closed(c) { return Err("the caller left"); }
        }
        Ok(busy)
    }

    /// Give the caller output. Returns how much was taken.
    pub fn write(&mut self, b: &[u8]) -> usize {
        match &self.chan { Some(c) => self.run.write_channel(c, ChanData::Normal, b).unwrap_or(0), None => 0 }
    }

    /// What the caller has typed.
    pub fn read(&mut self, b: &mut [u8]) -> usize {
        match &self.chan { Some(c) => self.run.read_channel(c, ChanData::Normal, b).unwrap_or(0), None => 0 }
    }

    /// Whether the caller has closed their input and all of it has been read.
    pub fn input_ended(&self) -> bool {
        self.chan.as_ref().is_some_and(|c| self.run.is_channel_eof(c)) && self.run.read_channel_ready().is_none()
    }

    /// Give the caller the result. `false` when there was no room yet.
    pub fn result(&mut self, status: u8) -> bool {
        match &self.chan { Some(c) => self.run.channel_exit_status(c, status as u32).is_ok(), None => true }
    }

    /// End the caller's session from this side.
    pub fn done(&mut self) {
        if let Some(c) = self.chan.take() { let _ = self.run.channel_done(c); }
    }
}
