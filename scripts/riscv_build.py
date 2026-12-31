#!/usr/bin/env python3
"""Build the riscv64 kernel, gated by the same checks every other build path runs.

WHY THIS EXISTS AT ALL. `kernel/src/arch/riscv64/` has been in the tree for a while and had ROTTED:
35 compile errors, every one a seam member the neutral kernel grew after the stub was written. The
boundary was doing its job - a new `arch::imp` member is a compile error for every arch at once - but
nothing ever COMPILED this target, so the errors were latent instead of loud.

That is the same failure as a test outside the default path, and it has bitten this project before in
both directions: the ARM build ran no checkers for an entire port, and the x86 build ran no
arch-boundary check (it does now, in osdev's `EXTRA_CHECKS`). A rule enforced on one build path is
enforced on none. So this script exists
before any real RISC-V work does, and it runs the checkers rather than only the compiler.

Two machines, one arch. QEMU `virt` enters the kernel at 0x8020_0000; the StarFive VisionFive 2 Lite
enters at 0x4020_0000. `--visionfive` selects the board linker script and emits a FLAT BINARY, which
is what U-Boot's `booti` loads - an ELF is fine for QEMU's `-kernel` and useless to U-Boot.

USERSPACE IS BUILT HERE TOO, and in the right order. The kernel embeds ONE image - the supervisor -
and the supervisor embeds every service it spawns, so a supervisor built before the services it
carries embeds STALE ones. That is not a hypothetical: it shipped on both Pi ports and made several
"confirmations" tests of code that was not running. `embed_order_check.py` is the guard, and it only
guards a path that runs it - which, until 2026-09-12, this path did not. It named the guard in this
very sentence and called none of the three; the ARM paths ran all three. The sentence was right and
the file was the counter-example to it.

RELEASE, for userspace, always. A debug service carries frames many times larger than its user stack
- the arm32 port found this as `fs` crash-looping on a 503 KiB `service_main` frame against a 256 KiB
stack - and a debug supervisor embedding debug services is 40 MB of `.rodata`. `--release` is
therefore forced for the userspace half regardless of what the kernel half is built as.

Usage:
    py scripts/riscv_build.py [--release] [--features F]     QEMU `virt` (ELF)
    py scripts/riscv_build.py --release --visionfive         the board  (flat .img)
    py scripts/riscv_build.py --release --no-userspace       kernel only (placeholder supervisor)
"""

import os, shutil, subprocess, sys

ROOT   = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TARGET = "riscv64imac-unknown-none-elf"


