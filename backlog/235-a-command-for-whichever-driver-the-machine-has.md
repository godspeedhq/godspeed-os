# 235. A command for whichever driver a machine has

**Status: OPEN - needs a decision.** The command `display` asks a graphics chip's driver. There are two such drivers now, for two machines, and the command can be made
for one of them.

**Why.** A package must require every package it sends to, and a requirement must be installed (`docs/developer-services-design.md` 16.2). Naming both drivers would
demand the one for a chip the machine does not have.

**Ways out:**

1. **A requirement with a choice.** In `godspeed.toml`, "one of these". The manifest's format, the registry, the `godspeed` command and the machine all read it, and
   the registry's program would be put live again.
2. **An optional peer.** Installed without the package; the send then says it is not there, which a command has to handle anyway. Smaller, and the same four readers.
3. **By what a driver does and not by its name.** `hardware status` already works so: a driver's contract says `machine_facts`, and whoever has them is asked. A driver
   that says it has screens could be asked by a built-in command. No change to packages, and the command is no longer one.

The second is the smallest that lets a package be written once. Until one is chosen the T630's driver says what it found in the log.
