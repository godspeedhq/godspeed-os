// SPDX-License-Identifier: Apache-2.0
//! What the shell and `server` say to each other for `serve`, and the reading of one HTTP request
//! (`backlog/218`, `utilities/71_serve.md`).
//!
//! ```text
//! [START, `Start`]                     ->  [OK, START, head..]        serving; `head` is what to show
//!                                          [REFUSED, START, why..]
//! [HEAD]                               ->  [OK, HEAD, head..]         the same text again
//! [LOOK, from:u32]                     ->  [OK, LOOK, `Look`, now.., lines..]
//! [NAME]                               ->  [OK, NAME, `Start`]        for a shell that was restarted
//! ```
//!
//! There is no stop: `server` changes nothing on the disk, so the shell ends the program. Numbers are little-endian.
#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

// Not `copier`'s numbers: the shell asks both, and tells a late answer by its op.
pub const START: u8 = 0x71;
pub const HEAD: u8 = 0x72;
pub const LOOK: u8 = 0x73;
pub const NAME: u8 = 0x74;

pub const OK: u8 = 0;
pub const REFUSED: u8 = 1;

pub const SERVING: u8 = 1;
/// The time asked for is up and nothing is on its way.
pub const TIME_UP: u8 = 2;
/// The network took the port away and would not give it back.
pub const LOST: u8 = 3;

/// The ports used unless told otherwise.
pub const PORT: u16 = 8000;
pub const PORT_SECURE: u16 = 8443;
/// The longest path `fs` takes.
pub const PATH_MAX: usize = 120;
/// The longest line kept for a request on its way.
pub const NOW_MAX: usize = 200;

/// The longest [`Start`].
pub const START_MAX: usize = 7 + PATH_MAX;

/// What is to be served, and how.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Start<'a> {
    /// Over TLS, with a key made for this one `serve`.
    pub secure: bool,
    pub port: u16,
    /// 0: until it is ended.
    pub secs: u32,
    pub path: &'a [u8],
}

impl<'a> Start<'a> {
    /// Its bytes, and how many. A path longer than [`PATH_MAX`] is no path `fs` takes, and is `None`.
    pub fn write(&self) -> Option<([u8; START_MAX], usize)> {
        let mut b = [0u8; START_MAX];
        b[0] = self.secure as u8;
        b[1..3].copy_from_slice(&self.port.to_le_bytes());
        b[3..7].copy_from_slice(&self.secs.to_le_bytes());
        let n = 7 + self.path.len();
        b.get_mut(7..n)?.copy_from_slice(self.path);
        Some((b, n))
    }

    pub fn read(b: &'a [u8]) -> Option<Self> {
        match b {
            [secure @ (0 | 1), p0, p1, s0, s1, s2, s3, path @ ..] if !path.is_empty() && path.len() <= PATH_MAX => Some(Start {
                secure: *secure == 1, port: u16::from_le_bytes([*p0, *p1]), secs: u32::from_le_bytes([*s0, *s1, *s2, *s3]), path,
            }),
            _ => None,
        }
    }
}

/// How it stands: what a [`LOOK`] answer begins with, after its two bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Look {
    pub state: u8,
    /// Where the lines returned begin, counted from the first line ever said. Later than was asked for when the
    /// lines between are no longer held.
    pub start: u32,
    /// Where the lines said so far end.
    pub end: u32,
    pub files: u32,
    pub bytes: u64,
    pub machines: u32,
    pub stopped: u32,
    pub refused: u32,
    pub secs: u32,
    /// How many bytes of the line of a file on its way follow.
    pub now: u8,
}

impl Look {
    pub const LEN: usize = 2 + 1 + 4 * 2 + 4 + 8 + 4 * 4 + 1;

