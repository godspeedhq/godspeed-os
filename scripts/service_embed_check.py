"""Refuse to build an image whose supervisor spawns a service the kernel did not embed.

The failure this prevents has now happened twice, both times on a fresh port, both times with a
diagnostic that points at the wrong thing:

    task: spawn 'console' failed: LoadFailed(TooSmall)

`TooSmall` means the kernel embedded the empty PLACEHOLDER, because the name was missing from that
arch's list in `kernel/build.rs`. It reads like a corrupt or truncated binary. It is not: the binary
was never built, or was built and never listed. First time it was `nic-driver` + `net-stack` on the
Pi 4; second time `console`, `time` and `control` on the Pi 4, after all three were added for the
Pi 2 and the aarch64 list was not kept in step.

Three facts had to agree and nothing checked that they did:
  1. `services/supervisor` MANAGED - who gets spawned,
  2. `kernel/build.rs` <arch>_built  - whose ELF is embedded for real,
  3. the build script's service list  - who gets compiled.

(3) no longer exists as a separate fact: both build scripts now DERIVE it from (2). This closes the
remaining gap, (1) against (2).

NOTE 2026-10-09: on every port the kernel now `include_bytes!`s only the supervisor
(`SVC_SUPERVISOR_ELF`, kernel/src/task/mod.rs); the supervisor embeds the rest. The `arm_built` and
`aarch64_built` lists in kernel/build.rs still name ~25 services, but they decide nothing a boot
depends on.

FIXED 2026-10-10 (backlog/fixed/80 T7): this compared arm and aarch64 against those kernel lists, and
x86_64 - which has none - not at all. Every arch the supervisor builds for is now checked against the
supervisor's own roster (services/supervisor/build.rs), x86_64 included, and the arches come from that
file. Shown: with `time` removed from `EMBEDDED` the old check passed arm and aarch64; with x86's
`audio-driver` removed it passed outright.

A name may be absent from an arch's list only by being named here, with a reason. That is the whole
design: an exemption is a sentence someone wrote, not a silence.
"""
import io
import os
import re

# Services the supervisor manages that are legitimately absent on a GIVEN arch, and why.
#
# Keyed BY ARCH, deliberately. The first version of this was one flat set, and it made the check blind
# in exactly the place it was most needed: `xhci` was exempted because the Pi 2 has no xHCI controller,
# which then also excused it from the aarch64 list - where it is the Pi 4's only USB driver and the
# service being edited all day. Deleting it from `aarch64_built` still passed. An exemption is a claim
# about ONE machine; letting it span every machine is how a guard stops guarding.
#
# Anything not listed here must be embedded for that arch. A new exemption is a sentence someone
# writes, not a silence.
ARCH_EXEMPT = {
    # Checked from 2026-10-10. This file read only the kernel's `<arch>_built` lists, and x86_64 has
    # none, so the arch where most services run was never compared at all (backlog/fixed/80 T7).
    "x86_64": {
        "dwc2": "arm32-only (Pi 2) USB host driver; a PC's USB hosts are xhci and ehci",
        "wifi-driver": "the onboard SDIO radios of the Pi 4 and the VisionFive; a PC has no SD-host "
                       "radio, and its WiFi is the USB dongle's driver, `wifi-usb` (docs/wifi-usb.md)",
        "pwm-audio": "the Pis' PWM-driven 3.5 mm jack; a PC's sound is HD Audio, `audio-driver` "
                     "(docs/audio.md)",
    },
    "arm": {
        "ehci": "x86-only USB2 controller driver; the Pi 2 has no EHCI",
        "xhci": "the Pi 2 has no PCIe and no xHCI controller; its USB host is dwc2",
        "wifi-driver": "the Pi 2's WiFi is a USB DONGLE, not an SDIO part on an SD host "
                       "controller - a soft-MAC device behind `dwc2` where the host runs the whole "
                       "802.11 state machine. That is a different driver, not this one ported "
                       "(docs/wifi.md, phase 6).",
        "hw-enumerator": "its authority is legacy PCI CF8/CFC PORT I/O, and ARM has no port I/O "
                         "address space at all - `in`/`out` are x86 instructions with no equivalent. "
                         "Not 'not ported yet': there is nothing here for it to read. A hardware "
                         "enumerator for this board would reach devices by device tree instead, "
                         "which is a different implementation behind the same service contract "
                         "(docs/service-ownership.md, D2).",
        "audio-driver": "Intel High Definition Audio, a PCI controller this board does not have; its sound is the Pi's PWM headphone jack, a different driver, `pwm-audio` (docs/audio.md, The Pis)",
    },
    "aarch64": {
        "ehci": "x86-only USB2 controller driver; the Pi 4's USB host is the VL805 xHCI",
        "dwc2": "arm32-only (Pi 2) USB host driver; the Pi 4 drives xhci over PCIe",
        "audio-driver": "Intel High Definition Audio, a PCI controller this board does not have; its sound is the Pi's PWM headphone jack, a different driver, `pwm-audio` (docs/audio.md, The Pis)",
    },
    "riscv64": {
        "ehci": "x86-only USB2 controller driver; the VisionFive 2's USB host is a Cadence USB3 "
                "whose host half is an xHCI",
        "dwc2": "arm32-only (Pi 2) USB host driver",
        "pwm-audio": "the Pis' PWM-driven 3.5 mm jack; the VisionFive 2 Lite has no analog audio at all - "
                     "its PWM-DAC is disabled in the vendor device tree and its Linux finds no sound "
                     "card (docs/audio.md)",
        "audio-driver": "Intel High Definition Audio, a PCI controller the VisionFive 2 Lite does not "
                        "have; this tree drives no audio hardware on it (docs/audio.md)",
    },
}

