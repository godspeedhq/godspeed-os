// SPDX-License-Identifier: Apache-2.0
//! Writing a screen again at another width, when the size of the text changes. It names nothing outside `core`, so its tests run on the host
//! (`scripts/host_test_check.py`).

/// What to do next, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Write the old screen's cell at this column and row.
    Cell(usize, usize),
    /// End the line.
    Line,
}

/// The old screen: how many columns, the cursor's column and row, and how much of a row is used.
pub struct Old<F: Fn(usize) -> usize> {
    pub cols: usize,
    pub rows: usize,
    pub col: usize,
    pub row: usize,
    pub used: F,
}

/// Write `old` on an empty screen of `cols` by `rows`, one step at a time, as if it had been printed there. A row that was full ran on into the next
/// one, so the two are one line again. Returns the column and row of the cursor, on the character it was on.
pub fn reflow<F: Fn(usize) -> usize>(old: Old<F>, cols: usize, rows: usize, mut step: impl FnMut(Step)) -> (usize, usize) {
    if cols == 0 || rows == 0 { return (0, 0); }
    let (mut c, mut r, mut at) = (0, 0, (0, 0));
    // To the next row, or, on the last one, everything up by one: the cursor's place too.
    let down = |c: &mut usize, r: &mut usize, at: &mut (usize, usize)| {
        *c = 0;
        if *r + 1 >= rows { at.1 = at.1.saturating_sub(1); } else { *r += 1; }
    };
    // Under the cursor there may be more of the line being typed.
    let last = (0..old.rows).rev().find(|&i| (old.used)(i) > 0).unwrap_or(0).max(old.row);
    for i in 0..=last {
        let mut end = (old.used)(i);
        if i == old.row { end = end.max(old.col); }
        for j in 0..end {
            if (i, j) == (old.row, old.col) { at = (c, r); }
            step(Step::Cell(j, i));
            c += 1;
            if c >= cols { down(&mut c, &mut r, &mut at); }
        }
        if (i, end) == (old.row, old.col) { at = (c, r); }
        if end < old.cols && i < last {
            step(Step::Line);
            down(&mut c, &mut r, &mut at);
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::{string::String, vec, vec::Vec};

    /// A terminal of plain text, which wraps and scrolls as the console does.
    struct Screen { rows: Vec<Vec<char>>, cols: usize, col: usize, row: usize, gone: Vec<String> }

    impl Screen {
        fn new(cols: usize, rows: usize) -> Self { Screen { rows: vec![vec![' '; cols]; rows], cols, col: 0, row: 0, gone: vec![] } }
        fn text(row: &[char]) -> String { String::from(row.iter().collect::<String>().trim_end()) }
        fn line(&mut self) {
            self.col = 0;
            if self.row + 1 < self.rows.len() { self.row += 1; return; }
            let top = self.rows.remove(0);
            self.gone.push(Self::text(&top));
            self.rows.push(vec![' '; self.cols]);
        }
        fn put(&mut self, ch: char) {
            self.rows[self.row][self.col] = ch;
            self.col += 1;
            if self.col >= self.cols { self.line(); }
        }
        fn print(mut self, text: &str) -> Self {
            for ch in text.chars() { if ch == '\n' { self.line() } else { self.put(ch) } }
            self
        }
        fn at(&self, cols: usize, rows: usize) -> Screen {
            let mut new = Screen::new(cols, rows);
            let used = |r: usize| Self::text(&self.rows[r]).chars().count();
            let at = reflow(Old { cols: self.cols, rows: self.rows.len(), col: self.col, row: self.row, used }, cols, rows, |s| match s {
                Step::Cell(c, r) => new.put(self.rows[r][c]),
                Step::Line => new.line(),
            });
            (new.col, new.row) = at;
            new
        }
        fn shown(&self) -> Vec<String> { self.rows.iter().map(|r| Self::text(r)).collect() }
        /// What is left of the cursor on its row.
        fn before(&self) -> String { self.rows[self.row][..self.col].iter().collect() }
    }

    #[test]
    fn a_line_that_was_wrapped_is_one_line_again() {
        let s = Screen::new(6, 4).print("abcdefgh\n\ngsh> ");
        assert_eq!(s.shown(), ["abcdef", "gh", "", "gsh>"]);
        let wide = s.at(20, 4);
        assert_eq!(wide.shown(), ["abcdefgh", "", "gsh>", ""]);
        assert_eq!((wide.col, wide.row), (5, 2));
    }

    #[test]
    fn what_no_longer_fits_goes_off_the_top_and_the_prompt_stays() {
        let s = Screen::new(8, 4).print("one\ntwo\nabcdefg\ngsh> x");
        let small = s.at(4, 3);
        assert_eq!(small.gone, ["one", "two", "abcd"]);
        assert_eq!(small.shown(), ["efg", "gsh>", " x"]);
        assert_eq!((small.col, small.row), (2, 2));
    }

    #[test]
    fn the_cursor_stays_on_its_character_wherever_the_line_wraps() {
        for back in 0..12 {
            let mut s = Screen::new(10, 5).print("first\ngsh> abcdefghijkl");
            for _ in 0..back { if s.col > 0 { s.col -= 1 } else { s.row -= 1; s.col = s.cols - 1 } }
            let on = s.rows[s.row][s.col];
            for (c, r) in [(4, 5), (7, 3), (17, 5), (30, 2), (5, 4)] {
                let new = s.at(c, r);
                assert_eq!(new.rows[new.row][new.col], on, "{back} back, {c} by {r}");
            }
        }
    }

    #[test]
    fn there_and_back_is_the_same_screen_when_nothing_was_lost() {
        let s = Screen::new(12, 8).print("a line that is long\nshort\n\ngsh> ");
        let back = s.at(9, 8).at(12, 8);
        assert_eq!((back.shown(), back.col, back.row), (s.shown(), s.col, s.row));
        assert_eq!(back.before(), "gsh> ");
    }

    #[test]
    fn an_empty_screen_and_no_screen() {
        assert_eq!((Screen::new(5, 3).at(9, 2).col, Screen::new(5, 3).at(9, 2).row), (0, 0));
        assert_eq!(reflow(Old { cols: 5, rows: 3, col: 1, row: 1, used: |_| 2 }, 0, 0, |_| panic!()), (0, 0));
    }
}
