# 126. There is no guide to porting a driver, only the rule

**Status: FIXED (2026-12-14).** Raised by the operator the same day, after a discussion of whether
Godspeed should run existing C drivers: no general compatibility layer, and the better investment is a
porting guide that "covers all our drivers so that there'll be multiple examples spanning different
devices".

## What is wrong

How we port a driver is stated as a rule in two places: CLAUDE.md 26.14 ("borrow the mechanism, never the
model") and twelve lines in `kernel/src/arch/README.md` ("Porting a driver: the method"). The evidence for
the rule, what each part of it cost when it was skipped, is scattered across `docs/wifi.md`,
`docs/wifi-usb.md`, `docs/audio.md`, `docs/ahci.md`, `docs/arm32-usb-userspace.md`, a dozen `backlog/fixed`
entries and the comments of eleven drivers. A contributor writing a new driver can read the rule, but has
nowhere that shows it done, step by step, on a device like theirs.

One line of the method was also inexact: it said the Pi 4 radio "lost five fixes" to a guessed
clock-request value. `docs/wifi.md` section 20 records six boots and five wrong explanations ruled out.

## What is ruled out

- **A compatibility layer for C drivers**, which would import their model wholesale (26.14), needs an
  unsafe-policy amendment (18), and costs a re-port with every Linux release.
- **One worked example only.** One driver teaches one bus. The tree has four network chips, three USB
  hosts, two SDIO radios, a USB radio, storage, two audio paths and a framebuffer, and their lessons differ.
- **A full walkthrough of every driver.** The per-driver design notes already hold the depth (`docs/wifi-usb.md`
  alone is over 3,000 lines); a second copy would drift. The guide summarises each driver and links its note.

## The fix

`docs/driver-porting.md`: the method as ten steps, each illustrated from a real driver with what it cost
when skipped; a table from what a Linux driver asks its kernel for to `gs::driver` and the contract; one
worked example end to end (restarting the RTL8168 after a chaos storm, `backlog/fixed/19`); every driver in
the tree, with its references, the facts that crossed, where it differs and why, and what a fact cost to
learn; and how to test and ship one.

Every symbol and file it cites was checked against the tree before it was written, by four readers over
the drivers and then by hand.

## Done

On `docs/driver-porting`:

- `docs/driver-porting.md`, new.
- `kernel/src/arch/README.md`: the clock-value sentence corrected, and a pointer to the guide.
- `docs/README.md` index and the book (`website/src/design/driver-porting.md`, `SUMMARY.md`).

**Found while writing it, and stated in the guide rather than left implicit:** a table generated
mechanically from a GPL reference keeps that reference's licence. `services/wifi-usb/src/rtl_tables.rs`
carries GPL-2.0-only, and `dwc2`, `wifi-driver` and `wifi-usb` are GPL-2.0-only until their derived
material is reimplemented or cleared (`docs/licensing.md`). Step 3 of the guide says so beside the advice
to keep a reference's tables.

**Also found:** `backlog/fixed/98` section 4's table, written before the fix, labels the swapped `HCSPLT`
layout correct while its section 0 has the right one. A note now says so at the table, which is otherwise
kept as the record. And two steps commit messages called
"THE universal blocker" for the Pi 2's USB (halting every host channel at init, and the full-speed PHY
clock select) were in the deleted kernel driver and are not in `services/dwc2`; section 2 of
`backlog/fixed/98` names the firmware's USB power-on as the key step instead. The guide cites neither, and
nothing was changed for them.

## Tested, not asserted (2026-12-14)

The operator asked for the guide to be tested rather than claimed. Three strangers, each the least capable
model, ported a device the tree does not drive, the RTL8139, from its Linux and u-boot drivers. Each package was
booted in QEMU with its frames captured, then run under GDCS. Runs 5 to 7 are in `docs/stranger-test.md`; the
console lines, pcaps and GDCS results are in `audits/2026-12-14-driver-porting-stranger-test.md`.

**What the test changed in the guide.** The guide as first committed left out three things, and run 6 failed on
two of them:
- **The BAR.** It named an I/O BAR and was given no registers.
- **The identity check.** It skipped it, was handed GDCS's e1000, and wrote into it.

They are now stated beside the contract example: name a memory BAR or `"auto"`; confirm the device is yours;
bus mastering is the kernel's. Run 7, with that paragraph, sent the frame on its first boot unaided.

**Run 5 was the tester's error:** the guide was on another branch than the tree the stranger was given. It is
kept as a control.

**Found and not fixed here.** A PCI contract cannot name a device by vendor and product, so with two of a class
a package is granted the first. Under GDCS that stood down the in-tree `nic-driver` and handed its e1000 to an
RTL8139 driver that refused it. The guide records it. The fix is a supervisor and kernel change, left for the
operator to decide on.

**The CLI's site** (`godspeed-cli`, `site/kinds.html`) now links to the guide in the book, rather than
restating it.