NAME = chr(34) + "([a-z0-9" + chr(45) + "]+)" + chr(34)


def _strip_comments(text):
    return chr(10).join(ln.split("//")[0] for ln in text.split(chr(10)))


def _block(src, head, what, where):
    """The source text of the array/expression introduced by `head`, comments stripped.

    Terminated by the first `];` or `};` after the head, whichever comes first - the three rosters
    this reads are written in three shapes (an array closed on its own line, one closed inline, and a
    conditional returning two arrays), and the check is worth more than a preference about which.
    """
    at = src.find(head)
    if at < 0:
        raise SystemExit(
            "service_embed_check: cannot find " + what + " in " + where + "." + chr(10)
            + "Refusing to pass a check I could not actually run - a gate that silently finds"
            + chr(10) + "nothing to check is worse than no gate, because it reports success."
        )
    ends = [e for e in (src.find("];", at), src.find("};", at)) if e >= 0]
    if not ends:
        raise SystemExit(
            "service_embed_check: found " + what + " in " + where + " but not its end."
        )
    return _strip_comments(src[at:min(ends)])


def managed(root):
    """The images behind the service names the supervisor spawns and watches: a `BUILTIN` row may run another's program
    under its own name (`ehci2` runs `ehci`'s), and it is the program that must be embedded."""
    src = io.open(os.path.join(root, "services", "supervisor", "src", "main.rs"),
                  encoding="utf-8").read()
    body = _block(src, "const MANAGED: [&str; MANAGED_N] =", "`MANAGED`",
                  "services/supervisor/src/main.rs")
    table = _block(src, "const BUILTIN: &[(&str, &[u8], &str)] =", "`BUILTIN`", "services/supervisor/src/main.rs")
    image = {name: elf.lower().replace("_", "-")
             for name, elf in re.findall(r'\("([a-z0-9-]+)",\s*([A-Z0-9_]+)_ELF\b', table)}
    return [image.get(name, name) for name in re.findall(NAME, body)]


def embedded_arms(root, arch):
    """[(label, names)] - one entry per ARM of the arch's embed list.

    Per arm, deliberately, NOT the union. `aarch64_built` is a conditional: one array when the
    `pi4-demo-services` feature is on and another when it is off. The first version of this check
    took the union, and so PASSED a build with `time` deleted from the shipping arm because the demo
    arm still mentioned it - an inert gate that reported success on the very defect it was written
    for. A name has to be present in every arm that can be built, because every arm can be shipped.
    """
    src = io.open(os.path.join(root, "kernel", "build.rs"), encoding="utf-8").read()
    head = "let " + arch + "_built: &[&str] = "
    body = _block(src, head, "`" + arch + "_built`", "kernel/build.rs")
    arms = body.split("} else {")
    out = []
    # THE KERNEL LIST IS NOT ALWAYS THE ROSTER. A port that has finished step C embeds one image - the
    # supervisor - and its services live in the supervisor's own embed list. Ask that file instead, or
    # every managed service reads as missing. See _supervisor_embedded().
    if len(arms) == 1 and [n for n in re.findall(NAME, arms[0])] == ["supervisor"]:
        return [(arch + " (via the supervisor: the kernel embeds only `supervisor`)",
                 _supervisor_embedded(root, arch))]
    for i, arm in enumerate(arms):
        seen, names = set(), []
        for n in re.findall(NAME, arm):
            if n not in seen:
                seen.add(n)
                names.append(n)
        label = arch if len(arms) == 1 else arch + " arm " + str(i + 1) + " of " + str(len(arms))
        out.append((label, names))
    return out


