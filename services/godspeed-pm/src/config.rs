// SPDX-License-Identifier: GPL-2.0-only
//! The package manager's configuration (`docs/developer-services-design.md` 10.8): the registries it knows and
//! the one in use, the plain settings, how each is checked, and how the file is read (backlog/fixed/114).
//!
//! Names nothing outside `core`, so `scripts/host_test_check.py` compiles this file on its own and runs its tests
//! on the host. Everything that touches the machine is in `main.rs`, which gives the file to [`read`] as a [`Text`].
//!
//! # The file
//!
//! ```text
//! registry <name> <url> <sha256:pin>     one line per registry this machine knows, as many as wanted
//! use <name>                             the one in use: searched, installed from
//! tls-roots /system/services/godspeed/roots/   plain settings, `key value`
//! # registry old https://... sha256:...  `#` starts a comment, so a `#` in front turns a line off
//! ```
//!
//! THE FILE IS THE OPERATOR'S. The program writes it once, on first start, when it does not exist, and never
//! again: a command that changes something (`godspeed registry add`, `use`, `godspeed config set`) checks what it
//! was given and prints the line to put in the file. A file a program rewrites can be cut half-written by a power
//! cut (`fs` keeps metadata crash-consistent, not contents, CLAUDE.md 6.1), and is not plainly its owner's.
//!
//! THE FILE IS READ THROUGH A WINDOW, one line at a time ([`Lines`]), so nothing bounds how many registries it
//! holds: only one line's length is bounded ([`LINE_MAX`]). Every command reads the whole file and refuses one
//! with a problem, naming its line; `godspeed registry` names every problem, not only the first.
//!
//! Exactly one registry is in use, so no package is ever found in two places and there is no priority to decide.
//! A file written before registries had names - `registry <url>` and `trust-root <pin>` - reads as one registry
//! called `default`.
//!
//! WHAT A NEW MACHINE STARTS WITH is not Rust: it is `services/godspeed-pm/default-config` ([`SHIPPED`]), in this
//! file's own form plus `retired` lines, which say where a shipped registry has moved from ([`moved`]).

/// The file, in the service's own folder (`docs/filesystem-layout.md`, L2).
pub const DIR: &str = "/system/services/godspeed";
pub const PATH: &str = "/system/services/godspeed/config";
/// The longest line read. A registry line is under 200 characters; a longer line is named by number, not cut.
pub const LINE_MAX: usize = 512;
/// How much of the file is held at a time: one line and the start of the next.
const WINDOW: usize = 1024;
/// The longest registry name.
pub const NAME_MAX: usize = 32;
/// The longest registry address.
pub const URL_MAX: usize = 400;
/// A signing root: `sha256:` and 64 hex digits.
pub const PIN_LEN: usize = 71;
/// The longest plain setting's value.
pub const VALUE_MAX: usize = 200;
/// The largest first-start file: the shipped registries and every setting. A host test keeps it inside.
pub const FIRST_MAX: usize = 4096;

/// What a new machine starts with (backlog/fixed/114): its registries and the one in use, and the addresses those
/// registries have left. Changing the official registry's address is changing this file.
#[cfg(not(feature = "simulated-domain"))]
pub const SHIPPED: &[u8] = include_bytes!("../default-config");
/// THE MOVE, REHEARSED (`osdev test registry-domain`, never an image): the default registry at a domain of its
/// own, and the `workers.dev` address it has left.
#[cfg(feature = "simulated-domain")]
pub const SHIPPED: &[u8] = include_bytes!("../default-config-simulated");

/// One plain setting: its name, its default, and what it is (shown by `godspeed config`).
pub struct Key {
    pub name: &'static str,
    pub default: &'static str,
    pub about: &'static str,
}

/// Every plain setting, in the order the file and `godspeed config` show them.
pub const KEYS: [Key; 4] = [
    Key {
        name: "tls-roots",
        default: "/system/services/godspeed/roots/",
        about: "the folder of certificate authorities TLS accepts, one DER file each",
    },
    Key { name: "timeout-secs", default: "30", about: "how long a request may go with nothing moving" },
    Key { name: "max-package-mib", default: "64", about: "the largest package that will be downloaded" },
    Key {
        name: "offline-max-age-days",
        default: "30",
        about: "how old a package file's registry check may be before installing it asks (`accept-old`)",
    },
];

/// The folder the default root is written to on first start, and the root itself.
pub const DEFAULT_ROOTS: &str = "/system/services/godspeed/roots/";
pub const DEFAULT_ROOT_FILE: &str = "/system/services/godspeed/roots/isrg-root-x2.der";

/// A registry: what it is called here, where it is, and the root its metadata must be signed by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Registry<'f> {
    pub name: &'f str,
    pub url: &'f str,
    pub pin: &'f str,
}

/// Where a value came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    File,
    Default,
}

impl Source {
    pub fn word(self) -> &'static str {
        match self {
            Source::File => "file",
            Source::Default => "default",
        }
    }
}

// ---- READING THROUGH A WINDOW -------------------------------------------------------------------------------

/// Where the file's bytes come from: the disk on the machine, a byte string in a test and for [`SHIPPED`].
pub trait Text {
    /// Up to `buf.len()` bytes from `at`; 0 at the end. `Err` when the file cannot be read.
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, ()>;
}

/// Bytes already in memory, read as a [`Text`].
pub struct Bytes<'b>(pub &'b [u8]);

impl Text for Bytes<'_> {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, ()> {
        let at = (at as usize).min(self.0.len());
        let n = (self.0.len() - at).min(buf.len());
        buf[..n].copy_from_slice(&self.0[at..at + n]);
        Ok(n)
    }
}

/// One line, copied out of the window, and its number (from 1).
pub struct Line {
    b: [u8; LINE_MAX],
    n: usize,
    pub no: usize,
}

impl Line {
    pub fn new() -> Line {
        Line { b: [0; LINE_MAX], n: 0, no: 0 }
    }

    /// The line, or `None` when it is not text.
    pub fn text(&self) -> Option<&str> {
        core::str::from_utf8(&self.b[..self.n]).ok()
    }
}

/// What [`Lines::next`] found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    /// A line, in the [`Line`] given.
    Line,
    /// A line longer than [`LINE_MAX`], skipped; the `Line`'s number says which.
    TooLong,
    /// The file could not be read.
    Unreadable,
    End,
}

/// A file's lines, read a window at a time. `\n` ends a line, a `\r` before it is dropped, and a last line with
/// no `\n` is a line. The [`Text`] is passed to each call rather than held, so a second reading of the same file
/// can run inside the first (the duplicate-name check does).
pub struct Lines {
    win: [u8; WINDOW],
    start: usize,
    end: usize,
    at: u64,
    no: usize,
    eof: bool,
    /// Inside a line already known to be too long: what is read is dropped until its end.
    skipping: bool,
}

impl Lines {
    pub fn new() -> Lines {
        Lines { win: [0; WINDOW], start: 0, end: 0, at: 0, no: 0, eof: false, skipping: false }
    }

