// SPDX-License-Identifier: MIT OR Apache-2.0
//! Structured records - the typed `Table` that flows through GodspeedOS pipes.
//!
//! POSIX pipes carry text, so structured data is flattened to a string and `grep`/`awk`/`cut`
//! re-parse it back. GodspeedOS keeps the structure: a producer emits a **`Table`** (typed
//! columns + rows); filters operate on real fields (`where mem>0`), and JSON/YAML/the grid are
//! *renderings* of the model, not the model itself. This module is that model, lifted into the
//! SDK so **any** service - not just the shell - can build records, filter them, and render them
//! to JSON/YAML. See `docs/records.md`.
//!
//! ## Building a pipe-friendly service
//!
//! A service participates in a record pipe today without any new kernel surface: build a
//! `Table`, render it with [`Table::to_json`], and emit the bytes (EOT-terminated) like any byte
//! producer (`docs/pipes.md`). The shell's `| from json` lifts it back to records:
//!
//! ```ignore
//! let mut t = Table::new(&["name", "n"]);
//! let n = t.intern(b"alpha");
//! t.add_row(&[n, Value::Int(1)]);
//! let mut buf = MyBuf::new();        // any RecordSink (e.g. wrapping an IPC message)
//! t.to_json(&mut buf);              // → `[ {"name": "alpha", "n": 1} ]`
//! ```
//!
//! To cross a **service** boundary *as records* (skipping the JSON round-trip), use the bounded
//! binary **wire codec** instead: [`Table::encode`] on the producer, [`Table::decode`] on the
//! consumer. It is the `Table` itself on the wire - compact and typed, not JSON. `examples/roster`
//! produces records this way; the shell decodes them straight into a `Table`.
//!
//! ## Bounds (§26.6)
//!
//! Everything is fixed-size and stack-resident - no heap, loud on overflow: at most
//! [`REC_MAX_COLS`] columns, [`REC_MAX_ROWS`] rows, a [`REC_ARENA`]-byte string arena, and
//! [`REC_COL_NAME`]-byte column names. Overflowing any bound sets [`Table::overflow`].
//! One input is ignored WITHOUT setting it: values past the column count in an `add_row` call.

use core::cmp::Ordering;

/// Maximum columns in a table.
pub const REC_MAX_COLS: usize = 8;
/// Maximum rows in a table. 160 holds every component of an image (`about sbom`, 146 at most today); it was 64.
/// At most 255: the wire form counts rows in one byte ([`Table::encode`]).
pub const REC_MAX_ROWS: usize = 160;
/// Backing store (bytes) for interned `Str` cell values.
pub const REC_ARENA: usize = 4 * 1024;
/// Maximum column-name length (bytes).
pub const REC_COL_NAME: usize = 24;

/// Magic prefix of the binary wire encoding (`Table::encode`/`decode`). Lets a decoder reject a
/// non-record byte stream loudly instead of misparsing it.
pub const REC_WIRE_MAGIC: &[u8; 4] = b"GSR1";

/// A typed cell. `Str` points into the owning [`Table`]'s arena (no lifetimes, no heap).
#[derive(Clone, Copy)]
pub enum Value {
    /// A string, stored as an `(offset, length)` into the table's arena.
    Str { off: u32, len: u32 },
    /// An unsigned integer.
    Int(u64),
    /// A SIGNED integer: a reading that can be below zero. Pulled into existence by `wifi list`, whose
    /// signal is in dBm - always negative - and is the raw fact (`utilities/0_conventions.md` rule 7):
    /// the magnitude would be a different number, and a string would sort by bytes, which orders
    /// `-9` after `-80`. Its own variant rather than a change to `Int`, so every count, size and tick
    /// keeps the type it had. Compares numerically with `Int` (`sort`, `where`) and is reduced by the
    /// aggregators through `cell_num_wide` (i128); only the u64 `cell_int` accessor refuses a negative.
    Signed(i64),
    /// An absent / null cell.
    Empty,
}

/// A numeric-column reducer (the `sum`/`min`/`max`/`avg` pipe aggregators, docs/scripting.md §5).
#[derive(Clone, Copy)]
pub enum AggOp { Sum, Min, Max, Avg }

/// Why an aggregate failed - each maps to a loud shell notice, never a silent 0.
#[derive(Clone, Copy)]
pub enum AggErr { NoColumn, NonNumeric }

/// A sink the renderers write bytes into - the caller's bridge to a console, a capture buffer,
/// or an IPC message. Implement it for whatever the bytes should go to.
pub trait RecordSink {
    /// Append `bytes` to the sink.
    fn put(&mut self, bytes: &[u8]);
}

/// A bounded table of typed rows - the canonical structured-pipe value. Owned column names (so a
/// `from_json` parse can name columns dynamically), rows of [`Value`], and a byte arena holding
/// the `Str` cells. All inline, no heap.
pub struct Table {
    col_names: [[u8; REC_COL_NAME]; REC_MAX_COLS],
    col_lens: [u8; REC_MAX_COLS],
    ncols: usize,
    rows: [[Value; REC_MAX_COLS]; REC_MAX_ROWS],
    nrows: usize,
    arena: [u8; REC_ARENA],
    alen: usize,
    overflow: bool,
}

impl Table {
    /// A new table with the given column names (in order).
    pub fn new(cols: &[&str]) -> Self {
        let mut t = Table {
            col_names: [[0u8; REC_COL_NAME]; REC_MAX_COLS], col_lens: [0; REC_MAX_COLS], ncols: 0,
            rows: [[Value::Empty; REC_MAX_COLS]; REC_MAX_ROWS], nrows: 0,
            arena: [0u8; REC_ARENA], alen: 0, overflow: false,
        };
        for c in cols { t.add_col(c.as_bytes()); }
        t
    }

