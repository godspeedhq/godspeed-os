// SPDX-License-Identifier: Apache-2.0
//! The prompt: `gsh> `, and `gsh:HOLIDAY> ` on a drive other than the one in use (`backlog/fixed/283`), so that what the next command works on is on the
//! screen after it is cleared. The drive and not the folder, which `pwd` says. It names nothing outside `core`, so its tests run on the host
//! (`scripts/host_test_check.py`).

/// How much of a drive's label is shown.
const NAME_MAX: usize = 12;

/// A prompt as it is printed. Its width is where the typed text starts, so the two are kept as one.
#[derive(Clone, Copy)]
pub struct Prompt { text: [u8; NAME_MAX + 7], len: usize }

impl Prompt {
    /// Inside a block that is still open.
    pub const BLOCK: Prompt = Prompt::made(b"...> ");

    const fn made(from: &[u8]) -> Prompt {
        let mut text = [0u8; NAME_MAX + 7];
        let mut len = 0;
        while len < from.len() { text[len] = from[len]; len += 1; }
        Prompt { text, len }
    }

    /// For somebody who is at `path`: `/users/default`, `disc:photos`, `HOLIDAY:photos`.
    pub fn at(path: &str) -> Prompt {
        let Some((drive, _)) = path.split_once(':').filter(|(d, _)| !d.contains('/')) else { return Prompt::made(b"gsh> ") };
        let mut p = Prompt::made(b"gsh:");
        // A label is plain characters; a disc's is whatever was burned on it, so what could move the cursor is not printed.
        for c in drive.bytes().take(NAME_MAX) { p.push(if (0x20..0x7F).contains(&c) { c } else { b'?' }); }
        if drive.len() > NAME_MAX { p.push(b'~'); }
        p.push(b'>');
        p.push(b' ');
        p
    }

    fn push(&mut self, c: u8) { self.text[self.len] = c; self.len += 1; }

    pub fn as_str(&self) -> &str { core::str::from_utf8(&self.text[..self.len]).unwrap_or("gsh> ") }
    pub fn len(&self) -> usize { self.len }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drive_is_named_only_away_from_the_one_in_use() {
        for (path, want) in [("/", "gsh> "), ("/users/default", "gsh> "), ("/users/12:30", "gsh> "), ("disc:", "gsh:disc> "), ("disc:photos/2026", "gsh:disc> "),
                             ("HOLIDAY 2026:a", "gsh:HOLIDAY 2026> "), ("a label of 31 characters, or so:x", "gsh:a label of 3~> "), ("a\u{1b}[2J:", "gsh:a?[2J> ")] {
            assert_eq!(Prompt::at(path).as_str(), want);
            assert_eq!(Prompt::at(path).len(), want.len());
        }
        assert_eq!(Prompt::BLOCK.as_str(), "...> ");
    }
}
