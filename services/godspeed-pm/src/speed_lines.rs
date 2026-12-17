// SPDX-License-Identifier: GPL-2.0-only
//! `net speed`'s settings lines and its arithmetic (`utilities/40_net.md` 2a, backlog/fixed/119), with nothing outside
//! `core`, so `scripts/host_test_check.py` runs the tests below on every build.
//!
//! **The file** is `/system/services/net/speed`, the operator's, one target a line: a name and an address,
//! `#` turning a line off. The first line that is on is the target `net speed` runs with no name. A line that
//! does not read is named by its number, and a file with any such line is not used at all: half of a file is
//! not what its author meant.

/// The longest target name.
pub const TARGET_NAME_MAX: usize = 32;
/// The longest address on a line.
pub const ADDRESS_MAX: usize = 200;

/// What the image writes when the file does not exist, so the file shows what is in effect.
///
/// Plain http on purpose. It measures the network path alone, with no decrypting on this machine, which is
/// the figure `net speed` exists for; and Cloudflare's certificate reaches GTS Root R4, which this machine's
/// roots (`godspeed config`'s `tls-roots`) do not hold unless the operator puts it there. The second line,
/// turned on, measures the same over TLS.
pub const SHIPPED: &str = "\
# net speed: the targets, one a line - a name, then its address. # turns a line off.
# `net speed` runs the first line that is on; `net speed <name>` any of them.
# A target answers GET <address>/__down?bytes=N and POST <address>/__up, as Cloudflare's speed test does;
# scripts/speed_server.py is one for a PC on your network.
# Plain http measures the network alone; https adds this machine's decrypting, and its certificate must
# reach a root in godspeed's tls-roots (Cloudflare's reaches GTS Root R4).
cloudflare      http://speed.cloudflare.com
# cloudflare-tls  https://speed.cloudflare.com
";

/// One line of the file, read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Line<'a> {
    /// Empty, or a comment that is not a target.
    Blank,
    /// A target turned off with `#`, by its name.
    Off(&'a str),
    Target { name: &'a str, address: &'a str },
}

/// Why a line does not read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bad {
    /// Not two words.
    Form,
    /// A name of letters, digits and `-`, 1 to [`TARGET_NAME_MAX`] long, is what a target is called.
    Name,
    Address(&'static str),
}

impl Bad {
    pub fn text(self) -> &'static str {
        match self {
            Bad::Form => "a target is two words: a name, then its address",
            Bad::Name => "a name is 1 to 32 letters, digits or -",
            Bad::Address(why) => why,
        }
    }
}

/// Read one line.
pub fn line(text: &str) -> Result<Line<'_>, Bad> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(Line::Blank);
    }
    if let Some(rest) = t.strip_prefix('#') {
        // A line turned off is a target whose `#` was put in front of it; any other comment is a comment.
        let mut w = rest.split_whitespace();
        return Ok(match (w.next(), w.next(), w.next()) {
            (Some(n), Some(a), None) if name_ok(n) && address(a).is_ok() => Line::Off(n),
            _ => Line::Blank,
        });
    }
    let mut w = t.split_whitespace();
    let (Some(n), Some(a), None) = (w.next(), w.next(), w.next()) else { return Err(Bad::Form) };
    if !name_ok(n) {
        return Err(Bad::Name);
    }
    address(a).map_err(Bad::Address)?;
    Ok(Line::Target { name: n, address: a })
}

fn name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= TARGET_NAME_MAX && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// An address: `http://` or `https://`, a host with an optional port, and an optional path ending in `/`
/// that the two requests are made under. No query: the requests add their own.
pub fn address(a: &str) -> Result<(), &'static str> {
    if a.len() > ADDRESS_MAX {
        return Err("an address is at most 200 characters");
    }
    let rest = a.strip_prefix("https://").or_else(|| a.strip_prefix("http://"))
        .ok_or("an address begins http:// or https://")?;
    if a.bytes().any(|b| b <= b' ' || b == b'?' || b == b'#' || b >= 0x7f) {
        return Err("an address has no spaces, ? or #");
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err("an address names a host");
    }
    if let Some((_, port)) = authority.rsplit_once(':') {
        if port.parse::<u16>().ok().filter(|&p| p != 0).is_none() {
            return Err("the port is a number, 1 to 65535");
        }
    }
    if !path.is_empty() && !path.ends_with('/') {
        return Err("a path after the host ends in /, and the requests are made under it");
    }
    Ok(())
}

/// The path the requests go under: the address's own, or `/`.
pub fn base(a: &str) -> &str {
    let rest = a.strip_prefix("https://").or_else(|| a.strip_prefix("http://")).unwrap_or(a);
    match rest.find('/') {
        Some(i) => &rest[i..],
        None => "/",
    }
}

