#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Boot an x86 machine on a new kernel over the network, without writing its stick (backlog/150).

    py scripts/board_console.py open --allow-danger          # in a window of its own, first
    py scripts/board.py x86 --development                    # build it
    py scripts/x86_netboot.py                                # boot it: about a minute

The machine's own firmware must be set to try the network before its stick. It gets an address from the router as usual,
and this program, answering beside the router, says where the files are: Limine, its settings, and the kernel. Nothing
is written to the machine.

It answers ONE machine, by its network card's address, because every other PC in the house would ask the same question
the same way. A machine at `gsh>` is asked for that address. `--power` when it is off or not answering: give the address
with `--mac` and switch it on once this says it is ready. Nothing checks who supplies the files, so it is for a network
you trust.
"""
import argparse
import hashlib
import os
import re
import select
import socket
import struct
import subprocess
import sys
import threading
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
from pi_netboot import MAGIC, options  # noqa: E402
from visionfive_netboot import board, send  # noqa: E402

KERNEL = "kernel.elf"
CONF = b"timeout: 0\n\n/GodspeedOS\n    protocol: limine\n    kernel_path: boot():/kernel.elf\n" + b"".join(
    b"    module_path: boot():/%s\n" % n for n in (b"disk-uefi.bin", b"disk-bios.bin", b"disk-start.bin"))
# A LIMINE OF ITS OWN, newer than the 12.3.1 on the stick, which crashes in a UEFI network boot as soon as it has the kernel
# (Limine's own notes give 12.3.3 as the release that fixed it). Held to its checksum, since it is fetched by hand.
LIMINE = "12.12.0"
LOADERS = {
    "BOOTX64.EFI": "b44200c2eea9016fbe4df96b532a2f76dcd46401ea41c381cb9e9b965052b75c",
    "limine-bios-pxe.bin": "33f630e288fca9ce1bc341ca904f3d2986f89a2e9937f908f0e39fa0ad257953",
    "limine-bios.sys": "b1bba82bcb9088ea9d0b6089598aaa0c5fff0f26b0820b9babeb50146b408e55",
}
# What `board.py x86` leaves: the kernel that went into the stick's image. Not the one under target/, which a test
# suite's build replaces.
FILES = {n: ("build", "x86-net", n) for n in LOADERS} | {
    KERNEL: ("build", "kernel-x86.elf"),
    # The loader that `os install` puts on a drive, which the machine is handed along with the kernel: the one in every image, whole, and not
    # the newer one this starts it with (`backlog/150`).
    "disk-uefi.bin": ("tools", "limine", "BOOTX64.EFI"),
    "disk-bios.bin": ("tools", "limine", "limine-bios.sys"),
    "disk-start.bin": ("build", "limine-start.bin"),
}
# What a machine calls itself (RFC 4578), and the file it is told to fetch: 0 is the old BIOS way, which is how the T630
# asks, and 7 and 9 are UEFI on x86-64. The BIOS one then asks for limine-bios.sys itself.
FIRST = {0: "limine-bios-pxe.bin", 7: "BOOTX64.EFI", 9: "BOOTX64.EFI"}


def find(name):
    """The file's bytes, or None. By its last part only: Limine asks with a leading slash. A path is never followed."""
    name = name.replace("\\", "/").rsplit("/", 1)[-1]
    if name == "limine.conf":
        return CONF
    if name not in FILES:
        return None
    path = os.path.join(ROOT, *FILES[name])
    if not os.path.isfile(path):
        return None
    with open(path, "rb") as f:
        return f.read()