def _supervisor_embedded(root, arch):
    """The roster the SUPERVISOR embeds, for the ports where the kernel no longer holds one.

    Step C moved every service image out of the kernel and into the supervisor, and riscv64 is the
    first port to ship on that model: `riscv64_built` in kernel/build.rs is literally `["supervisor"]`.
    Checking the KERNEL's list on such a port asks the wrong file - every managed service is "missing"
    from a list that is correct at one entry, which is a FALSE FAILURE on the only port that has
    finished the migration. (arm and aarch64 still LIST ~25 images in kernel/build.rs, though the
    kernel embeds only the supervisor there too - see the 2026-10-09 note at the top.)

    So when the kernel's arm is supervisor-only, the roster comes from services/supervisor/build.rs
    instead: its flat `EMBEDDED` array, plus the arch-conditional groups it adds - the USB host
    (per-controller, not per-ISA), the PCI enumerator (only where config space is reachable), the
    onboard radio and the USB dongle's driver. The `audio` group is NOT read; riscv64 exempts both
    audio drivers, so nothing it embeds is missed today.
    """
    src = io.open(os.path.join(root, "services", "supervisor", "build.rs"), encoding="utf-8").read()
    names = list(re.findall(NAME, _block(src, "const EMBEDDED: &[&str] = ",
                                         "`EMBEDDED`", "services/supervisor/build.rs")))

    # `let usb: &[&str] = match arch.as_str() { "x86_64" => &["xhci", "ehci"], ... }` - take only the
    # arm for THIS arch, for the same reason embedded_arms() refuses to union the aarch64 arms: a name
    # present in some other arch's arm is not present in the build being checked.
    usb = _block(src, "let usb: &[&str] = ", "`usb`", "services/supervisor/build.rs")
    stripped = _strip_comments(usb)
    for line in stripped.split(chr(10)):
        if (chr(34) + arch + chr(34)) in line and "=>" in line:
            names += re.findall(NAME, line.split("=>", 1)[1])
            break

    # The enumerator group is an `if arch == "a" || arch == "b" ...` rather than a match, so the test
    # is simply whether this arch is named in its condition.
    enum_src = _strip_comments(src)
    marker = "let enumerator: &[&str] = if "
    if marker in enum_src:
        cond = enum_src.split(marker, 1)[1].split("{", 1)[0]
        if (chr(34) + arch + chr(34)) in cond:
            names.append("hw-enumerator")

    # The radio groups, read the way build.rs decides them, because a roster that skips a group reports
    # everything in it as missing - which is how the VisionFive's `wifi-driver` came to need an
    # exemption it never deserved: the board embeds it, and this function never looked. `radio` is an
    # `if arch == ...` like the enumerator; `usb_radio` (the USB dongle's driver) follows whether this
    # arch's `usb` arm has a host that serves the dongle - ANY host the condition names (`dwc2`, `xhci`).
    # This read only the first, which was right while the condition named `dwc2` alone; when `xhci`
    # joined, riscv64 was reported missing the driver it embeds.
    marker = "let radio: &[&str] = if "
    if marker in enum_src:
        cond, rest = enum_src.split(marker, 1)[1].split("{", 1)
        if (chr(34) + arch + chr(34)) in cond:
            names += re.findall(NAME, rest.split("}", 1)[0])
    marker = "let usb_radio: &[&str] = if usb.contains(&"
    if marker in enum_src:
        cond, body = enum_src.split(marker, 1)[1].split("{", 1)
        hosts = re.findall(NAME, cond)
        rest = body.split("}", 1)[0]
        if any(h in names for h in hosts):
            names += re.findall(NAME, rest)

    # The audio group, a per-arch `match` like `usb` - its arms can name two arches at once
    # (`"arm" | "aarch64" => ...`), which the line scan handles because it asks only whether this
    # arch is named on the arm's line. Read since 2026-10-10: before, riscv64 was the only arch read
    # from this file and it exempts both audio drivers, so nothing it embedded was missed - but every
    # other arch is read here now (backlog/fixed/80 T7), and without this all three would miss their driver.
    audio = _block(src, "let audio: &[&str] = ", "`audio`", "services/supervisor/build.rs")
    for line in _strip_comments(audio).split(chr(10)):
        if (chr(34) + arch + chr(34)) in line and "=>" in line:
            names += re.findall(NAME, line.split("=>", 1)[1])
            break

    seen, out = set(), []
    for n in names:
        if n not in seen:
            seen.add(n)
            out.append(n)
    return out


