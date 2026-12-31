# 241. `net` said nothing of the link on a machine with no network card

**Status: FIXED 2026-12-31.**

`nic-driver` is started only where the machine has a card for it, since 2026-12-14. On a machine with none `net` waited for it, heard nothing and went on to the address lines, so the
one line that explains the rest was missing. It now says:

    link     none - nic-driver is not running: this machine has no network card it drives (`hardware pci` names the cards)

A driver that runs and does not answer is `link     unknown - nic-driver did not answer`. `osdev test gsp` starts a machine with no card and checks the first.