    pub fn write(&self) -> [u8; Self::LEN] {
        let mut b = [0u8; Self::LEN];
        b[0] = OK;
        b[1] = LOOK;
        b[2] = self.state;
        b[3..7].copy_from_slice(&self.start.to_le_bytes());
        b[7..11].copy_from_slice(&self.end.to_le_bytes());
        b[11..15].copy_from_slice(&self.files.to_le_bytes());
        b[15..23].copy_from_slice(&self.bytes.to_le_bytes());
        b[23..27].copy_from_slice(&self.machines.to_le_bytes());
        b[27..31].copy_from_slice(&self.stopped.to_le_bytes());
        b[31..35].copy_from_slice(&self.refused.to_le_bytes());
        b[35..39].copy_from_slice(&self.secs.to_le_bytes());
        b[39] = self.now;
        b
    }

    /// The answer, the line of a file on its way, and the lines. `None` for any other message.
    pub fn read(b: &[u8]) -> Option<(Look, &[u8], &[u8])> {
        if b.len() < Self::LEN || b[0] != OK || b[1] != LOOK { return None; }
        let four = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let look = Look {
            state: b[2], start: four(3), end: four(7), files: four(11),
            bytes: four(15) as u64 | (four(19) as u64) << 32,
            machines: four(23), stopped: four(27), refused: four(31), secs: four(35), now: b[39],
        };
        let rest = &b[Self::LEN..];
        let n = look.now as usize;
        if n > rest.len() { return None; }
        Some((look, &rest[..n], &rest[n..]))
    }
}

/// Why `path` may not be served, or `None`. `path` is absolute and already resolved.
pub fn refused(path: &str) -> Option<&'static str> {
    if path == "/" { return Some("/ holds the whole machine, its WiFi keys and settings with it - name a folder in it"); }
    if path == "/system" || path.starts_with("/system/") {
        return Some("/system holds this machine's keys and settings, and everybody on the network could read them");
    }
    if path == "/wifi.keys" { return Some("it holds this machine's WiFi keys, and everybody on the network could read them"); }
    None
}

/// What an HTTP request asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ask {
    /// The path wanted, decoded into the caller's buffer: its length. Begins with `/`.
    Get { path: usize, head_only: bool },
    /// A method other than GET and HEAD.
    ReadOnly,
    /// A path that leaves the folder, or could not name a file here.
    Outside,
    Malformed,
}

/// Whether the request's `Host` is an address: `None` when it names no host at all, as an old client does.
///
/// A name is refused. A web page open in a browser on this network can have its own name point at this machine, and
/// would then read what is served here and send it anywhere. It cannot do that to an address, and an address is what
/// `serve` prints.
///
/// Only a line that is here whole is read. One cut short where the caller's buffer ended could be the first part of a name
/// (`192.0.2.10` of `192.0.2.10.example.com`), and whoever wrote the link chose where that falls.
pub fn host_is_address(req: &[u8]) -> Option<bool> {
    let mut seen = None;
    for line in req.split_inclusive(|&c| c == b'\n').skip(1) {
        let Some(line) = line.strip_suffix(b"\n") else { break };
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() { break; }
        let Some(i) = line.iter().position(|&c| c == b':') else { continue };
        if !line[..i].trim_ascii().eq_ignore_ascii_case(b"host") { continue; }
        let value = line[i + 1..].trim_ascii();
        let at = value.iter().position(|&c| c == b':').unwrap_or(value.len());
        let ok = core::str::from_utf8(&value[..at]).is_ok_and(|s| s.parse::<core::net::Ipv4Addr>().is_ok());
        // Two of them is not a request anybody honest sends: both must be addresses.
        seen = Some(ok && seen != Some(false));
    }
    seen
}

/// Finds the empty line that ends a request, a byte at a time, so nothing but its first line need be kept.
#[derive(Clone, Copy, Default)]
pub struct End(bool);

impl End {
    /// Whether `b` ends the request.
    pub fn at(&mut self, b: u8) -> bool {
        match b {
            b'\r' => false,
            b'\n' if self.0 => true,
            b'\n' => { self.0 = true; false }
            _ => { self.0 = false; false }
        }
    }
}

