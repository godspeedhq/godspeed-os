// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a driver knows about the MACHINE it is in: its battery, its lid, its fan, how hot it is.
//!
//! # Why this exists
//!
//! `hardware status` shows these on every machine, and knows no driver by name. A driver whose device tells one says so in its contract
//! (`machine_facts = true`, which asks for nothing), and is then asked. So a driver for a laptop nobody here has seen shows up beside
//! the others, and a machine with no such driver shows `N/A`.
//!
//! # What it is, and is not
//!
//! A fact is a name and a value, both text, in one of four [`Part`]s. The driver chooses the words and the unit. A fact it cannot
//! read is left out, never guessed. When it can tell nothing, it answers why, and that is shown too.
//!
//! ```ignore
//! use gs::driver::machine::{self, Facts, Part};
//! loop {
//!     let r = Request::of(&ctx, ipc::recv(&ctx));
//!     let Some(to) = r.reply else { continue };
//!     if machine::asked(&r.msg) {
//!         let mut facts = Facts::new();
//!         facts.say(Part::Cooling, "fan", format_args!("{} rpm", 3568));
//!         let _ = machine::answer(&ctx, to, Ok(&facts));
//!     }
//! }
//! ```

use core::fmt::{self, Write as _};

#[cfg(not(test))]
use crate::{cap::Cap, ipc::{self, Message}, Error};
#[cfg(not(test))]
use godspeed_sdk::service_context::ServiceContext;

/// The question, whole: the payload of the message a driver is asked with.
pub const QUESTION: &[u8] = b"gs machine facts 1";

/// The most text one answer holds: about fifteen facts.
pub const FACTS_MAX: usize = 512;

/// Where a fact is shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    /// `battery`, `voltage`, `charger`.
    Power,
    /// `lid`, `fan`.
    Cooling,
    /// `processor`, `chipset`, and any other place that is measured.
    Temperature,
    /// `screen brightness`, and whatever else is set to something. Memory, disk, network and sound the system tells itself.
    Use,
}

impl Part {
    fn letter(self) -> char { match self { Part::Power => 'P', Part::Cooling => 'C', Part::Temperature => 'T', Part::Use => 'U' } }
    fn of(letter: &str) -> Option<Part> {
        match letter { "P" => Some(Part::Power), "C" => Some(Part::Cooling), "T" => Some(Part::Temperature), "U" => Some(Part::Use), _ => None }
    }
}

/// One driver's facts: a line for each, its part, its name and its value, with a tab between.
pub struct Facts { buf: [u8; FACTS_MAX], n: usize, over: bool }

impl Default for Facts { fn default() -> Self { Self::new() } }

impl Facts {
    pub const fn new() -> Facts { Facts { buf: [0; FACTS_MAX], n: 0, over: false } }

    /// Add a fact. A value is plain ASCII: any other character is sent as `?`. More than an answer holds is not cut short: the answer
    /// then says that instead ([`answer`]).
    pub fn say(&mut self, part: Part, name: &str, value: fmt::Arguments<'_>) {
        let was = self.n;
        let said = self.raw(part.letter() as u8).and_then(|()| self.raw(b'\t')).and_then(|()| Plain(self).write_str(name))
            .and_then(|()| self.raw(b'\t')).and_then(|()| Plain(self).write_fmt(value)).and_then(|()| self.raw(b'\n'));
        if said.is_err() { self.n = was; self.over = true; }
    }

    fn raw(&mut self, b: u8) -> fmt::Result {
        *self.buf.get_mut(self.n).ok_or(fmt::Error)? = b;
        self.n += 1;
        Ok(())
    }

    /// An answer's payload, read. `Err` is the driver's own reason for telling nothing, or this module's for not believing it.
    pub fn read(payload: &[u8]) -> Result<Facts, Why> {
        match payload.split_first() {
            Some((b'!', why)) => Err(Why::of(why)),
            Some((b'=', lines)) if lines.len() <= FACTS_MAX => {
                let mut f = Facts::new();
                f.buf[..lines.len()].copy_from_slice(lines);
                f.n = lines.len();
                // Read whole or not at all. What a driver sends reaches the operator's screen, so a byte that could move the cursor is no fact.
                let whole = f.text().lines().all(|l| fact(l).is_some()) && f.buf[..f.n].iter().all(|&b| matches!(b, b'\t' | b'\n' | 0x20..=0x7E));
                if whole { Ok(f) } else { Err(Why::of(b"its answer is not a list of facts")) }
            }
            _ => Err(Why::of(b"its answer is not a list of facts")),
        }
    }