    pub fn next<T: Text>(&mut self, t: &mut T, line: &mut Line) -> Step {
        loop {
            if let Some(i) = self.win[self.start..self.end].iter().position(|&b| b == b'\n') {
                let (s, e) = (self.start, self.start + i);
                self.start = e + 1;
                self.no += 1;
                line.no = self.no;
                if self.skipping {
                    self.skipping = false;
                    return Step::TooLong;
                }
                return self.take(s, e, line);
            }
            if self.eof {
                if self.skipping {
                    self.skipping = false;
                    self.start = self.end;
                    self.no += 1;
                    line.no = self.no;
                    return Step::TooLong;
                }
                if self.start < self.end {
                    let (s, e) = (self.start, self.end);
                    self.start = self.end;
                    self.no += 1;
                    line.no = self.no;
                    return self.take(s, e, line);
                }
                return Step::End;
            }
            if self.end - self.start > LINE_MAX + 1 {
                // No end in more than a whole line's worth (and a CR before it): too long, whatever follows. Drop what is held.
                self.skipping = true;
                self.start = 0;
                self.end = 0;
            } else if self.start > 0 {
                self.win.copy_within(self.start..self.end, 0);
                self.end -= self.start;
                self.start = 0;
            }
            match t.read_at(self.at, &mut self.win[self.end..]) {
                Err(()) => return Step::Unreadable,
                Ok(0) => self.eof = true,
                Ok(n) => {
                    self.at += n as u64;
                    self.end += n;
                }
            }
        }
    }

    fn take(&self, s: usize, mut e: usize, line: &mut Line) -> Step {
        if e > s && self.win[e - 1] == b'\r' {
            e -= 1;
        }
        if e - s > LINE_MAX {
            return Step::TooLong;
        }
        line.b[..e - s].copy_from_slice(&self.win[s..e]);
        line.n = e - s;
        Step::Line
    }
}

// ---- WHAT A LINE SAYS ---------------------------------------------------------------------------------------

/// One line of the file, read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Entry<'l> {
    /// Empty, or only a comment.
    Blank,
    Registry(Registry<'l>),
    /// `registry <url>`, the form from before registries had names.
    OldRegistry(&'l str),
    /// `trust-root <pin>`, its pin, from the same time.
    TrustRoot(&'l str),
    Use(&'l str),
    /// `retired <name> <old url>`: in the shipped file only.
    Retired(&'l str, &'l str),
    /// A plain setting: its place in [`KEYS`], and its value.
    Setting(usize, &'l str),
}

/// What is wrong, as a word for the message: the key, or the name, the problem is about.
type Wrong<'l> = (Bad, &'l str);

/// What one line says, or why it says nothing that can be used.
pub fn entry(raw: &str) -> Result<Entry<'_>, Wrong<'_>> {
    let line = raw.split('#').next().unwrap_or("").trim();
    if line.is_empty() {
        return Ok(Entry::Blank);
    }
    let mut words = line.split_whitespace();
    let key = words.next().unwrap_or("");
    let (w1, w2, w3, w4) = (words.next(), words.next(), words.next(), words.next());
    match key {
        "registry" => match (w1, w2, w3, w4) {
            (Some(name), Some(url), Some(pin), None) => {
                let r = Registry { name, url, pin };
                check_registry(&r).map_err(|why| (Bad::Invalid(why), "registry"))?;
                Ok(Entry::Registry(r))
            }
            (Some(url), None, None, None) => self::url(url).map(|_| Entry::OldRegistry(url)).map_err(|why| (Bad::Invalid(why), "registry")),
            (None, ..) => Err((Bad::NoValue, "registry")),
            _ => Err((Bad::RegistryForm, "registry")),
        },
        "trust-root" => match (w1, w2) {
            (Some(pin), None) => pin_check(pin).map(|_| Entry::TrustRoot(pin)).map_err(|why| (Bad::Invalid(why), "trust-root")),
            (None, _) => Err((Bad::NoValue, "trust-root")),
            _ => Err((Bad::Invalid("one value"), "trust-root")),
        },
        "use" => match (w1, w2) {
            (Some(name), None) => name_check(name).map(|_| Entry::Use(name)).map_err(|why| (Bad::Invalid(why), "use")),
            (None, _) => Err((Bad::NoValue, "use")),
            _ => Err((Bad::Invalid("one registry's name"), "use")),
        },
        "retired" => match (w1, w2, w3) {
            (Some(name), Some(old), None) => {
                name_check(name).map_err(|why| (Bad::Invalid(why), "retired"))?;
                self::url(old).map_err(|why| (Bad::Invalid(why), "retired"))?;
                Ok(Entry::Retired(name, old))
            }
            _ => Err((Bad::Invalid("retired <name> <old address>"), "retired")),
        },
        _ => {
            let Some(i) = KEYS.iter().position(|k| k.name == key) else {
                return Err((Bad::UnknownKey, key));
            };
            match (w1, w2) {
                (None, _) => Err((Bad::NoValue, key)),
                (Some(_), Some(_)) => Err((Bad::Invalid("one value"), key)),
                (Some(v), None) => check(key, v).map(|_| Entry::Setting(i, v)).map_err(|why| (Bad::Invalid(why), key)),
            }
        }
    }
}

/// A registry line turned off with a `#` in front: what it would be, so `use` naming it can say so.
pub fn commented_registry(raw: &str) -> Option<Registry<'_>> {
    let t = raw.trim_start();
    if !t.starts_with('#') {
        return None;
    }
    match entry(t.trim_start_matches('#').trim_start()) {
        Ok(Entry::Registry(r)) => Some(r),
        _ => None,
    }
}

// ---- THE FILE, CHECKED --------------------------------------------------------------------------------------

/// A short string kept by value, so what was read outlives the window it was read through.
#[derive(Clone, Copy)]
pub struct Small<const N: usize> {
    b: [u8; N],
    n: usize,
}

impl<const N: usize> Small<N> {
    pub const EMPTY: Small<N> = Small { b: [0; N], n: 0 };

    /// `s`, cut at `N` bytes on a character boundary. Every caller has checked its length already.
    pub fn of(s: &str) -> Small<N> {
        let mut n = s.len().min(N);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        let mut b = [0; N];
        b[..n].copy_from_slice(&s.as_bytes()[..n]);
        Small { b, n }
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.b[..self.n]).unwrap_or("")
    }
}

impl<const N: usize> PartialEq for Small<N> {
    fn eq(&self, o: &Self) -> bool {
        self.as_str() == o.as_str()
    }
}
impl<const N: usize> Eq for Small<N> {}

impl<const N: usize> core::fmt::Debug for Small<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}

/// A registry kept by value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Reg {
    name: Small<NAME_MAX>,
    url: Small<URL_MAX>,
    pin: Small<PIN_LEN>,
}

impl Reg {
    pub fn of(r: &Registry<'_>) -> Reg {
        Reg { name: Small::of(r.name), url: Small::of(r.url), pin: Small::of(r.pin) }
    }

    pub fn get(&self) -> Registry<'_> {
        Registry { name: self.name.as_str(), url: self.url.as_str(), pin: self.pin.as_str() }
    }
}

