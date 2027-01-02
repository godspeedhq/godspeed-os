// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a release says of itself, and every text that is not that.

use godspeed_bootvol::release::*;
use godspeed_bootvol::Version;

fn v(s: &str) -> Version { Version::new(s).unwrap() }
fn text(r: &Release) -> String { let mut s = String::new(); r.write(&mut s).unwrap(); s }
fn one() -> Release { Release { version: v("0.36.0+af4ce993"), arch: "x86_64", bytes: 4_357_104, digest: core::array::from_fn(|i| (i * 37) as u8) } }

#[test]
fn what_is_written_is_read() {
    let r = one();
    assert_eq!(Release::parse(&text(&r)), Some(r));
    let most = Release { version: v(&"9".repeat(32)), arch: "aarch64", bytes: u32::MAX, digest: [0xFF; 32] };
    assert!(text(&most).len() <= MOST, "{}", text(&most).len());
    assert_eq!(Release::parse(&text(&most)), Some(most));
}

#[test]
fn nothing_else_is() {
    let good = text(&one());
    // Each byte changed to each of these, taken out, and put in twice. What still reads says something else, and says it in the one way there is.
    for at in 0..good.len() {
        for c in [" ", "\n", "\"", "0", "9", "A", "a", "F", "+", "-", ".", "\0", ""] {
            let bad = format!("{}{c}{}", &good[..at], &good[at + 1..]);
            if let Some(r) = Release::parse(&bad) { assert_eq!(text(&r), bad); }
        }
        let twice = format!("{}{}", &good[..=at], &good[at..]);
        if let Some(r) = Release::parse(&twice) { assert_eq!(text(&r), twice); }
        assert!(Release::parse(&good[..at]).is_none());
    }
    for (from, to) in [("4357104", "04357104"), ("4357104", "+4357104"), ("4357104", "0"), ("4357104", "4294967296"), ("x86_64", "z80"), ("x86_64", "X86_64"), ("sha256:", "sha512:"),
                       ("format = 1", "format = 2"), ("[system]", "[package]"), ("\n\n", "\n\n\n"), ("0.36.0", "0.36.0 (A)"), ("0.36.0", "0.36.0/../x")] {
        assert!(good.contains(from) && Release::parse(&good.replacen(from, to, 1)).is_none(), "{from} -> {to}");
    }
    assert!(Release::parse("").is_none() && Release::parse(&format!("{good}\n")).is_none() && Release::parse(&good.replace('\n', "\r\n")).is_none());
}

#[test]
fn a_system_says_which_machine_it_is_for() {
    let mut head = *b"\x7fELF................";
    for (n, is) in [(62u16, Some("x86_64")), (183, Some("aarch64")), (40, Some("armv7a")), (243, Some("riscv64")), (3, None), (0x3E00, None)] {
        head[18..].copy_from_slice(&n.to_le_bytes());
        assert_eq!(arch_of(&head), is);
    }
    head[18..].copy_from_slice(&62u16.to_le_bytes());
    assert_eq!(arch_of(&head), Some("x86_64"));
    assert!(arch_of(&head[..19]).is_none() && arch_of(&[0; 32]).is_none());
}

fn file(m: &str, s: &str, image: &[u8]) -> Vec<u8> {
    let mut f = format!("godspeed-package-file 1\nentry {} {MANIFEST}\n{m}\nentry {} {SIGNATURE}\n{s}\nentry {} {IMAGE}\n", m.len(), s.len(), image.len()).into_bytes();
    f.extend_from_slice(image);
    f.extend_from_slice(b"\nend\n");
    f
}

#[test]
fn a_file_is_opened_and_one_cut_anywhere_is_not() {
    let (m, s, image) = (text(&one()), "a signature\nof three\nlines\n", b"\x7fELF and the rest");
    let f = file(&m, s, image);
    let o = open(&f).expect("a release");
    assert_eq!((o.manifest, o.signature, o.size as usize), (&m[..], s, image.len()));
    assert_eq!(&f[o.at as usize..][..image.len()], image);
    // Only its beginning is ever read, so a cut in the system itself is found by its hash and not here.
    for n in 0..f.len() { assert_eq!(open(&f[..n]).is_some(), n >= o.at as usize, "cut at {n}"); }
    // Anything may be in it. What opens lies within what was given.
    for at in 0..o.at as usize {
        for c in 0..=255u8 {
            let mut bad = f.clone();
            bad[at] = c;
            if let Some(o) = open(&bad) { assert!(o.at as usize <= bad.len()); }
        }
    }
    for size in ["18446744073709551615", "18446744073709551616", "99999", "-1", "+5", "", " 5"] {
        let bad = format!("godspeed-package-file 1\nentry {size} {MANIFEST}\nx\n");
        assert!(open(bad.as_bytes()).is_none(), "{size}");
    }
    assert!(open(&file(&m, &"s".repeat(513), image)).is_none() && open(b"").is_none() && open(&[0xFF; 300]).is_none());
}

#[test]
fn which_is_older() {
    for (new, old, is) in [("0.35.0", "0.36.0", true), ("0.9.0", "0.10.0", true), ("0.36.0", "0.35.9", false), ("0.36.0+aa", "0.36.0+bb", false), ("0.35.0+ff", "0.36.0+00", true),
                           ("1.0.0-rc1", "1.0.0", false), ("odd", "0.36.0", false), ("0.1.0", "odd", false), ("0.35", "0.36.0", false), ("0.35.0.1", "0.36.0", false), ("99999999999.0.0", "1.0.0", false)] {
        assert_eq!(is_older(&v(new), &v(old)), is, "{new} {old}");
    }
}
