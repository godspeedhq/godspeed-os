# 199. X201: a utility that takes a while was ended after 5 seconds

**Status: FIXED 2026-12-30, on the laptop.** Part of `backlog/178`.

## What was seen

`bluetooth scan` listens for ten seconds. It said so, and then the shell ended it:

```
pipe: 'godspeed/bluetooth' stopped sending without EOT (waited ~5s) - it may have failed mid-stream
looking for 10 seconds, then asking for names...
```

Two things were wrong for anybody writing a utility:

1. An installed utility could be silent for 5 seconds at most. That bound was made for the parts of a pipe, before the shell could tell
   a program that had died from one that was busy.
2. Its output is shown when it has ended, so the line saying "wait 10 seconds" came after them.

## What was done

- **It may be silent for two minutes.** One that dies is noticed within 5 seconds, as before, and `q` ends it at any time.
- **`gs::program::progress`** says a line on the console at once. It is no part of the output, so a pipe does not get it, and it is shown as
  plain text: a package cannot move the cursor or clear the screen with it. `godspeed fetch` has shown its progress this way since 2026-10-19.
- `osdev test kinds` runs a utility that is silent for 8 seconds, in a pipe.

## On the laptop

`bluetooth scan` ran for 10 seconds and `fingerprint` waited its whole 20 for a finger, each saying first what it was doing.