/// The configuration as read. A file with a problem is never half used: `problem` makes every command refuse
/// until it is fixed. Only what every command needs is kept; a registry is looked up by [`find`] and [`in_use`].
pub struct Config {
    values: [(Small<VALUE_MAX>, Source); KEYS.len()],
    /// The `use` line's name, and its line.
    use_name: Option<(Small<NAME_MAX>, usize)>,
    /// How many registry lines there are, and the first.
    registries: usize,
    first: Option<Reg>,
    /// The file is in the form from before registries had names: this is its one registry, `default`.
    legacy: Option<Reg>,
    pub problem: Option<Problem>,
}

/// What is wrong with the file, and on which line (0 for the file as a whole). `word` is the key or name it is
/// about; `at` another line it involves (where a name was first used, where a registry is commented out).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Problem {
    pub line: usize,
    pub what: Bad,
    pub word: Small<64>,
    pub at: usize,
}

impl Problem {
    fn new(line: usize, what: Bad, word: &str) -> Problem {
        Problem { line, what, word: Small::of(word), at: 0 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bad {
    UnknownKey,
    NoValue,
    /// Set twice (a setting, or `use`).
    Twice,
    Invalid(&'static str),
    /// A `registry` line that is neither `<name> <url> <pin>` nor the old one-word form.
    RegistryForm,
    /// Two registries with one name; `at` is the first.
    SameName,
    /// `use` names a registry the file does not have.
    NoSuchRegistry,
    /// `use` names a registry whose line is commented out; `at` is that line.
    CommentedOut,
    /// Several registries and no `use` line: which one is meant is not the program's to guess.
    NoneInUse,
    /// `trust-root` beside a named registry, where the pin belongs on the registry's own line.
    StrayTrustRoot,
    /// The old one-registry form and named registries together.
    Mixed,
    /// `retired` outside the shipped file: where a shipped registry has moved is the image's to say.
    RetiredHere,
    NotText,
    TooLong,
    Unreadable,
}

impl Config {
    pub fn get(&self, key: &str) -> &str {
        // Every caller names a key from `KEYS`; an unknown one reads as empty, which every check refuses.
        KEYS.iter().position(|k| k.name == key).map(|i| self.values[i].0.as_str()).unwrap_or("")
    }

    /// Plain setting `i` of [`KEYS`], and where it came from.
    pub fn value(&self, i: usize) -> (&str, Source) {
        (self.values[i].0.as_str(), self.values[i].1)
    }
}

/// Read the whole file and check every line. `shipped` is the shipped file ([`SHIPPED`]), where `retired` lines
/// belong and the old form does not. `each` is told every problem, in order; the first is also `problem`.
pub fn read<T: Text>(t: &mut T, shipped: bool, mut each: impl FnMut(&Problem)) -> Config {
    let mut c = Config {
        values: core::array::from_fn(|i| (Small::of(KEYS[i].default), Source::Default)),
        use_name: None,
        registries: 0,
        first: None,
        legacy: None,
        problem: None,
    };
    let mut note = |c: &mut Config, p: Problem| {
        each(&p);
        if c.problem.is_none() {
            c.problem = Some(p);
        }
    };
    let mut set = 0u32;
    let mut legacy_url: Option<Small<URL_MAX>> = None;
    let mut legacy_pin: Option<(Small<PIN_LEN>, usize)> = None;
    let mut seen = Seen::new();
    let mut lines = Lines::new();
    let mut line = Line::new();
    loop {
        match lines.next(t, &mut line) {
            Step::End => break,
            Step::Unreadable => {
                note(&mut c, Problem::new(0, Bad::Unreadable, ""));
                break;
            }
            Step::TooLong => {
                note(&mut c, Problem::new(line.no, Bad::TooLong, ""));
                continue;
            }
            Step::Line => {}
        }
        let no = line.no;
        let Some(raw) = line.text() else {
            note(&mut c, Problem::new(no, Bad::NotText, ""));
            continue;
        };
        match entry(raw) {
            Err((bad, word)) => note(&mut c, Problem::new(no, bad, word)),
            Ok(Entry::Blank) => {}
            Ok(Entry::Registry(r)) => {
                // A name met before is checked by reading the file again up to here; most never are (`Seen`).
                if seen.maybe(r.name) {
                    if let Some(first) = earlier(t, r.name, no) {
                        note(&mut c, Problem { at: first, ..Problem::new(no, Bad::SameName, r.name) });
                        continue;
                    }
                }
                seen.add(r.name);
                if c.first.is_none() {
                    c.first = Some(Reg::of(&r));
                }
                c.registries += 1;
            }
            Ok(Entry::OldRegistry(_) | Entry::TrustRoot(_)) if shipped => {
                note(&mut c, Problem::new(no, Bad::RegistryForm, "registry"));
            }
            Ok(Entry::OldRegistry(u)) => match legacy_url {
                None => legacy_url = Some(Small::of(u)),
                Some(_) => note(&mut c, Problem::new(no, Bad::RegistryForm, "registry")),
            },
            Ok(Entry::TrustRoot(p)) => match legacy_pin {
                None => legacy_pin = Some((Small::of(p), no)),
                Some(_) => note(&mut c, Problem::new(no, Bad::Twice, "trust-root")),
            },
            Ok(Entry::Use(n)) => match c.use_name {
                None => c.use_name = Some((Small::of(n), no)),
                Some(_) => note(&mut c, Problem::new(no, Bad::Twice, "use")),
            },
            Ok(Entry::Retired(..)) => {
                if !shipped {
                    note(&mut c, Problem::new(no, Bad::RetiredHere, "retired"));
                }
            }
            Ok(Entry::Setting(i, v)) => {
                if set & (1 << i) != 0 {
                    note(&mut c, Problem::new(no, Bad::Twice, KEYS[i].name));
                } else {
                    set |= 1 << i;
                    c.values[i] = (Small::of(v), Source::File);
                }
            }
        }
    }
    // The old form is one registry called `default`, unless named ones exist too, which is a mix nobody wrote.
    if let Some(url) = legacy_url {
        if c.registries > 0 {
            note(&mut c, Problem::new(0, Bad::Mixed, "registry"));
        } else {
            let pin = match legacy_pin {
                Some((p, _)) => p,
                None => shipped_in_use().pin,
            };
            c.legacy = Some(Reg { name: Small::of("default"), url, pin });
        }
    } else if let Some((_, line)) = legacy_pin {
        note(&mut c, Problem::new(line, Bad::StrayTrustRoot, "trust-root"));
    }
    match c.use_name {
        Some((name, line)) => match find(t, &c, name.as_str()) {
            Found::Yes(..) => {}
            Found::Commented(at) => note(&mut c, Problem { at, ..Problem::new(line, Bad::CommentedOut, name.as_str()) }),
            Found::No => note(&mut c, Problem::new(line, Bad::NoSuchRegistry, name.as_str())),
        },
        None if c.registries > 1 => note(&mut c, Problem::new(0, Bad::NoneInUse, "use")),
        None => {}
    }
    c
}

/// Where a registry is in the file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Found {
    /// The registry, and its line (0 when it is not in the file: the old form, or the shipped default).
    Yes(Reg, usize),
    /// Not there, but a line with a `#` in front would be it: that line.
    Commented(usize),
    No,
}

/// Registry `name`, read from the file again.
pub fn find<T: Text>(t: &mut T, c: &Config, name: &str) -> Found {
    if let Some(l) = &c.legacy {
        return if l.name.as_str() == name { Found::Yes(*l, 0) } else { Found::No };
    }
    if c.registries == 0 {
        // A file that names no registry knows the shipped one, as a new machine does.
        let s = shipped_in_use();
        return if s.name.as_str() == name { Found::Yes(s, 0) } else { Found::No };
    }
    let mut lines = Lines::new();
    let mut line = Line::new();
    let mut commented = None;
    loop {
        match lines.next(t, &mut line) {
            Step::Line => {}
            Step::TooLong => continue,
            Step::Unreadable | Step::End => break,
        }
        let Some(raw) = line.text() else { continue };
        match entry(raw) {
            Ok(Entry::Registry(r)) if r.name == name => return Found::Yes(Reg::of(&r), line.no),
            Ok(Entry::Blank) if commented.is_none() && commented_registry(raw).is_some_and(|r| r.name == name) => {
                commented = Some(line.no);
            }
            _ => {}
        }
    }
    commented.map_or(Found::No, Found::Commented)
}

/// The registry in use. Only asked of a file with no problem.
pub fn in_use<T: Text>(t: &mut T, c: &Config) -> Reg {
    in_use_here(t, c).unwrap_or_else(shipped_in_use)
}

fn in_use_here<T: Text>(t: &mut T, c: &Config) -> Option<Reg> {
    if let Some((name, _)) = &c.use_name {
        if let Found::Yes(r, _) = find(t, c, name.as_str()) {
            return Some(r);
        }
    }
    c.legacy.or(c.first)
}

/// Each registry the file knows, in order, with its line (0 for one not in the file).
pub fn each_registry<T: Text>(t: &mut T, c: &Config, mut f: impl FnMut(&Registry<'_>, usize)) {
    if let Some(l) = &c.legacy {
        return f(&l.get(), 0);
    }
    if c.registries == 0 {
        return f(&shipped_in_use().get(), 0);
    }
    let mut lines = Lines::new();
    let mut line = Line::new();
    loop {
        match lines.next(t, &mut line) {
            Step::Line => {}
            Step::TooLong => continue,
            Step::Unreadable | Step::End => break,
        }
        if let Some(Ok(Entry::Registry(r))) = line.text().map(entry) {
            f(&r, line.no);
        }
    }
}

/// The first line before `before` that is a registry called `name`.
fn earlier<T: Text>(t: &mut T, name: &str, before: usize) -> Option<usize> {
    let mut lines = Lines::new();
    let mut line = Line::new();
    loop {
        match lines.next(t, &mut line) {
            Step::Line => {}
            Step::TooLong => continue,
            Step::Unreadable | Step::End => return None,
        }
        if line.no >= before {
            return None;
        }
        if let Some(Ok(Entry::Registry(r))) = line.text().map(entry) {
            if r.name == name {
                return Some(line.no);
            }
        }
    }
}

/// Which names may have been met: two bits of 2048 per name. A name whose bits are not both set was never met,
/// so only a likely repeat costs a second reading of the file. Bounded, whatever the number of registries.
struct Seen([u64; 32]);

impl Seen {
    fn new() -> Seen {
        Seen([0; 32])
    }

    fn bits(name: &str) -> [usize; 2] {
        // FNV-1a, 64-bit.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in name.bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        [(h % 2048) as usize, ((h >> 32) % 2048) as usize]
    }

    fn maybe(&self, name: &str) -> bool {
        Seen::bits(name).iter().all(|&b| self.0[b / 64] & (1 << (b % 64)) != 0)
    }

    fn add(&mut self, name: &str) {
        for b in Seen::bits(name) {
            self.0[b / 64] |= 1 << (b % 64);
        }
    }
}

// ---- THE SHIPPED FILE ---------------------------------------------------------------------------------------

/// The registry a new machine uses: [`SHIPPED`]'s `use`. A host test keeps the shipped file reading.
pub fn shipped_in_use() -> Reg {
    shipped_in_use_of(SHIPPED)
}

fn shipped_in_use_of(bytes: &[u8]) -> Reg {
    let mut t = Bytes(bytes);
    let c = read(&mut t, true, |_| {});
    in_use_here(&mut t, &c).unwrap_or(Reg { name: Small::EMPTY, url: Small::EMPTY, pin: Small::EMPTY })
}

/// `r` at the address its registry has moved to, when [`SHIPPED`] says so: a `retired <name> <old>` line whose
/// old address is `r`'s, naming a shipped registry signed by `r`'s root and now elsewhere. Its name and root
/// are kept, so what this machine has accepted from it and the packages fetched from it carry over. A registry
/// signed by another root is never moved, whatever its address, because the root is what says which it is.
pub fn moved(r: &Registry<'_>) -> Option<Reg> {
    moved_in(SHIPPED, r)
}

fn moved_in(shipped: &[u8], r: &Registry<'_>) -> Option<Reg> {
    let c = read(&mut Bytes(shipped), true, |_| {});
    let mut lines = Lines::new();
    let mut line = Line::new();
    let mut t = Bytes(shipped);
    loop {
        match lines.next(&mut t, &mut line) {
            Step::Line => {}
            Step::TooLong => continue,
            Step::Unreadable | Step::End => return None,
        }
        let Some(Ok(Entry::Retired(name, old))) = line.text().map(entry) else { continue };
        if !same_address(r.url, old) {
            continue;
        }
        if let Found::Yes(s, _) = find(&mut Bytes(shipped), &c, name) {
            if s.pin.as_str() == r.pin && !same_address(r.url, s.url.as_str()) {
                return Some(Reg { name: Small::of(r.name), url: s.url, pin: s.pin });
            }
        }
    }
}

/// The file written on first start: the shipped registries and the one in use, every setting at its default,
/// and what each is, so the file always shows what is in effect and nothing is a hidden default (26.4). `None`
/// when it would not fit `out`.
pub fn first_start_file(out: &mut [u8]) -> Option<usize> {
    let mut w = Out { buf: out, n: 0 };
    w.put("# The godspeed package manager's settings. `#` starts a comment, so a `#` in front turns a line off.\n");
    w.put("# Read by every command and never written by one: change it with `edit`. `godspeed config` and\n");
    w.put("# `godspeed registry` show what is in effect, and name any line that does not read.\n");
    w.put("\n");
    w.put("# The registries this machine knows: a name, an address, and the root its metadata is signed by.\n");
    w.put("# Exactly one is in use. `godspeed registry add` checks a registry and prints its line to put here.\n");
    let mut lines = Lines::new();
    let mut line = Line::new();
    let mut t = Bytes(SHIPPED);
    while lines.next(&mut t, &mut line) == Step::Line {
        let Some(raw) = line.text() else { continue };
        if let Ok(Entry::Registry(_) | Entry::Use(_)) = entry(raw) {
            w.put(raw.split('#').next().unwrap_or("").trim());
            w.put("\n");
        }
    }
    for k in KEYS.iter() {
        w.put("\n# ");
        w.put(k.about);
        w.put("\n");
        w.put(k.name);
        w.put(" ");
        w.put(k.default);
        w.put("\n");
    }
    (!w.overflow()).then_some(w.n)
}

struct Out<'b> {
    buf: &'b mut [u8],
    n: usize,
}

impl Out<'_> {
    fn put(&mut self, s: &str) {
        let b = s.as_bytes();
        // Once past the end nothing more is copied, but `n` keeps counting so `overflow` can say so.
        if self.n < self.buf.len() {
            let end = (self.n + b.len()).min(self.buf.len());
            self.buf[self.n..end].copy_from_slice(&b[..end - self.n]);
        }
        self.n += b.len();
    }
    fn overflow(&self) -> bool {
        self.n > self.buf.len()
    }
}

// ---- EACH VALUE, CHECKED ------------------------------------------------------------------------------------

/// Whether `value` is acceptable for plain setting `key`, and if not, why, in words a person can act on.
pub fn check(key: &str, value: &str) -> Result<(), &'static str> {
    match key {
        "tls-roots" => {
            if value.starts_with('/') && value.ends_with('/') && value.len() > 1 && value.len() <= VALUE_MAX
                && !value.contains("//") {
                Ok(())
            } else {
                Err("tls-roots is a folder: a full path ending in /, at most 200 characters")
            }
        }
        "timeout-secs" => number(value, 1, 100, "timeout-secs is a whole number of seconds, 1 to 100"),
        "max-package-mib" => number(value, 1, 4096, "max-package-mib is a whole number, 1 to 4096"),
        "offline-max-age-days" => number(value, 0, 3650, "offline-max-age-days is a whole number of days, 0 to 3650"),
        _ => Err("no such setting"),
    }
}

/// Whether a registry can be known: a name, an address, a pin.
pub fn check_registry(r: &Registry<'_>) -> Result<(), &'static str> {
    name_check(r.name)?;
    url(r.url)?;
    pin_check(r.pin)
}

/// A registry's name: what `use` calls it. Letters, digits and hyphens.
pub fn name_check(name: &str) -> Result<(), &'static str> {
    let ok = !name.is_empty() && name.len() <= NAME_MAX && !name.starts_with('-')
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok { Ok(()) } else { Err("a registry's name is 1 to 32 lower-case letters, digits and hyphens") }
}

/// Whether two registry addresses name the same place: the same scheme, host, port and path once read, so a
/// trailing `/` or a written-out `:443` does not make one address two. An address that does not read is the
/// same as nothing.
pub fn same_address(a: &str, b: &str) -> bool {
    plain(a) == plain(b) && matches!((url(a), url(b)), (Ok(x), Ok(y)) if x == y)
}

/// The registry's signing root: `sha256:` and 64 hex digits.
pub fn pin_check(pin: &str) -> Result<(), &'static str> {
    let ok = pin.strip_prefix("sha256:").is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
    if ok { Ok(()) } else { Err("a signing root is sha256: and 64 hex digits") }
}