    fn text(&self) -> &str { core::str::from_utf8(&self.buf[..self.n]).unwrap_or("") }

    /// Each fact, in the order it was said: its part, its name, its value.
    pub fn each(&self) -> impl Iterator<Item = (Part, &str, &str)> { self.text().lines().filter_map(fact) }
}

fn fact(l: &str) -> Option<(Part, &str, &str)> {
    let mut it = l.split('\t');
    let (part, name, value) = (Part::of(it.next()?)?, it.next()?, it.next()?);
    (it.next().is_none() && !name.is_empty() && !value.is_empty()).then_some((part, name, value))
}

/// Text into a fact, with nothing in it that would end the fact or move a cursor.
struct Plain<'a>(&'a mut Facts);

impl fmt::Write for Plain<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        s.chars().try_for_each(|c| self.0.raw(if matches!(c, ' '..='~') { c as u8 } else { b'?' }))
    }
}

/// Why a driver told nothing, as text.
pub struct Why { buf: [u8; 96], n: usize }

impl Why {
    fn of(why: &[u8]) -> Why {
        let mut w = Why { buf: [0; 96], n: why.len().min(96) };
        for (to, &b) in w.buf.iter_mut().zip(why) { *to = if matches!(b, 0x20..=0x7E) { b } else { b'?' }; }
        w
    }
    pub fn as_str(&self) -> &str { core::str::from_utf8(&self.buf[..self.n]).unwrap_or("") }
}

/// Is this message the question?
#[cfg(not(test))]
pub fn asked(msg: &Message) -> bool { msg.payload_bytes() == QUESTION }

/// Answer it: the facts, or why there are none. One that stopped waiting is no failure of the driver's.
#[cfg(not(test))]
pub fn answer(ctx: &ServiceContext, reply: Cap, told: Result<&Facts, &str>) -> Result<(), Error> {
    let mut buf = [0u8; 1 + FACTS_MAX];
    let told = told.and_then(|f| if f.over { Err("it knows more than one answer holds") } else { Ok(f) });
    let (mark, body) = match told { Ok(f) => (b'=', &f.buf[..f.n]), Err(why) => (b'!', why.as_bytes()) };
    let n = body.len().min(FACTS_MAX);
    buf[0] = mark;
    buf[1..1 + n].copy_from_slice(&body[..n]);
    ipc::reply(ctx, reply, &Message::from_bytes(&buf[..1 + n]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn sent(f: &Facts) -> Vec<u8> { let mut v = std::vec![b'=']; v.extend_from_slice(&f.buf[..f.n]); v }

    #[test]
    fn what_is_said_is_read_back() {
        let mut f = Facts::new();
        f.say(Part::Power, "battery", format_args!("{}%, full", 100));
        f.say(Part::Temperature, "chipset", format_args!("59.0 C"));
        f.say(Part::Use, "screen brightness", format_args!("15 of 15"));
        let got = Facts::read(&sent(&f)).ok().unwrap();
        let v: Vec<_> = got.each().collect();
        assert_eq!(v, [(Part::Power, "battery", "100%, full"), (Part::Temperature, "chipset", "59.0 C"), (Part::Use, "screen brightness", "15 of 15")]);
    }

    #[test]
    fn a_value_cannot_end_its_fact_or_move_the_cursor() {
        let mut f = Facts::new();
        f.say(Part::Cooling, "fan", format_args!("1\n2\t3\x1b[2J"));
        assert_eq!(f.each().next(), Some((Part::Cooling, "fan", "1?2?3?[2J")));
        assert!(Facts::read(b"=C\tfan\t\x1b[2J\n").is_err());
    }

    #[test]
    fn a_reason_is_read_as_one_and_anything_else_is_refused() {
        assert_eq!(Facts::read(b"!the chip does not answer").err().unwrap().as_str(), "the chip does not answer");
        for bad in [&b""[..], b"hello", b"=X\tfan\t1\n", b"=C\tfan\n", b"=C\t\t1\n", b"=C\tfan\t\n", b"=C\ta\tb\tc\n"] {
            assert!(Facts::read(bad).is_err(), "{:?}", bad);
        }
        assert_eq!(Facts::read(b"=").ok().unwrap().each().count(), 0);
    }

    #[test]
    fn too_much_is_said_and_never_cut() {
        let mut f = Facts::new();
        for _ in 0..200 { f.say(Part::Cooling, "fan", format_args!("3568 rpm")); }
        assert!(f.over && f.each().all(|(_, n, v)| n == "fan" && v == "3568 rpm"));
    }
}