def answer(packet, ip, mac):
    """The reply to one request to boot from `mac`, or None. It offers no address: the router does that."""
    if len(packet) < 244 or packet[0] != 1 or packet[236:240] != MAGIC or packet[28:34] != mac:
        return None
    o = options(packet)
    if not o.get(60, b"").startswith(b"PXEClient") or o.get(53) not in (b"\x01", b"\x03"):
        return None
    kind = struct.unpack("!H", o[93][:2])[0] if len(o.get(93, b"")) >= 2 else None
    first = FIRST.get(kind)
    if first is None:
        return None
    me = socket.inet_aton(ip)
    out = struct.pack("!BBBB", 2, 1, 6, 0) + packet[4:8] + b"\0\0" + packet[10:12] + packet[12:16] + bytes(4) + me
    out += bytes(4) + packet[28:44] + ip.encode().ljust(64, b"\0") + first.encode().ljust(128, b"\0") + MAGIC
    # Option 43, "discovery control" 8: take the file named here, and look for no other boot server. For the old BIOS way
    # only. Some UEFI firmware ignores an answer that says so (the Wyse 5070's took the router's address and never asked for
    # a file); without it, UEFI asks again on port 4011 and takes the file from that answer. The pixiecore boot server does
    # the same, and says why.
    for tag, value in ((53, b"\x02" if o[53] == b"\x01" else b"\x05"), (54, me), (60, b"PXEClient"),
                       (97, o.get(97)), (43, b"\x06\x01\x08\xff" if kind == 0 else None)):
        if value:
            out += bytes((tag, len(value))) + value
    return out + b"\xff"


def bind(ip, port):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
    try:
        s.bind((ip, port))
    except OSError as e:
        sys.exit("x86_netboot: cannot answer on %s port %d (%s) - is another boot server running?" % (ip, port, e))
    return s


def ask_to_reboot():
    r = subprocess.run([sys.executable, os.path.join(ROOT, "scripts", "board_console.py"), "send", "reboot now",
                        "--until", "rebooting", "--timeout", "10"], capture_output=True, text=True, errors="replace")
    if r.returncode:
        print("it did not say it is rebooting, which some consoles lose; still answering. If it stays up, restart it by hand",
              flush=True)


