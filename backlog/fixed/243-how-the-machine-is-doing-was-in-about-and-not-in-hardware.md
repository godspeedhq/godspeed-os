# 243. How the machine is doing was in `about`, and not in `hardware`

**Status: FIXED 2026-12-31, and seen on the X201.**

`about` and `about sbom` say what GodspeedOS is. `about machine` said how the battery, the fan and the temperatures were, which is the machine and not the system. Two commands had the machine, and
neither pointed to the other.

**Decided:** `about` is the system, `hardware` is what is in the machine, and `hardware status` is how it is doing now. `about machine` is gone, with no second name kept: GodspeedOS is not at v1.

**Added to it:** memory, disk, network, sound and how long the machine has run, which the system knows by itself, and the screen's brightness, which a driver tells. `gs::driver::machine` has a fourth
part for that, `Part::Use`. Drivers are asked the same question as before, so none of them has to change.

**Left out:** the maker and model in words. The firmware's tables that the kernel reads hold only the maker's own code for the model.

Spec: `utilities/58_hardware.md` 2a.

## What was checked

- On the X201, as a replacement of the running shell: every row answered, none `N/A`; in a pipe by `from` and by `name`; `about machine` refused, naming the new command.
- A shell that does not know the fourth part refuses the answer of a driver that uses it, by name, and shows the rest. Seen before the shell was replaced.
- In QEMU, `shell` 306/0: with no such driver the machine's own rows are `N/A`, and the kernel's are there.
- Not seen: a machine with WiFi in use, with sound off, or with a disk that is not formatted.
