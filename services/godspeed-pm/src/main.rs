// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK's audited ABI. `deny` rather
// than `forbid` for exactly one reason: the exported `service_main` symbol needs `#[allow(unsafe_code)]`.
#![deny(unsafe_code)]
//! `godspeed` - the native package manager (`docs/developer-services-design.md` 10, `utilities/61_godspeed.md`).
//!
//! A FOREGROUND PROGRAM FOR ONE COMMAND, shaped like `ask`: the shell starts it wired to send to the
//! shell, hands it the command line and an end-of-stream byte, reads the answer back as one record table,
//! and ends it. Nothing of it stays running and nothing restarts it.
//!
//! What it can do in this first version, and no more:
//! - `godspeed registry` - the registries this machine knows, the one in use, and every problem in the
//!   settings file by its line. `registry add` and `registry use` check what they are given and print the
//!   line to put in the file. Exactly one is in use, so a package is never found in two places and there is
//!   no priority to decide (`utilities/61_godspeed.md` 2).
//! - `godspeed config` - every plain setting, its value, and whether it came from the file or the
//!   default; `godspeed config <key>` one of them; `godspeed config set <key> <value>` checked, and its line
//!   printed. The file (`/system/services/godspeed/config`) is written once, on first start, from the shipped
//!   registries and every default, so it always shows what is in effect (10.8); after that it is the
//!   operator's, and this program only reads it (backlog/fixed/114).
//! - `godspeed check` - reach the registry in use over TLS, verified to the roots in `tls-roots`, and
//!   say what it answered. Each step is a row, and a failure says which step and why.
//! - `godspeed search <word>`, `godspeed info <publisher/name>`, `godspeed fetch <publisher/name>[@version]`,
//!   `godspeed list available | fetched | installed` and `godspeed remove <publisher/name>[@version]` - the
//!   packages the registry's signed metadata vouches for, verified on this machine by the shared crate's own
//!   checks, and a verified copy FETCHED to `/system/packages/` (`packages.rs`, `chain.rs`). A list answers
//!   with its packages only; an empty one is no rows, not a failure.
//! - `godspeed install <publisher/name>[@version]` and `uninstall` - a fetched package started by the supervisor,
//!   at once and at every boot, with the send peers the operator approved of those its contract requests and no
//!   privilege (`install.rs`; `docs/developer-services-design.md` 12). The supervisor checks the copy from the
//!   disk again, by the same code, before it starts it.

#![no_std]
#![no_main]

mod chain;
mod check;
mod install;
mod keys;
mod config;
mod conn;
mod default_root;
mod download;
mod upload;
mod http;
mod https;
mod meta;
mod packages;
#[cfg(development)]
mod replace;
mod source;
mod speed;
mod speed_lines;
mod toml_lines;

use core::fmt::Write as _;

use godspeed::{self as gs, ipc::Message, record::{RecordSink, Table, Value}, task::ClockSource, ServiceContext};
use godspeed_tls::{CertProblem, TlsError};

use config::Bad;

