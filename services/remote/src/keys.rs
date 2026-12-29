// SPDX-License-Identifier: Apache-2.0
//! The trusted keys: one to a line, in the form of an OpenSSH `.pub` file. Ed25519 and no other kind.

use sha2::{Digest, Sha256};

/// The most keys kept, and the longest name one may have.
pub const MAX: usize = 16;
pub const NAME_MAX: usize = 40;
/// The longest file of them read.
pub const FILE_MAX: usize = 3072;

const KIND: &str = "ssh-ed25519";
/// What the text form decodes to: the kind and the 32 bytes of the key, each after its length.
const BLOB: usize = 4 + 11 + 4 + 32;

#[derive(Clone, Copy)]
pub struct Key { pub raw: [u8; 32], name: [u8; NAME_MAX], nl: usize }

impl Key {
    /// Read one line, or say why it is not a key this machine can use.
    pub fn parse(line: &str) -> Result<Key, &'static str> {
        let mut w = line.split_ascii_whitespace();
        let (kind, text) = (w.next().unwrap_or(""), w.next().unwrap_or(""));
        if kind != KIND {
            return Err(if kind.starts_with("ssh-") || kind.starts_with("ecdsa-") || kind.starts_with("sk-") {
                "only Ed25519 keys are taken, and this is another kind - `ssh-keygen -t ed25519` makes the right one"
            } else {
                "not a public key - it is the one line of a .pub file, starting `ssh-ed25519`"
            });
        }
        let mut blob = [0u8; BLOB];
        if !unbase64(text.as_bytes(), &mut blob) || blob[..4] != [0, 0, 0, 11] || &blob[4..15] != KIND.as_bytes() || blob[15..19] != [0, 0, 0, 32] {
            return Err("the key is damaged or cut short - copy the whole line of the .pub file");
        }
        let mut k = Key { raw: [0; 32], name: [0; NAME_MAX], nl: 0 };
        k.raw.copy_from_slice(&blob[19..]);
        let name = w.next().ok_or("the key has no name - put one word after it, such as `laptop`")?;
        if name.len() > NAME_MAX || !name.is_ascii() { return Err("the key's name is longer than 40 characters, or not plain ASCII"); }
        k.name[..name.len()].copy_from_slice(name.as_bytes());
        k.nl = name.len();
        Ok(k)
    }
    pub fn name(&self) -> &str { core::str::from_utf8(&self.name[..self.nl]).unwrap_or("?") }
    /// `SHA256:` and 43 characters, as `ssh-keygen -l` shows it.
    pub fn fingerprint(&self) -> Print { fingerprint(&self.raw) }
}

/// A fingerprint as text.
pub struct Print([u8; 43]);
impl core::fmt::Display for Print {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "SHA256:{}", core::str::from_utf8(&self.0).unwrap_or("?"))
    }
}

fn blob(raw: &[u8; 32]) -> [u8; BLOB] {
    let mut b = [0u8; BLOB];
    b[3] = 11;
    b[4..15].copy_from_slice(KIND.as_bytes());
    b[18] = 32;
    b[19..].copy_from_slice(raw);
    b
}

/// Whether a key may be kept under this name.
pub fn name_fits(name: &str) -> bool { !name.is_empty() && name.len() <= NAME_MAX && name.bytes().all(|b| b.is_ascii_graphic()) }

/// The line a key is kept as, for one that was offered and not read from a file.
pub fn write_line(raw: &[u8; 32], name: &str, to: &mut dyn core::fmt::Write) -> core::fmt::Result {
    write!(to, "{} {} {}", KIND, core::str::from_utf8(&base64::<{ BLOB.div_ceil(3) * 4 }>(&blob(raw))).unwrap_or(""), name)
}

pub fn fingerprint(raw: &[u8; 32]) -> Print { Print(base64(&Sha256::digest(blob(raw)))) }

/// The first `N` characters of `d` in base64.
fn base64<const N: usize>(d: &[u8]) -> [u8; N] {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        let bit = i * 6;
        let two = ((d.get(bit / 8).copied().unwrap_or(0) as u16) << 8) | d.get(bit / 8 + 1).copied().unwrap_or(0) as u16;
        *o = A[(two >> (10 - bit % 8)) as usize & 63];
    }
    out
}

/// Decode exactly `out.len()` bytes.
fn unbase64(text: &[u8], out: &mut [u8]) -> bool {
    let text = text.strip_suffix(b"==").or_else(|| text.strip_suffix(b"=")).unwrap_or(text);
    if text.len() != (out.len() * 8).div_ceil(6) { return false; }
    let (mut acc, mut bits, mut n) = (0u32, 0u32, 0usize);
    for &c in text {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return false,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            if n == out.len() { return false; }
            out[n] = (acc >> bits) as u8;
            n += 1;
        }
    }
    n == out.len()
}

/// The keys in force.
pub struct Keys { k: [Option<Key>; MAX] }

impl Keys {
    pub const fn none() -> Keys { Keys { k: [None; MAX] } }
    pub fn iter(&self) -> impl Iterator<Item = &Key> { self.k.iter().flatten() }
    pub fn len(&self) -> usize { self.iter().count() }
    /// The trusted key with these bytes.
    pub fn find(&self, raw: &[u8; 32]) -> Option<&Key> { self.iter().find(|k| &k.raw == raw) }
    pub fn named(&self, name: &str) -> Option<&Key> { self.iter().find(|k| k.name() == name) }
    /// Read a whole file. Each line that is not a key is handed to `bad` with its number and the reason, and skipped.
    pub fn read(text: &str, mut bad: impl FnMut(usize, &'static str)) -> Keys {
        let mut keys = Keys::none();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') { continue; }
            match Key::parse(line) {
                Ok(k) if keys.find(&k.raw).is_some() || keys.named(k.name()).is_some() => bad(n + 1, "its key or its name is already on an earlier line"),
                Ok(k) => match keys.k.iter_mut().find(|s| s.is_none()) {
                    Some(s) => *s = Some(k),
                    None => bad(n + 1, "sixteen keys are kept, and this is one more"),
                },
                Err(why) => bad(n + 1, why),
            }
        }
        keys
    }
}
