#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Boot the VisionFive 2 on a new image over the network, without touching its card (backlog/150).

    py scripts/board_console.py open --allow-danger          # in a window of its own, first
    py scripts/board.py visionfive --development             # build the image
    py scripts/visionfive_netboot.py                         # boot it: about 40 seconds

It asks the board to reboot, stops U-Boot, and has it fetch the image from this program, which serves that one file
over TFTP until the board has it and then stops. Nothing is written to the board: the image is in its memory, and the
next plain reboot boots the card. The card must be in, for the device tree, and the cable must be in.

`--at-prompt` when U-Boot is already stopped at its `StarFive #` prompt. Nothing here checks who asks or answers, so it
is for a network you trust.
"""
import argparse
import os
import socket
import struct
import subprocess
import sys
import threading

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
IMAGE = os.path.join(ROOT, "build", "godspeed-riscv64-visionfive.img")
DTB = "/dtbs/6.12.5-starfive/starfive/jh7110s-starfive-visionfive-2-lite.dtb"
NAME = "godspeed.img"


def send(peer, opts, data):
    """One file to one client: RFC 1350, with the blksize and tsize options (RFC 2348, 2349)."""
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(1)
    size, oack = 512, b""
    if opts.get("blksize", "").isdigit():
        size = max(8, min(1468, int(opts["blksize"])))
        oack += b"blksize\0%d\0" % size
    if "tsize" in opts:
        oack += b"tsize\0%d\0" % len(data)
    if opts.get("timeout", "").isdigit():
        oack += b"timeout\0%s\0" % opts["timeout"].encode()

    def go(packet, want):
        for _ in range(12):
            s.sendto(packet, peer)
            try:
                while True:
                    a, who = s.recvfrom(600)
                    if who == peer and a[:2] == b"\0\5":
                        return False
                    if who == peer and a[:4] == struct.pack("!HH", 4, want):
                        return True
            except socket.timeout:
                pass
        return False

    if oack and not go(struct.pack("!H", 6) + oack, 0):
        return
    for n, off in enumerate(range(0, len(data) + 1, size), 1):
        if not go(struct.pack("!HH", 3, n & 0xFFFF) + data[off:off + size], n & 0xFFFF):
            if off:                       # at 0 it asked only for the size, as a Pi does
                print(f"  the board stopped taking the image at byte {off}")
            return


def serve(sock, data):
    while True:
        try:
            p, who = sock.recvfrom(1500)
        except ConnectionResetError:
            continue
        except OSError:
            return
        f = [x.decode("ascii", "replace") for x in p[2:].split(b"\0")]
        if p[:2] != b"\0\1" or f[0] != NAME:
            sock.sendto(struct.pack("!HH", 5, 1) + b"no such file\0", who)
            continue
        opts = {k.lower(): v for k, v in zip(f[2::2], f[3::2])}
        threading.Thread(target=send, args=(who, opts, data), daemon=True).start()


def board(text, until, secs):
    """Type one line at the board through its open console, and return what it said. Ends this program if it did not."""
    r = subprocess.run([sys.executable, os.path.join(ROOT, "scripts", "board_console.py"), "send", text,
                        "--until", until, "--timeout", str(secs)], capture_output=True, text=True, errors="replace")
    if r.returncode:
        print((r.stdout + r.stderr).strip()[-1500:])
        sys.exit(f"netboot: `{text}` did not reach `{until}` in {secs} s")
    return r.stdout


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--image", default=IMAGE)
    ap.add_argument("--address", help="this PC's address on the board's network, when the guess is wrong")
    ap.add_argument("--at-prompt", action="store_true", help="U-Boot is already stopped at its prompt")
    a = ap.parse_args()
    data = open(a.image, "rb").read()
    address = a.address
    if not address:
        # Which of this PC's addresses faces the network. Connecting a UDP socket sends nothing.
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as u:
            u.connect(("192.0.2.1", 9))
            address = u.getsockname()[0]
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        sock.bind((address, 69))
    except OSError as e:
        sys.exit(f"netboot: cannot serve on {address} port 69 ({e}) - is another TFTP server running?")
    threading.Thread(target=serve, args=(sock, data), daemon=True).start()
    print(f"netboot: {os.path.relpath(a.image, ROOT)}, {len(data)} bytes, from {address}")

    if not a.at_prompt:
        board("reboot now", "Hit any key", 60)
        board("", "StarFive #", 5)
    board("setenv autoload no", "StarFive #", 10)
    board("dhcp", "bound to address", 60)
    board(f"setenv serverip {address}", "StarFive #", 10)
    said = board("tftpboot ${kernel_addr_r} " + NAME, "Bytes transferred", 120)
    if f"Bytes transferred = {len(data)} " not in said:
        sys.exit("netboot: the board did not take the whole image")
    print("netboot: the board has it, starting")
    board("load mmc 0:3 ${fdt_addr_r} " + DTB, "bytes read", 20)
    out = board("booti ${kernel_addr_r} - ${fdt_addr_r}", "gsh>", 120)
    print(next((l.strip() for l in out.splitlines() if "GodspeedOS" in l), "netboot: gsh> reached"))


if __name__ == "__main__":
    main()