/// End of a stream, as every pipe stage uses it.
const EOT: u8 = 0x04;
/// The longest command line taken.
const COMMAND_MAX: usize = 512;
/// The most roots read from `tls-roots`, and the largest one. A root certificate is under 2 KiB.
pub(crate) const MAX_ROOTS: usize = 8;
const ROOT_MAX: usize = 2048;

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    gs::trace::as_name(&ctx, "godspeed-pm");
    let mut line = [0u8; COMMAND_MAX];
    let len = read_command(&ctx, &mut line);
    let text = core::str::from_utf8(&line[..len]).unwrap_or("");
    let mut words = text.split_whitespace();
    let mut r = Rows::new(&["item", "value", "note"]);
    // NO FILESYSTEM: the settings, what is fetched and what is installed all live on the disk, so there is nothing
    // to do until it has one. Said first, as what to do, not as the error's name.
    if let Err(gs::Error::NoFilesystem) = gs::fs::Fs::new(&ctx).exists(config::PATH) {
        r.fail("filesystem", "none", if text.starts_with("speed") {
            "no drive is in use - `drives` lists them: the speed targets and the trusted roots are kept on the disk"
        } else {
            "no drive is in use - `drives` lists them: packages and their trust are kept on the disk"
        });
        r.send(&ctx);
        gs::ipc::park(&ctx);
    }
    match (words.next(), words.next()) {
        (Some("config"), None) => config_show(&ctx, None, &mut r),
        (Some("config"), Some(key)) => match words.next() {
            None => config_show(&ctx, Some(key), &mut r),
            Some(_) => r.fail("usage", "godspeed config [<key>]", "one key"),
        },
        (Some("registry"), None) => registry_list(&ctx, &mut r),
        // A registry is a line of the file, the operator's to change with `edit` (backlog/fixed/114, backlog/fixed/115).
        (Some("registry"), Some(_)) => r.fail("usage", "godspeed registry",
                                              cell(format_args!("the registries are lines of {}: change them with `edit`", config::PATH)).as_str()),
        (Some("check"), None) => check(&ctx, &mut r, None),
        // `download`, the shell's own command (`utilities/65_download.md`): the shell resolved the path.
        (Some("download"), Some(link)) => match (words.next(), words.next()) {
            (Some(dest), code) => download(&ctx, &mut r, link, dest, code),
            _ => r.fail("usage", "download <link> [to <file>] [code <code>]", "one link, and where to put it"),
        },
        // `upload`, the shell's own command (`utilities/67_upload.md`): the shell resolved the file's path.
        (Some("upload"), Some(src)) => match (words.next(), words.next(), words.next()) {
            (Some(link), None, None) => upload(&ctx, &mut r, src, link, "PUT"),
            (Some(link), Some("post"), None) => upload(&ctx, &mut r, src, link, "POST"),
            _ => r.fail("usage", "upload <file> to <link> [post]", "one file, and where to send it"),
        },
        (Some("check"), Some(page)) if words.clone().next().is_none() => check(&ctx, &mut r, Some(page)),
        // `os upgrade`, the shell's (`utilities/74_os.md`): which system the registries have for this machine.
        (Some("system"), None) => system(&ctx, &mut r),
        // `net speed`, the shell's (`speed.rs`): `config`, or `run <card|table> <over> <link-mbit> [<target>]`.
        (Some("speed"), Some("config")) if words.clone().next().is_none() => speed::config_show(&ctx, &mut r),
        (Some("speed"), Some("run")) => match (words.next(), words.next(), words.next(), words.next(), words.next()) {
            (Some(view @ ("card" | "table")), Some(over), Some(mbit), target, None) => {
                let mbit = mbit.parse::<u64>().unwrap_or(0);
                with_setup(&ctx, &mut r, &mut |setup, r| speed::run(&ctx, r, setup, view, over, mbit, target));
            }
            _ => r.fail("usage", "net speed [<target>]", "a target's name, or an address"),
        },
        (Some("search"), Some(word)) => match page_from(&mut words) {
            Ok(from) => listing(&ctx, &mut r, Some(word), from),
            Err(()) => r.fail("usage", "godspeed search <word> [from <n>]", "`from` and a number: where the page starts"),
        },
        (Some("search"), _) => r.fail("usage", "godspeed search <word>", "a word is needed; `godspeed list available` lists everything"),
        (Some("info"), Some(name)) if words.clone().next().is_none() => with_ready(&ctx, &mut r, Pick::Package(name), &mut |ready, roots, r| packages::info(&ctx, r, ready, roots, name)),
        (Some("fetch"), Some(name)) if words.clone().next().is_none() => with_ready(&ctx, &mut r, Pick::Package(name), &mut |ready, roots, r| packages::fetch(&ctx, r, ready, roots, name, None)),
        (Some("fetch"), Some(name)) => match (words.next(), words.next(), words.next()) {
            (Some("save"), Some(file), None) => with_ready(&ctx, &mut r, Pick::Package(name), &mut |ready, roots, r| packages::fetch(&ctx, r, ready, roots, name, Some(file))),
            // From one registry, named: how a requirement is fetched from the registry of the package that needs it.
            (Some("from"), Some(reg), None) => with_ready(&ctx, &mut r, Pick::From(name, reg), &mut |ready, roots, r| packages::fetch(&ctx, r, ready, roots, name, None)),
            _ => r.fail("usage", "godspeed fetch <publisher/name>[@version] [offline | from <registry>]", "`offline` writes it as one file too, for a machine with no network"),
        },
        (Some("list"), Some("available")) => match page_from(&mut words) {
            Ok(from) => listing(&ctx, &mut r, None, from),
            Err(()) => r.fail("usage", "godspeed list available [from <n>]", "`from` and a number: where the page starts"),
        },
        (Some("list"), Some("fetched")) if words.clone().next().is_none() => packages::list_fetched(&ctx, &mut r),
        (Some("list"), Some("installed")) if words.clone().next().is_none() => install::list(&ctx, &mut r),
        (Some("list"), Some("updates")) if words.clone().next().is_none() => list_updates(&ctx, &mut r),
        (Some("list"), Some("versions")) => match (words.next(), words.next()) {
            (Some(name), None) => with_ready(&ctx, &mut r, Pick::Package(name), &mut |ready, roots, r| packages::versions(&ctx, r, ready, roots, name)),
            _ => r.fail("usage", "godspeed list versions <publisher/name>", "one package"),
        },
        (Some("list"), _) => r.fail("usage", "godspeed list available | fetched | installed | updates | versions <publisher/name>", "say which"),
        (Some("verify"), which) if words.clone().next().is_none() => packages::verify(&ctx, &mut r, which),
        (Some("trust"), None) => trust_show(&ctx, &mut r),
        // The operator's own keys, for unpublished package files (`keys.rs`). The shell asks before `add`.
        (Some("trust"), Some(verb @ ("add" | "remove"))) => match (words.next(), words.next(), words.next()) {
            (Some(p), Some(k), None) if verb == "add" => keys::add(&ctx, &mut r, p, k),
            (Some(p), Some(k), None) => keys::remove(&ctx, &mut r, p, k),
            _ => r.fail("usage", "godspeed trust add | remove <publisher> <key>", "a publisher and the key, as `godspeed key show` prints it"),
        },
        (Some("trust"), Some("reset")) => match (words.next(), words.next()) {
            (Some(name), None) => trust_reset(&ctx, &mut r, name),
            _ => r.fail("usage", "godspeed trust reset <registry>", "one registry, by the name `godspeed registry` lists"),
        },
        (Some("remove"), Some(name)) if words.clone().next().is_none() => packages::remove(&ctx, &mut r, name),
        // The shell asks the operator about each requested peer between the two forms (`install.rs`).
        (Some("install"), Some(name)) => match (words.next(), words.next(), words.next()) {
            (None, _, _) => install::requests(&ctx, &mut r, name),
            (Some("grant"), Some(peers), None) => install::install(&ctx, &mut r, name, peers),
            _ => r.fail("usage", "godspeed install <publisher/name>[@version] [grant <peer>,... | grant none]",
                        "the shell asks about each peer the contract requests"),
        },
        // A PACKAGE FILE: `unpack` is the shell's first step of `godspeed install <file>.gsp`, which then installs
        // what it unpacked as any fetched package (`docs/developer-services-design.md` 15).
        // A FILE, or a release on the registry: checked as installing would check it, and nothing kept.
        (Some("inspect"), Some(file)) if words.clone().next().is_none() && file.ends_with(".gsp") => unpack(&ctx, &mut r, file, false, true, false),
        (Some("inspect"), Some(name)) if words.clone().next().is_none() =>
            with_ready(&ctx, &mut r, Pick::Package(name), &mut |ready, roots, r| packages::inspect(&ctx, r, ready, roots, name)),
        (Some("inspect"), _) => r.fail("usage", "godspeed inspect <publisher/name>[@version] | <file>.gsp",
                                       "a release on the registry, or a package file"),
        (Some("unpack"), Some(file)) => match (words.next(), words.next()) {
            (None, _) => unpack(&ctx, &mut r, file, false, false, false),
            (Some("accept-old"), None) => unpack(&ctx, &mut r, file, true, false, false),
            // The operator agreed that it takes the place of the copy that is installed (the shell asked).
            (Some("replace"), None) => unpack(&ctx, &mut r, file, false, false, true),
            _ => r.fail("usage", "godspeed install <file>.gsp [yes] [accept-old]", "a package file, as the CLI writes one"),
        },
        // `restart <service> with <file>.gsp`, its first half: the shell resolved the path. A development image only.
        #[cfg(development)]
        (Some("replace"), Some(service)) => match (words.next(), words.next()) {
            (Some(file), None) => replace::unpack(&ctx, &mut r, service, file),
            _ => r.fail("usage", "restart <service> with <file>.gsp", "one built-in service, and one package file"),
        },
        (Some("install"), None) => r.fail("usage", "godspeed install <publisher/name>[@version]", "a fetched package to install"),
        // What installing a package takes: its requirements, resolved, in the order to install them (`install.rs`).
        (Some("plan"), Some(name)) if words.clone().next().is_none() => install::plan(&ctx, &mut r, name),
        (Some("resolve"), Some(name)) => match (words.next(), words.next(), words.next(), words.next()) {
            (Some(range), None, _, _) => with_ready(&ctx, &mut r, Pick::Package(name), &mut |ready, roots, r| packages::resolve(&ctx, r, ready, roots, name, range)),
            (Some(range), Some("from"), Some(reg), None) =>
                with_ready(&ctx, &mut r, Pick::From(name, reg), &mut |ready, roots, r| packages::resolve(&ctx, r, ready, roots, name, range)),
            _ => r.fail("usage", "godspeed resolve <publisher/name> <range> [from <registry>]", "a package and the versions that will do"),
        },
        // What the package manager keeps that nothing uses: listed, and deleted only once the shell has asked.
        (Some("cleanup"), None) => packages::cleanup(&ctx, &mut r, false),
        (Some("cleanup"), Some("delete")) if words.clone().next().is_none() => packages::cleanup(&ctx, &mut r, true),
        (Some("cleanup"), _) => r.fail("usage", "godspeed cleanup [yes]", "lists what nothing uses and asks before deleting it"),
        (Some("uninstall"), Some(name)) if words.clone().next().is_none() => install::uninstall(&ctx, &mut r, name, false),
        // PURGE: uninstalled, and every fetched version of it deleted - what `uninstall` and `remove` did as two
        // commands. The shell asked first, naming both. A package file the operator keeps is theirs, not touched.
        (Some("uninstall"), Some(name)) => match (words.next(), words.next()) {
            (Some("purge"), None) => {
                install::uninstall(&ctx, &mut r, name, true);
                if !r.failed { packages::purge_fetched(&ctx, &mut r, name); }
            }
            _ => r.fail("usage", "godspeed uninstall <publisher/name> [purge]", "`purge` deletes its fetched copies too"),
        },
        (Some("uninstall"), _) => r.fail("usage", "godspeed uninstall <publisher/name> [purge]", "one installed package"),
        _ => r.fail("usage", "godspeed search | info | fetch | list | verify | remove | trust | registry | config | check",
                    "`godspeed help` says what each does"),
    }
    r.send(&ctx);
    // DONE. The shell ends this program once it has the end-of-stream byte.
    gs::ipc::park(&ctx);
}

/// The command, from the shell: every message up to the end-of-stream byte.
#[inline(never)]
fn read_command(ctx: &ServiceContext, line: &mut [u8; COMMAND_MAX]) -> usize {
    let mut len = 0usize;
    loop {
        let m = gs::ipc::recv(ctx);
        let p = m.payload_bytes();
        if p == [EOT] { return len; }
        let take = p.len().min(line.len() - len);
        line[len..len + take].copy_from_slice(&p[..take]);
        len += take;
    }
}