    /// Add a column by name; returns its index (or `None` if full / name too long → overflow).
    pub fn add_col(&mut self, name: &[u8]) -> Option<usize> {
        if self.ncols >= REC_MAX_COLS || name.len() > REC_COL_NAME { self.overflow = true; return None; }
        let i = self.ncols;
        self.col_names[i][..name.len()].copy_from_slice(name);
        self.col_lens[i] = name.len() as u8;
        self.ncols += 1;
        Some(i)
    }

    /// Copy bytes into the arena and return a `Str` value (or `Empty` if the arena is full). Text that is there already is not copied again,
    /// so a word every row says costs its length once.
    pub fn intern(&mut self, s: &[u8]) -> Value {
        if let Some(&first) = s.first() {
            let had = &self.arena[..self.alen];
            for off in 0..(had.len() + 1).saturating_sub(s.len()) {
                if had[off] == first && &had[off..off + s.len()] == s { return Value::Str { off: off as u32, len: s.len() as u32 }; }
            }
        }
        if self.alen + s.len() > REC_ARENA { self.overflow = true; return Value::Empty; }
        let off = self.alen as u32;
        self.arena[self.alen..self.alen + s.len()].copy_from_slice(s);
        self.alen += s.len();
        Value::Str { off, len: s.len() as u32 }
    }

