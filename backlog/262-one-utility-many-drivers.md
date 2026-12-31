# 262. X201: one utility cannot ask whichever driver the machine has

**Status: OPEN - found 2026-12-31 with the T630's memory sticks. Nothing is built.**

`ram` shows the memory in each slot and asks `godspeed/ibex-smbus`, the X201's driver. The T630's `godspeed/carrizo-sticks` answers the same question in the same words, and `ram` cannot ask it.
`display` and `carrizo-display` have the same trouble.

A peer that is a package must be in `[requires]` (`docs/developer-services-design.md` 16.2), and a requirement is one package by name. Naming both drivers would install both, and one of them has
no device on any machine. So a utility for a kind of device needs a copy for each driver of it, which cannot hold when there are many drivers.

## What it could be (not decided)

- **A driver says what it answers for,** such as `answers = "memory-sticks"`, and a utility asks for that name. The supervisor wires it to the installed driver that has it. The operator must be told
  which driver it is, and two drivers that say the same must be refused or chosen between, out loud.
- **A requirement that is met by one of several names.** Smaller, and every new driver would need a new version of the utility.

The first is close to what `net_frames` does for a network card. It belongs with driver discovery (`docs/driver-discovery.md`), since both need a name for what a driver is for.