/// `unpack <file>`: the settings it needs, and the clock if it is set. Unlike every registry command, a package file
/// is checked with the clock unset - its chain is checked as of its own date - and then only installs if accepted.
#[inline(never)]
fn unpack(ctx: &ServiceContext, r: &mut Rows, file: &str, accept_old: bool, inspect: bool, replace: bool) {
    let Some((mut t, c)) = read_settings(ctx, r) else { return };
    // A package file names its registry by the root it carries, not by an address (backlog/fixed/115).
    let mut by_pin = |pin: &str| {
        let mut hit = None;
        config::each_registry(&mut t, &c, |reg, _| if hit.is_none() && reg.pin == pin { hit = Some(config::Reg::of(reg)) });
        hit
    };
    let clock = match gs::task::wall_clock(ctx) {
        Some((now, _)) if now > 0 => Some(now as u64),
        _ => None,
    };
    let max_bytes = config::number_of(c.get("max-package-mib")) as u64 * 1024 * 1024;
    let max_age = config::number_of(c.get("offline-max-age-days")) as u64;
    packages::unpack(ctx, r, &mut by_pin, max_bytes, clock, max_age, file, accept_old, inspect, replace);
}

/// `[from <n>]` at the end of a listing: where its page starts. Nothing is 0; anything else is a usage error.
fn page_from<'a>(words: &mut impl Iterator<Item = &'a str>) -> Result<usize, ()> {
    match (words.next(), words.next(), words.next()) {
        (None, _, _) => Ok(0),
        (Some("from"), Some(n), None) => n.parse::<usize>().map_err(|_| ()),
        _ => Err(()),
    }
}

/// The answer being built: a record table whose last row is `status`, `ok` or `failed`.
pub(crate) struct Rows {
    t: Table,
    failed: bool,
    /// The `status` row's note: what a list's rows do not say about themselves (that the registry's chain
    /// verified, or why a list is empty). The shell prints it under the table.
    note: Cell,
    /// The columns are `item value note`, the shape every answer had and every failure still has.
    triple: bool,
    /// What the operator should know whatever the answer's shape (a registry is plain http): put before
    /// the note in the `status` row, so a list's own columns do not lose it.
    warns: [Long; 2],
    nwarn: usize,
    /// Bytes the rows take on the way to the shell, and the rows there was no room for.
    wire: usize,
    left: usize,
}

/// The most an answer takes on the way to the shell, and what of it, and of the table's text, is kept from the rows for the `status` row: a table
/// that filled up lost that row with the rest, and an answer without one does not say whether it worked (backlog/fixed/238).
const WIRE_MAX: usize = 8 * 1024;
const STATUS_ROOM: usize = 700;

/// One cell of a [`Rows::entry`]: text, or a number a pipe can compare (`where size>1000000`).
#[derive(Clone, Copy)]
pub(crate) enum C<'a> { S(&'a str), N(u64), E }

impl Rows {
    fn new(cols: &[&str]) -> Rows {
        Rows { t: Table::new(cols), failed: false, note: Cell::new(), triple: true, warns: [Long::new(), Long::new()], nwarn: 0, wire: 0, left: 0 }
    }

    /// The answer's columns, for a command whose rows are not `item value note`: a LIST names what it lists
    /// (`package version from size state`), and a CARD about one thing is `key value note`. Called before
    /// any row. A failure afterwards still answers in `item value note` (see [`fail`](Rows::fail)).
    ///
    /// Its own frame, as in `fail`: folded into a caller, the new table stays on the stack under everything the
    /// caller does next, a TLS session included.
    #[inline(never)]
    pub(crate) fn columns(&mut self, cols: &[&str]) {
        self.t = Table::new(cols);
        self.triple = cols == ["item", "value", "note"];
        self.wire = 0;
        self.left = 0;
    }

    pub(crate) fn row(&mut self, item: &str, value: &str, note: &str) {
        self.entry(&[C::S(item), C::S(value), C::S(note)]);
    }

    /// A row of up to eight cells, in the columns' order; the rest are empty. One there is no room for is counted, and the status row says how many.
    pub(crate) fn entry(&mut self, cells: &[C<'_>]) {
        let text: usize = cells.iter().map(|c| if let C::S(s) = c { s.len() } else { 0 }).sum();
        self.wire += text + 9 * self.t.ncols();
        if self.left > 0 || self.wire + STATUS_ROOM > WIRE_MAX || text + STATUS_ROOM > self.t.room() || self.t.nrows() + 2 > gs::record::REC_MAX_ROWS {
            self.left += 1;
            return;
        }
        self.put(cells);
    }

    fn put(&mut self, cells: &[C<'_>]) {
        let mut vals = [Value::Empty; 8];
        for (i, c) in cells.iter().enumerate().take(8) {
            vals[i] = match *c { C::S(s) => self.t.intern(s.as_bytes()), C::N(n) => Value::Int(n), C::E => Value::Empty };
        }
        let n = self.t.ncols();
        self.t.add_row(&vals[..n]);
    }

    /// Set the status row's note.
    pub(crate) fn note(&mut self, args: core::fmt::Arguments<'_>) {
        self.note = cell(args);
    }

    /// A warning, said in the status row before its note. Two at most; a third is dropped.
    pub(crate) fn warn(&mut self, args: core::fmt::Arguments<'_>) {
        // Said once: a registry is reached twice when it is first asked whether it has a package (backlog/fixed/115).
        let w = long(args);
        if self.warns[..self.nwarn].iter().any(|x| x.as_str() == w.as_str()) {
            return;
        }
        if self.nwarn < self.warns.len() {
            self.warns[self.nwarn] = w;
            self.nwarn += 1;
        }
    }

    /// The command failed, and its rows, in the shape they already have, say why (a damaged copy in `verify`).
    pub(crate) fn failed_in_place(&mut self) {
        self.failed = true;
    }

    /// A failure, always as `item value note`: a list or a card that fails part way is not shown half made,
    /// and the failure reads the same whatever the command was.
    #[inline(never)]
    pub(crate) fn fail(&mut self, item: &str, value: &str, note: &str) {
        if !self.triple {
            self.t = Table::new(&["item", "value", "note"]);
            self.triple = true;
        }
        self.put(&[C::S(item), C::S(value), C::S(note)]);
        self.failed = true;
    }

    /// By reference: taken by value, `service_main` held a second copy of the table (25 KiB) under every command
    /// (`backlog/fixed/169`).
    #[inline(never)]
    fn send(&mut self, ctx: &ServiceContext) {
        let st = if self.failed { "failed" } else { "ok" };
        let mut note = Long::new();
        if self.left > 0 { let _ = write!(note, "{} more row(s) did not fit; ", self.left); }
        for w in &self.warns[..self.nwarn] {
            let _ = write!(note, "{}; ", w.as_str());
        }
        let _ = write!(note, "{}", if self.note.n == 0 { "-" } else { self.note.as_str() });
        // A note longer than what was kept for it loses its end, never the row.
        let mut n = note.as_str().len().min(self.t.room().saturating_sub(16));
        while !note.as_str().is_char_boundary(n) { n -= 1; }
        self.put(&[C::S("status"), C::S(st), C::S(&note.as_str()[..n])]);
        let mut sink = BufSink { buf: [0u8; WIRE_MAX], len: 0 };
        self.t.encode(&mut sink);
        let Some(dst) = gs::ipc::peer_at(ctx, 0) else { return };
        let mut off = 0usize;
        while off < sink.len {
            let mut n = (sink.len - off).min(4000);
            // A chunk that is a lone 0x04 would read as the end of the stream (as `ask` guards).
            if sink.len - off - n == 1 && sink.buf[sink.len - 1] == EOT { n -= 1; }
            if n == 1 && sink.buf[off] == EOT && off + 1 < sink.len { n = 2; }
            let _ = gs::ipc::send_to(ctx, dst, &Message::from_bytes(&sink.buf[off..off + n]));
            off += n;
        }
        let _ = gs::ipc::send_to(ctx, dst, &Message::from_bytes(&[EOT]));
    }
}

/// A progress frame for the shell, sent BEFORE the answer: `PROGRESS` and one line of text, which the shell
/// draws in place until the answer arrives - the words on one line and, when the frame has a bar, the bar on
/// the line under them. The shell reads frames only until the first byte of the answer, and sets aside anything
/// else that comes before it, so nothing in an answer can be taken for one.
pub(crate) use gs::program::PROGRESS;

/// Send one progress line to the shell. A frame that cannot be sent changes nothing: progress is a courtesy,
/// the answer is what counts.
pub(crate) fn progress(ctx: &ServiceContext, args: core::fmt::Arguments<'_>) {
    let Some(dst) = gs::ipc::peer_at(ctx, 0) else { return };
    let mut b = [0u8; 8 + 160];
    b[..8].copy_from_slice(PROGRESS);
    let line = cell(args);
    let n = line.n.min(160);
    b[8..8 + n].copy_from_slice(&line.as_str().as_bytes()[..n]);
    let _ = gs::ipc::send_to(ctx, dst, &Message::from_bytes(&b[..8 + n]));
}

struct BufSink { buf: [u8; WIRE_MAX], len: usize }
impl RecordSink for BufSink {
    fn put(&mut self, b: &[u8]) {
        let end = (self.len + b.len()).min(self.buf.len());
        let n = end - self.len;
        self.buf[self.len..end].copy_from_slice(&b[..n]);
        self.len = end;
    }
}

/// A short formatted string, for a table cell.
#[derive(Clone, Copy)]
pub(crate) struct Cell { b: [u8; 160], pub(crate) n: usize }
impl Cell {
    pub(crate) fn new() -> Cell { Cell { b: [0; 160], n: 0 } }
    pub(crate) fn as_str(&self) -> &str { core::str::from_utf8(&self.b[..self.n]).unwrap_or("") }
}
impl core::fmt::Write for Cell {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let take = s.len().min(self.b.len() - self.n);
        self.b[self.n..self.n + take].copy_from_slice(&s.as_bytes()[..take]);
        self.n += take;
        Ok(())
    }
}
pub(crate) fn cell(args: core::fmt::Arguments<'_>) -> Cell {
    let mut c = Cell::new();
    let _ = c.write_fmt(args);
    c
}

/// A string as long as two settings lines, for what a [`Cell`] would cut: a registry's line, whose address may
/// be 400 characters, and a status note that carries warnings.
#[derive(Clone, Copy)]
pub(crate) struct Long { b: [u8; 2 * config::LINE_MAX], n: usize }
impl Long {
    pub(crate) fn new() -> Long { Long { b: [0; 2 * config::LINE_MAX], n: 0 } }
    pub(crate) fn as_str(&self) -> &str { core::str::from_utf8(&self.b[..self.n]).unwrap_or("") }
}
impl core::fmt::Write for Long {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let take = s.len().min(self.b.len() - self.n);
        self.b[self.n..self.n + take].copy_from_slice(&s.as_bytes()[..take]);
        self.n += take;
        Ok(())
    }
}
pub(crate) fn long(args: core::fmt::Arguments<'_>) -> Long {
    let mut c = Long::new();
    let _ = c.write_fmt(args);
    c
}