    /// [`Table::intern`] for the inside of a JSON string: each escape becomes the character it stands for.
    fn intern_escaped(&mut self, s: &[u8]) -> Value {
        if !s.contains(&b'\\') { return self.intern(s); }
        let off = self.alen;
        let mut i = 0;
        while i < s.len() {
            // Never longer than what it is written as, so this is room enough for the longest character.
            if self.alen + 4 > REC_ARENA { self.overflow = true; self.alen = off; return Value::Empty; }
            let mut add = |c: char| self.alen += c.encode_utf8(&mut self.arena[self.alen..]).len();
            if s[i] != b'\\' || i + 1 >= s.len() { self.arena[self.alen] = s[i]; self.alen += 1; i += 1; continue; }
            i += 2;
            match s[i - 1] {
                b'n' => add('\n'),
                b'r' => add('\r'),
                b't' => add('\t'),
                b'b' => add('\u{8}'),
                b'f' => add('\u{c}'),
                b'u' => {
                    let hex = |at: usize| s.get(at..at + 4).and_then(|h| core::str::from_utf8(h).ok()).and_then(|h| u32::from_str_radix(h, 16).ok());
                    let mut code = hex(i);
                    if code.is_some() { i += 4; }
                    // A character past the first 65,536 is written as two halves.
                    if let (Some(hi @ 0xD800..=0xDBFF), Some(b"\\u"), Some(lo @ 0xDC00..=0xDFFF)) = (code, s.get(i..i + 2), hex(i + 2)) {
                        code = Some(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00));
                        i += 6;
                    }
                    add(code.and_then(char::from_u32).unwrap_or(char::REPLACEMENT_CHARACTER));
                }
                other => add(other as char),
            }
        }
        Value::Str { off: off as u32, len: (self.alen - off) as u32 }
    }

    /// Append a row (values in column order). Loud-bounded: extra rows set [`Table::overflow`].
    pub fn add_row(&mut self, vals: &[Value]) {
        if self.nrows >= REC_MAX_ROWS { self.overflow = true; return; }
        // More values than columns is a row that does not fit, and says so like every other
        // bound here; the extras were dropped silently until 2026-10-10 (`backlog/fixed/80` S7).
        if vals.len() > self.ncols { self.overflow = true; }
        // Every column, a missing value included: the row may hold a cell from before a `clear`.
        for i in 0..self.ncols { self.rows[self.nrows][i] = vals.get(i).copied().unwrap_or(Value::Empty); }
        self.nrows += 1;
    }

    /// Number of columns.
    pub fn ncols(&self) -> usize { self.ncols }
    /// Number of rows.
    pub fn nrows(&self) -> usize { self.nrows }

    /// The value of a numeric cell; `None` for a string or absent one. The twin of
    /// [`Table::cell_bytes`], for the same reason: deriving a view from a table beats rendering it
    /// and parsing the text back.
    pub fn cell_int(&self, r: usize, c: usize) -> Option<u64> {
        if r >= self.nrows || c >= self.ncols { return None; }
        self.cell_num(self.rows[r][c])
    }

    /// The bytes of a string cell; empty for a numeric or absent one.
    ///
    /// Exists so one table can be DERIVED from another - `events deps` reads the event table to count
    /// what a service actually called. Without it the only way to consume a `Table` was to render it
    /// and re-parse the text, which is the round-trip this record model exists to avoid.
    pub fn cell_bytes(&self, r: usize, c: usize) -> &[u8] {
        if r >= self.nrows || c >= self.ncols { return b""; }
        match self.rows[r][c] {
            Value::Str { .. } => self.cell_str(self.rows[r][c]),
            _ => b"",
        }
    }
    /// True if any bound was exceeded while building (rows/cols/arena/name).
    pub fn overflow(&self) -> bool { self.overflow }

    /// Bytes of new text there is still room for.
    pub fn room(&self) -> usize { REC_ARENA - self.alen }

    /// Column `c`'s name bytes.
    pub fn col_name(&self, c: usize) -> &[u8] { &self.col_names[c][..self.col_lens[c] as usize] }

    fn col_index(&self, name: &str) -> Option<usize> {
        (0..self.ncols).find(|&i| self.col_name(i) == name.as_bytes())
    }

    /// Resolve a cell's text: a `Str` from the arena, or the empty slice for non-strings.
    fn cell_str(&self, v: Value) -> &[u8] {
        match v {
            Value::Str { off, len } => &self.arena[off as usize..(off + len) as usize],
            _ => &[],
        }
    }

    // ── filters / ops ─────────────────────────────────────────────────────────────────────

    /// Keep only rows whose column `col` satisfies `<op> val` (in place). Ops: `=`/`==` `!=` `>`
    /// `<` `>=` `<=` `~`(contains). Numeric when both sides parse as numbers, else textual.
    /// Returns `false` (table unchanged) if `col` is not a column.
    /// Keep rows matching `col op val`. Returns false if `col` is not a column - and in that case the
    /// table is EMPTIED, not left alone.
    ///
    /// It used to be left alone, so `where peeer contains reply` printed a notice and then handed the
    /// whole table onward: a mistyped column produced output identical to "everything matched", and a
    /// `| count` downstream reported the full count. A predicate that could not be evaluated has not
    /// selected anything, and saying so with zero rows is the honest answer (invariant 12) - the loud
    /// notice stays, but it is no longer contradicted by the data underneath it.
    pub fn filter(&mut self, col: &str, op: &str, val: &str) -> bool {
        let ci = match self.col_index(col) { Some(i) => i, None => { self.nrows = 0; return false; } };
        let mut keep = 0usize;
        for r in 0..self.nrows {
            if row_matches(self, r, ci, op, val) {
                if keep != r { self.rows[keep] = self.rows[r]; }
                keep += 1;
            }
        }
        self.nrows = keep;
        true
    }

    /// Keep only the named columns, in the given order (in place). Returns `false` (table
    /// unchanged) if any name is not a column. The arena (string storage) is untouched.
    pub fn select(&mut self, names: &[&str]) -> bool {
        let mut new_names = [[0u8; REC_COL_NAME]; REC_MAX_COLS];
        let mut new_lens = [0u8; REC_MAX_COLS];
        let mut map = [0usize; REC_MAX_COLS];
        let mut nc = 0usize;
        for &name in names {
            if name.is_empty() { continue; }
            match self.col_index(name) {
                Some(oi) if nc < REC_MAX_COLS => {
                    new_names[nc] = self.col_names[oi];
                    new_lens[nc] = self.col_lens[oi];
                    map[nc] = oi;
                    nc += 1;
                }
                Some(_) => {}
                None => return false,
            }
        }
        for r in 0..self.nrows {
            let old = self.rows[r];
            for i in 0..nc { self.rows[r][i] = old[map[i]]; }
            for i in nc..self.ncols { self.rows[r][i] = Value::Empty; }
        }
        self.col_names = new_names;
        self.col_lens = new_lens;
        self.ncols = nc;
        true
    }

    /// Order rows by column `col` (numeric when both ints, else by bytes), descending if
    /// `reverse`. Returns `false` (table unchanged) if `col` is not a column.
    pub fn sort(&mut self, col: &str, reverse: bool) -> bool {
        let ci = match self.col_index(col) { Some(i) => i, None => return false };
        let n = self.nrows;
        let arena = &self.arena; // disjoint field borrow: rows sorted mutably, arena read-only
        self.rows[..n].sort_unstable_by(|a, b| {
            let o = cmp_values(a[ci], b[ci], arena);
            if reverse { o.reverse() } else { o }
        });
        true
    }

    /// Keep the first of each row, in the order they came. With `counted`, a last column `count` says how many of each there were.
    /// Two rows are the same when every cell is: a number and the same digits as text are not. Returns `false` (table unchanged)
    /// when there is no room for that column, or there is one of that name.
    pub fn unique(&mut self, counted: bool) -> bool {
        const COUNT: &str = "count";
        if counted && (self.ncols >= REC_MAX_COLS || self.col_index(COUNT).is_some()) { return false; }
        let nc = self.ncols;
        let mut times = [0u64; REC_MAX_ROWS];
        let mut keep = 0usize;
        for r in 0..self.nrows {
            let same = |k: &usize| (0..nc).all(|c| match (self.rows[*k][c], self.rows[r][c]) {
                (Value::Str { .. }, Value::Str { .. }) => self.cell_str(self.rows[*k][c]) == self.cell_str(self.rows[r][c]),
                (Value::Int(a), Value::Int(b)) => a == b,
                (Value::Signed(a), Value::Signed(b)) => a == b,
                (Value::Empty, Value::Empty) => true,
                _ => false,
            });
            if let Some(k) = (0..keep).find(same) { times[k] += 1; continue; }
            self.rows[keep] = self.rows[r];
            times[keep] = 1;
            keep += 1;
        }
        self.nrows = keep;
        if counted && self.add_col(COUNT.as_bytes()).is_some() {
            for (row, n) in self.rows[..keep].iter_mut().zip(times) { row[nc] = Value::Int(n); }
        }
        true
    }

    /// A cell as a number: an `Int` directly, or a `Str` of ASCII digits; `None` otherwise (a
    /// non-numeric or empty cell - the caller turns that into a loud [`AggErr::NonNumeric`]).
    fn cell_num(&self, v: Value) -> Option<u64> {
        match v {
            Value::Int(n) => Some(n),
            Value::Signed(n) => u64::try_from(n).ok(),
            Value::Str { off, len } => {
                let b = &self.arena[off as usize..(off + len) as usize];
                if b.is_empty() { return None; }
                let mut acc: u64 = 0;
                for &c in b {
                    if !c.is_ascii_digit() { return None; }
                    acc = acc.saturating_mul(10).saturating_add((c - b'0') as u64);
                }
                Some(acc)
            }
            Value::Empty => None,
        }
    }

    /// A cell as a number for the aggregators, signed or not: `i128` holds every `u64` and every `i64`
    /// exactly. A `Str` of ASCII digits, with an optional leading `-`, counts; anything else is `None`.
    fn cell_num_wide(&self, v: Value) -> Option<i128> {
        match v {
            Value::Int(n) => Some(n as i128),
            Value::Signed(n) => Some(n as i128),
            Value::Str { off, len } => {
                let b = &self.arena[off as usize..(off + len) as usize];
                let (neg, digits) = match b.split_first() {
                    Some((b'-', rest)) => (true, rest),
                    _ => (false, b),
                };
                if digits.is_empty() || !digits.iter().all(|c| c.is_ascii_digit()) { return None; }
                let mut acc: i128 = 0;
                for &c in digits {
                    acc = acc.saturating_mul(10).saturating_add((c - b'0') as i128);
                }
                Some(if neg { -acc } else { acc })
            }
            Value::Empty => None,
        }
    }

    /// Reduce a numeric column to a scalar (§5). Loud: `NoColumn` if `col` is not a column,
    /// `NonNumeric` if any cell is not a number - never a silent 0. Empty table reduces to 0.
    /// `avg` is integer, truncated toward zero. Signed columns reduce too (`wifi list | max dbm` is the
    /// strongest signal), which is why the result is wide.
    pub fn aggregate(&self, col: &str, op: AggOp) -> Result<i128, AggErr> {
        let ci = self.col_index(col).ok_or(AggErr::NoColumn)?;
        if self.nrows == 0 { return Ok(0); }
        let (mut sum, mut mn, mut mx) = (0i128, i128::MAX, i128::MIN);
        for r in 0..self.nrows {
            let n = self.cell_num_wide(self.rows[r][ci]).ok_or(AggErr::NonNumeric)?;
            sum = sum.saturating_add(n);
            if n < mn { mn = n; }
            if n > mx { mx = n; }
        }
        Ok(match op {
            AggOp::Sum => sum,
            AggOp::Min => mn,
            AggOp::Max => mx,
            AggOp::Avg => sum / self.nrows as i128,
        })
    }

    // ── renderers (edge formats) ──────────────────────────────────────────────────────────

    /// Render as an aligned text grid (the default view). String cells render in full (via the
    /// arena), so a long value is never silently clipped (§3.12).
    pub fn to_grid(&self, out: &mut impl RecordSink) {
        let w = self.grid_widths();
        self.grid_header(out, &w);
        for r in 0..self.nrows { self.grid_row(out, r, &w); }
    }

    /// Column widths for the grid rendering, computed over EVERY row.
    ///
    /// Split out so a caller can render rows one at a time. A pager scrolling a long table needs the
    /// columns to stay put between frames, which means the widths must come from the whole table and
    /// not from the slice currently on screen.
    pub fn grid_widths(&self) -> [usize; REC_MAX_COLS] {
        let mut w = [0usize; REC_MAX_COLS];
        for c in 0..self.ncols { w[c] = self.col_name(c).len(); }
        for r in 0..self.nrows {
            for c in 0..self.ncols {
                let n = cell_width(self, self.rows[r][c]);
                if n > w[c] { w[c] = n; }
            }
        }
        w
    }

    /// The grid header line, at the widths from [`Table::grid_widths`].
    pub fn grid_header(&self, out: &mut impl RecordSink, w: &[usize; REC_MAX_COLS]) {
        for c in 0..self.ncols {
            out.put(self.col_name(c));
            pad(out, w[c].saturating_sub(self.col_name(c).len()) + 2);
        }
        out.put(b"\n");
    }

    /// One row of the grid, at the widths from [`Table::grid_widths`]. An out-of-range `r` writes
    /// nothing, so a pager asking past the end gets a blank line rather than a panic.
    pub fn grid_row(&self, out: &mut impl RecordSink, r: usize, w: &[usize; REC_MAX_COLS]) {
        if r >= self.nrows { return; }
        let mut scratch = [0u8; 24];
        for c in 0..self.ncols {
            let n = match self.rows[r][c] {
                Value::Str { .. } => { let s = self.cell_str(self.rows[r][c]); out.put(s); s.len() }
                v => { let n = fmt_cell(self, v, &mut scratch); out.put(&scratch[..n]); n }
            };
            pad(out, w[c].saturating_sub(n) + 2);
        }
        out.put(b"\n");
    }

    /// Render as a JSON array of objects (`to json`).
    pub fn to_json(&self, out: &mut impl RecordSink) {
        out.put(b"[\n");
        for r in 0..self.nrows {
            out.put(b"  {");
            for c in 0..self.ncols {
                if c > 0 { out.put(b", "); }
                put_quoted(out, self.col_name(c));
                out.put(b": ");
                match self.rows[r][c] {
                    Value::Empty => out.put(b"null"),
                    v => self.put_value(out, v),
                }
            }
            out.put(if r + 1 < self.nrows { b"},\n" } else { b"}\n" });
        }
        out.put(b"]\n");
    }

    /// Render as YAML - a list of mappings (`to yaml`). Text that YAML would read as something else is quoted: a class code of
    /// `060000` is not the number 24576, and `no` is not `false`.
    pub fn to_yaml(&self, out: &mut impl RecordSink) {
        for r in 0..self.nrows {
            for c in 0..self.ncols {
                out.put(if c == 0 { b"- " } else { b"  " });
                put_yaml(out, self.col_name(c));
                out.put(b": ");
                match self.rows[r][c] {
                    Value::Str { .. } => put_yaml(out, self.cell_str(self.rows[r][c])),
                    v => self.put_value(out, v),
                }
                out.put(b"\n");
            }
        }
    }

    /// Render as TOML (`to toml`): each record is one `[[record]]`. TOML has no empty value, so a field with none is left out.
    pub fn to_toml(&self, out: &mut impl RecordSink) {
        for r in 0..self.nrows {
            if r > 0 { out.put(b"\n"); }
            out.put(b"[[record]]\n");
            for c in 0..self.ncols {
                let v = self.rows[r][c];
                if matches!(v, Value::Empty) { continue; }
                let name = self.col_name(c);
                if !name.is_empty() && name.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) { out.put(name); }
                else { put_quoted(out, name); }
                out.put(b" = ");
                self.put_value(out, v);
                out.put(b"\n");
            }
        }
    }

    /// A number as it is, text in quotes, nothing for an absent value.
    fn put_value(&self, out: &mut impl RecordSink, v: Value) {
        match v {
            Value::Str { .. } => put_quoted(out, self.cell_str(v)),
            v => {
                let mut b = [0u8; 24];
                let n = fmt_cell(self, v, &mut b);
                out.put(&b[..n]);
            }
        }
    }

    // ── from json (text → records bridge) ─────────────────────────────────────────────────

    /// Parse a JSON array of flat objects into a `Table` - the `from json` bridge. Bounded
    /// subset: `[ {"k": v, …}, … ]` with string / number / `true|false` / `null` values, **no
    /// nesting**. The first object defines the columns; later objects fill known columns (new
    /// keys ignored). On malformed input, returns `Err(reason)` with a bare static reason (the
    /// caller adds any `from json:` prefix).
    #[inline(never)]
    pub fn from_json(input: &[u8]) -> Result<Table, &'static str> {
        let mut t = Table::new(&[]);
        let b = input;
        let mut i = json_ws(b, 0);
        if i >= b.len() || b[i] != b'[' { return Err("expected a JSON array '[ … ]'"); }
        i = json_ws(b, i + 1);
        if i < b.len() && b[i] == b']' { return Ok(t); }
        let mut first_obj = true;
        loop {
            i = json_ws(b, i);
            if i >= b.len() || b[i] != b'{' { return Err("expected an object '{ … }'"); }
            i = json_ws(b, i + 1);
            let mut row = [Value::Empty; REC_MAX_COLS];
            if i < b.len() && b[i] == b'}' { i += 1; } else {
                loop {
                    i = json_ws(b, i);
                    let (ks, ke, kn) = match json_string(b, i) {
                        Some(x) => x,
                        None => return Err("expected a \"key\""),
                    };
                    i = json_ws(b, kn);
                    if i >= b.len() || b[i] != b':' { return Err("expected ':'"); }
                    i = json_ws(b, i + 1);
                    let v;
                    if i < b.len() && b[i] == b'"' {
                        let (vs, ve, vn) = match json_string(b, i) {
                            Some(x) => x, None => return Err("unterminated string"),
                        };
                        v = t.intern_escaped(&b[vs..ve]);
                        i = vn;
                    } else if b[i..].starts_with(b"true") { v = Value::Int(1); i += 4; }
                    else if b[i..].starts_with(b"false") { v = Value::Int(0); i += 5; }
                    else if b[i..].starts_with(b"null") { v = Value::Empty; i += 4; }
                    else if i < b.len() && (b[i] == b'-' || b[i].is_ascii_digit()) {
                        let s = i;
                        if b[i] == b'-' { i += 1; }
                        while i < b.len() && b[i].is_ascii_digit() { i += 1; }
                        if i < b.len() && (b[i] == b'.' || b[i] == b'e' || b[i] == b'E') {
                            while i < b.len() && !matches!(b[i], b',' | b'}' | b' ' | b'\t' | b'\n' | b'\r') { i += 1; }
                            v = t.intern(&b[s..i]);
                        } else {
                            // A negative integer is a Signed cell; it used to fail the u64 parse and
                            // arrive as null, silently.
                            let txt = core::str::from_utf8(&b[s..i]).ok();
                            v = match txt.and_then(|x| x.parse::<u64>().ok()) {
                                Some(n) => Value::Int(n),
                                None => txt.and_then(|x| x.parse::<i64>().ok()).map(Value::Signed).unwrap_or(Value::Empty),
                            };
                        }
                    } else {
                        return Err("unsupported value (nested objects/arrays not supported)");
                    }
                    let key = &b[ks..ke];
                    let ci = (0..t.ncols).find(|&c| t.col_name(c) == key);
                    let ci = match ci {
                        Some(c) => Some(c),
                        None if first_obj => t.add_col(key),
                        None => None,
                    };
                    if let Some(ci) = ci { row[ci] = v; }
                    i = json_ws(b, i);
                    if i < b.len() && b[i] == b',' { i += 1; continue; }
                    if i < b.len() && b[i] == b'}' { i += 1; break; }
                    return Err("expected ',' or '}'");
                }
            }
            // This table's columns only - see the same line in `decode`, which had the same fault.
            t.add_row(&row[..t.ncols]);
            first_obj = false;
            i = json_ws(b, i);
            if i < b.len() && b[i] == b',' { i += 1; continue; }
            if i < b.len() && b[i] == b']' { return Ok(t); }
            return Err("expected ',' or ']'");
        }
    }

    // ── wire codec (records across a service boundary) ────────────────────────────────────

    /// Encode the table into a compact, *bounded* binary form for crossing a **service**
    /// boundary as records (no JSON round-trip). This is emphatically **not** JSON - it is the
    /// `Table` itself on the wire. Layout:
    ///
    /// ```text
    /// magic "GSR1" | ncols:u8 | nrows:u8
    /// per column:  name_len:u8 | name bytes
    /// per cell:    tag:u8 (0=empty 1=int 2=str 3=signed)
    ///              int → val:u64-le ; str → len:u16-le | bytes ; empty → (nothing)
    /// ```
    ///
    /// Symmetric with [`Table::decode`]. The whole encoding is bounded by the table's own
    /// bounds; a producer sends it as one IPC message (≤ 4 KiB) for a small table, or chunks it
    /// - the shell drains chunks until EOT, then decodes. (A chunked producer must never emit a
    /// lone `0x04` chunk, which is the EOT marker; the magic guarantees the first chunk is not.)
    pub fn encode(&self, out: &mut impl RecordSink) {
        out.put(REC_WIRE_MAGIC);
        out.put(&[self.ncols as u8, self.nrows as u8]);
        for c in 0..self.ncols {
            let name = self.col_name(c);
            out.put(&[name.len() as u8]);
            out.put(name);
        }
        for r in 0..self.nrows {
            for c in 0..self.ncols {
                match self.rows[r][c] {
                    Value::Empty => out.put(&[0u8]),
                    Value::Int(i) => { out.put(&[1u8]); out.put(&i.to_le_bytes()); }
                    Value::Signed(i) => { out.put(&[3u8]); out.put(&i.to_le_bytes()); }
                    Value::Str { .. } => {
                        let s = self.cell_str(self.rows[r][c]);
                        out.put(&[2u8]);
                        out.put(&(s.len() as u16).to_le_bytes());
                        out.put(s);
                    }
                }
            }
        }
    }

    /// Decode the binary form produced by [`Table::encode`]. Validates the magic and every length
    /// against the table bounds and the buffer end - a truncated, oversized, or non-record buffer
    /// is a loud `Err`, never a misparse (§3.12). Strings intern into the new table's arena.
    #[inline(never)]
    pub fn decode(bytes: &[u8]) -> Result<Table, &'static str> {
        let mut t = Table::new(&[]);
        t.decode_into(bytes)?;
        Ok(t)
    }

    /// [`decode`](Table::decode) into this table, whatever it held. A table is 25 KiB and a user stack is 256, so a
    /// caller deep in a command decodes into the one it has. On an `Err` the table is empty.
    #[inline(never)]
    pub fn decode_into(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        self.clear();
        let done = self.decode_rows(bytes);
        if done.is_err() { self.clear(); }
        done
    }

    /// No columns, no rows and an empty arena. Nothing past a count is ever read, so the old cells can stay.
    fn clear(&mut self) {
        self.ncols = 0;
        self.nrows = 0;
        self.alen = 0;
        self.overflow = false;
    }

    fn decode_rows(&mut self, b: &[u8]) -> Result<(), &'static str> {
        let t = self;
        if b.len() < 6 || &b[..4] != &REC_WIRE_MAGIC[..] { return Err("not a record stream (bad magic)"); }
        let mut p = 4usize;
        let ncols = b[p] as usize; p += 1;
        let nrows = b[p] as usize; p += 1;
        if ncols > REC_MAX_COLS { return Err("record has too many columns"); }
        if nrows > REC_MAX_ROWS { return Err("record has too many rows"); }
        for _ in 0..ncols {
            if p >= b.len() { return Err("truncated record (column count)"); }
            let nl = b[p] as usize; p += 1;
            if p + nl > b.len() { return Err("truncated record (column name)"); }
            if t.add_col(&b[p..p + nl]).is_none() { return Err("record column rejected (name too long)"); }
            p += nl;
        }
        for _ in 0..nrows {
            let mut row = [Value::Empty; REC_MAX_COLS];
            for cell in row.iter_mut().take(ncols) {
                if p >= b.len() { return Err("truncated record (cell tag)"); }
                let tag = b[p]; p += 1;
                *cell = match tag {
                    0 => Value::Empty,
                    1 => {
                        if p + 8 > b.len() { return Err("truncated record (int)"); }
                        let mut a = [0u8; 8];
                        a.copy_from_slice(&b[p..p + 8]); p += 8;
                        Value::Int(u64::from_le_bytes(a))
                    }
                    3 => {
                        if p + 8 > b.len() { return Err("truncated record (signed int)"); }
                        let mut a = [0u8; 8];
                        a.copy_from_slice(&b[p..p + 8]); p += 8;
                        Value::Signed(i64::from_le_bytes(a))
                    }
                    2 => {
                        if p + 2 > b.len() { return Err("truncated record (string length)"); }
                        let len = u16::from_le_bytes([b[p], b[p + 1]]) as usize; p += 2;
                        if p + len > b.len() { return Err("truncated record (string)"); }
                        let v = t.intern(&b[p..p + len]); p += len;
                        v
                    }
                    _ => return Err("bad record cell tag"),
                };
            }
            // THIS TABLE'S COLUMNS, not the whole `REC_MAX_COLS` scratch row. Since `add_row` calls more
            // values than columns an overflow (`backlog/fixed/80` S7, `507c2d55`), passing the scratch row made
            // every decoded table of fewer than 8 columns report a truncation that did not happen - a
            // record service piped into anything printed "result exceeded the record bound" over three
            // rows. Found by `ask`, the first record service whose pipe a test read closely.
            t.add_row(&row[..ncols]);
        }
        Ok(())
    }
}