fn number(value: &str, lo: u32, hi: u32, why: &'static str) -> Result<(), &'static str> {
    match value.parse::<u32>() {
        Ok(n) if (lo..=hi).contains(&n) => Ok(()),
        _ => Err(why),
    }
}

/// A number already checked by [`check`].
pub fn number_of(value: &str) -> u32 {
    value.parse().unwrap_or(0)
}

/// A registry address, taken apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Url<'u> {
    pub host: &'u str,
    pub port: u16,
    /// The path to the registry's root, ending in `/` (the registry's files are read relative to it).
    pub base: &'u str,
}

/// Whether a registry address is plain `http://`: read with no TLS, so what is fetched is visible on the network.
/// The signatures are what make a registry trustworthy, not the transport, so nothing it serves is believed any
/// more for it (`docs/self-hosted-registry.md` 2); a command that reads one says so in a row.
pub fn plain(s: &str) -> bool {
    s.starts_with("http://")
}

/// `https://host[:port][/path]`, the host a DNS name TLS checks the certificate against; or `http://`, whose host
/// may also be an IPv4 address, since nothing is checked against its name (a lab's server). The path ends in `/`.
pub fn url(s: &str) -> Result<Url<'_>, &'static str> {
    if s.len() > URL_MAX {
        return Err("a registry's address is at most 400 characters");
    }
    let (rest, default_port, tls) = if let Some(r) = s.strip_prefix("https://") {
        (r, 443, true)
    } else if let Some(r) = s.strip_prefix("http://") {
        (r, 80, false)
    } else {
        return Err("a registry's address begins https:// (or http://, unchecked by TLS)");
    };
    let (authority, base) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if !base.ends_with('/') {
        return Err("the registry's path must end in /");
    }
    if base.bytes().any(|b| b <= b' ' || b == b'?' || b == b'#' || b >= 0x7f) {
        return Err("the registry's path has a character a URL path cannot");
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok().filter(|&p| p != 0).ok_or("the port is a number, 1 to 65535")?),
        None => (authority, default_port),
    };
    if !is_dns_name(host) && (tls || !is_ipv4(host)) {
        return Err(if tls {
            "an https registry's host must be a DNS name, which TLS checks the certificate against"
        } else {
            "the registry's host must be a DNS name or an IPv4 address"
        });
    }
    Ok(Url { host, port, base })
}