/// The settings file, read through `fs` a window at a time (`config::Lines`): nothing is held but what a line
/// says, so the file may know any number of registries.
pub(crate) struct FileText<'c> {
    fs: gs::fs::Fs<'c>,
}

impl config::Text for FileText<'_> {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, ()> {
        self.fs.read_at(config::PATH, at, buf).map_err(|_| ())
    }
}

/// The settings file, made on FIRST START when it does not exist: the shipped registries and every default
/// (`config::first_start_file`), so the file always shows what is in effect (10.8). That is the one time this
/// program writes it; from then on it is the operator's (backlog/fixed/114). `Err` is a sentence for the row.
fn settings<'c>(ctx: &'c ServiceContext, r: &mut Rows) -> Result<FileText<'c>, Cell> {
    let mut fs = gs::fs::Fs::new(ctx);
    match fs.exists(config::PATH) {
        Ok(true) => return Ok(FileText { fs }),
        Ok(false) => {}
        Err(gs::Error::NoFilesystem) => return Err(cell(format_args!("no drive is in use - `drives` lists them"))),
        Err(e) => return Err(cell(format_args!("could not read {}: {:?}", config::PATH, e))),
    }
    if let Err(e) = fs.create_dir_all(config::DIR) {
        return Err(cell(format_args!("could not create {}: {:?}", config::DIR, e)));
    }
    let mut buf = [0u8; config::FIRST_MAX];
    let Some(n) = config::first_start_file(&mut buf) else {
        return Err(cell(format_args!("the shipped settings are larger than {} bytes", config::FIRST_MAX)));
    };
    if let Err(e) = fs.write(config::PATH, &buf[..n]) {
        return Err(cell(format_args!("could not write the first settings to {}: {:?}", config::PATH, e)));
    }
    r.row("written", config::PATH, "first start: the shipped registries and every default; yours to change with `edit`");
    Ok(FileText { fs })
}

/// The settings, read and checked, for a command that uses them. `None` after a row naming the first problem and
/// its line: a file that does not say what it means is never half used. (`godspeed registry` names every one.)
fn read_settings<'c>(ctx: &'c ServiceContext, r: &mut Rows) -> Option<(FileText<'c>, config::Config)> {
    let mut t = match settings(ctx, r) {
        Ok(t) => t,
        Err(why) => {
            r.fail("config", "unreadable", why.as_str());
            return None;
        }
    };
    let c = config::read(&mut t, |_| {});
    if let Some(p) = c.problem {
        r.fail("config", config::PATH, problem_text(&p).as_str());
        return None;
    }
    Some((t, c))
}

/// A registry about to be reached, with a warning when it is plain http.
fn reaching(r: &mut Rows, reg: config::Reg) -> config::Reg {
    if config::plain(reg.get().url) {
        r.warn(format_args!("registry {} is plain http: what is fetched is visible on the network; every signature is still checked",
                            reg.get().name));
    }
    reg
}

/// The registry called `name`, or a failure row saying why there is none to use.
fn named(t: &mut FileText<'_>, c: &config::Config, r: &mut Rows, name: &str) -> Option<config::Reg> {
    match config::find(t, c, name) {
        config::Found::Yes(reg, _) => Some(reg),
        config::Found::Commented(line) => {
            r.fail(name, "turned off", cell(format_args!("its line ({}) in {} starts with #", line, config::PATH)).as_str());
            None
        }
        config::Found::No => {
            r.fail(name, "not known", "`godspeed registry` lists the registries this machine knows");
            None
        }
    }
}

fn problem_text(p: &config::Problem) -> Long {
    let w = p.word.as_str();
    match p.what {
        Bad::UnknownKey => long(format_args!("line {}: no setting is called '{}'", p.line, w)),
        Bad::NoValue => long(format_args!("line {}: '{}' has no value", p.line, w)),
        Bad::Twice => long(format_args!("line {}: '{}' is set twice", p.line, w)),
        Bad::Invalid(why) => long(format_args!("line {}: {} ({})", p.line, why, w)),
        Bad::RegistryForm => long(format_args!("line {}: a registry is `registry <name> <url> <sha256:root>`", p.line)),
        Bad::SameName => long(format_args!("line {}: a registry called {} is on line {} already", p.line, w, p.at)),
        Bad::AllOff => long(format_args!("line {}: every registry is turned off with #, so none would be searched", p.line)),
        Bad::NotText => long(format_args!("line {}: not text", p.line)),
        Bad::TooLong => long(format_args!("line {}: longer than {} characters", p.line, config::LINE_MAX)),
        Bad::Unreadable => long(format_args!("{} could not be read", config::PATH)),
    }
}

