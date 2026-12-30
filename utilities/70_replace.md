# Utility: `replace` - one text in place of another

**Status:** Built (`backlog/216`), verified in QEMU (`osdev test shell`, and `selfcheck data`).

    <text> | replace "<old>" "<new>"

    gsh> read /log.txt | replace "ehci" "usb"
    gsh> read /log.txt | replace "WARNING: " "" | write /clean.txt

Every place on every line, exactly as written: there are no patterns. `""` takes it out. It changes no file: `write` puts the result in one.
`sed` answers with its name.

It works on text. A command that answers in records gives text after `to grid`, `to json` or `to yaml`. A pipe carries 16 KiB, and says so when the
result is longer. A `|` cannot be replaced: the shell divides the line there, in quotes or not.