/// Read the first line of a request, the path decoded into `out`.
///
/// Every part of the path is looked at AFTER decoding, so `%2e%2e` is refused as `..` is, and `%2f` cannot make
/// a part of its own.
pub fn ask(req: &[u8], out: &mut [u8; PATH_MAX]) -> Ask {
    let line = req.split(|&c| c == b'\n').next().unwrap_or(&[]);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let mut words = line.split(|&c| c == b' ');
    let (Some(method), Some(target), Some(version), None) = (words.next(), words.next(), words.next(), words.next())
        else { return Ask::Malformed };
    if !version.starts_with(b"HTTP/") || method.is_empty() { return Ask::Malformed; }
    let head_only = match method { b"GET" => false, b"HEAD" => true, _ => return Ask::ReadOnly };
    if target.first() != Some(&b'/') { return Ask::Malformed; }
    let target = target.split(|&c| c == b'?' || c == b'#').next().unwrap_or(&[]);
    let mut n = 0;
    for part in target.split(|&c| c == b'/') {
        if part.is_empty() { continue; }
        if n == out.len() { return Ask::Outside; }
        out[n] = b'/';
        n += 1;
        let from = n;
        let mut i = 0;
        while i < part.len() {
            let c = if part[i] == b'%' {
                let (Some(h), Some(l)) = (part.get(i + 1).and_then(hex), part.get(i + 2).and_then(hex))
                    else { return Ask::Malformed };
                i += 3;
                h << 4 | l
            } else { i += 1; part[i - 1] };
            if c < 0x20 || c == 0x7f || c == b'/' || n == out.len() { return Ask::Outside; }
            out[n] = c;
            n += 1;
        }
        if matches!(&out[from..n], b"." | b"..") { return Ask::Outside; }
    }
    if n == 0 { out[0] = b'/'; n = 1; }
    Ask::Get { path: n, head_only }
}

fn hex(c: &u8) -> Option<u8> { (*c as char).to_digit(16).map(|d| d as u8) }

/// `b` as a link writes it: what a link cannot hold is `%` and two digits, and `/` stays.
pub fn for_link(b: &[u8], mut put: impl FnMut(u8)) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &c in b {
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~' | b'/') { put(c); }
        else { put(b'%'); put(HEX[(c >> 4) as usize]); put(HEX[(c & 15) as usize]); }
    }
}

/// `b` as a page shows it: a name can hold what a page would read as its own markup.
pub fn for_page(b: &[u8], mut put: impl FnMut(u8)) {
    for &c in b {
        let word: &[u8] = match c { b'<' => b"&lt;", b'>' => b"&gt;", b'&' => b"&amp;", b'"' => b"&quot;", _ => { put(c); continue } };
        for &w in word { put(w); }
    }
}

/// A size, shown: `780 B`, `12.3 MiB`.
pub struct Size(pub u64);

impl core::fmt::Display for Size {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let b = self.0;
        let (shift, unit) = match b {
            0..=0x3ff => return write!(f, "{} B", b),
            0x400..=0xf_ffff => (10, "KiB"),
            0x10_0000..=0x3fff_ffff => (20, "MiB"),
            _ => (30, "GiB"),
        };
        write!(f, "{}.{} {}", b >> shift, ((b & ((1 << shift) - 1)) * 10) >> shift, unit)
    }
}

/// A time, shown: `45s`, `1m 18s`, `2h 5m`.
pub struct Time(pub u64);

impl core::fmt::Display for Time {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let (s, m, h) = (self.0 % 60, self.0 / 60 % 60, self.0 / 3600);
        match (h, m, s) {
            (0, 0, _) => write!(f, "{}s", s),
            (0, _, 0) => write!(f, "{}m", m),
            (0, _, _) => write!(f, "{}m {}s", m, s),
            (_, 0, _) => write!(f, "{}h", h),
            _ => write!(f, "{}h {}m", h, m),
        }
    }
}

/// The headers over the lines of [`Row`].
pub const COLUMNS: &str = "TIME      TO               FILE                      STATE    SIZE        SPEED         TOOK";
const FILE_WIDE: usize = 24;