# Every service the SUPERVISOR embeds, which is what its own `build.rs` demands be on disk before it
# will link. Not a subset: the supervisor's list is the source of truth, and a missing entry there is
# a hard panic rather than a placeholder, so this list either matches it or the build stops.
#
# `probe` is absent deliberately, and for the same reason it is absent on ARM: it is the adversarial
# test service, and the supervisor is built with `bare-metal`, which is the feature that drops it from
# the embedded set. That IS the posture a real board takes - a bare-metal image ships no adversary
# (4.4) - so this is the rule rather than an exception for this port.
#
# This used to give a second reason, that the SDK's fault primitives `probe` calls
# (`fault_noncanonical_read`, `fault_divide_by_zero`) "are x86 instructions". That stopped being true
# when the ARM ports wrote their own (`sdk/rust/src/adversarial.rs` has arm and aarch64 bodies using
# the ARMv7 high-address abort, the AArch64 VA hole, and `udf #0`), and it read as the blocker - as
# though this port could not run the adversarial suite until somebody wrote assembly. It could not run
# it because no non-x86 build asks for `probe` at all, which is a different statement with a different
# fix. riscv64 bodies are genuinely missing, and what that costs is recorded in `backlog/24`.
SERVICES = [
    "events", "recorder", "copier", "server", "ask", "godspeed-pm", "console", "shell", "chaos", "observe", "mem-pressure", "chaos-work", "time", "control",
    # `hw-enumerator` joins the build now that this arch answers `pci_cfg_read32`. It was absent
    # because the seam member returned None unconditionally, so the service had nothing to enumerate
    # WITH - not because the board has no PCI (QEMU `virt` has a generic host bridge and this port
    # walks it). Its absence was the last thing keeping PCI semantics in ring 0 on this arch.
    "hw-enumerator",
    "ping", "pong", "greet", "upper", "roster", "counter", "reply-server", "asker",
    "resource-server", "holder", "block-driver", "fs", "nic-driver", "net-stack",
    # The power policy (docs/power.md). Arch-neutral; on this board the OS has no clock control, so it
    # says so once at start and answers every lease "no control".
    "power",
    # Random numbers for keys (docs/random-numbers.md). Arch-neutral, on every board.
    "random",
    # `xhci` was missing, and that is the whole of "supervisor: spawn xhci FAILED" - the supervisor
    # holds every service's image and cannot spawn one it was never given. The kernel had found the
    # controller, resolved its window and offered it; the driver simply was not in the build.
    "xhci",
    # The VisionFive's AIC8800 radio (docs/wifi-aic8800.md, phases V0-V6): bring-up, scan, WPA2 join and
    # frames through nic-driver's bridge; on QEMU `virt` the kernel grants no window and it says so. The
    # supervisor embeds it on this arch now (`radio` in services/supervisor/build.rs), so it must be built.
    "wifi-driver",
    # The USB WiFi dongle's driver (docs/wifi-usb.md), reached through xhci and started by the supervisor
    # when the dongle is plugged in - beside the onboard radio (`usb_radio` in services/supervisor/build.rs).
    "wifi-usb",
]


def run(cmd, **kw):
    print(">", " ".join(cmd))
    r = subprocess.run(cmd, cwd=ROOT, **kw)
    if r.returncode != 0:
        sys.exit(r.returncode)


def gates():
    """The same list `osdev build` runs, read from it (scripts/build_gates.py). This was "the same
    set `arm_build.py` runs", seven checkers listed by hand "so ADDING a checker is a decision each
    build path makes" - and every checker added since was added to one path only, so a VisionFive image
    skipped seventeen of `osdev build`'s gates (backlog/fixed/80 T8)."""
    sys.path.insert(0, os.path.join(ROOT, "scripts"))
    import build_gates
    build_gates.run_all()
    # Is every service the supervisor spawns actually EMBEDDED for this arch? On this port the kernel
    # embeds one image - the supervisor - so the roster lives in services/supervisor/build.rs, and the
    # checker asks that file rather than `riscv64_built`. `xhci` missing from it is the whole of
    # "supervisor: spawn xhci FAILED", which cost a hardware round to find by hand.
    sys.path.insert(0, os.path.join(ROOT, "scripts"))
    import service_embed_check
    service_embed_check.enforce(ROOT, "riscv64")
    print("build gates + service-embed (riscv64): pass")