fn config_show(ctx: &ServiceContext, key: Option<&str>, r: &mut Rows) {
    let mut t = match settings(ctx, r) {
        Ok(t) => t,
        Err(why) => return r.fail("config", "unreadable", why.as_str()),
    };
    let c = config::read(&mut t, |_| {});
    if let Some(k) = key {
        if k == "registry" {
            return r.fail(k, "not a plain setting", "registries are `godspeed registry`: every one searched, and their problems");
        }
        let Some(i) = config::KEYS.iter().position(|x| x.name == k) else {
            return r.fail(k, "not a setting", "the settings are tls-roots, timeout-secs, max-package-mib, offline-max-age-days");
        };
        let (v, src) = c.value(i);
        r.row(k, v, src.word());
    } else {
        for (i, k) in config::KEYS.iter().enumerate() {
            let (v, src) = c.value(i);
            r.row(k.name, v, src.word());
        }
        default_roots(ctx, r, c.get("tls-roots"));
    }
    if let Some(p) = c.problem {
        r.fail("problem", config::PATH, problem_text(&p).as_str());
    }
}

/// `godspeed registry`: every registry searched, one row each, and every problem in the file, each by its line,
/// so a file being edited is checked in one go.
fn registry_list(ctx: &ServiceContext, r: &mut Rows) {
    let mut t = match settings(ctx, r) {
        Ok(t) => t,
        Err(why) => return r.fail("config", "unreadable", why.as_str()),
    };
    let c = config::read(&mut t, |p| r.fail("problem", config::PATH, problem_text(p).as_str()));
    config::each_registry(&mut t, &c, |reg, line| {
        let mut note = long(format_args!("signed by {}", reg.pin));
        if line == 0 {
            let _ = write!(note, "; the shipped registry: the file names none");
        }
        if config::plain(reg.url) {
            let _ = write!(note, "; plain http, visible on the network");
        }
        r.row(reg.name, reg.url, note.as_str());
    });
}

/// What the roots folder is given on first start: each file, and the certificate in it.
const DEFAULT_ROOT_FILES: [(&str, &[u8]); 2] = [
    ("/system/services/godspeed/roots/isrg-root-x2.der", &default_root::ISRG_ROOT_X2),
    ("/system/services/godspeed/roots/gts-root-r4.der", &default_root::GTS_ROOT_R4),
];

/// The default roots folder is given the roots of `default_root` when it does not exist yet. A folder that exists is
/// left as it is, even empty: removing a root is a decision, and putting it back would undo it.
fn default_roots(ctx: &ServiceContext, r: &mut Rows, folder: &str) {
    if folder != config::DEFAULT_ROOTS { return; }
    let mut fs = gs::fs::Fs::new(ctx);
    if fs.exists(config::DEFAULT_ROOTS).unwrap_or(true) { return; }
    if fs.create_dir_all(config::DEFAULT_ROOTS).is_err() { return; }
    for (file, root) in DEFAULT_ROOT_FILES {
        if fs.write(file, root).is_ok() { r.row("written", file, "first start: a root the registry's certificate may reach"); }
    }
}

/// `download <link> <path> [<code>]`: the settings, the clock if it is set, and the roots, then `download::run`.
#[inline(never)]
fn download(ctx: &ServiceContext, r: &mut Rows, link: &str, dest: &str, code: Option<&str>) {
    with_setup(ctx, r, &mut |setup, r| download::run(ctx, r, link, dest, code, setup));
}

/// `upload <path> <link> [post]`: the same settings, clock and roots as `download`, then `upload::run`.
#[inline(never)]
fn upload(ctx: &ServiceContext, r: &mut Rows, src: &str, link: &str, method: &str) {
    with_setup(ctx, r, &mut |setup, r| upload::run(ctx, r, src, link, method, setup));
}

/// What a fetch of any link needs, read once: the settings, the clock if it is set (only `https://` needs it, so
/// its absence is not a failure here), and the roots; then `f`.
#[inline(never)]
fn with_setup(ctx: &ServiceContext, r: &mut Rows, f: &mut dyn FnMut(&download::Setup<'_>, &mut Rows)) {
    let Some((_, c)) = read_settings(ctx, r) else { return };
    // The clock only matters to https; a plain http download needs none, so its absence is not a failure here.
    let (now, clock_word) = match gs::task::wall_clock(ctx) {
        Some((t, src)) if t > 0 => (Some(t as u64), match src {
            ClockSource::Rtc => "hardware clock",
            ClockSource::Ntp => "network time",
            ClockSource::Floor => "floor from the last boot (a lower bound)",
            ClockSource::Unset => "unset",
        }),
        _ => (None, "unset"),
    };
    let folder = c.get("tls-roots");
    let mut store = Roots::new();
    if !read_roots(ctx, r, folder, &mut store) { return; }
    let mut roots: [&[u8]; MAX_ROOTS] = [&[]; MAX_ROOTS];
    for i in 0..store.count { roots[i] = &store.store[i][..store.lens[i]]; }
    let setup = download::Setup {
        roots: &roots[..store.count], now, clock_word, folder, timeout: config::number_of(c.get("timeout-secs")),
    };
    f(&setup, r);
}

/// Reach the registry over verified TLS, one row per step.
#[inline(never)]
/// `godspeed check`: the registry in use, one row per step. With an address, that one page instead, read to its
/// end and thrown away: how fast this machine downloads from there, through every step a fetch takes.
fn check(ctx: &ServiceContext, r: &mut Rows, page: Option<&str>) {
    let Some((mut t, c)) = read_settings(ctx, r) else { return };
    match page {
        Some(_) => check_one(ctx, r, &c, None, page),
        // Every registry searched, one after another: one that cannot be reached does not hide the others.
        None => config::each_registry(&mut t, &c, |reg, _| {
            let held = reaching(r, config::Reg::of(reg));
            check_one(ctx, r, &c, Some(&held.get()), None);
        }),
    }
}

/// `godspeed check` of one registry, or of one page.
#[inline(never)]
fn check_one(ctx: &ServiceContext, r: &mut Rows, c: &config::Config, reg: Option<&config::Registry<'_>>, page: Option<&str>) {
    if let Some(reg) = reg.filter(|reg| config::plain(reg.url)) {
        return check_plain(ctx, r, reg, config::number_of(c.get("timeout-secs")));
    }
    let url = match (page, reg) {
        (Some(p), _) => match config::page(p) {
            Ok(u) => { r.row("page", p, "read to its end and thrown away"); u }
            Err(why) => return r.fail("page", p, why),
        },
        (None, Some(reg)) => match config::url(reg.url) {
            Ok(u) => { r.row("registry", reg.url, reg.name); u }
            Err(why) => return r.fail("registry", reg.url, why),
        },
        (None, None) => return,
    };

    let Some((now, source_word)) = clock(ctx, r) else { return };
    let (y, mo, d, h, mi) = config::civil(now);
    r.row("clock", cell(format_args!("{:04}-{:02}-{:02} {:02}:{:02} UTC", y, mo, d, h, mi)).as_str(), source_word);

    let folder = c.get("tls-roots");
    let mut store = Roots::new();
    if !read_roots(ctx, r, folder, &mut store) { return; }
    let mut roots: [&[u8]; MAX_ROOTS] = [&[]; MAX_ROOTS];
    for i in 0..store.count { roots[i] = &store.store[i][..store.lens[i]]; }
    let count = store.count;
    r.row("roots", cell(format_args!("{}", count)).as_str(), folder);

    // THE REQUEST.
    let timeout = config::number_of(c.get("timeout-secs"));
    let began = gs::driver::wait::counter_ms(ctx);
    match https::get(ctx, url.host, url.port, url.base, &roots[..count], now, timeout) {
        Ok(a) => {
            // HOW FAST, from the name lookup to the last byte: what a download of this size costs on this link.
            let ms = gs::driver::wait::counter_ms(ctx).saturating_sub(began).max(1);
            r.row("address", cell(format_args!("{}.{}.{}.{}", a.ip[0], a.ip[1], a.ip[2], a.ip[3])).as_str(), url.host);
            r.row("tls", "verified", "TLS 1.3; the server's certificate chain reaches a trusted root and names it");
            let status = cell(format_args!("HTTP/1.1 {}{}", a.status, if a.status == 200 { " OK" } else { "" }));
            let size = cell(format_args!("{} bytes", a.total));
            if a.status == 200 { r.row("http", status.as_str(), size.as_str()); } else { r.fail("http", status.as_str(), size.as_str()); }
            if a.status == 200 && began != 0 {
                let kib_s = a.total as u64 * 1000 / 1024 / ms;
                r.row("speed", cell(format_args!("{} KiB/s", kib_s)).as_str(),
                      cell(format_args!("{} bytes in {}.{:03} s, the handshake included", a.total, ms / 1000, ms % 1000)).as_str());
            }
            if a.status == 200 && a.kept_len > 0 && page.is_none() {
                r.row("says", first_line(&a.kept[..a.kept_len]), "the first line of the registry's answer");
            }
        }
        Err(f) => {
            let (step, why) = failure(&f, folder, source_word);
            r.fail(step, url.host, why.as_str());
        }
    }
}

/// The newest system that a registry has for this machine: its version, and the link of the file. The first registry in the file's order that has one
/// answers. Nothing here is believed, and nothing needs to be: a system is taken for the signature in its own file, by a key no registry has
/// (`services/fs/src/upgrade.rs`). What a dishonest registry can do is say nothing of a newer one.
#[inline(never)]
fn system(ctx: &ServiceContext, r: &mut Rows) {
    let Some(arch) = packages::this_arch() else { return r.fail("system", "-", "no systems are made for this machine") };
    let Some((mut t, c)) = read_settings(ctx, r) else { return };
    let mut found = false;
    config::each_registry(&mut t, &c, |reg, _| {
        if found { return; }
        let held = reaching(r, config::Reg::of(reg));
        let reg = held.get();
        with_setup(ctx, r, &mut |setup, r| {
            let mut text = [0u8; 40];
            match latest(ctx, &reg, arch.as_str(), setup, &mut text) {
                Ok(Some(version)) => {
                    found = true;
                    let link = long(format_args!("{}system/{}/{}.gsp", reg.url, arch.as_str(), OnAPath(version)));
                    r.row("system", version, link.as_str());
                }
                Ok(None) => r.row(reg.name, "-", "has no system for this machine"),
                Err(why) => r.row(reg.name, "-", why.as_str()),
            }
        });
    });
    if !found { r.fail("system", "-", "no registry has a system for this machine"); }
}

/// A version as the name of its file: some storage reads a `+` in a link as a space.
struct OnAPath<'a>(&'a str);