def embedded(root, arch):
    """Every name embedded for `arch` in ANY arm - what to BUILD (over-building is free)."""
    seen, out = set(), []
    for _, names in embedded_arms(root, arch):
        for n in names:
            if n not in seen:
                seen.add(n)
                out.append(n)
    return out


def arches(root):
    """Every arch the SUPERVISOR builds an image for, from the arms of its per-arch `usb` table.

    This read the `<arch>_built` lists in kernel/build.rs, and so checked arm, aarch64 and riscv64
    and never x86_64, which has no such list - while x86 is where most services run. Those lists no
    longer decide what boots anywhere (the kernel embeds only the supervisor on every port), so the
    arches are the ones the supervisor's own build script knows (backlog/fixed/80 T7).
    """
    src = io.open(os.path.join(root, "services", "supervisor", "build.rs"), encoding="utf-8").read()
    usb = _block(src, "let usb: &[&str] = ", "`usb`", "services/supervisor/build.rs")
    return re.findall(r"^\s*" + chr(34) + r"([a-z0-9_]+)" + chr(34) + r"\s*=>", usb, re.M)


def check(root, arch):
    """Return a list of failure lines; empty means the supervisor embeds every managed service.

    THE SUPERVISOR'S ROSTER, ON EVERY ARCH. The kernel `include_bytes!`s only the supervisor on every
    port (kernel/src/task/mod.rs, `SVC_SUPERVISOR_ELF`), and the supervisor embeds the rest - so what a
    machine can spawn is decided in services/supervisor/build.rs. This compared arm and aarch64 against
    their `_built` lists in kernel/build.rs, which name ~25 services and decide nothing a boot depends
    on, and so passed or failed on a list that is not the truth (backlog/fixed/80 T7).
    """
    names = managed(root)
    bad = []
    roster = [(arch + " (the supervisor's roster - the kernel embeds only `supervisor`)",
               _supervisor_embedded(root, arch))]
    for label, have in roster:
        have = set(have)
        exempt = ARCH_EXEMPT.get(arch, {})
        # NAME THE FILE THAT IS ACTUALLY SHORT. On a port that has finished step C the roster comes
        # from the supervisor, so telling the reader to edit `<arch>_built` in kernel/build.rs sends
        # them to a list that is correct at one entry. A checker that reports the wrong location is
        # only marginally better than one that says nothing.
        via_supervisor = "the supervisor" in label
        if via_supervisor:
            where = ("`EMBEDDED` (or the `usb` / `enumerator` arm for this arch) in "
                     "services/supervisor/build.rs")
            effect = ("the supervisor embeds no image for it and `spawn " + "%s" + " FAILED` is the "
                      "whole of the boot symptom")
        else:
            where = "that arm of `" + arch + "_built` in kernel/build.rs"
            effect = ("the kernel embeds an empty placeholder and the boot fails with "
                      "LoadFailed(TooSmall)")
        for name in names:
            if name in have or name in exempt:
                continue
            bad.append(
                "  " + name + " [" + label + "]: the supervisor SPAWNS it, but it is not in "
                + where + ", so " + (effect % name if via_supervisor else effect) + "."
            )
    return bad


def enforce(root, arch):
    bad = check(root, arch)
    if bad:
        raise SystemExit(
            "service_embed_check FAILED for " + arch + ":" + chr(10)
            + chr(10).join(bad) + chr(10) + chr(10)
            + "Add each name to that list, or - if it genuinely does not exist on this arch - add it"
            + chr(10) + "to ARCH_EXEMPT in scripts/service_embed_check.py with the reason."
        )
    print("OK  service-embed check (" + arch + "): every managed service is embedded for real")


if __name__ == "__main__":
    import sys
    here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    failed = False
    # Every arch with an embed list in kernel/build.rs, discovered rather than restated - riscv64 was
    # absent from this pair for its whole life, so running this file directly checked two of the three
    # ports that have one.
    for a in arches(here):
        try:
            enforce(here, a)
        except SystemExit as e:
            print(e)
            failed = True
    sys.exit(1 if failed else 0)
