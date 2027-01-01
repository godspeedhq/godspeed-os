# Utility: `unique` - drop the repeats

**Status:** Built (`backlog/fixed/269`).

    <records or text> | unique
    <records or text> | unique count
    unique <path>

    gsh> hardware | select section | unique
    gsh> hardware | select section | unique count

It keeps the first of each, in the order they came. Repeats need not stand together, so there is no need to `sort` first. `uniq` answers with its name.

- **Records:** two are the same when every column is, so `select` before it says which columns count. A number and the same digits as text are not the same.
- **Text:** lines, exactly as they are, capitals and spaces included. Blank lines are left out, as `sort` and `first` leave them out.
- **`unique count`** adds a column `count`. Of text it makes a table of `line` and `count`, so `| sort reverse count` puts the most frequent first.

What it gives is a stream like the one it took, for any stage after it. It is refused, and says so, where a table has eight columns already or one
called `count`. Different lines past what a table holds (160, or 4 KiB of text) are left out of `unique count`, and it says so; plain `unique` has no such bound.