def restart():
    """Off and on by the machine's AMT: for one that has crashed, and so cannot be asked."""
    r = subprocess.run([sys.executable, os.path.join(ROOT, "scripts", "board_console.py"), "restart"],
                       capture_output=True, text=True, errors="replace")
    if r.returncode:
        sys.exit("x86_netboot: " + (r.stderr or r.stdout).strip())


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--mac", help="the machine's network card, e.g. 02:00:00:00:00:01; asked of the machine if left out")
    ap.add_argument("--ip", help="this PC's address on the machine's network")
    ap.add_argument("--power", action="store_true", help="the machine will be switched on by hand; do not ask it to reboot")
    ap.add_argument("--secs", type=int, default=300, help="how long to wait for the machine")
    ap.add_argument("--no-serial", action="store_true", help="end once the kernel is sent; do not look for `gsh>`")
    ap.add_argument("--name", help="which open console is this machine's, when there are two (`board_console.py --name`)")
    ap.add_argument("--restart", action="store_true", help="switch a machine with Intel AMT off and on, even one that has crashed")
    ap.add_argument("--kernel", help="another kernel to send than build/kernel-x86.elf, e.g. the last one that worked")
    a = ap.parse_args()
    if a.kernel:
        FILES[KERNEL] = (os.path.abspath(a.kernel),)
    if a.restart and not a.mac:
        sys.exit("x86_netboot: --restart needs --mac, since the machine may not answer")
    if a.name:
        os.environ["GODSPEED_BOARD"] = a.name     # read by every `board_console.py` started from here
    if find(KERNEL) is None:
        sys.exit("x86_netboot: no %s to serve - run `py scripts/board.py x86 --development`" % KERNEL)
    for name in ("disk-uefi.bin", "disk-bios.bin", "disk-start.bin"):
        if find(name) is None:
            sys.exit("x86_netboot: no %s - run `py scripts/board.py x86 --development`" % "/".join(FILES[name]))
    for name, want in LOADERS.items():
        if hashlib.sha256(find(name) or b"").hexdigest() != want:
            sys.exit("x86_netboot: build/x86-net/%s is not Limine %s's. Take it from\n  https://github.com/limine-bootloader/"
                     "limine/releases/download/v%s/limine-binary.tar.xz" % (name, LIMINE, LIMINE))
    if not a.mac:
        if a.power:
            sys.exit("x86_netboot: --power needs --mac, since nothing is there to ask")
        net = board("net", "dns ", 20)
        if "via wifi" in net:                 # then `nic-mac` is the radio's, and the firmware boots from the cable
            sys.exit("x86_netboot: the machine is on wifi. Plug the cable in, or give its card's address with --mac")
        said = re.search(r"nic-mac\s+((?:[0-9a-f]{2}:){5}[0-9a-f]{2})", net)
        if not said:
            sys.exit("x86_netboot: `net` did not say the card's address; give it with --mac")
        a.mac = said[1]
        if not a.mac.strip("0:"):
            sys.exit("x86_netboot: GodspeedOS has no driver for this machine's network card, so it cannot say the card's address.\n"
                     "  Give it with --mac: it is on the machine's label, in its firmware, or in this PC's `arp -a`")
    if not re.fullmatch(r"(?:[0-9a-fA-F]{2}[:-]){5}[0-9a-fA-F]{2}", a.mac):
        sys.exit("x86_netboot: %r is not a network card's address" % a.mac)
    mac = bytes.fromhex(re.sub("[:-]", "", a.mac))
    ip = a.ip
    if not ip:
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.connect(("192.0.2.1", 9))           # sends nothing: it only asks which address would be used
        ip = s.getsockname()[0]
        s.close()
    dhcp, boot, tftp = bind(ip, 67), bind(ip, 4011), bind(ip, 69)
    print("x86_netboot: at %s, for %s, for %d s.%s" % (ip, a.mac, a.secs, " Switch it on now." if a.power else ""), flush=True)
    if a.restart:
        restart()
    elif not a.power:
        # ASKED WHILE THIS ANSWERS, and its reply is not waited for. A machine whose console is Intel AMT restarts before its last
        # words have left, so waiting to read "rebooting" answered nobody for a minute and then gave up (backlog/fixed/179).
        threading.Thread(target=ask_to_reboot, daemon=True).start()
    end, sending, quiet = time.time() + a.secs, [], time.time()
    while time.time() < end:
        for s in select.select([dhcp, boot, tftp], [], [], 0.5)[0]:
            try:
                packet, who = s.recvfrom(2048)
            except ConnectionResetError:      # Windows reports an earlier send nobody took
                continue
            if s is not tftp:
                # On port 67 only a DISCOVER is ours. A REQUEST there is the machine taking the router's address.
                reply = answer(packet, ip, mac)
                if reply and (s is boot or options(packet).get(53) == b"\x01"):
                    s.sendto(reply, who if s is boot else ("255.255.255.255", 68))
                    print("it asked where to boot from; answered", flush=True)
                elif packet[28:34] == mac:
                    # Said, because a machine that asks in a way this does not serve looks the same as one that never asked.
                    o = options(packet)
                    named = [socket.inet_ntoa(o[t]) if len(o.get(t, b"")) == 4 else "none" for t in (50, 54)]
                    print("it sent a request of type %s as %r, for address %s from server %s; left to the router"
                          % (o.get(53, b"").hex(), o.get(60, b"")[:40], *named), flush=True)
                continue
            if packet[:2] != b"\0\1":
                continue
            f = packet[2:].split(b"\0")
            name = f[0].decode("ascii", "replace")
            opts = {k.decode("ascii", "replace").lower(): v.decode("ascii", "replace") for k, v in zip(f[2::2], f[3::2])}
            data = find(name)
            print("%-28s %s" % (name[:60], "no such file" if data is None else "%d bytes" % len(data)), flush=True)
            if data is None:
                tftp.sendto(b"\0\5\0\1not found\0", who)
                continue
            t = threading.Thread(target=send, args=(who, opts, data), daemon=True)
            t.start()
            sending.append((name, t))
        if any(t.is_alive() for _, t in sending):
            quiet = time.time()
        # A file is asked for twice, its size first, so the kernel is there when nothing more is asked for.
        if any(n.endswith(KERNEL) for n, _ in sending) and time.time() - quiet > 5:
            if not a.no_serial:
                board("", "gsh>", 60)
            print("x86_netboot: it has the kernel" + ("" if a.no_serial else ", and is at gsh>"))
            return 0
    sys.exit("x86_netboot: it did not take the kernel in %d s" % a.secs)


if __name__ == "__main__":
    sys.exit(main())
