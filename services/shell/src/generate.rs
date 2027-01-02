// SPDX-License-Identifier: Apache-2.0
//! `generate <size> [zero | random [seed <n>]] to <file> [overwrite] [check]` and `generate check <file> [seed <n>]`: a file of a
//! known size and known bytes, and whether it still holds them (`utilities/72_generate.md`). The bytes are `pattern.rs`.

use super::pattern::{self, Fill, Line, Wrong};
use super::{fit, fmt_into, fs_no_answer, fs_stat_r, gs, human_bytes, resolve_or_err, sh_delete, str_of, term, unwind_progress, Cwd, FixedStr,
            ShellCtx, ShellError, Table, Value, IO_CHUNK, PATH_MAX, WRITE_TRIES};
use gs::driver::wait;

const USAGE: &str = "usage: generate <size> [zero | random [seed <number>]] to <file> [overwrite] [check] | generate check <file> [seed <number>]";
/// `fs` is waited for this long when it stops answering, before the file is given up.
const FS_BACK_SECS: i64 = 30;
/// How often one piece is offered to an `fs` that is there and does not take it.
const PIECE_TRIES: u32 = 4;

pub(super) fn cmd(ctx: &ShellCtx, cwd: &Cwd, words: &[&str]) -> Result<(), ShellError> {
    match understood(ctx, words)? {
        Line::Make { size, fill, file, overwrite, check: then_check } => {
            let fill = fill.unwrap_or_else(|| Fill::Random(pattern::seed_from(wait::ticks(ctx) ^ ((gs::task::epoch_secs_monotonic(ctx) as u64) << 32))));
            let mut pbuf = [0u8; PATH_MAX];
            let path = resolve_or_err(ctx, cwd, file, &mut pbuf).ok_or(ShellError::Unknown)?;
            if !make(ctx, path, size, fill, overwrite)? || !then_check { return Ok(()); }
            show(ctx, path, &check(ctx, path, Wanted::Made(size, fill))?)
        }
        Line::Check { file, seed } => {
            let mut pbuf = [0u8; PATH_MAX];
            let path = resolve_or_err(ctx, cwd, file, &mut pbuf).ok_or(ShellError::Unknown)?;
            show(ctx, path, &check(ctx, path, Wanted::Seed(seed))?)
        }
    }
}

fn understood<'a>(ctx: &ShellCtx, words: &[&'a str]) -> Result<Line<'a>, ShellError> {
    pattern::line(words).map_err(|why| {
        term::println(ctx, match why {
            Wrong::Line => USAGE,
            Wrong::Size => "generate: a size is a whole number of bytes, or one with KiB, MiB, GiB, TiB (1024 times each) or KB, MB, GB, TB (1000)",
            Wrong::TooLarge => "generate: that size is larger than any file can be",
            Wrong::Seed => "generate: a seed is a whole number, up to 18446744073709551615",
        });
        ShellError::Unknown
    })
}

/// What a file is full of, in words.
fn named(fill: Fill) -> FixedStr<40> {
    use core::fmt::Write as _;
    let mut s = FixedStr::<40>::new();
    let _ = match fill {
        Fill::Pattern => write!(s, "pattern"),
        Fill::Random(seed) => write!(s, "random seed {}", seed),
        Fill::Zero => write!(s, "zeros"),
    };
    s
}

fn bytes(n: u64) -> FixedStr<40> {
    let mut s = FixedStr::<40>::new();
    let _ = human_bytes(&mut s, n);
    s
}

