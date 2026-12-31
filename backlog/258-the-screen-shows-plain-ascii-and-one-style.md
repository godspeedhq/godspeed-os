# 258. The screen shows plain ASCII, and one style

**Status: OPEN - agreed for later on 2026-12-31, after the driver work. Nothing is built.**

The `console` service decodes UTF-8 and then has nowhere to put most of it. A cell of its grid is one byte, taken up by ASCII and the box lines, and the font is built in for plain ASCII alone.
Anything else is a `?` (`backlog/257`). The only style is reverse video.

## 1. More characters

- **Accented letters first**, since the names of files and people hold them. The font has them, in ranges we do not build in (`unicode-latin-1-supplement`, `unicode-latin-extended-a`).
- **A cell of two bytes.** The grid is then twice its size. The scrollback is 32 KiB of bytes (`SB_BYTES`), so at two bytes a character it holds half as many, or is made twice as big.
- **Arrows and symbols** are in no range of this font. They need a second font or pictures drawn by the service.
- To measure first: how much bigger the service gets with each range, at four sizes of text, against the 2 MiB that a service's image may be.

## 2. A few styles

Bold, underline and a small set of colours, each with one meaning, such as an error or a heading. Colour is never the only thing that says something: a serial log and a pipe have none.

## Not part of this

- **All of Unicode.** Chinese and Japanese characters are two cells wide, Arabic runs from right to left and joins its letters, and emoji are pictures. That belongs to a graphical
  interface.
- **Our own messages stay in plain ASCII** either way. They are also read in serial logs, in files and in other people's terminals.
