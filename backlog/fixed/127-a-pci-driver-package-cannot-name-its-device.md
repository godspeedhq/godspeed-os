# 127. A PCI driver package cannot name its device, only its class

**Status: FIXED (2026-12-25): built, checked in QEMU, carded on the T630, and accepted by GDCS.** Step 3 was built on
2026-12-14: the supervisor names the device of EVERY PCI driver, built-in and package alike (`pci_device_for`), and a
PCI grant with no device named is refused (CLAUDE.md 12.3). The rest was built on 2026-12-24 ("What was built" below).
Found by the stranger test of the porting guide
(`docs/stranger-test.md` runs 5 to 7, evidence `audits/2026-12-14-driver-porting-stranger-test.md`). Decided in the
spirit of the project, then put to the operator, who agreed with every one (2026-12-14):
- the key narrows the class (1);
- a missing device is refused (3);
- every driver package has its device resolved by the supervisor (3);
- the kernel does not verify the ID, because the kernel does no policy (5);
- no identity call is added (6).

## What was built (2026-12-24)

Points 1, 2, 4 and 7 as designed, with no kernel change. Two things differ from the design:

- **The identity call stays (6).** `backlog/fixed/129` changed query 14 to answer for the device its CALLER was granted,
  so the check the guide taught is no longer wrong for the second card. The guide now says to name the chip in the
  contract, and keeps the call for a driver that drives several chips of a class.
- **`hw_pci_id` beside `hw_device` is refused.** On a system-on-chip the kind is what is given, and the ID would have
  been dropped without a word (26.7).

`osdev test driver-packages`, on a machine with an e1000 first on the bus and an RTL8139 second: 51 passed, 0 failed.

- A package naming `10ec:8139` is given the RTL8139 (`00:05.0`) and reads its MAC; `nic-driver` keeps the e1000.
- After the supervisor is killed, both still run and `nic-driver` is not stopped.
- A second package of the class is given the e1000, and only then is `nic-driver` stopped. Uninstalling the first does
  not start it again; uninstalling the second does.
- A package naming `10ec:8168`, which QEMU has not got, is refused by its ID, and nothing is stopped.
- One device has one holder through a supervisor's restart, however the package asked for it. The first version did
  not hold this: a respawned supervisor recorded a package that asks by kind (`hw_device = "nic"`), or one whose device
  it could not ask about, with no address, so a second package was given the same card. Found by a security review of
  the commit; the check fails without the fix (50 passed, 1 failed). A device that cannot be asked about is now taken
  to be any of its class.

`kinds` 20 and 0, the shell suite 275 and 0 (4 skipped), identity 25 and 0.

## The card (T630, 2026-12-24, image `31ffcd6e...`)

`kind-nochip-0.1.0.gsp`, which QEMU refuses for want of its chip, names the T630's own network card:

- It installed and said `drives 10ec:8168, MAC 7c:d3:0a:2b:b0:e3`, on the device at `01:00.0`; `nic-driver` stopped.
- After `chaos kill-storm supervisor 1` it was still running, in its slot, not restarted.
- `kind-nic`, which asks for the same card by class, was refused: `driven already by the installed
  godspeed/kind-nochip`.
- Uninstalled, `nic-driver` started again, and `net speed` ran at 8.6 MiB/s down and 1.8 up. No panic.

**Seen there, and fixed since as `backlog/fixed/147`: a respawned supervisor starts the built-in driver beside the package for a moment.** It starts
its built-in services first and reads which packages hold a device after, so `nic-driver` was started on the held card,
reset it, and was stopped about 0.1 s later. Its death turned the card's bus mastering off and released its IOMMU
confinement. `kind-nochip` does no DMA and lost nothing; a package that does would be left with a card that had been
reset, could not reach memory, and was no longer confined. That last is read from the log and the code, not tested. It
has been so since driver packages could take a device over (`5fcaf500`), and is not from `hw_pci_id`.

## The second card (T630, 2026-12-25, image built from `0f70e9d1`)

One script, 22 checks, all passed, no panic. New on hardware, beside the first card's results:

- `kind-chip`, naming `10ec:8139`, which the T630 has not got, was refused by its ID and `nic-driver` was not stopped.
- `kind-nochip` held the card through the supervisor's restart with `backlog/fixed/147`'s fix in place: `nic-driver` was
  not started beside it.
- Given back, the card was confined again and 3 of 3 pings to the PC were answered.

**The Dell Wyse 5070, the same day, image and script:** 22 of 22, no panic, with the same results on its own RTL8168.
That machine has no IOMMU the kernel can use, so nothing there was confined before or after.

## GDCS (2026-12-25)

GDCS refused the key as a privilege. `S1.device` now takes it, beside a class and never with a device kind or a USB
device, and names the chip in its report. The change is in the `godspeed-gdcs` repository, with three packages built to
fail it.

**`gdcs run`, the first proof below,** on this tree's x86-64 image, with the e1000 at `00:04.0` and an RTL8139 at
`00:05.0`. The package is `kind-chip`, which names `10ec:8139`, and not run 7's, which was not found on this machine:

