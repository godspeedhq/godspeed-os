#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Boot a Pi 2 or a Pi 4 on a new image over the network, without moving its card (backlog/150).

    py scripts/board_console.py open --allow-danger          # in a window of its own, first
    py scripts/board.py pi2 --development                    # build the image
    py scripts/pi_netboot.py                                 # boot it: about a minute (`--board pi4` for that one)

It asks the Pi to reboot, answers its boot loader, sends it the files and waits for `gsh>`. `--power` when the Pi is off
or not answering: switch it on by hand once this says it is ready.

The Pi 2 cannot do this by itself. `bootcode.bin` can, when the card holds it and neither `config.txt` nor `start.elf`:
it looks for a USB disk to boot, then asks the network. docs/pi2-deploy.md says how to make a card that does. The Pi 4
can, with no card in it, once its boot order names the network: docs/pi4-netboot.md. This
program answers beside the router: the router gives the Pi its address, and this says where the files are. It answers
only a Raspberry Pi of that model, by what its request says, and hands out only the files named in BOARDS.
The firmware comes from a copy of the card in build/pi-card. Nothing checks who asks, so it is for a network you trust.
"""
import argparse
import os
import re
import select
import socket
import struct
import sys
import threading
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
from visionfive_netboot import board, send  # noqa: E402

CARD = os.path.join(ROOT, "build", "pi-card")
# For each board: its kernel's name, what is served from build/ and under which name there, what from the copy of the
# card, what tells its request from any other machine's, and what is seen when it has taken the reboot.
BOARDS = {
    "pi2": ("kernel7.img", {"kernel7.img": "kernel7.img", "config.txt": "config-pi2.txt"},
            re.compile(r"(start\.elf|fixup\.dat|cmdline\.txt|bcm27\d\d-rpi-2-b\.dtb)$"),
            lambda p, o: p[28:31] == b"\xb8\x27\xeb", "Found SD card"),
    "pi4": ("godspeed8.img", {"godspeed8.img": "kernel8.img", "config.txt": "config-pi4.txt"},
            re.compile(r"(start4\.elf|fixup4\.dat|cmdline\.txt|bcm2711-rpi-4-b\.dtb|overlays/(overlay_map\.dtb|disable-bt\.dtbo))$"),
            lambda p, o: o.get(97, b"")[1:5] == b"4iPR", "rebooting"),
}
KERNEL, BUILD, FILES, IS_IT, RESTARTED = BOARDS["pi2"]
MAGIC = b"\x63\x82\x53\x63"


def find(name):
    """The file's bytes, or None. A path is never followed: the Pi also asks for <serial>/start.elf, and gets a no."""
    if name in BUILD:
        path = os.path.join(ROOT, "build", BUILD[name])
    elif FILES.match(name):
        path = os.path.join(CARD, name)
    else:
        return None
    if not os.path.isfile(path):
        return None
    with open(path, "rb") as f:
        return f.read()


def options(packet):
    out, i = {}, 240
    while i + 1 < len(packet) and packet[i] != 255:
        if packet[i] == 0:
            i += 1
            continue
        out[packet[i]] = packet[i + 2:i + 2 + packet[i + 1]]
        i += 2 + packet[i + 1]
    return out


def offer(packet, ip):
    """The answer to one DISCOVER from a Pi's boot loader, or None if it is not one. It offers no address."""
    if len(packet) < 244 or packet[0] != 1 or packet[236:240] != MAGIC:
        return None
    o = options(packet)
    if not IS_IT(packet, o):
        return None
    if o.get(53) != b"\x01" or not o.get(60, b"").startswith(b"PXEClient"):
        return None
    me = socket.inet_aton(ip)
    out = struct.pack("!BBBB", 2, 1, 6, 0) + packet[4:8] + b"\0\0" + b"\x80\0" + bytes(8) + me + bytes(4)
    out += packet[28:44] + bytes(192) + MAGIC
    boot = b"\x06\x01\x03\x0a\x04\0PXE\x09\x14\0\0\x11Raspberry Pi Boot\xff"
    for tag, value in ((53, b"\x02"), (54, me), (60, b"PXEClient"), (97, o.get(97)), (66, ip.encode()), (43, boot)):
        if value:
            out += bytes((tag, len(value))) + value
    return out + b"\xff"


def main():
    global KERNEL, BUILD, FILES, IS_IT, RESTARTED
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--board", choices=sorted(BOARDS), default="pi2")
    ap.add_argument("--ip", help="this PC's address on the Pi's network")
    ap.add_argument("--power", action="store_true", help="the Pi will be switched on by hand; do not ask it to reboot")
    ap.add_argument("--secs", type=int, default=300, help="how long to wait for the Pi")
    a = ap.parse_args()
    KERNEL, BUILD, FILES, IS_IT, RESTARTED = BOARDS[a.board]
    ip = a.ip
    if not ip:
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.connect(("192.0.2.1", 9))           # sends nothing: it only asks which address would be used
        ip = s.getsockname()[0]
        s.close()
    for need in ("start.elf" if a.board == "pi2" else "start4.elf", "config.txt", KERNEL):
        if find(need) is None:
            sys.exit("pi_netboot: no %s to serve" % need)
    dhcp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    dhcp.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
    try:
        dhcp.bind((ip, 67))
    except OSError as e:
        sys.exit("pi_netboot: cannot answer on %s port 67 (%s) - is another DHCP server running?" % (ip, e))
    tftp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        tftp.bind((ip, 69))
    except OSError as e:
        sys.exit("pi_netboot: cannot serve on %s port 69 (%s) - is another TFTP server running?" % (ip, e))
    print("pi_netboot: at %s, for %d s.%s" % (ip, a.secs, " Switch the Pi on now." if a.power else ""), flush=True)
    if not a.power:
        board("reboot now", RESTARTED, 60)
    end, sending, quiet = time.time() + a.secs, [], time.time()
    while time.time() < end:
        for s in select.select([dhcp, tftp], [], [], 0.5)[0]:
            try:
                packet, who = s.recvfrom(2048)
            except ConnectionResetError:      # Windows reports an earlier send nobody took
                continue
            if s is dhcp:
                answer = offer(packet, ip)
                if answer:
                    dhcp.sendto(answer, ("255.255.255.255", 68))
                    print("the Pi asked where to boot from; answered", flush=True)
                elif IS_IT(packet, options(packet)):
                    print("a Pi asked for an address only (type %s); left to the router" % options(packet).get(53), flush=True)
                elif options(packet).get(60, b"").startswith(b"PXEClient"):
                    print("something else asked where to boot from; not answered, since it is not a %s (it calls itself %r)"
                          % (a.board, options(packet).get(97, b"")[1:5]), flush=True)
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
            quiet = time.time()
        # The Pi 2's firmware asks for each file twice: once for its size, dropping the transfer, and then for its bytes. So one
        # transfer of the kernel ending proves nothing; it has what it wants when it has asked for nothing for a while.
        if any(t.is_alive() for _, t in sending):
            quiet = time.time()
        if sum(n == KERNEL for n, _ in sending) >= (2 if a.board == "pi2" else 1) and time.time() - quiet > 5:
            board("", "gsh>", 60)
            print("pi_netboot: the Pi has it, and is at gsh>")
            return 0
    sys.exit("pi_netboot: the Pi did not take the kernel in %d s" % a.secs)


if __name__ == "__main__":
    sys.exit(main())