/// One line about a request, each value under its header in [`COLUMNS`]. `-` where there is nothing to say.
pub struct Row<'a> {
    /// Hours, minutes, seconds.
    pub at: (u8, u8, u8),
    pub to: [u8; 4],
    pub file: &'a [u8],
    pub state: &'a str,
    pub size: Option<u64>,
    /// Bytes in a second, and the seconds it took.
    pub pace: Option<(u64, u64)>,
    /// The reason, at the end and under no header.
    pub why: core::fmt::Arguments<'a>,
}

/// Counts what is written, so a value can be followed by the spaces that fill its column.
struct Column<'a, 'b> { f: &'a mut core::fmt::Formatter<'b>, n: usize }

impl core::fmt::Write for Column<'_, '_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result { self.n += s.chars().count(); self.f.write_str(s) }
}

fn column(f: &mut core::fmt::Formatter<'_>, wide: usize, what: core::fmt::Arguments<'_>) -> core::fmt::Result {
    let mut c = Column { f, n: 0 };
    core::fmt::Write::write_fmt(&mut c, what)?;
    let n = c.n;
    for _ in n..wide + 2 { f.write_str(" ")?; }
    Ok(())
}

/// A name, shown: anything a console would act on is a `?`. Only its last `.1` characters, after `..`, when it is
/// longer than that: the end of a path says which file it is.
struct Shown<'a>(&'a [u8], usize);

impl core::fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        use core::fmt::Write as _;
        let chars = || self.0.utf8_chunks().flat_map(|p| p.valid().chars().map(|c| if c.is_control() { '?' } else { c })
            .chain((!p.invalid().is_empty()).then_some('?')));
        let n = chars().count();
        let skip = if n > self.1 { f.write_str("..")?; n + 2 - self.1 } else { 0 };
        for c in chars().skip(skip) { f.write_char(c)?; }
        Ok(())
    }
}