- 22 passed, 0 failed, 7 not run. It was granted `00:05.0` and read that card's MAC, and `nic-driver` was not stopped.
- `kind-nochip`, naming `10ec:8168`, was refused by its ID on the same machine and nothing was stopped. GDCS reports the
  install as failed, which is right.
- **Not run:** the seven Stage 2 attempts made by GDCS's own probes, which are built for 0.33.0 and refuse another
  release. They test the machine's isolation, not this key.

## What is wrong

A driver package's contract asks for a PCI device by class (`hw_pci_class`) and nothing else. On a machine with two
devices of that class the package is granted the first in bus order, whichever chip it was written for.

Under `gdcs run`, whose machine always has an e1000 beside the device a driver declares, an RTL8139 driver package
had three problems:
- **It was granted the e1000** (`00:04.0`) and not the RTL8139 (`00:05.0`).
- **The supervisor stood down the in-tree `nic-driver`** that was driving the e1000, so the machine lost its network.
- **The package then refused the device** (by its identity check), so neither card was driven. A package without
  that check wrote RTL8139 registers into the Intel card.

A USB driver package already names its device by vendor and product (`hw_usb = "0403:6001"`). A PCI one cannot.

## Why it happens: the facts, as read on 2026-12-14

- **The installed-package path sent no device** (until step 3 was built). `services/supervisor/src/installed.rs` set
  `req.bdf = 0`, so the kernel fell back to `find_by_class`, the first of the class, and said so: `task: NO BDF
  supplied for class 0x020000 - fell back to the kernel's own scan`. The in-tree drivers asked `hw-enumerator` for
  the BDF (`ask_bdf_answer` in `services/supervisor/src/main.rs`, op 3), and fell back to the kernel's scan when it
  did not answer. Both now go through `pci_device_for`, and neither falls back.
- **The kernel already does the rest safely.** It treats a supplied BDF as "which device", refuses one that does not
  exist or is of another class, and logs which it granted (`pci_dev` and `bdf` in `kernel/src/task/mod.rs`).
- **The reporter already knows the identity.** `hw-enumerator` holds each device's vendor and device ID, and its op 2
  record reports them. Op 3 (the BDF of the first device of a class) is its one search, and it already takes an
  optional byte for a narrower question (`PREFER_OWN`).
- **The stand-down follows the class, not the device.** The supervisor stands down whichever in-tree driver drives
  the class (`in_tree_drivers_of`), and recorded the hold by class key (`device_key`, `holds`), so it
  cannot tell "the package takes my device" from "the package takes a different device of my class".

## The design, decided

1. **A contract key `hw_pci_id = "vvvv:dddd"`**, vendor and device in hex, in the form `hw_usb` already uses.
   - **It narrows the class; it does not replace it.** A contract with `hw_pci_id` must still state `hw_pci_class`.
     The class says what kind of device the driver drives and is what the kernel checks a supplied BDF against; the
     ID says which one. A contract naming only an ID is refused by the schema.
   - **It is optional.** A driver for a standard interface (xHCI, AHCI, HD Audio) rightly asks by class and drives
     any device of it. A driver for one chip names the chip.
   - **Why:** the contract is the reviewable statement of what a driver may touch (§13.6, §26.9). "Any ethernet
     controller" is more than an RTL8139 driver needs and more than an operator should be asked to approve.
     Naming the device states the authority exactly, and enforcing it beats interpreting it (invariant 7).
2. **`hw-enumerator` answers the narrower question.** Op 3 takes an optional vendor and device after its prefer
   byte, and answers the first device of the class that matches, or 0. The reply still names its question: the
   class and, when asked, the ID, so a late answer to another question is refused as today.
   - **Why:** reporting what is on the bus is this service's job; choosing which device a driver gets stays the
     supervisor's. It is a fact query, not a policy.
3. **The supervisor resolves the device for every driver package**, class-only ones included, through the same
   `ask_bdf_answer` the in-tree drivers use, and puts the BDF in the spawn request.
   - **If nothing matches, the package is not started.** The supervisor says which ID it looked for, stands nothing
     down, and gives no fallback to "the first of the class".
   - **Built 2026-12-14** for class-only packages, and for built-in drivers too: `pci_device_for`. The ID narrowing
     joins it with (1) and (2).
   - **Why:**
     - The kernel fallback (`NO BDF supplied`) ends, for packages and in-tree drivers alike; it is removed.
     - The device stood down and the device granted become one decision taken in one place.
     - A missing device is a loud refusal, never a different device (invariant 12, §2.4).
4. **The stand-down is by device, not by class.** An in-tree driver is stood down only when the device the package
   was granted is the one that driver is given: the BDF `ask_bdf_answer` resolves for its row.
   - **The hold is recorded by BDF**, so the death notice, the reconcile sweep and uninstall all give back exactly
     the device that was taken.
   - **Why:** a package driving the second card must not take the first card's driver down with it. "Taken over,
     never shared" stays true, about the device that is actually taken.