/// Any `https://host[:port][/path][?query]` page, for `godspeed check <url>`: a registry's root rules (a
/// path ending in `/`, no query) do not apply to one page read and thrown away. `base` is the whole path.
pub fn page(s: &str) -> Result<Url<'_>, &'static str> {
    let rest = s.strip_prefix("https://").ok_or("an address to check is https:// only: the transport is TLS")?;
    page_parts(rest, 443, true)
}

/// A link `download` takes: `https://` (checked by TLS, `true`) or plain `http://` (`false`), port 443 or 80 by
/// default, any path and query. A plain link's host may be an IPv4 address (`http://192.168.4.40:8000/f`): nothing
/// is checked against its name, so nothing needs one - the way a board fetches a file from a PC on its network.
pub fn link(s: &str) -> Result<(Url<'_>, bool), &'static str> {
    if let Some(rest) = s.strip_prefix("https://") {
        return page_parts(rest, 443, true).map(|u| (u, true));
    }
    if let Some(rest) = s.strip_prefix("http://") {
        return page_parts(rest, 80, false).map(|u| (u, false));
    }
    Err("a link begins http:// or https://")
}

/// `tls`: the host is checked against a certificate, so it must be a name. Otherwise an IPv4 address will do too.
fn page_parts(rest: &str, default_port: u16, tls: bool) -> Result<Url<'_>, &'static str> {
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) if rest.as_bytes()[i] == b'/' => (&rest[..i], &rest[i..]),
        Some(_) => return Err("a query goes after a path: https://host/path?query"),
        None => (rest, "/"),
    };
    if path.len() > 400 || path.bytes().any(|b| b <= b' ' || b == b'#' || b >= 0x7f) {
        return Err("the path has a character a URL path cannot, or is longer than 400");
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok().filter(|&p| p != 0).ok_or("the port is a number, 1 to 65535")?),
        None => (authority, default_port),
    };
    if !is_dns_name(host) && (tls || !is_ipv4(host)) {
        return Err(if tls {
            "the host must be a DNS name, which TLS checks the certificate against"
        } else {
            "the host must be a DNS name or an IPv4 address"
        });
    }
    Ok(Url { host, port, base: path })
}