/// Parse a compact predicate token `col<op>val` (e.g. `mem>0`, `state=BlockRecv`, `name!=x`).
/// The operator is the longest match (`!=`/`>=`/`<=`/`==` before `=`/`>`/`<`/`~`); before it is
/// the column, after it the value. `None` if no operator is present.
pub fn parse_predicate(tok: &str) -> Option<(&str, &str, &str)> {
    // `contains` IS A WORD, and words are the vocabulary here (`utilities/0_conventions.md` rule 4:
    // "Subcommands are words, never single-letter flags. A word means the same thing across every
    // utility"). The comparison operators `= != > < >= <=` are self-evident to anyone who has seen
    // arithmetic; `~` was the one nobody could read without being told, which is exactly the cost that
    // rule exists to avoid. It is REPLACED rather than aliased - rule 3 rejects synonyms outright.
    //
    // Written spaced (`peer contains reply`) because that is how a word reads. The symbolic operators
    // are written unspaced, and mean the same with spaces round them.
    let t = tok.trim();
    if let Some(i) = t.find(" contains ") {
        return Some((t[..i].trim(), "~", unquoted(&t[i + " contains ".len()..])));
    }
    for op in ["!=", ">=", "<=", "=="] {
        if let Some(i) = t.find(op) { return Some((t[..i].trim(), op, unquoted(&t[i + op.len()..]))); }
    }
    for op in ["=", ">", "<"] {
        if let Some(i) = t.find(op) { return Some((t[..i].trim(), &t[i..i + 1], unquoted(&t[i + 1..]))); }
    }
    None
}