impl core::fmt::Display for OnAPath<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.chars().try_for_each(|c| f.write_char(if c == '+' { '-' } else { c }))
    }
}

/// The one line of a registry's `system/<arch>/latest`, when it has one.
#[inline(never)]
fn latest<'t>(ctx: &ServiceContext, reg: &config::Registry<'_>, arch: &str, setup: &download::Setup<'_>, text: &'t mut [u8; 40]) -> Result<Option<&'t str>, Cell> {
    let url = config::url(reg.url).map_err(|why| cell(format_args!("{}", why)))?;
    let path = long(format_args!("{}system/{}/latest", url.base, arch));
    let (status, total) = if config::plain(reg.url) {
        let at = config::Url { base: path.as_str(), ..url };
        let mut total = 0usize;
        let head = download::plain_get(ctx, &at, setup.timeout, &mut |_| true, &mut |b| {
            for c in b { if let Some(to) = text.get_mut(total) { *to = *c; } total += 1; }
            true
        }).map_err(|f| failure(&f, setup.folder, setup.clock_word).1)?;
        (head.status, total)
    } else {
        let now = setup.now.ok_or_else(|| cell(format_args!("the clock is not set, so its certificate cannot be checked: `date sync` first")))?;
        let a = https::get(ctx, url.host, url.port, path.as_str(), setup.roots, now, setup.timeout).map_err(|f| failure(&f, setup.folder, setup.clock_word).1)?;
        let n = a.kept_len.min(text.len());
        text[..n].copy_from_slice(&a.kept[..n]);
        (a.status, a.total)
    };
    match status { 200 => {} 404 => return Ok(None), n => return Err(cell(format_args!("it answered HTTP {}", n))) }
    let version = text.get(..total).and_then(|t| core::str::from_utf8(t).ok()).map(str::trim_end)
        .filter(|v| (1..=31).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c)));
    version.map(Some).ok_or_else(|| cell(format_args!("what it says of its newest system is no version")))
}

/// `godspeed check` for a plain `http://` registry: reached and its first page read, one row per step. There is no
/// certificate and no clock to check, and the rows say so rather than leave them out.
#[inline(never)]
fn check_plain(ctx: &ServiceContext, r: &mut Rows, reg: &config::Registry<'_>, timeout: u32) {
    let url = match config::url(reg.url) {
        Ok(u) => u,
        Err(why) => return r.fail("registry", reg.url, why),
    };
    r.row("registry", reg.url, reg.name);
    r.row("tls", "none", "plain http: the server is not checked, and what is fetched is visible on the network");
    let began = gs::driver::wait::counter_ms(ctx);
    let mut total = 0u64;
    let mut first = [0u8; 160];
    let mut first_len = 0usize;
    let got = download::plain_get(ctx, &url, timeout, &mut |_| true, &mut |b| {
        let take = b.len().min(first.len() - first_len);
        first[first_len..first_len + take].copy_from_slice(&b[..take]);
        first_len += take;
        total += b.len() as u64;
        true
    });
    match got {
        Ok(h) => {
            let ms = gs::driver::wait::counter_ms(ctx).saturating_sub(began).max(1);
            let status = cell(format_args!("HTTP/1.1 {}{}", h.status, if h.status == 200 { " OK" } else { "" }));
            let size = cell(format_args!("{} bytes", total));
            if h.status == 200 { r.row("http", status.as_str(), size.as_str()); } else { r.fail("http", status.as_str(), size.as_str()); }
            if h.status == 200 && began != 0 {
                r.row("speed", cell(format_args!("{} KiB/s", total * 1000 / 1024 / ms)).as_str(),
                      cell(format_args!("{} bytes in {}.{:03} s", total, ms / 1000, ms % 1000)).as_str());
            }
            if h.status == 200 && first_len > 0 {
                r.row("says", first_line(&first[..first_len]), "the first line of the registry's answer");
            }
        }
        Err(f) => {
            let (step, why) = failure(&f, "", "");
            r.fail(step, url.host, why.as_str());
        }
    }
}

/// THE CLOCK. A certificate's dates, and the trust metadata's expiries, are checked against it, so without
/// one nothing is checked.
fn clock(ctx: &ServiceContext, r: &mut Rows) -> Option<(u64, &'static str)> {
    let (now, source) = match gs::task::wall_clock(ctx) {
        Some((now, source)) if now > 0 => (now as u64, source),
        _ => {
            r.fail("clock", "not set", "a certificate's dates cannot be checked - `date sync` first");
            return None;
        }
    };
    Some((now, match source {
        ClockSource::Rtc => "hardware clock",
        ClockSource::Ntp => "network time",
        ClockSource::Floor => "floor from the last boot (a lower bound)",
        ClockSource::Unset => "unset",
    }))
}

