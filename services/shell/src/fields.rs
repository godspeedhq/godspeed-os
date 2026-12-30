// SPDX-License-Identifier: Apache-2.0
//! `fields` and `replace` (`utilities/69_fields.md`, `utilities/70_replace.md`): a line of text taken apart by a drawing of it, and one text put
//! in place of another. Outside `main.rs` so that `scripts/host_test_check.py` can test it on the PC: nothing here is outside `core`.

/// As many as a table has columns, and the longest name it takes (`REC_MAX_COLS`, `REC_COL_NAME`).
pub(crate) const NAMES_MAX: usize = 8;
const NAME_LEN: usize = 24;

/// A line drawn with names where its values are, as `[date time] name: text`.
///
/// A word is a name when it is lower case letters, digits and `_`, and starts with a letter. All else must be in the line as drawn.
pub(crate) struct Drawing<'a> {
    names: [&'a str; NAMES_MAX],
    n: usize,
    /// What stands before the first name, then what follows each.
    between: [&'a str; NAMES_MAX + 1],
}

impl<'a> Drawing<'a> {
    pub(crate) fn parse(s: &'a str) -> Result<Drawing<'a>, &'static str> {
        let s = s.trim_matches(blank);
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let mut d = Drawing { names: [""; NAMES_MAX], n: 0, between: [""; NAMES_MAX + 1] };
        let (mut at, mut from) = (0, 0);
        while let Some(i) = s[at..].find(word) {
            let start = at + i;
            at = s[start..].find(|c| !word(c)).map_or(s.len(), |i| start + i);
            let w = &s[start..at];
            if !w.starts_with(|c: char| c.is_ascii_lowercase()) || w.contains(|c: char| c.is_ascii_uppercase()) { continue; }
            if d.names[..d.n].contains(&w) { return Err("a name is there twice"); }
            if d.n == NAMES_MAX { return Err("more names than a table has columns (8)"); }
            if w.len() > NAME_LEN { return Err("a name is longer than 24 letters"); }
            d.between[d.n] = &s[from..start];
            d.names[d.n] = w;
            d.n += 1;
            from = at;
        }
        if d.n == 0 { return Err("no names in it: draw the line with a word in lower case where each value is"); }
        d.between[d.n] = &s[from..];
        Ok(d)
    }

    pub(crate) fn names(&self) -> &[&'a str] { &self.names[..self.n] }

    /// The value at each name, or `None` when the line is not as drawn. A name takes as little as it can; the last takes the rest.
    pub(crate) fn read<'l>(&self, line: &'l str) -> Option<[&'l str; NAMES_MAX]> {
        let line = line.trim_matches(blank);
        let mut got = [""; NAMES_MAX];
        let mut at = follows(line, self.between[0])?;
        for i in 0..self.n {
            let rest = &line[at..];
            let next = self.between[i + 1];
            let last = i + 1 == self.n;
            let (len, after) = if last && next.is_empty() { (rest.len(), rest.len()) } else {
                rest.char_indices().find_map(|(j, _)| {
                    let end = j + follows(&rest[j..], next)?;
                    // What is drawn after the last name is the end of the line.
                    (!last || end == rest.len()).then_some((j, end))
                })?
            };
            got[i] = &rest[..len];
            at += after;
        }
        Some(got)
    }
}

fn blank(c: char) -> bool { c == ' ' || c == '\t' || c == '\r' }

/// How far `s` goes on as `drawn`, where one space drawn stands for any number of them: a table's columns are padded.
fn follows(s: &str, drawn: &str) -> Option<usize> {
    let mut rest = s;
    let mut spaced = false;
    for c in drawn.chars() {
        if blank(c) {
            if spaced { continue; }
            let t = rest.trim_start_matches(blank);
            if t.len() == rest.len() { return None; }
            rest = t;
        } else {
            rest = rest.strip_prefix(c)?;
        }
        spaced = blank(c);
    }
    Some(s.len() - rest.len())
}

/// `text` with `new` wherever `old` stands, handed to `put` a piece at a time. `old` is not empty.
pub(crate) fn replace(text: &[u8], old: &[u8], new: &[u8], mut put: impl FnMut(&[u8])) {
    let (mut from, mut at) = (0, 0);
    while !old.is_empty() && at + old.len() <= text.len() {
        if text[at..].starts_with(old) {
            put(&text[from..at]);
            put(new);
            at += old.len();
            from = at;
        } else {
            at += 1;
        }
    }
    put(&text[from..]);
}

#[cfg(test)]
mod tests {
    use super::{replace, Drawing};

    fn read<'a>(drawing: &str, line: &'a str) -> Option<Vec<&'a str>> {
        let d = Drawing::parse(drawing).ok().unwrap();
        let n = d.names().len();
        d.read(line).map(|v| v[..n].to_vec())
    }

    #[test]
    fn a_log_line_is_who_said_it_and_what() {
        assert_eq!(read("name: text", "ehci: legacy INTx routed: vector=0x29"), Some(vec!["ehci", "legacy INTx routed: vector=0x29"]));
        assert_eq!(read("name: text", "  supervisor started"), None);
    }

    #[test]
    fn a_time_in_brackets() {
        let d = Drawing::parse("[date time] name: text").ok().unwrap();
        assert_eq!(d.names(), ["date", "time", "name", "text"]);
        assert_eq!(read("[date time] name: text", "[2026-12-30 13:25:27.169] ehci: up"), Some(vec!["2026-12-30", "13:25:27.169", "ehci", "up"]));
        assert_eq!(read("[date time] name: text", "ehci: up"), None);
    }

    #[test]
    fn a_space_stands_for_all_the_padding() {
        assert_eq!(read("name core state", "  shell     0\tRunning  \r"), Some(vec!["shell", "0", "Running"]));
        assert_eq!(read("name core state", "shell 0"), None);
    }

    #[test]
    fn what_is_drawn_after_the_last_name_ends_the_line() {
        assert_eq!(read("what (why)", "stopped (no reply (yet))"), Some(vec!["stopped", "no reply (yet)"]));
        assert_eq!(read("what (why)", "stopped (no reply) again"), None);
    }

    #[test]
    fn a_word_with_a_capital_or_a_digit_first_is_text() {
        assert_eq!(read("KERNEL PANIC: why", "KERNEL PANIC: out of memory"), Some(vec!["out of memory"]));
        assert_eq!(read("0x2A n", "0x2A 7"), Some(vec!["7"]));
    }

    #[test]
    fn letters_of_more_than_one_byte_are_kept_whole() {
        assert_eq!(read("a→b", "né→é"), Some(vec!["né", "é"]));
    }

    #[test]
    fn a_drawing_that_cannot_be_is_refused() {
        assert!(Drawing::parse("").is_err() && Drawing::parse("[]: 12 ABC").is_err());
        assert!(Drawing::parse("a b a").is_err() && Drawing::parse("a b c d e f g h i").is_err());
        assert!(Drawing::parse("a b c d e f g h").is_ok());
        assert!(Drawing::parse("abcdefghijklmnopqrstuvwxy").is_err());
    }

    #[test]
    fn every_place_is_replaced_once() {
        let r = |t: &str, a: &str, b: &str| { let mut v = Vec::new(); replace(t.as_bytes(), a.as_bytes(), b.as_bytes(), |p| v.extend_from_slice(p)); String::from_utf8(v).unwrap() };
        assert_eq!(r("ehci and ehci2\nehci", "ehci", "usb"), "usb and usb2\nusb");
        assert_eq!(r("aaa", "aa", "a"), "aa");
        assert_eq!(r("a-b-c", "-", ""), "abc");
        assert_eq!(r("short", "much longer", "x"), "short");
    }
}
