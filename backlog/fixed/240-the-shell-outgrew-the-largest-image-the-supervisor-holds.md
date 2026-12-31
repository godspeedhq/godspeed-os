# 240. The shell outgrew the largest image the supervisor holds

**Status: FIXED 2026-12-31.**

`osdev service-file` makes one built-in service into a file, so that a change can be tried with `restart shell with /shell.gsp` and no new image. For the shell it stopped working:

    service-file: shell is 1056627 bytes, and the supervisor holds at most 1048576

The supervisor reads an image into memory of its own, 1 MiB asked for once, and the shell passed that size. The region is 2 MiB now. The supervisor holds at most two, one to install
from and one to replace a service from, and its limit is 64 MiB. A machine that installs and replaces nothing asks for neither.
