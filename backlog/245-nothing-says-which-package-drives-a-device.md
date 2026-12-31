# 245. Nothing says which package drives a device

**Status: OPEN - step 1 of 5 in progress, begun 2026-12-31.** The design is `docs/driver-discovery.md`, approved the same day.

A machine can list its devices, and a registry can hold a driver for one of them, and nothing joins the two. `godspeed search` matches names.

| Step | What | State |
|---|---|---|
| 1a | `hardware inventory`: what a machine has, for a program to read | built |
| 1b | a driver's contract may name several chips (`hw_pci_id`, `hw_usb`), and asks which it was given (`gs::driver::device::pci_id`) | built |
| 2 | the registry's tree of digests, a file for each device, `godspeed drivers`, withdrawing a release | not begun |
| 3 | the same for another machine, from its inventory | not begun |
| 4 | reports from real hardware beside a release | waits for GDCS on hardware |
| 5 | a public list of machines | after step 4 |

Step 2 begins with a measurement: a registry of a million made-up packages on a PC, the tree against one list.
