# 184. X201: `restart --core` is not used for a package

**Status: OPEN (2026-12-29).** Found on the X201, true of every machine. Part of `backlog/178`.

`restart godspeed/pc-keyboard --core 2` started the package on core 1, and nothing said that the core asked for was not used. The supervisor kills
the package and its ordinary restart then places it, which knows nothing of the request (`services/supervisor/src/main.rs`,
`services/supervisor/src/installed.rs`). For a built-in service the core is used. CLAUDE.md 14.4 says a core given to `restart` is required.

It should be used, or refused with the reason.