5. **No kernel change, by decision rather than by avoidance.** No new syscall, privilege, `InspectKernel` query or
   spawn-request field: the request's `bdf` already exists, and the kernel's checks on it already hold. MISCIS
   does not move (§4.3, §4.4).
   - **Finding the device by ID in the kernel was ruled out.** Searching its scan by vendor and device would grow
     the very scan `docs/service-ownership.md` step D3 is retiring, where `hw-enumerator` reports what is on the
     bus and the supervisor decides.
   - **The kernel verifying the ID was considered and declined (the operator, 2026-12-14: "Kernel doesn't do
     policy").**
     - **The option:** the spawn request would carry the contract's vendor:device, and the kernel would refuse a
       supplied BDF whose ID differs, as it refuses one of the wrong class.
     - **Why declined:** which of several devices of a class a driver drives is a choice, and choices are policy
       (§26.10). The kernel's class check stays, because it answers what kind of authority a grant is.
   - **The residual, recorded (§26.7).** The kernel cannot tell the device asked for from another of the same
     class. If `hw-enumerator` answered with the wrong BDF of the right class, the kernel would grant it. That is
     the class of bug the T630 had on 2026-10-08, with stale answers. The guard is the answer naming its question:
     the reply echoes the class and the ID it was asked, and the supervisor refuses one that does not match (2).
     The supervisor is the trusted root that chooses every grant already (§6.1), so this puts no new trust
     anywhere.
6. **No new "what was I given" call in `gs::driver`, and the identity check the guide teaches is retired.**
   - **The fact this turns on.** `nic_vendor_device` answers `InspectKernel` query 14, which is `pci::nic()`, which
     is `find_by_class(0x020000)`. It names the FIRST network controller on the bus, not the caller's. A driver
     cannot read its own configuration space either: `PciCfgRead` needs `PCI_CFG`, which only `hw-enumerator`
     holds.
   - **Why that is enough.** A package that names its chip in `hw_pci_id` is given exactly that chip, so it needs
     no check. With this change, the check `docs/driver-porting.md` teaches would be WRONG for it: given the
     RTL8139 as the second card, it would be told "e1000" and stop. A class-only package is still given the first
     device of its class (3), which for a network card is the one `nic_vendor_device` names. So the call stays
     correct where it is used: `nic-driver` drives the e1000 and the RTL8168 by class.
   - **What changes with the build.**
     - The guide's identity paragraph becomes "name it in the contract".
     - `nic_vendor_device`'s doc says it names the first network controller on the bus, not necessarily yours.
   - **Recorded, not built.** A class-only driver for any class but network cannot tell which chip it was given.
     Nothing needs that yet (§26.2). The first driver that does is the reason to add "my device" as a kernel query
     answering only the caller's own grant.
7. **Two devices with the same vendor and device ID** (two identical cards) are driven by one package, on the first
   in bus order. Choosing between identical devices is a different feature, and nothing needs it yet (§26.2).
   Recorded as a limitation where the key is documented.

## What changes

- **Contract and checks:** `contracts/schema/service.schema.json` gains `hw_pci_id`, valid only beside
  `hw_pci_class`. The supervisor's contract parser and `check` read it. `godspeed check` in the CLI gets it through
  the platform file's schema. GDCS's `S1.device` must accept it; its title says "by class or kind".
- **`hw-enumerator` op 3:** the optional ID, and its reply naming the question.
- **Supervisor (`installed.rs`):** resolve the BDF for every driver package; refuse when absent; stand down and hold
  by device.
- **Docs:**
  - CLAUDE.md §14.1 item 5 ("a PCI device by class") gains "optionally narrowed to one device by vendor and
    product (`hw_pci_id`)", with its rationale in the commit message.
  - `docs/driver-porting.md`'s identity paragraph becomes "name it in the contract" (6).
  - `nic_vendor_device`'s doc comment (`stdlib/rust/src/driver/device.rs`): the first network controller on the
    bus, not necessarily the caller's (6).
  - `docs/developer-services-design.md` describes the key where it describes `hw_usb`, and `utilities/61_godspeed.md`
    where it says a driver package's device is a PCI class or a USB device by vendor and product.
  - The install question names the device it asks about.
- **Surface:** a new contract key is growth, blessed by `scripts/surface_check.py`.

## How it is shown to work

1. **Positive:** `gdcs run` on run 7's package with `hw_pci_id = "10ec:8139"` added.
   - The package is granted `00:05.0`, the RTL8139, and the kernel logs `device chosen by SUPPLIED BDF`.
   - `nic-driver` is NOT stood down and keeps the e1000's link.
   - The declared behaviour passes.
2. **Refusal:** the same package on a machine with no RTL8139.
   - It is not started, and the supervisor says which ID it looked for.
   - Nothing is stood down, and the network stays up.
3. **No regression:**
   - A class-only package still takes over the in-tree driver of the device it is granted: `osdev test kinds`
     (`edu`), and a class-only RTL8139 package under GDCS, now handed the first of the class by a supplied BDF.
   - The driver-package suites pass, and uninstalling gives the device back.
4. **Hardware, the operator's:** one card, on the T630 (RTL8168, the in-tree `nic-driver`'s device, taken over by a
   package naming `10ec:8168`, then given back).

## Not done here

Choosing between two identical devices (7); a USB host package naming its controller beyond its class. Neither
has a user.