/// A value typed in double quotes is what is between them: `state="no driver"` asks for the two words, not for the marks.
fn unquoted(val: &str) -> &str {
    let v = val.trim();
    v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v)
}

// ── private helpers ───────────────────────────────────────────────────────────────────────

fn pad(out: &mut impl RecordSink, n: usize) {
    for _ in 0..n { out.put(b" "); }
}

/// Format one cell into `buf`, returning its length. Strings copy out (clamped to `buf`); ints
/// are decimal. Used for the numeric/scratch path; full-string rendering bypasses this.
fn fmt_cell(t: &Table, v: Value, buf: &mut [u8; 24]) -> usize {
    match v {
        Value::Str { .. } => {
            let s = t.cell_str(v);
            let n = s.len().min(buf.len());
            buf[..n].copy_from_slice(&s[..n]);
            n
        }
        Value::Int(i) => fmt_u64(i, buf),
        Value::Signed(i) if i < 0 => {
            buf[0] = b'-';
            let mut rest = [0u8; 24];
            let n = fmt_u64(i.unsigned_abs(), &mut rest);
            buf[1..1 + n].copy_from_slice(&rest[..n]);
            1 + n
        }
        Value::Signed(i) => fmt_u64(i as u64, buf),
        Value::Empty => 0,
    }
}