/// The certificate authorities TLS accepts, read from their folder: adding one is adding a file (10.8).
pub(crate) struct Roots {
    pub(crate) store: [[u8; ROOT_MAX]; MAX_ROOTS],
    pub(crate) lens: [usize; MAX_ROOTS],
    pub(crate) count: usize,
}

impl Roots {
    fn new() -> Roots { Roots { store: [[0; ROOT_MAX]; MAX_ROOTS], lens: [0; MAX_ROOTS], count: 0 } }
}

/// Read every root in `folder` into `out`, writing the default ones there on first start. `false` after a row
/// saying why there are none to use.
#[inline(never)]
fn read_roots(ctx: &ServiceContext, r: &mut Rows, folder: &str, out: &mut Roots) -> bool {
    default_roots(ctx, r, folder);
    let mut count = 0usize;
    let mut too_many = false;
    let mut names = [[0u8; 64]; MAX_ROOTS];
    let mut name_lens = [0usize; MAX_ROOTS];
    let mut fs = gs::fs::Fs::new(ctx);
    let listed = fs.list_dir(folder, |e| {
        if e.is_dir { return true; }
        let name = e.name;
        if count == MAX_ROOTS { too_many = true; return false; }
        let take = name.len().min(64);
        names[count][..take].copy_from_slice(&name[..take]);
        name_lens[count] = take;
        count += 1;
        true
    });
    if listed.is_err() {
        r.fail("roots", folder, "the folder could not be listed - it holds the certificate authorities TLS accepts");
        return false;
    }
    if too_many {
        r.fail("roots", folder, cell(format_args!("more than {} files; TLS takes at most {}", MAX_ROOTS, MAX_ROOTS)).as_str());
        return false;
    }
    if count == 0 {
        r.fail("roots", folder, "no certificate authority is trusted, so no server can be");
        return false;
    }
    for i in 0..count {
        let mut path = Cell::new();
        let _ = write!(path, "{}{}", folder, core::str::from_utf8(&names[i][..name_lens[i]]).unwrap_or("?"));
        match fs.read_into(path.as_str(), &mut out.store[i]) {
            Ok(n) => out.lens[i] = n,
            Err(gs::Error::BufferTooSmall) => {
                r.fail("roots", path.as_str(), "larger than 2 KiB, which no root certificate is");
                return false;
            }
            Err(e) => {
                r.fail("roots", path.as_str(), cell(format_args!("could not be read: {:?}", e)).as_str());
                return false;
            }
        }
    }
    out.count = count;
    true
}

/// Which registry a command reaches (backlog/fixed/115).
enum Pick<'a> {
    /// The one called this: what a fetched package's updates are asked of, its origin.
    Named(&'a str),
    /// Every one searched, in the file's order, until one fails: a listing.
    Each,
    /// The one that publishes this package. A package fetched here is asked of the registry it came from and no
    /// other (backlog/fixed/117). Otherwise, with one registry searched, that one, asked nothing first; with several,
    /// each is asked, and a package two of them offer is refused, naming both, never picked.
    Package(&'a str),
    /// The registry named, for this package: refused when the package is fetched here from another.
    From(&'a str, &'a str),
}

/// The configuration, the registry or registries `pick` names, the clock and the roots, then `f` for each: what
/// every registry command needs before it connects. Each that is missing is a row saying so, and `f` does not
/// run.
#[inline(never)]
fn with_ready(ctx: &ServiceContext, r: &mut Rows, pick: Pick<'_>, f: &mut dyn FnMut(&packages::Ready<'_>, &Roots, &mut Rows)) {
    let Some((mut t, c)) = read_settings(ctx, r) else { return };
    // The clock still matters to plain http: every signed document's expiry is checked against it.
    let Some((now, _)) = clock(ctx, r) else { return };
    // The roots, when any registry reached is https; a plain one has no certificate to check.
    let mut https = false;
    config::each_registry(&mut t, &c, |reg, _| {
        https |= !config::plain(reg.url);
    });
    let mut roots = Roots::new();
    if https && !read_roots(ctx, r, c.get("tls-roots"), &mut roots) { return; }
    match pick {
        Pick::Named(name) => {
            if let Some(reg) = named(&mut t, &c, r, name) {
                on(r, &c, reg, now, &roots, f);
            }
        }
        Pick::Each => config::each_registry(&mut t, &c, |reg, _| {
            if !r.failed {
                on(r, &c, config::Reg::of(reg), now, &roots, f);
            }
        }),
        Pick::From(which, from) => {
            let name = which.split('@').next().unwrap_or(which);
            match packages::origin(ctx, name) {
                Err(why) => return r.fail("fetched", packages::DIR, why.as_str()),
                Ok(packages::CameFrom::One(o)) if o.as_str() != from => return r.fail("package", name, long(format_args!(
                    "fetched here from {}, not {}: a package is taken only from the registry it came from", o.as_str(), from)).as_str()),
                Ok(packages::CameFrom::Two(a, b)) => return two_origins(r, name, &a, &b),
                _ => {}
            }
            if let Some(reg) = named(&mut t, &c, r, from) {
                on(r, &c, reg, now, &roots, f);
            }
        }
        Pick::Package(which) => {
            let name = which.split('@').next().unwrap_or(which);
            match packages::origin(ctx, name) {
                Err(why) => return r.fail("fetched", packages::DIR, why.as_str()),
                Ok(packages::CameFrom::One(o)) => {
                    if let Some(reg) = origin_named(&mut t, &c, r, name, o.as_str()) {
                        on(r, &c, reg, now, &roots, f);
                    }
                    return;
                }
                Ok(packages::CameFrom::Two(a, b)) => return two_origins(r, name, &a, &b),
                Ok(packages::CameFrom::Nowhere) => {}
            }
            if let Some(reg) = config::only(&mut t, &c) {
                return on(r, &c, reg, now, &roots, f);
            }
            let (mut first, mut second, mut more) = (None, None, 0usize);
            config::each_registry(&mut t, &c, |reg, _| {
                if r.failed { return; }
                let this = config::Reg::of(reg);
                on(r, &c, this, now, &roots, &mut |ready, roots, r| {
                    if packages::lists(ctx, r, ready, roots, which) == Some(true) {
                        if first.is_none() { first = Some(this); } else if second.is_none() { second = Some(this); } else { more += 1; }
                    }
                });
            });
            if r.failed { return; }
            match (first, second) {
                (None, _) => r.fail("package", name, cell(format_args!(
                    "published by none of the {} registries searched - `godspeed registry` lists them", c.count())).as_str()),
                (Some(a), Some(b)) => r.fail("package", name, long(format_args!(
                    "offered by {} and {}{}: which is meant is not guessed - add `from {}` to the command, or put # in front of the one you do not mean in {}",
                    a.get().name, b.get().name, if more > 0 { " and others" } else { "" }, a.get().name, config::PATH)).as_str()),
                (Some(a), None) => on(r, &c, a, now, &roots, f),
            }
        }
    }
}

/// The registry a fetched package came from, the only one it is asked of (backlog/fixed/117), or a failure row
/// saying why it cannot be.
fn origin_named(t: &mut FileText<'_>, c: &config::Config, r: &mut Rows, pkg: &str, origin: &str) -> Option<config::Reg> {
    if origin == check::OPERATOR {
        r.fail("package", pkg, "fetched here from a package file the operator trusts, not from a registry: a newer file updates it");
        return None;
    }
    match config::find(t, c, origin) {
        config::Found::Yes(reg, _) => Some(reg),
        config::Found::Commented(line) => {
            r.fail("package", pkg, long(format_args!("fetched here from {}, whose line ({}) in {} starts with #: a package is asked only of the registry it came from",
                                                     origin, line, config::PATH)).as_str());
            None
        }
        config::Found::No => {
            r.fail("package", pkg, long(format_args!("fetched here from {}, which {} no longer names: a package is asked only of the registry it came from",
                                                     origin, config::PATH)).as_str());
            None
        }
    }
}