/// The bar, two lines, drawn again once a second.
pub(super) struct Bar { what: &'static str, size: u64, began: i64, drawn: i64, up: bool }

impl Bar {
    pub(super) fn new(ctx: &ShellCtx, what: &'static str, size: u64) -> Bar {
        let now = gs::task::epoch_secs_monotonic(ctx);
        Bar { what, size, began: now, drawn: now, up: false }
    }
    pub(super) fn at(&mut self, ctx: &ShellCtx, done: u64) {
        let now = gs::task::epoch_secs_monotonic(ctx);
        if now == self.drawn || self.size == 0 { return; }
        self.drawn = now;
        self.clear(ctx);
        self.up = true;
        let secs = (now - self.began).max(1) as u64;
        // In KiB, so that no size overflows.
        let (got, all) = (done >> 10, (self.size >> 10).max(1));
        let rate = done / secs;
        let left = (self.size - done) / rate.max(1);
        let clip = match ctx.console_dims() { (_, 0) => usize::MAX, (_, c) => (c as usize).saturating_sub(1) };
        let mut tbuf = [0u8; 512];
        let text = fmt_into(&mut tbuf, format_args!("  {}  {}%  {} of {}  {}/s  about {} min {} s left   [q] quit", self.what,
            got.min(all) * 100 / all, bytes(done).as_str(), bytes(self.size).as_str(), bytes(rate).as_str(), left / 60, left % 60));
        term::print(ctx, fit::cut(text, clip));
        term::print(ctx, "\r\n");
        let mut row = [0u8; 192];
        term::print(ctx, fit::bar_line((got.min(all) * 1000 / all) as usize, 1000, if clip == usize::MAX { 60 } else { clip }, &mut row));
        ctx.quit_shown();
    }
    pub(super) fn clear(&mut self, ctx: &ShellCtx) {
        if core::mem::replace(&mut self.up, false) { unwind_progress(ctx, 2); }
    }
}

/// Why a file was not finished.
enum Stop {
    /// `[q]`.
    Quit,
    /// `fs` said why, or did not answer.
    Refused(FixedStr<96>),
    /// Accepted, and then lost by the disk or by an `fs` that died, every time it was tried.
    Lost,
}

fn refused(why: &str) -> Stop {
    use core::fmt::Write as _;
    let mut s = FixedStr::<96>::new();
    let _ = s.write_str(why);
    Stop::Refused(s)
}

/// Whether the file was made: false is a `q`, which is no failure and leaves no file.
#[inline(never)]
fn make(ctx: &ShellCtx, path: &[u8], size: u64, fill: Fill, overwrite: bool) -> Result<bool, ShellError> {
    match fs_stat_r(ctx, path) {
        Ok(st) if st.is_dir => {
            term::println_fmt(ctx, format_args!("generate: {} is a folder", str_of(path)));
            return Err(ShellError::Unknown);
        }
        Ok(_) if !overwrite => {
            term::println_fmt(ctx, format_args!("generate: {} already exists - end the line with `overwrite` to replace it, or name another file", str_of(path)));
            return Err(ShellError::Unknown);
        }
        Ok(_) | Err(gs::Error::NotFound) => {}
        Err(gs::Error::NoFilesystem) => {
            term::println(ctx, "no drive is in use - `drives` lists them");
            return Err(ShellError::Unknown);
        }
        Err(_) => { fs_no_answer(ctx, "generate"); return Err(ShellError::Unknown); }
    }
    let began = wait::ticks(ctx);
    let mut bar = Bar::new(ctx, "writing", size);
    // Once this holds, what is at `path` is this command's, and may be deleted if it is not finished.
    let (mut done, mut ours) = (0u64, false);
    let mut end = Err(Stop::Lost);
    for again in 0..WRITE_TRIES {
        if again > 0 {
            bar.clear(ctx);
            term::println(ctx, "generate: part of it was lost on its way to the disk - writing it again from the beginning");
        }
        end = pass(ctx, path, size, fill, overwrite, &mut bar, &mut done, &mut ours);
        if !matches!(end, Err(Stop::Lost)) { break; }
    }
    bar.clear(ctx);
    let ms = (wait::ticks(ctx).wrapping_sub(began) / (wait::ticks_per_10ms(ctx) / 10).max(1)).max(1);
    let Err(stop) = end else {
        term::println_fmt(ctx, format_args!("  wrote     {}", str_of(path)));
        term::println_fmt(ctx, format_args!("  contents  {}", named(fill).as_str()));
        term::println_fmt(ctx, format_args!("  size      {} ({} bytes), all written", bytes(size).as_str(), size));
        let rate = (size as u128 * 1000 / ms as u128) as u64;
        term::println_fmt(ctx, format_args!("  time      {}.{} s   {}/s", ms / 1000, ms % 1000 / 100, bytes(rate).as_str()));
        return Ok(true);
    };
    let quit = matches!(stop, Stop::Quit);
    let why = match &stop {
        Stop::Quit => "stopped",
        Stop::Refused(why) => why.as_str(),
        Stop::Lost => "the disk took it and did not keep it, each time",
    };
    term::println_fmt(ctx, format_args!("generate: {} - {} of {} bytes were accepted for {}", why, done, size, str_of(path)));
    if ours {
        // The person's `q` ended the writing. The delete after it is a request of its own, and may be quit too.
        ctx.quit.set(false);
        term::println(ctx, if sh_delete(ctx, path) { "generate: the unfinished file was deleted" }
            else { "generate: the UNFINISHED FILE could not be deleted - it has its full size and is not whole, so delete it" });
        ctx.quit.set(quit);
    } else if overwrite {
        term::println(ctx, "generate: look at the file with `dir` before trusting it - it was to be replaced");
    }
    if quit { Ok(false) } else { Err(ShellError::Unknown) }
}

/// The file once, from its first byte to the disk's word that it is kept. `done` is what was accepted, and `ours` whether
/// the file there is this one.
#[inline(never)]
fn pass(ctx: &ShellCtx, path: &[u8], size: u64, fill: Fill, overwrite: bool, bar: &mut Bar, done: &mut u64, ours: &mut bool) -> Result<(), Stop> {
    let mut g = ctx.fs();
    let mut piece = [0u8; IO_CHUNK];
    let r = (|| {
        *done = 0;
        let mark = g.mark().map_err(|e| failed(e, ""))?;
        if let Err(e) = g.create_sized(path, size) {
            let unanswered = matches!(e, gs::Error::PeerDied | gs::Error::OutcomeUnknown | gs::Error::Unreachable | gs::Error::Busy);
            // There may be a file now. Nothing was there before, so it is this one - unless an old one was to be replaced: then
            // it may be the old one still, and that is not this command's to delete.
            *ours |= !overwrite && (unanswered || e == gs::Error::Cancelled);
            if !unanswered { return Err(failed(e, g.reason())); }
            back(ctx, &mut g)?;
            return Err(Stop::Lost);
        }
        *ours = true;
        let mut asked = 0u32;
        while *done < size {
            let n = (size - *done).min(IO_CHUNK as u64) as usize;
            fill.write(*done, &mut piece[..n]);
            match g.write_at(path, *done, &piece[..n]) {
                Ok(()) => { *done += n as u64; asked = 0; bar.at(ctx, *done); }
                // `fs` died or was slow. The same bytes to the same place twice do no harm, so it is asked again - if it
                // is the same `fs`. Another one never knew what the first had not put on the disk.
                Err(gs::Error::PeerDied | gs::Error::OutcomeUnknown | gs::Error::Unreachable | gs::Error::Busy) => {
                    if back(ctx, &mut g)? != mark { return Err(Stop::Lost); }
                    asked += 1;
                    if asked == PIECE_TRIES { return Err(refused("fs answers and does not take the next piece")); }
                }
                Err(e) => return Err(failed(e, g.reason())),
            }
        }
        g.settle(mark).map_err(|e| failed(e, ""))
    })();
    ctx.fs_tag.set(g.tag());
    r
}

fn failed(e: gs::Error, reason: &str) -> Stop {
    match e {
        gs::Error::NotFound => refused("there is no such folder"),
        gs::Error::Cancelled => Stop::Quit,
        gs::Error::Lost => Stop::Lost,
        e if reason.is_empty() => refused(e.as_str()),
        _ => refused(reason),
    }
}

/// Wait for `fs` to answer again: where the volume stands now.
fn back(ctx: &ShellCtx, g: &mut gs::fs::Fs<'_>) -> Result<gs::fs::Mark, Stop> {
    let began = gs::task::epoch_secs_monotonic(ctx);
    loop {
        let _ = gs::cap::reacquire(ctx, "fs");
        match g.mark() {
            Ok(m) => return Ok(m),
            Err(gs::Error::Cancelled) => return Err(Stop::Quit),
            Err(e) if gs::task::epoch_secs_monotonic(ctx) - began >= FS_BACK_SECS => return Err(failed(e, "")),
            Err(_) => gs::task::sleep_ms(ctx, 200),
        }
    }
}

/// What `generate check` found.
struct Verdict { size: u64, fill: Option<Fill>, found: Found }
enum Found {
    Good,
    /// The first byte that is wrong.
    Damaged(u64),
    /// The filesystem would not give the piece that begins here.
    Unreadable(u64),
    /// Not one of ours, or of another seed.
    Unknown,
}

/// What a file is held against.
#[derive(Clone, Copy)]
enum Wanted {
    /// The words of `generate check`: the size is the file's own, and without a seed it may be the pattern or zeros.
    Seed(Option<u64>),
    /// What was just written, and nothing else: a pattern that reads back as zeros, or a file of another size, is damaged.
    Made(u64, Fill),
}

#[inline(never)]
fn check(ctx: &ShellCtx, path: &[u8], wanted: Wanted) -> Result<Verdict, ShellError> {
    let size = match fs_stat_r(ctx, path) {
        Ok(st) if !st.is_dir => st.size,
        Ok(_) => { term::println_fmt(ctx, format_args!("generate: {} is a folder", str_of(path))); return Err(ShellError::Unknown); }
        Err(gs::Error::NotFound) => { term::println_fmt(ctx, format_args!("generate: {} is not here", str_of(path))); return Err(ShellError::FileNotFound); }
        Err(_) => { fs_no_answer(ctx, "generate"); return Err(ShellError::Unknown); }
    };
    let (mut fill, made) = match wanted {
        Wanted::Seed(Some(s)) => (Fill::Random(s), false),
        Wanted::Seed(None) => (Fill::Pattern, false),
        Wanted::Made(all, fill) => {
            if all != size {
                term::println_fmt(ctx, format_args!("  damaged   {}   it has {} bytes, and {} were written", str_of(path), size, all));
                return Err(ShellError::Unknown);
            }
            (fill, true)
        }
    };
    let mut g = ctx.fs();
    let mut bar = Bar::new(ctx, "checking", size);
    let mut piece = [0u8; IO_CHUNK];
    let mut at = 0u64;
    let found = loop {
        if at == size { break Ok(Found::Good); }
        let want = (size - at).min(IO_CHUNK as u64) as usize;
        let n = match g.read_at(path, at, &mut piece[..want]) {
            Ok(0) => break Ok(Found::Unreadable(at)),
            Ok(n) => n,
            Err(gs::Error::Cancelled) => break Err(()),
            Err(_) => break Ok(Found::Unreadable(at)),
        };
        let data = &piece[..n];
        if at == 0 && !made && !fill.resembles(data) {
            if matches!(wanted, Wanted::Seed(Some(_))) || !Fill::Zero.resembles(data) { break Ok(Found::Unknown); }
            fill = Fill::Zero;
        }
        if let Some(i) = fill.first_wrong(at, data) { break Ok(Found::Damaged(at + i as u64)); }
        at += n as u64;
        bar.at(ctx, at);
    };
    ctx.fs_tag.set(g.tag());
    bar.clear(ctx);
    match found {
        Ok(found) => Ok(Verdict { size, fill: (!matches!(found, Found::Unknown)).then_some(fill), found }),
        Err(()) => { term::println_fmt(ctx, format_args!("generate: stopped - the first {} of {} bytes are good", at, size)); Err(ShellError::Unknown) }
    }
}

fn show(ctx: &ShellCtx, path: &[u8], v: &Verdict) -> Result<(), ShellError> {
    let p = str_of(path);
    match v.found {
        Found::Good => {
            term::println_fmt(ctx, format_args!("  good      {}   {} ({} bytes), {}, every byte as it was written", p, bytes(v.size).as_str(), v.size,
                v.fill.map_or(FixedStr::new(), named).as_str()));
            return Ok(());
        }
        Found::Damaged(at) => term::println_fmt(ctx, format_args!("  damaged   {}   first wrong byte at {} of {}, {}", p, at, v.size, v.fill.map_or(FixedStr::new(), named).as_str())),
        Found::Unreadable(at) => term::println_fmt(ctx, format_args!("  damaged   {}   the filesystem could not read it at {} of {}", p, at, v.size)),
        Found::Unknown => term::println_fmt(ctx, format_args!("  unknown   {}   not what `generate` writes with these words - a random file needs the seed it was made with", p)),
    }
    Err(ShellError::Unknown)
}

/// `generate check <file> [seed <n>] | ...`: the same answer, as one record.
#[inline(never)]
pub(super) fn table(ctx: &ShellCtx, cwd: &Cwd, arg: &str) -> Option<Table> {
    let mut words = [""; 6];
    let mut n = 0usize;
    for w in arg.split_whitespace() {
        // One too many is kept as too many: the line is refused by its length.
        if n < words.len() { words[n] = w; n += 1; }
    }
    let Line::Check { file, seed } = understood(ctx, &words[..n]).ok()? else { return None };
    let mut pbuf = [0u8; PATH_MAX];
    let path = resolve_or_err(ctx, cwd, file, &mut pbuf)?;
    let v = check(ctx, path, Wanted::Seed(seed)).ok()?;
    let (word, at) = match v.found {
        Found::Good => ("good", Value::Empty),
        Found::Damaged(at) => ("damaged", Value::Int(at)),
        Found::Unreadable(at) => ("unreadable", Value::Int(at)),
        Found::Unknown => ("unknown", Value::Empty),
    };
    let mut t = Table::new(&["path", "size", "contents", "result", "wrong_at"]);
    let (p, c, r) = (t.intern(path), t.intern(v.fill.map_or(FixedStr::new(), named).as_str().as_bytes()), t.intern(word.as_bytes()));
    t.add_row(&[p, Value::Int(v.size), c, r, at]);
    Some(t)
}