impl core::fmt::Display for Row<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let (h, m, s) = self.at;
        let [a, b, c, d] = self.to;
        column(f, 8, format_args!("{:02}:{:02}:{:02}", h, m, s))?;
        column(f, 15, format_args!("{}.{}.{}.{}", a, b, c, d))?;
        column(f, FILE_WIDE, format_args!("{}", Shown(self.file, FILE_WIDE)))?;
        column(f, 7, format_args!("{}", self.state))?;
        match self.size { Some(n) => column(f, 10, format_args!("{}", Size(n)))?, None => column(f, 10, format_args!("-"))? }
        match self.pace {
            Some((speed, secs)) => {
                column(f, 12, format_args!("{}/s", Size(speed)))?;
                if secs == 0 { column(f, 6, format_args!("<1s"))? } else { column(f, 6, format_args!("{}", Time(secs)))? }
            }
            None => { column(f, 12, format_args!("-"))?; column(f, 6, format_args!("-"))? }
        }
        f.write_fmt(self.why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> (Ask, String) {
        let mut out = [0u8; PATH_MAX];
        let a = ask(format!("{line}\r\nHost: x\r\n\r\n").as_bytes(), &mut out);
        let n = if let Ask::Get { path, .. } = a { path } else { 0 };
        (a, String::from_utf8_lossy(&out[..n]).into_owned())
    }

    #[test]
    fn a_path_is_decoded() {
        assert_eq!(read("GET / HTTP/1.1").1, "/");
        assert_eq!(read("GET /a%20b/c.txt?x=1 HTTP/1.1").1, "/a b/c.txt");
        assert_eq!(read("GET //a//b/ HTTP/1.0").1, "/a/b");
        assert_eq!(read("HEAD /a HTTP/1.1").0, Ask::Get { path: 2, head_only: true });
        assert_eq!(read("GET /...txt HTTP/1.1").1, "/...txt");
    }

    #[test]
    fn nothing_leaves_the_folder() {
        for p in ["/..", "/../keys", "/a/../../b", "/%2e%2e/keys", "/.%2E/keys", "/a/./b", "/a%2f..%2fb", "/a%00", "/a%0a", "/a%2Fb"] {
            assert_eq!(read(&format!("GET {p} HTTP/1.1")).0, Ask::Outside, "{p}");
        }
        assert_eq!(read(&format!("GET /{} HTTP/1.1", "a".repeat(PATH_MAX))).0, Ask::Outside);
        assert_eq!(read(&format!("GET /{} HTTP/1.1", "a".repeat(PATH_MAX - 1))).1.len(), PATH_MAX);
    }

    #[test]
    fn what_is_not_a_read_is_refused() {
        for m in ["POST", "PUT", "DELETE", "get", "OPTIONS"] {
            assert_eq!(read(&format!("{m} /a HTTP/1.1")).0, Ask::ReadOnly, "{m}");
        }
        for l in ["", "GET", "GET /a", "GET a HTTP/1.1", "GET http://x/a HTTP/1.1", "GET /a b HTTP/1.1", "GET /%zz HTTP/1.1",
                  "GET /%4 HTTP/1.1", " /a HTTP/1.1", "GET /a FTP/1"] {
            assert_eq!(read(l).0, Ask::Malformed, "{l}");
        }
    }

    #[test]
    fn any_bytes_are_answered() {
        let mut x = 0x1234_5678u32;
        for _ in 0..200_000 {
            let mut b = [0u8; 40];
            for c in b.iter_mut() {
                x ^= x << 13; x ^= x >> 17; x ^= x << 5;
                let from = b"GET HEAD/%2e.fF?\r\n\0\xffHTTP";
                *c = from[x as usize % from.len()];
            }
            let mut out = [0u8; PATH_MAX];
            if let Ask::Get { path, .. } = ask(&b, &mut out) {
                assert_eq!(out[0], b'/');
                assert!(!out[..path].split(|&c| c == b'/').any(|p| p == b".." || p == b"."));
            }
        }
    }

    #[test]
    fn the_machines_own_are_kept() {
        for p in ["/", "/system", "/system/shared/wifi/keys", "/wifi.keys"] { assert!(refused(p).is_some(), "{p}"); }
        for p in ["/films", "/systems", "/users/default/wifi.keys.txt", "/a.txt"] { assert!(refused(p).is_none(), "{p}"); }
    }

    #[test]
    fn a_link_reads_back() {
        let name = "/a b&<\u{e9}>#?%.txt".as_bytes();
        let mut link = Vec::new();
        for_link(name, |c| link.push(c));
        assert_eq!(read(&format!("GET {} HTTP/1.1", String::from_utf8(link).unwrap())).1.as_bytes(), name);
        let mut page = Vec::new();
        for_page(b"<a href=\"&\">", |c| page.push(c));
        assert_eq!(page, b"&lt;a href=&quot;&amp;&quot;&gt;");
    }

    #[test]
    fn a_look_reads_back() {
        let l = Look { state: SERVING, start: 7, end: 9, files: 3, bytes: 5 << 33, machines: 2, stopped: 1, refused: 4, secs: 99, now: 2 };
        let mut b = l.write().to_vec();
        b.extend(b"nolines");
        assert_eq!(Look::read(&b), Some((l, &b"no"[..], &b"lines"[..])));
        assert_eq!(Look::read(&b[..Look::LEN + 1]), None);
        assert_eq!(Look::read(&[OK, HEAD]), None);
    }

    #[test]
    fn sizes_and_times() {
        let s = |b| Size(b).to_string();
        assert_eq!((s(780), s(1536), s(12 << 20), s(9 << 28)), ("780 B".into(), "1.5 KiB".into(), "12.0 MiB".into(), "2.2 GiB".into()));
        let t = |b| Time(b).to_string();
        assert_eq!((t(45), t(78), t(120), t(7200), t(7500)), ("45s".into(), "1m 18s".into(), "2m".into(), "2h".into(), "2h 5m".into()));
    }

    #[test]
    fn each_value_is_under_its_header() {
        let long = format!("old/{}/last.mkv", "x".repeat(60));
        for (file, state, size, pace, why) in [
            (&b"big.bin"[..], "sent", Some(10_000_000), Some((9_900_000, 0)), ""),
            (long.as_bytes(), "100%", Some(1023 << 20), Some((1023 << 10, 359_999)), "of 640.1 MiB, the other end closed it"),
            ("\u{e9}t\u{e9}\x1b[2J\n.txt".as_bytes(), "stopped", Some(0), None, "why"),
            (b"/\xff\xfe..", "refused", None, None, "outside the folder"),
        ] {
            let r = Row { at: (1, 2, 3), to: [255, 255, 255, 255], file, state, size, pace, why: format_args!("{why}") }.to_string();
            let c: Vec<char> = r.chars().collect();
            let at = |h: &str| COLUMNS.find(h).unwrap();
            for h in ["TO", "FILE", "STATE", "SIZE", "SPEED", "TOOK"] {
                assert!(c[at(h) - 1] == ' ' && c[at(h) - 2] == ' ' && c[at(h)] != ' ', "{h}: {r}");
            }
            assert!(c.iter().all(|c| !c.is_control()), "{r}");
            assert!(r.ends_with(why) && r.contains(state));
        }
        assert_eq!(Shown(b"a/long/way/last.mkv", 10).to_string(), "..last.mkv");
        assert_eq!(Shown(b"last.mkv", 8).to_string(), "last.mkv");
    }

    #[test]
    fn what_to_serve_is_read_back() {
        for (secure, port, secs, path) in [(false, 8000, 0, &b"/a"[..]), (true, 65535, 7200, &[b'x'; PATH_MAX][..])] {
            let s = Start { secure, port, secs, path };
            let (b, n) = s.write().unwrap();
            assert_eq!(Start::read(&b[..n]), Some(s));
            assert_eq!(Start::read(&b[..7]), None);
        }
        assert!(Start { secure: true, port: 1, secs: 1, path: &[b'x'; PATH_MAX + 1] }.write().is_none());
        assert_eq!(Start::read(&[2, 0, 0, 0, 0, 0, 0, b'/']), None);
    }

    #[test]
    fn a_name_is_not_an_address() {
        let host = |h: &str| host_is_address(format!("GET / HTTP/1.1\r\n{h}\r\nAccept: *\r\n\r\n").as_bytes());
        for h in ["Host: 192.0.2.10", "Host: 192.0.2.10:8000", "host:192.0.2.10:8443", "HOST:  192.0.2.10 "] {
            assert_eq!(host(h), Some(true), "{h}");
        }
        for h in ["Host: example.com", "Host: example.com:8000", "Host: localhost", "Host: 192.0.2.10.example.com", "Host:",
                  "Host: 192.0.2", "Host: 192.0.2.10\r\nHost: example.com", "Host: example.com\r\nHost: 192.0.2.10"] {
            assert_eq!(host(h), Some(false), "{h}");
        }
        assert_eq!(host("User-Agent: old"), None);
        let whole = b"GET / HTTP/1.1\r\nHost: 192.0.2.10.example.com\r\n\r\n";
        for n in 0..whole.len() {
            assert_ne!(host_is_address(&whole[..n]), Some(true), "cut at {n}");
        }
        assert_eq!(host_is_address(b"GET /Host: example.com HTTP/1.0\r\n\r\n"), None);
    }

    #[test]
    fn a_request_is_whole_at_its_empty_line() {
        let ends = |b: &[u8]| { let mut e = End::default(); b.iter().position(|&c| e.at(c)) };
        assert_eq!(ends(b"GET / HTTP/1.0\r\n\r\nxx"), Some(17));
        assert_eq!(ends(b"GET / HTTP/1.0\n\n"), Some(15));
        assert_eq!(ends(b"GET / HTTP/1.0\r\nA: b\r\n"), None);
    }
}