def main():
    rel  = ["--release"] if "--release" in sys.argv else []
    prof = "release" if rel else "debug"
    board = "--visionfive" in sys.argv
    feats = []
    want = ["visionfive"] if board else []
    if "--features" in sys.argv:
        i = sys.argv.index("--features")
        if i + 1 >= len(sys.argv):
            sys.exit("--features needs a comma-separated list")
        # ADDITIVE by convention (see arm_build.py): anything passed rides WITH the defaults rather
        # than replacing them, because a build with the boot path silently swapped out compiles fine
        # and boots into nothing.
        want += [f for f in sys.argv[i + 1].split(",") if f]
    if want:
        feats = ["--features", ",".join(want)]

    gates()
    # Set either way: the shell lists `remote`'s crates only in an image that holds them (`about sbom`).
    os.environ["GODSPEED_REMOTE"] = "1" if "--remote" in sys.argv else ""

    # Userspace FIRST, and in dependency order: every service, then the supervisor that embeds them,
    # then the kernel that embeds the supervisor. Building the other way round embeds whatever was
    # last on disk, which is the stale-image trap this comment exists to prevent.
    if "--no-userspace" not in sys.argv:
        crash_window = "--crash-window" in sys.argv
        for svc in SERVICES:
            feats_svc = []
            if svc == "fs" and crash_window:
                feats_svc = ["--features", "crash-window"]
            run(["cargo", "build", "-p", svc, "--target", TARGET, "--release"] + feats_svc)
        if crash_window:
            print("")
            print("*** THIS IS A CRASH-WINDOW IMAGE - NOT A NORMAL ONE. ***")
            print("    `fs` holds the commit-to-checkpoint window open for 10 s whenever a")
            print("    transaction touches a path beginning /cutme. Write to /cutme.txt, then")
            print("    pull the power within ten seconds: the cut is GUARANTEED to land inside")
            print("    the window, so the next mount must report `journal recovered`.")
            print("    Reflash a normal image afterwards - this one deliberately stalls writes.")
            print("")
        # `examples-test` adds the five examples nothing else ever spawns - the same feature
        # the x86 `osdev test examples` uses, so the proof is the same proof.
        if "--examples" in sys.argv:
            for ex in ["hello", "stdlib-hello", "cap-grant", "e1000", "driver-skeleton"]:
                run(["cargo", "build", "-p", ex, "--target", TARGET, "--release"])
        sup_feats = "bare-metal,examples-test" if "--examples" in sys.argv else "bare-metal"
        # `remote` and `remote-shell` (backlog/148), in no ordinary image yet.
        if "--remote" in sys.argv:
            run(["cargo", "build", "-p", "remote", "--target", TARGET, "--release"])
            sup_feats += ",remote-test"
        run(["cargo", "build", "-p", "supervisor", "--target", TARGET, "--release",
             "--features", sup_feats])
        sup = os.path.join(ROOT, "target", TARGET, "release", "supervisor")
        if not os.path.exists(sup):
            sys.exit("supervisor did not build; the kernel would silently embed a placeholder")
        print("OK  userspace: %d services + supervisor (%d bytes)" % (len(SERVICES), os.path.getsize(sup)))

        # The two gates that need the BINARIES, so they run here rather than in gates(). Services and
        # the supervisor are both built `--release` above regardless of the kernel's profile, so the
        # profile passed here is "release" and not `prof`.
        #
        # embed_order: the supervisor `include_bytes!`s every service, so one built AFTER it ships the
        # PREVIOUS build of itself - the image looks perfect and runs code nobody changed. That is how
        # several ARM "confirmations" tested stale binaries.
        #
        # stack_fit: every frame must fit the 256 KiB user stack (USER_STACK_PAGES, kernel/src/task/mod.rs).
        # This checker matched only the ARM `sub sp, sp, #N` prologue until 2026-09-12 and censused ZERO
        # of this arch's 412 `addi sp, sp, -N` frames; it now knows both, and refuses to report a pass
        # when it recognises nothing.
        sys.path.insert(0, os.path.join(ROOT, "scripts"))
        import embed_order_check, stack_fit_check
        built = SERVICES + (["remote"] if "--remote" in sys.argv else [])
        embed_order_check.enforce(ROOT, TARGET, "release", built)
        stack_fit_check.enforce(shutil.which("rust-objdump") or "rust-objdump",
                                ROOT, TARGET, "release", built, 64 * 4096)

    if board and not rel:
        sys.exit("--visionfive without --release: refusing.\n"
                 "        A board image is never a debug build. Debug stack frames are several\n"
                 "        times larger, and a debug kernel on this board faults with an\n"
                 "        `instruction access fault` shortly after `xhci` goes interrupt-driven -\n"
                 "        a kernel stack overflow that reads like a corrupt pointer. `arm_build.py`\n"
                 "        carries the same rule for the same reason.\n"
                 "        Use: py scripts/riscv_build.py --visionfive --release")

    run(["cargo", "build", "-p", "kernel", "--target", TARGET] + feats + rel)

    elf = os.path.join(ROOT, "target", TARGET, prof, "kernel")
    if not os.path.exists(elf):
        sys.exit("kernel ELF not found at %s" % elf)
    # A kernel that embedded the PLACEHOLDER instead of the supervisor links, boots, and fails at
    # `spawn_supervisor` with `LoadFailed(TooSmall)` - which reads like a corrupt binary rather than a
    # build-order mistake. The size difference is unmistakable, so it is stated here rather than
    # discovered there.
    ksize = os.path.getsize(elf)
    print("OK  %s  (%d bytes, target=%s, profile=%s%s)"
          % (elf, ksize, TARGET, prof, ", board=visionfive" if board else ""))
    # THE THRESHOLD WAS CALIBRATED FOR A RELEASE KERNEL AND SAID NOTHING ABOUT A DEBUG ONE. A debug
    # kernel is ~4 MB of its own, so it clears 1 MB comfortably WITHOUT the supervisor in it - which
    # is precisely the build that shipped a placeholder to a card on 2026-09-22 and panicked.
    #
    # Compare against what the supervisor actually weighs instead of a constant: the kernel must be
    # bigger than the thing it embeds. `kernel/build.rs` now refuses the missing-binary case
    # outright, so this is the second line of defence rather than the only one.
    if "--no-userspace" not in sys.argv:
        sup_size = os.path.getsize(sup)
        if ksize < sup_size:
            sys.exit("the kernel (%d bytes) is SMALLER than the supervisor it must embed (%d) - it\n"
                     "        embedded the placeholder. Check kernel/build.rs `riscv64_built` and\n"
                     "        that the userspace was built for %s." % (ksize, sup_size, TARGET))

    if not board:
        # WITHOUT `--visionfive` THIS LEAVES THE DEPLOYABLE IMAGE UNTOUCHED, and the deploy script
        # writes THAT file, not the ELF built above. So a plain `--release` build followed by
        # `deploy_visionfive.ps1` flashes whatever was built last time - the stale-image trap, one
        # layer further out than the one `osdev build` already has a note about.
        #
        # Nearly cost a wasted flash and a false hardware result on 2026-09-16: the stale copy was a
        # day old and BYTE-IDENTICAL IN SIZE to the fresh one, so a size check would have called it
        # unchanged. Only the timestamp gave it away, which is why this compares timestamps.
        flat = os.path.join(ROOT, "build", "godspeed-riscv64-visionfive.img")
        if os.path.exists(flat) and os.path.getmtime(flat) < os.path.getmtime(elf):
            print("")
            print("WARNING: build/godspeed-riscv64-visionfive.img is OLDER than the kernel just built.")
            print("         That file is what scripts/deploy_visionfive.ps1 writes to the card, so")
            print("         deploying now would flash the PREVIOUS kernel and test the wrong code.")
            print("         Re-run with --visionfive to regenerate it.")
        print("Boot in QEMU:  py scripts/riscv_run.py%s" % (" --release" if rel else ""))
        return

    # FLAT BINARY, because U-Boot's `booti` loads an image, not an ELF. Same step the ARM ports take
    # (`rust-objcopy -O binary`); an ELF works for QEMU's `-kernel` only because QEMU parses it.
    objcopy = shutil.which("rust-objcopy") or "rust-objcopy"
    out = os.path.join(ROOT, "build", "godspeed-riscv64-visionfive.img")
    os.makedirs(os.path.dirname(out), exist_ok=True)
    run([objcopy, "-O", "binary", elf, out])
    size = os.path.getsize(out)
    print("OK  %s  (%d bytes, flat, load at 0x40200000)" % (out, size))
    print("")
    print("Deploy: copy it to the card's FAT partition (partition 3, the ESP) and add a label to")
    print("        /extlinux/extlinux.conf pointing at it - see backlog/fixed/14 for the exact stanza.")
    print("        Or, faster for first light, load and `booti` it from the U-Boot prompt.")


if __name__ == "__main__":
    main()