/// `s` in double quotes, with the escapes that JSON, TOML and YAML all read the same way.
fn put_quoted(out: &mut impl RecordSink, s: &[u8]) {
    out.put(b"\"");
    let mut from = 0;
    for (i, &b) in s.iter().enumerate() {
        if b >= 0x20 && b != 0x7f && b != b'"' && b != b'\\' { continue; }
        out.put(&s[from..i]);
        from = i + 1;
        match b {
            b'"' => out.put(b"\\\""),
            b'\\' => out.put(b"\\\\"),
            _ => {
                let hex = |n: u8| b"0123456789abcdef"[n as usize];
                out.put(&[b'\\', b'u', b'0', b'0', hex(b >> 4), hex(b & 15)]);
            }
        }
    }
    out.put(&s[from..]);
    out.put(b"\"");
}

/// `s` for YAML: as it is when nothing in it could be read as anything but text, in quotes otherwise.
fn put_yaml(out: &mut impl RecordSink, s: &[u8]) {
    const WORDS: [&[u8]; 9] = [b"true", b"false", b"null", b"yes", b"no", b"on", b"off", b"y", b"n"];
    let plain = s.first().is_some_and(|b| b.is_ascii_alphabetic() || *b == b'/') && s.last() != Some(&b' ')
        && s.iter().all(|b| b.is_ascii_alphanumeric() || b" _./()+,-".contains(b))
        && !WORDS.iter().any(|w| s.eq_ignore_ascii_case(w));
    if plain { out.put(s) } else { put_quoted(out, s) }
}