/// A target typed on the command line rather than named: an address as it is, or a host with an optional
/// port, which is plain http (`net speed 192.168.1.20:8080`). `false` when it is a name.
pub fn typed_is_address(t: &str) -> bool {
    t.contains("://") || t.contains('.') || t.contains(':')
}

/// Kibibytes a second.
pub fn kib_per_s(bytes: u64, ms: u64) -> u64 {
    if ms == 0 { 0 } else { bytes.saturating_mul(1000) / ms / 1024 }
}

/// Megabits a second, a million bits each: how a link and an internet plan are sold.
pub fn mbit_per_s(bytes: u64, ms: u64) -> u64 {
    if ms == 0 { 0 } else { bytes.saturating_mul(8) / ms / 1000 }
}

/// The share of a link of `link_mbit` that `bytes` in `ms` used, in whole percent; `None` with no link speed.
pub fn link_pct(bytes: u64, ms: u64, link_mbit: u64) -> Option<u64> {
    if link_mbit == 0 || ms == 0 {
        return None;
    }
    // bits a second * 100 / (link_mbit * 1e6), kept in integers.
    Some(bytes.saturating_mul(8).saturating_mul(1000).saturating_mul(100) / ms / link_mbit.saturating_mul(1_000_000))
}

/// The most a link of `link_mbit` carries, in tenths of a MiB a second: 1000 Mbit/s is 119.2 MiB/s, written 1192.
pub fn link_mib_tenths(link_mbit: u64) -> u64 {
    link_mbit.saturating_mul(1_000_000) * 10 / 8 / (1024 * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_file_reads_and_its_first_target_is_cloudflare_over_http() {
        let mut first = None;
        let mut off = 0;
        for (i, l) in SHIPPED.lines().enumerate() {
            match line(l) {
                Ok(Line::Target { name, address }) => { if first.is_none() { first = Some((name, address)); } }
                Ok(Line::Off(_)) => off += 1,
                Ok(Line::Blank) => {}
                Err(e) => panic!("shipped line {} does not read: {:?}", i + 1, e),
            }
        }
        assert_eq!(first, Some(("cloudflare", "http://speed.cloudflare.com")));
        assert_eq!(off, 1, "the TLS line is shipped turned off");
    }

    #[test]
    fn a_target_is_two_words() {
        assert_eq!(line("mypc http://192.168.1.20:8080"), Ok(Line::Target { name: "mypc", address: "http://192.168.1.20:8080" }));
        assert_eq!(line("  lab   https://speed.example.org/test/  "), Ok(Line::Target { name: "lab", address: "https://speed.example.org/test/" }));
        assert_eq!(line("mypc"), Err(Bad::Form));
        assert_eq!(line("mypc http://a.b extra"), Err(Bad::Form));
        assert_eq!(line("my_pc http://a.b"), Err(Bad::Name));
        assert_eq!(line("mypc ftp://a.b"), Err(Bad::Address("an address begins http:// or https://")));
        assert_eq!(line("mypc http://a.b:0"), Err(Bad::Address("the port is a number, 1 to 65535")));
        assert_eq!(line("mypc http://a.b/x"), Err(Bad::Address("a path after the host ends in /, and the requests are made under it")));
        assert_eq!(line("mypc http://a.b/?q"), Err(Bad::Address("an address has no spaces, ? or #")));
    }

    #[test]
    fn a_hash_turns_a_target_off_and_leaves_a_comment_a_comment() {
        assert_eq!(line("# mypc http://192.168.1.20:8080"), Ok(Line::Off("mypc")));
        assert_eq!(line("#mypc http://192.168.1.20:8080"), Ok(Line::Off("mypc")));
        assert_eq!(line("# the targets, one a line"), Ok(Line::Blank));
        assert_eq!(line(""), Ok(Line::Blank));
    }

    #[test]
    fn the_requests_go_under_the_address_path() {
        assert_eq!(base("http://speed.cloudflare.com"), "/");
        assert_eq!(base("http://10.0.2.2:8080/speed/"), "/speed/");
        assert!(typed_is_address("192.168.1.20:8080"));
        assert!(typed_is_address("http://x"));
        assert!(!typed_is_address("mypc"));
    }

    #[test]
    fn the_arithmetic() {
        // 25 MiB in 6.944 s: the mock's figures.
        assert_eq!(kib_per_s(26_214_400, 6_944), 3686);
        assert_eq!(mbit_per_s(26_214_400, 6_944), 30);
        assert_eq!(link_pct(26_214_400, 6_944, 1000), Some(3));
        assert_eq!(link_pct(26_214_400, 6_944, 0), None);
        assert_eq!(link_mib_tenths(1000), 1192);
        assert_eq!(link_mib_tenths(100), 119);
        assert_eq!(kib_per_s(5, 0), 0);
    }
}