/// A package fetched here from two registries: which is meant is not guessed.
fn two_origins(r: &mut Rows, pkg: &str, a: &Cell, b: &Cell) {
    r.fail("package", pkg, long(format_args!("fetched here from both {} and {}: which is meant is not guessed - `godspeed list fetched` shows which copy came from where, and `godspeed remove` takes one away",
                                             a.as_str(), b.as_str())).as_str());
}

/// `f` with `reg` ready to reach: its warnings said, its address read.
fn on(r: &mut Rows, c: &config::Config, reg: config::Reg, now: u64, roots: &Roots,
      f: &mut dyn FnMut(&packages::Ready<'_>, &Roots, &mut Rows)) {
    let held = reaching(r, reg);
    let reg = held.get();
    let url = match config::url(reg.url) {
        Ok(u) => u,
        Err(why) => return r.fail("registry", reg.url, why),
    };
    let ready = packages::Ready {
        reg, url, now,
        timeout: config::number_of(c.get("timeout-secs")),
        max_bytes: config::number_of(c.get("max-package-mib")) as u64 * 1024 * 1024,
    };
    f(&ready, roots, r);
}

/// `godspeed search <word>` and `godspeed list available`: one page through every registry searched, each row
/// saying where it came from when there are several (backlog/fixed/115).
#[inline(never)]
fn listing(ctx: &ServiceContext, r: &mut Rows, word: Option<&str>, from: usize) {
    let registries = match read_settings(ctx, r) {
        Some((_, c)) => c.count(),
        None => return,
    };
    let mut page = packages::Page { word, from, registries, total: 0, shown: 0 };
    let mut set = false;
    with_ready(ctx, r, Pick::Each, &mut |ready, roots, r| {
        if !set {
            page.columns(r);
            set = true;
        }
        packages::search(ctx, r, ready, roots, &mut page);
    });
    if registries > 1 && set && !r.failed {
        let count = page.count();
        r.note(format_args!("{}every registry's chain verified - `godspeed trust` shows what each is signed by", count.as_str()));
    }
}

/// `godspeed list updates`: each fetched package against the registry IT came from (an installed package
/// will update from its origin, `utilities/61_godspeed.md` 2), one registry at a time.
#[inline(never)]
fn list_updates(ctx: &ServiceContext, r: &mut Rows) {
    let mut all = [packages::Fetched::EMPTY_PUB; packages::MAX_PACKAGES];
    let mut more = false;
    let n = match packages::newest(ctx, &mut all, &mut more) {
        Ok(n) => n,
        Err(e) => return r.fail("fetched", packages::DIR, cell(format_args!("could not be listed: {:?}", e)).as_str()),
    };
    if n == 0 {
        return r.note(format_args!("nothing is fetched here, so nothing can be newer"));
    }
    if more { r.note(format_args!("more packages are fetched here than are asked about")); }
    let mut done = [false; packages::MAX_PACKAGES];
    for i in 0..n {
        if done[i] { continue; }
        let reg_name = cell(format_args!("{}", all[i].registry()));
        for j in i..n { if all[j].registry() == reg_name.as_str() { done[j] = true; } }
        // Trusted by the operator, from a file: no registry has a newer one to offer.
        if reg_name.as_str() == check::OPERATOR {
            r.note(format_args!("an unpublished package trusted by the operator is updated by installing a newer file"));
            continue;
        }
        with_ready(ctx, r, Pick::Named(reg_name.as_str()), &mut |ready, roots, r| packages::updates(ctx, r, ready, roots, &all[..n]));
    }
}

/// `godspeed trust`: what this machine has accepted from every registry it knows.
#[inline(never)]
fn trust_show(ctx: &ServiceContext, r: &mut Rows) {
    let Some((mut t, c)) = read_settings(ctx, r) else { return };
    r.columns(&["key", "value", "note"]);
    config::each_registry(&mut t, &c, |reg, _| chain::show(ctx, r, reg));
    keys::show(ctx, r);
}

/// `godspeed trust reset <registry>`. The shell asked `[y/N]` first.
#[inline(never)]
fn trust_reset(ctx: &ServiceContext, r: &mut Rows, name: &str) {
    let mut t = match settings(ctx, r) {
        Ok(t) => t,
        Err(why) => return r.fail("config", "unreadable", why.as_str()),
    };
    // Forgetting is allowed whatever else the file says: it is how a pin that changed is met again.
    let c = config::read(&mut t, |_| {});
    if let Some(reg) = named(&mut t, &c, r, name) {
        chain::reset(ctx, r, &reg.get());
    }
}

fn first_line(b: &[u8]) -> &str {
    let end = b.iter().position(|&c| c == b'\r' || c == b'\n').unwrap_or(b.len());
    core::str::from_utf8(&b[..end]).unwrap_or("(not text)")
}

/// Which step failed, and why, in words a person can act on.
pub(crate) fn failure(f: &https::Fail, folder: &str, clock: &str) -> (&'static str, Cell) {
    use https::Fail::*;
    match *f {
        NoRandom => ("tls", cell(format_args!("this machine has no random numbers to make a key from, and a key share must not be guessable - `random status` says why"))),
        // Which of the ways a name fails, because they are acted on differently: a name nobody has is not
        // fixed by checking the cable, and a channel that answered out of step is not fixed by either.
        Resolve(gs::Error::NotFound) => ("address", cell(format_args!("no such name - the DNS server answered, with no address for it"))),
        Resolve(gs::Error::Unavailable) => ("address", cell(format_args!("no DNS server answered - is the network up? (`net`)"))),
        Resolve(e) => ("address", cell(format_args!("the name was not resolved: net-stack's answer was {:?} - its log says why", e))),
        Connect => ("connect", cell(format_args!("no TCP connection - net-stack's log says why"))),
        Transport => ("connect", cell(format_args!("the connection broke before the answer was complete"))),
        Timeout => ("connect", cell(format_args!("no answer within timeout-secs"))),
        Closed => ("connect", cell(format_args!("the server closed the connection before the answer was complete"))),
        Http(why) => ("http", cell(format_args!("the answer is not HTTP this client reads: {}", why))),
        Refused => ("http", cell(format_args!("the answer was refused part way (too large, or not what was asked for)"))),
        Framing(e) | Tls(e) => ("tls", match e {
            TlsError::CertificateRejected(p) => match p {
                CertProblem::Expired => cell(format_args!("the server's certificate has expired - or the clock is ahead ({})", clock)),
                CertProblem::NotYetValid => cell(format_args!("the server's certificate is not valid yet - or the clock is behind ({})", clock)),
                CertProblem::UnknownIssuer => cell(format_args!("the certificate does not reach any root in {}", folder)),
                CertProblem::NameMismatch => cell(format_args!("the certificate is for another name")),
                CertProblem::UnsupportedAlgorithm => cell(format_args!("the certificate is not ECDSA P-256 or P-384, which is all this client checks")),
                CertProblem::WrongCode => cell(format_args!("the code does not match: this is NOT the machine you were given, and nothing was fetched. (A machine reached by an address other than its own does not match either.)")),
                CertProblem::BadRoot => cell(format_args!("a file in {} is not a certificate", folder)),
                other => cell(format_args!("the certificate was refused: {:?}", other)),
            },
            // 40 is handshake_failure: nothing offered was acceptable. This client offers ECDSA signatures only, so a
            // server whose only certificate is RSA - common still - answers exactly this.
            TlsError::AlertReceived(40) => cell(format_args!("the server refused the handshake (alert 40) - most often it has only an RSA certificate, and this client checks ECDSA only")),
            TlsError::AlertReceived(a) => cell(format_args!("the server ended the handshake (alert {})", a)),
            TlsError::HelloRetryRequest => cell(format_args!("the server does not take X25519, the one key exchange offered")),
            TlsError::ProtocolVersion => cell(format_args!("the server does not speak TLS 1.3")),
            other => cell(format_args!("{:?}", other)),
        }),
    }
}