/// Dotted-quad IPv4, each part 1 to 3 digits and at most 255 - what `gs::net::Ipv4::parse` takes, which is what
/// resolves it without asking a name server. Written here because this file is host-tested on its own.
fn is_ipv4(h: &str) -> bool {
    let mut parts = 0;
    for f in h.split('.') {
        let ok = !f.is_empty() && f.len() <= 3 && f.bytes().all(|c| c.is_ascii_digit())
            && f.parse::<u16>().is_ok_and(|v| v <= 255);
        if !ok || parts == 4 {
            return false;
        }
        parts += 1;
    }
    parts == 4
}

/// Letters, digits and hyphens in dot-separated labels, and not an address: TLS needs a name to check.
fn is_dns_name(h: &str) -> bool {
    let b = h.as_bytes();
    if b.is_empty() || b.len() > 253 {
        return false;
    }
    let labels_ok = b.split(|&c| c == b'.').all(|l| {
        !l.is_empty() && l.len() <= 63 && l[0] != b'-' && l[l.len() - 1] != b'-'
            && l.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
    });
    let last = b.rsplit(|&c| c == b'.').next().unwrap_or(b);
    labels_ok && !last.iter().all(u8::is_ascii_digit)
}

/// Epoch seconds as a UTC calendar date and time: (year, month, day, hour, minute). The days-to-civil
/// conversion is the standard one for the proleptic Gregorian calendar (Hinnant, "chrono-Compatible
/// Low-Level Date Algorithms").
pub fn civil(epoch: u64) -> (u64, u64, u64, u64, u64) {
    let days = epoch / 86_400;
    let secs = epoch % 86_400;
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day, secs / 3600, secs % 3600 / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::string::String;
    use std::vec::Vec;

    const PIN_A: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const PIN_B: &str = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    /// A file read one byte at a time: every line crosses a window's edge somewhere.
    struct Drip<'b>(&'b [u8]);
    impl Text for Drip<'_> {
        fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, ()> {
            let at = at as usize;
            if at >= self.0.len() || buf.is_empty() {
                return Ok(0);
            }
            buf[0] = self.0[at];
            Ok(1)
        }
    }

    fn all_lines<T: Text>(t: &mut T) -> Vec<(Step, usize, String)> {
        let mut lines = Lines::new();
        let mut line = Line::new();
        let mut out = Vec::new();
        loop {
            let s = lines.next(t, &mut line);
            if s == Step::End {
                return out;
            }
            let text = if s == Step::Line { String::from(line.text().unwrap_or("?")) } else { String::new() };
            out.push((s, line.no, text));
        }
    }

    fn cfg(text: &str) -> (Config, Vec<Problem>) {
        let mut all = Vec::new();
        let c = read(&mut Bytes(text.as_bytes()), false, |p| all.push(*p));
        (c, all)
    }

    fn reg_line(name: &str, url: &str, pin: &str) -> String {
        std::format!("registry {name} {url} {pin}\n")
    }

    #[test]
    fn lines_cross_the_window_and_keep_their_numbers() {
        let long = "x".repeat(LINE_MAX + 1);
        let text = std::format!("a\r\n\nb{}\n{long}\n{}\nlast", "y".repeat(LINE_MAX - 1), "z".repeat(LINE_MAX));
        for lines in [all_lines(&mut Bytes(text.as_bytes())), all_lines(&mut Drip(text.as_bytes()))] {
            let got: Vec<(Step, usize, usize)> = lines.iter().map(|(s, n, t)| (*s, *n, t.len())).collect();
            assert_eq!(got, [(Step::Line, 1, 1), (Step::Line, 2, 0), (Step::Line, 3, LINE_MAX), (Step::TooLong, 4, 0),
                             (Step::Line, 5, LINE_MAX), (Step::Line, 6, 4)]);
            assert_eq!(lines[0].2, "a", "the \\r before \\n is dropped");
        }
        // A line many windows long is skipped whole, and the lines after it are still read.
        let huge = std::format!("{}\nafter\n", "w".repeat(3 * WINDOW));
        for lines in [all_lines(&mut Bytes(huge.as_bytes())), all_lines(&mut Drip(huge.as_bytes()))] {
            let got: Vec<(Step, usize, &str)> = lines.iter().map(|(s, n, t)| (*s, *n, t.as_str())).collect();
            assert_eq!(got, [(Step::TooLong, 1, ""), (Step::Line, 2, "after")]);
        }
        // A file that ends inside a line too long is that line, too long, then nothing.
        let only = "q".repeat(3 * WINDOW);
        assert_eq!(all_lines(&mut Bytes(only.as_bytes())).iter().map(|l| (l.0, l.1)).collect::<Vec<_>>(), [(Step::TooLong, 1)]);
        assert!(all_lines(&mut Bytes(b"")).is_empty());
    }

    #[test]
    fn an_unreadable_file_says_so() {
        struct Broken;
        impl Text for Broken {
            fn read_at(&mut self, _: u64, _: &mut [u8]) -> Result<usize, ()> {
                Err(())
            }
        }
        let c = read(&mut Broken, false, |_| {});
        assert_eq!(c.problem.map(|p| p.what), Some(Bad::Unreadable));
    }

    /// The bound is one line, not a number of registries: a thousand read, the one in use found at the end.
    #[test]
    fn any_number_of_registries() {
        let mut text = String::new();
        for i in 0..1000 {
            text += &reg_line(&std::format!("r{i}"), &std::format!("https://r{i}.example/"), PIN_B);
        }
        text += "use r999\n";
        let mut t = Bytes(text.as_bytes());
        let c = read(&mut t, false, |_| {});
        assert!(c.problem.is_none(), "{:?}", c.problem);
        assert_eq!(in_use(&mut t, &c).get().url, "https://r999.example/");
        let mut n = 0;
        each_registry(&mut t, &c, |_, _| n += 1);
        assert_eq!(n, 1000);
        // The same read a byte at a time.
        let c = read(&mut Drip(text.as_bytes()), false, |_| {});
        assert!(c.problem.is_none());
    }

    #[test]
    fn one_name_twice_is_named_with_both_lines_whatever_the_distance() {
        let mut text = reg_line("dup", "https://a.example/", PIN_A);
        for i in 0..300 {
            text += &reg_line(&std::format!("r{i}"), "https://r.example/", PIN_B);
        }
        text += &reg_line("dup", "https://b.example/", PIN_B);
        text += "use dup\n";
        let (c, all) = cfg(&text);
        let p = c.problem.unwrap();
        assert_eq!((p.what, p.line, p.at, p.word.as_str()), (Bad::SameName, 302, 1, "dup"));
        assert_eq!(all.len(), 1, "{all:?}");
    }

    #[test]
    fn several_registries_and_one_in_use() {
        let file = [reg_line("default", "https://a.example/", PIN_A), reg_line("mirror", "https://b.example/", PIN_B),
                    String::from("use mirror\n")].concat();
        let mut t = Bytes(file.as_bytes());
        let c = read(&mut t, false, |_| {});
        assert!(c.problem.is_none(), "{:?}", c.problem);
        let u = in_use(&mut t, &c);
        assert_eq!((u.get().name, u.get().pin), ("mirror", PIN_B));
        assert!(matches!(find(&mut t, &c, "default"), Found::Yes(r, 1) if r.get().url == "https://a.example/"));
        assert_eq!(find(&mut t, &c, "nope"), Found::No);
    }

    /// A `#` in front turns a registry off: it is not there, not a duplicate, and `use` naming it says where it is.
    #[test]
    fn a_commented_registry_is_not_there_and_use_says_where_it_is() {
        let file = [reg_line("a", "https://a.example/", PIN_A), String::from("# "), reg_line("acme", "https://acme.example/", PIN_B),
                    String::from("#"), reg_line("a", "https://old.example/", PIN_A), String::from("use acme\n")].concat();
        let (c, all) = cfg(&file);
        let p = c.problem.unwrap();
        assert_eq!((p.what, p.line, p.at, p.word.as_str()), (Bad::CommentedOut, 4, 2, "acme"));
        assert_eq!(all.len(), 1, "the commented `a` is no duplicate: {all:?}");
        let mut n = 0;
        each_registry(&mut Bytes(file.as_bytes()), &c, |_, _| n += 1);
        assert_eq!(n, 1);
    }

    #[test]
    fn which_registry_is_meant_is_never_guessed() {
        let two = [reg_line("a", "https://a.example/", PIN_B), reg_line("b", "https://b.example/", PIN_B)].concat();
        assert_eq!(cfg(&two).0.problem.map(|p| (p.what, p.line)), Some((Bad::NoneInUse, 0)));
        let named = [reg_line("a", "https://a.example/", PIN_B), String::from("use c\n")].concat();
        assert_eq!(cfg(&named).0.problem.map(|p| (p.what, p.line, p.word)), Some((Bad::NoSuchRegistry, 2, Small::of("c"))));
        // One registry needs no `use` line.
        let one = reg_line("a", "https://a.example/", PIN_B);
        let mut t = Bytes(one.as_bytes());
        let c = read(&mut t, false, |_| {});
        assert!(c.problem.is_none());
        assert_eq!(in_use(&mut t, &c).get().name, "a");
    }

    /// Every problem is told, in order, so `godspeed registry` can name each; the first is the one kept.
    #[test]
    fn every_problem_is_named_by_its_line() {
        let file = "timeout-secs 5\nspeed 9\ntimeout-secs 6\nregistry\nregistry a https://a.example/\nuse A\n";
        let (c, all) = cfg(file);
        let got: Vec<(usize, Bad, &str)> = all.iter().map(|p| (p.line, p.what, p.word.as_str())).collect();
        assert_eq!(got[..4], [(2, Bad::UnknownKey, "speed"), (3, Bad::Twice, "timeout-secs"), (4, Bad::NoValue, "registry"),
                              (5, Bad::RegistryForm, "registry")]);
        assert!(matches!(got[4], (6, Bad::Invalid(_), "use")));
        assert_eq!(c.problem, Some(all[0]));
        assert_eq!(cfg("# x\ntimeout-secs 0\n").0.problem.map(|p| p.line), Some(2));
        let mut bytes = Vec::from(&b"timeout-secs 5\n"[..]);
        bytes.extend_from_slice(&[0xff, 0xfe, b'\n']);
        assert_eq!(read(&mut Bytes(&bytes), false, |_| {}).problem.map(|p| (p.what, p.line)), Some((Bad::NotText, 2)));
        let long = std::format!("timeout-secs 5\n# {}\n", "x".repeat(LINE_MAX));
        assert_eq!(cfg(&long).0.problem.map(|p| (p.what, p.line)), Some((Bad::TooLong, 2)));
        // Where a shipped registry has moved from is the image's to say, never the machine's file.
        assert_eq!(cfg("retired default https://old.example/\n").0.problem.map(|p| p.what), Some(Bad::RetiredHere));
    }

    #[test]
    fn a_file_from_before_named_registries_reads_as_default() {
        let old = ["registry https://old.example/\ntrust-root ", PIN_B, "\ntimeout-secs 9\n"].concat();
        let mut t = Bytes(old.as_bytes());
        let c = read(&mut t, false, |_| {});
        assert!(c.problem.is_none(), "{:?}", c.problem);
        assert_eq!(in_use(&mut t, &c).get(), Registry { name: "default", url: "https://old.example/", pin: PIN_B });
        assert_eq!(c.get("timeout-secs"), "9");
        let stray = [reg_line("a", "https://a.example/", PIN_B), String::from("trust-root "), String::from(PIN_B)].concat();
        assert_eq!(cfg(&stray).0.problem.map(|p| (p.what, p.line)), Some((Bad::StrayTrustRoot, 2)));
        let mixed = [String::from("registry https://old.example/\n"), reg_line("a", "https://a.example/", PIN_B)].concat();
        assert_eq!(cfg(&mixed).0.problem.map(|p| p.what), Some(Bad::Mixed));
    }

    #[test]
    fn no_registry_line_is_the_shipped_one() {
        let mut t = Bytes(b"timeout-secs 9\n");
        let c = read(&mut t, false, |_| {});
        assert!(c.problem.is_none());
        assert_eq!(in_use(&mut t, &c), shipped_in_use());
        let name = shipped_in_use();
        assert!(matches!(find(&mut t, &c, name.get().name), Found::Yes(_, 0)));
    }

    /// The shipped file, both of them: it reads; it has a registry in use; every registry is https; every
    /// `retired` line names a registry it has, at an address that reads and is not that registry's own; and the
    /// first-start file made from it fits and reads back with the same registry in use.
    fn shipped_holds(bytes: &[u8]) {
        let mut problems = Vec::new();
        let mut t = Bytes(bytes);
        let c = read(&mut t, true, |p| problems.push(*p));
        assert!(problems.is_empty(), "{problems:?}");
        let used = in_use_here(&mut t, &c).expect("a registry in use");
        let mut regs = 0;
        each_registry(&mut t, &c, |r, _| {
            regs += 1;
            assert!(!plain(r.url), "{} is http://: what a new machine trusts out of the box is https", r.name);
        });
        assert!(regs >= 1);
        let mut lines = Lines::new();
        let mut line = Line::new();
        while lines.next(&mut t, &mut line) == Step::Line {
            if let Some(Ok(Entry::Retired(name, old))) = line.text().map(entry) {
                let Found::Yes(r, _) = find(&mut Bytes(bytes), &c, name) else { panic!("retired {name}: no such registry") };
                assert!(!same_address(old, r.get().url), "retired {name} {old}: its current address");
            }
        }
        let _ = used;
    }

    #[test]
    fn the_shipped_files_read() {
        shipped_holds(include_bytes!("../default-config"));
        shipped_holds(include_bytes!("../default-config-simulated"));
        shipped_holds(SHIPPED);
    }

    #[test]
    fn the_first_start_file_fits_and_reads_back_as_the_shipped_registry() {
        let mut buf = [0u8; FIRST_MAX];
        let n = first_start_file(&mut buf).expect("fits");
        let mut t = Bytes(&buf[..n]);
        let c = read(&mut t, false, |_| {});
        assert!(c.problem.is_none(), "{:?}", c.problem);
        assert_eq!(in_use(&mut t, &c), shipped_in_use());
        for (i, k) in KEYS.iter().enumerate() {
            assert_eq!(c.value(i), (k.default, Source::File));
        }
        assert!(!core::str::from_utf8(&buf[..n]).unwrap().contains("retired"));
    }

    #[test]
    fn every_default_passes_its_own_check() {
        for k in KEYS.iter() {
            assert_eq!(check(k.name, k.default), Ok(()), "{}", k.name);
        }
    }

    /// A registry at an address its shipped registry has left, signed by that registry's root, moves; nothing
    /// else does: not one signed by another root there, not one already at the new address.
    #[test]
    fn a_registry_moves_from_an_address_it_has_left_and_nothing_else_does() {
        let shipped = [reg_line("default", "https://registry.example/", PIN_A), String::from("use default
"),
                       String::from("retired default https://old.example.workers.dev
retired default https://older.example/
")].concat();
        let s = shipped.as_bytes();
        let new = "https://registry.example/";
        let at_old = Registry { name: "mine", url: "https://old.example.workers.dev/", pin: PIN_A };
        assert_eq!(moved_in(s, &at_old).map(|m| m.get() == Registry { name: "mine", url: new, pin: PIN_A }), Some(true),
                   "its name kept, its address the new one");
        assert!(moved_in(s, &Registry { url: "https://older.example", ..at_old }).is_some(), "from any address it has left");
        assert_eq!(moved_in(s, &Registry { pin: PIN_B, ..at_old }), None, "another root is another registry");
        assert_eq!(moved_in(s, &Registry { url: new, ..at_old }), None, "already there");
        assert_eq!(moved_in(s, &Registry { url: "https://other.example/", ..at_old }), None, "never there");
        // Today's image ships no retired address, so nothing moves; the rehearsal's moves workers.dev.
        assert_eq!(moved_in(include_bytes!("../default-config"), &Registry { name: "default", url: "https://x.example/", pin: PIN_A }), None);
        let sim = include_bytes!("../default-config-simulated");
        let d = shipped_in_use_of(include_bytes!("../default-config"));
        let wd = Registry { name: "default", url: d.get().url, pin: d.get().pin };
        assert_eq!(moved_in(sim, &wd).map(|m| m.get().url == shipped_in_use_of(sim).get().url), Some(true));
    }

    #[test]
    fn registry_addresses() {
        assert_eq!(url("https://a.example"), Ok(Url { host: "a.example", port: 443, base: "/" }));
        assert_eq!(url("https://a.example:8443/x/"), Ok(Url { host: "a.example", port: 8443, base: "/x/" }));
        // Plain http, by name or by IPv4 address.
        assert_eq!(url("http://a.example/"), Ok(Url { host: "a.example", port: 80, base: "/" }));
        assert_eq!(url("http://192.168.4.40:8000/reg/"), Ok(Url { host: "192.168.4.40", port: 8000, base: "/reg/" }));
        assert!(plain("http://a.example/") && !plain("https://a.example/"));
        for bad in ["https://", "https://10.0.0.1", "https://a.example:0", "https://a.example:99999",
                    "https://a.example/x", "https://a b/", "https://a.example/x?y/", "ftp://a.example", "http://256.1.1.1/",
                    "http://1.2.3/"] {
            assert!(url(bad).is_err(), "{bad}");
        }
        let long = std::format!("https://a.example/{}/", "p".repeat(URL_MAX));
        assert!(url(&long).is_err());
    }

    #[test]
    fn addresses_that_read_the_same_are_the_same() {
        assert!(same_address("https://a.example", "https://a.example/"));
        assert!(same_address("https://a.example:443/", "https://a.example/"));
        assert!(same_address("http://a.example:80/", "http://a.example/"));
        assert!(!same_address("https://a.example:8443/", "https://a.example/"));
        assert!(!same_address("https://a.example/x/", "https://a.example/"));
        assert!(!same_address("http://a.example:443/", "https://a.example/"), "another scheme is another place");
        assert!(!same_address("ftp://a.example/", "ftp://a.example/"), "not a registry address at all");
    }

    #[test]
    fn registry_names_and_pins() {
        for good in ["default", "mirror-2", "a"] {
            assert_eq!(name_check(good), Ok(()), "{good}");
        }
        for bad in ["", "-x", "Upper", "has space", "dot.ted", &"a".repeat(33)] {
            assert!(name_check(bad).is_err(), "{bad}");
        }
        assert!(pin_check("sha256:abc").is_err());
        assert!(pin_check(PIN_B).is_ok());
    }

    #[test]
    fn a_link_is_http_or_https_with_its_port() {
        assert_eq!(link("https://example.com/a?b=1").map(|(u, t)| (u.host, u.port, u.base, t)), Ok(("example.com", 443, "/a?b=1", true)));
        assert_eq!(link("http://example.com").map(|(u, t)| (u.port, u.base, t)), Ok((80, "/", false)));
        assert_eq!(link("http://example.com:8080/f.bin").map(|(u, _)| u.port), Ok(8080));
        assert!(link("ftp://example.com/f").is_err());
    }

    /// A plain link may name a machine by its address; a checked one may not, since TLS checks a name.
    #[test]
    fn a_plain_link_may_be_an_address() {
        assert_eq!(link("http://192.168.4.40:8000/kind-dongle-0.1.0.gsp").map(|(u, t)| (u.host, u.port, u.base, t)),
                   Ok(("192.168.4.40", 8000, "/kind-dongle-0.1.0.gsp", false)));
        assert_eq!(link("http://10.0.2.2/f").map(|(u, _)| u.port), Ok(80));
        assert!(link("https://192.168.4.40/f").is_err(), "https by address: TLS has no name to check");
        for bad in ["http://256.1.1.1/f", "http://1.2.3/f", "http://1.2.3.4.5/f", "http://1.2.3.0255/f", "http://1..3.4/f"] {
            assert!(link(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn epoch_seconds_as_a_date() {
        assert_eq!(civil(0), (1970, 1, 1, 0, 0));
        assert_eq!(civil(1_792_159_859), (2026, 10, 16, 14, 10));
        assert_eq!(civil(951_782_400), (2000, 2, 29, 0, 0));
        assert_eq!(civil(4_102_444_799), (2099, 12, 31, 23, 59));
    }

    #[test]
    fn checks_name_what_is_wrong() {
        assert!(check("tls-roots", "/system/roots").is_err());
        assert!(check("tls-roots", "/system/roots/").is_ok());
        assert!(check("max-package-mib", "4097").is_err());
        assert!(check("registry", "https://a.example/").is_err(), "a registry is not a plain setting");
    }
}