/// `x` in decimal at the front of `buf`; returns the length.
fn fmt_u64(x: u64, buf: &mut [u8; 24]) -> usize {
    let mut tmp = [0u8; 20];
    let mut p = tmp.len();
    let mut x = x;
    loop { p -= 1; tmp[p] = b'0' + (x % 10) as u8; x /= 10; if x == 0 { break; } }
    let n = tmp.len() - p;
    buf[..n].copy_from_slice(&tmp[p..]);
    n
}

/// Display width of a cell: a string's full arena length, else its formatted (numeric) length.
fn cell_width(t: &Table, v: Value) -> usize {
    match v {
        Value::Str { len, .. } => len as usize,
        Value::Int(_) | Value::Signed(_) => { let mut b = [0u8; 24]; fmt_cell(t, v, &mut b) }
        Value::Empty => 0,
    }
}

/// Does row `r`'s column `ci` satisfy `<op> val`? Numeric if both are numbers, else textual.
fn row_matches(t: &Table, r: usize, ci: usize, op: &str, val: &str) -> bool {
    let cell = t.rows[r][ci];
    let cell_num: Option<i128> = match cell {
        Value::Int(i) => Some(i as i128),
        Value::Signed(i) => Some(i as i128),
        Value::Str { .. } => core::str::from_utf8(t.cell_str(cell)).ok().and_then(|s| s.parse::<i128>().ok()),
        Value::Empty => None,
    };
    holds(cell_num, t.cell_str(cell), op, val)
}

/// Whether `cell`, a text not yet in any table, satisfies `<op> val` exactly as [`Table::filter`] would judge it there. For a stage
/// that makes rows: one a filter is about to turn down need not take up room first.
pub fn text_matches(cell: &str, op: &str, val: &str) -> bool {
    holds(cell.parse::<i128>().ok(), cell.as_bytes(), op, val)
}

/// The rule itself, for a cell's number (when it is one) and its text.
fn holds(num: Option<i128>, text: &[u8], op: &str, val: &str) -> bool {
    if let (Some(cn), Ok(vn)) = (num, val.parse::<i128>()) {
        return match op {
            "=" | "==" => cn == vn,
            "!=" => cn != vn,
            ">" => cn > vn,
            "<" => cn < vn,
            ">=" => cn >= vn,
            "<=" => cn <= vn,
            _ => false,
        };
    }
    let vb = val.as_bytes();
    match op {
        "=" | "==" => text == vb,
        "!=" => text != vb,
        "~" => contains(text, vb),
        _ => false,
    }
}

/// Resolve a value to its comparable bytes (arena slice for `Str`, empty otherwise).
fn val_str<'a>(v: Value, arena: &'a [u8]) -> &'a [u8] {
    match v { Value::Str { off, len } => &arena[off as usize..(off + len) as usize], _ => &[] }
}

/// Order two cells: numeric when both are integers (signed or not), else by bytes.
fn cmp_values(a: Value, b: Value, arena: &[u8]) -> Ordering {
    let num = |v: Value| match v {
        Value::Int(x) => Some(x as i128),
        Value::Signed(x) => Some(x as i128),
        _ => None,
    };
    match (num(a), num(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        _ => val_str(a, arena).cmp(val_str(b, arena)),
    }
}

/// Byte-substring test (private copy; the shell keeps its own for `find`/`match`).
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() { return true; }
    if needle.len() > haystack.len() { return false; }
    (0..=haystack.len() - needle.len()).any(|i| &haystack[i..i + needle.len()] == needle)
}

fn json_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t' || b[i] == b'\n' || b[i] == b'\r') { i += 1; }
    i
}

/// At a `"`, scan to the closing quote (a `\`-escaped char is skipped). Returns (content start,
/// content end, index past the closing quote). The escapes are still in the content.
fn json_string(b: &[u8], i: usize) -> Option<(usize, usize, usize)> {
    if i >= b.len() || b[i] != b'"' { return None; }
    let start = i + 1;
    let mut j = start;
    while j < b.len() {
        if b[j] == b'\\' { j += 2; continue; }
        if b[j] == b'"' { return Some((start, j, j + 1)); }
        j += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    impl RecordSink for Vec<u8> {
        fn put(&mut self, bytes: &[u8]) { self.extend_from_slice(bytes); }
    }

    fn text(f: impl Fn(&mut Vec<u8>)) -> String {
        let mut v = Vec::new();
        f(&mut v);
        String::from_utf8(v).unwrap()
    }

    fn sample() -> Table {
        let mut t = Table::new(&["id", "name", "n"]);
        let row = [t.intern(b"060000"), t.intern(b"a \"b\" \\ c\n"), Value::Int(7)];
        t.add_row(&row);
        let row = [t.intern(b"no"), t.intern(b"plain text"), Value::Empty];
        t.add_row(&row);
        t
    }

    #[test]
    fn unique_keeps_the_first_of_each_and_counts_them() {
        let mut t = Table::new(&["kind", "n"]);
        for (k, n) in [("pci", 1), ("usb", 1), ("pci", 1), ("pci", 2), ("usb", 1), ("pci", 1)] {
            let k = t.intern(k.as_bytes());
            t.add_row(&[k, Value::Int(n)]);
        }
        let d = t.intern(b"1");
        let k = t.intern(b"usb");
        t.add_row(&[k, d]); // the text, not the number
        assert!(t.unique(true));
        let got: [(&[u8], Option<u64>, Option<u64>); 4] = core::array::from_fn(|r| (t.cell_bytes(r, 0), t.cell_int(r, 1), t.cell_int(r, 2)));
        assert_eq!(t.nrows(), 4);
        let want: [(&[u8], Option<u64>, Option<u64>); 4] =
            [(b"pci", Some(1), Some(3)), (b"usb", Some(1), Some(2)), (b"pci", Some(2), Some(1)), (b"usb", Some(1), Some(1))];
        assert_eq!(got, want);
        // A second count would be a second column of the name.
        assert!(!t.unique(true));
        assert!(t.unique(false) && t.nrows() == 4);
    }

    #[test]
    fn text_stays_text_in_every_format() {
        let t = sample();
        assert_eq!(text(|o| t.to_json(o)),
            "[\n  {\"id\": \"060000\", \"name\": \"a \\\"b\\\" \\\\ c\\u000a\", \"n\": 7},\n  {\"id\": \"no\", \"name\": \"plain text\", \"n\": null}\n]\n");
        assert_eq!(text(|o| t.to_yaml(o)),
            "- id: \"060000\"\n  name: \"a \\\"b\\\" \\\\ c\\u000a\"\n  \"n\": 7\n- id: \"no\"\n  name: plain text\n  \"n\": \n");
        assert_eq!(text(|o| t.to_toml(o)),
            "[[record]]\nid = \"060000\"\nname = \"a \\\"b\\\" \\\\ c\\u000a\"\nn = 7\n\n[[record]]\nid = \"no\"\nname = \"plain text\"\n");
    }

    #[test]
    fn json_comes_back_as_it_went() {
        let t = sample();
        let once = text(|o| t.to_json(o));
        let back = Table::from_json(once.as_bytes()).ok().unwrap();
        assert_eq!(back.cell_bytes(0, 1), b"a \"b\" \\ c\n");
        assert_eq!(text(|o| back.to_json(o)), once);
        let t = Table::from_json(br#"[{"a": "\u00e9 \ud83d\ude00 \/ \ud83d"}]"#).ok().unwrap();
        assert_eq!(t.cell_bytes(0, 0), "\u{e9} \u{1f600} / \u{fffd}".as_bytes());
    }

    #[test]
    fn a_value_may_be_in_quotes() {
        for (typed, val) in [("state=\"no driver\"", "no driver"), ("state = no driver", "no driver"), ("state!=\"up\"", "up"),
                             ("state contains \"no d\"", "no d"), ("state=\"", "\""), ("state=\"\"", "")] {
            assert_eq!(parse_predicate(typed).unwrap().2, val, "{typed}");
        }
    }

    #[test]
    fn an_escaped_text_too_long_is_said_and_not_cut() {
        let long = format!("[{{\"a\": \"\\n{}\"}}]", "x".repeat(REC_ARENA));
        let t = Table::from_json(long.as_bytes()).ok().unwrap();
        assert!(t.overflow() && t.cell_bytes(0, 0).is_empty());
    }
}
