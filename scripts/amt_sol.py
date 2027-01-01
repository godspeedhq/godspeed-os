#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Serial-over-LAN client for an Intel AMT machine (port 16994, not encrypted, digest login).

    python scripts\\amt_sol.py <address>

To let `board_console.py send` type on it too, open it there instead: `--port amt:<address>`.

Asks for the password and never shows, stores or logs it. What the machine prints goes to the screen and to
build/amt_output.log, which is wiped at each start. Typed keys go to the machine; Ctrl+] ends it. A restart of the
machine can drop the session, so it is opened again by itself, for up to three minutes. A refused login is not retried.
"""
import argparse, getpass, hashlib, os, pathlib, socket, struct, sys, time

URI, NC = "/RedirectionService", "00000002"
md5 = lambda s: hashlib.md5(s.encode("latin1")).hexdigest()


class Dropped(Exception):
    """The session ended without being asked to."""


class Link:
    def __init__(self, host, port):
        self.s = socket.create_connection((host, port), 8); self.s.settimeout(15); self.b = b""; self.seq = 0; self.alive = time.time()

    def need(self, n):
        while len(self.b) < n:
            d = self.s.recv(4096)
            if not d: raise Dropped("the machine closed the connection")
            self.b += d

    def take(self, n):
        self.need(n); r, self.b = self.b[:n], self.b[n:]; return r

    def auth(self, kind, items):
        body = b"".join(bytes([len(i)]) + i.encode("latin1") for i in items)
        self.s.sendall(bytes([0x13, 0, 0, 0, kind]) + struct.pack("<I", len(body)) + body)
        h = self.take(9)
        if h[0] != 0x14: raise SystemExit(f"amt: unexpected login answer {h.hex(' ')}")
        return h[1], self.take(struct.unpack("<I", h[5:9])[0])


def strings(b):
    out = []
    while b: out.append(b[1:1 + b[0]].decode("latin1")); b = b[1 + b[0]:]
    return out


def login(l, user, password):
    l.s.sendall(b"\x10\0\0\0SOL ")
    h = l.take(13)
    if h[0] != 0x11 or h[1]: raise Dropped(f"it refused a SOL session (status {h[1]}): is SOL enabled in MEBx, or in use?")
    l.take(h[12])                                     # the maker's own bytes, if any
    l.s.sendall(b"\x13" + bytes(8)); h = l.take(9)
    kinds = l.take(struct.unpack("<I", h[5:9])[0])
    kind = 4 if 4 in kinds else 3 if 3 in kinds else None
    if kind is None: raise SystemExit("amt: it offers no digest login, and this will not send the password in the clear")
    _, b = l.auth(kind, [user, "", "", URI, "", "", ""] + ([""] if kind == 4 else []))
    got = strings(b) + [""]
    realm, nonce, qop = got[0], got[1], got[2] if kind == 4 else ""
    cnonce = os.urandom(16).hex()
    mid = f"{NC}:{cnonce}:{qop}:" if kind == 4 else ""
    answer = md5(f"{md5(f'{user}:{realm}:{password}')}:{nonce}:{mid}{md5('POST:' + URI)}")
    status, _ = l.auth(kind, [user, realm, nonce, URI, cnonce, NC, answer] + ([qop] if kind == 4 else []))
    if status: raise SystemExit(f"amt: login refused (status {status}). Tried once only.")


def start(l):
    l.s.sendall(struct.pack("<B3xIHHHHHHI", 0x20, 0, 1000, 100, 0, 10000, 0, 5000, 0))
    h = l.take(23)
    if h[0] != 0x21 or h[1]: raise Dropped(f"SOL did not start (status {h[1]})")


def poll(l, wait=0.05):
    """What the machine has written since the last call, and its power state if it said: (bytes, True, False or None)."""
    l.s.settimeout(wait)
    try:
        d = l.s.recv(4096)
        if not d: raise Dropped("the machine closed the session")
        l.b += d; l.alive = time.time()
    except socket.timeout:
        if time.time() - l.alive > 30: raise Dropped("silent for 30 s, not even a heartbeat")
    out, on = b"", None
    l.s.settimeout(5)
    while l.b:
        t = l.b[0]
        n = {0x2A: 10, 0x29: 10, 0x2B: 8, 0x24: 8, 0x25: 8, 0x23: 8}.get(t)
        if out and t not in (0x2A, 0x29, 0x2B, 0x24): break    # hand over the text first; the rest is read next time
        if n is None: raise Dropped(f"unknown message {l.b[:16].hex(' ')}")
        if t == 0x2A:
            if len(l.b) < 10: break
            n += struct.unpack("<H", l.b[8:10])[0]
        if len(l.b) < n: break
        m, l.b = l.b[:n], l.b[n:]
        if t == 0x2A: out += m[10:]
        elif t in (0x2B, 0x24): l.s.sendall(m)
        elif t == 0x23: raise Dropped("the machine ended the session")
        elif t == 0x29: on = bool(m[9] & 4)
    return out, on


def send(l, data):
    l.s.settimeout(5)
    l.s.sendall(struct.pack("<B3xIH", 0x28, l.seq, len(data)) + data); l.seq += 1


def session(l, log, keys):
    said = None
    while True:
        while keys and keys.kbhit():
            c = keys.getwch()
            if c == "\x1d":
                l.s.sendall(b"\x22" + bytes(7)); l.s.close(); print("\namt: closed"); return
            if c in "\x00\xe0": c = {"H": "\x1b[A", "P": "\x1b[B", "M": "\x1b[C", "K": "\x1b[D"}.get(keys.getwch(), "")
            if c.encode("latin1", "ignore"): send(l, c.encode("latin1", "ignore"))
        out, on = poll(l)
        if out: log.write(out); sys.stdout.write(out.decode("latin1")); sys.stdout.flush()
        if on is not None and on != said: said = on; print(f"\namt: the machine is {'on' if on else 'OFF'}", flush=True)


CIM = "http://schemas.dmtf.org/wbem/wscim/1/cim-schema/2/"
ANYONE = "http://schemas.xmlsoap.org/ws/2004/08/addressing/role/anonymous"
RESTART = """<?xml version="1.0" encoding="UTF-8"?>
<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:a="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:w="http://schemas.dmtf.org/wbem/wsman/1/wsman.xsd" xmlns:n="{cim}CIM_PowerManagementService">
<s:Header><a:Action s:mustUnderstand="true">{cim}CIM_PowerManagementService/RequestPowerStateChange</a:Action>
<a:To s:mustUnderstand="true">{to}</a:To><w:ResourceURI s:mustUnderstand="true">{cim}CIM_PowerManagementService</w:ResourceURI>
<a:MessageID s:mustUnderstand="true">uuid:{id}</a:MessageID><a:ReplyTo><a:Address>{anyone}</a:Address></a:ReplyTo>
<w:SelectorSet><w:Selector Name="Name">Intel(r) AMT Power Management Service</w:Selector></w:SelectorSet></s:Header>
<s:Body><n:RequestPowerStateChange_INPUT><n:PowerState>{state}</n:PowerState><n:ManagedElement><a:Address>{anyone}</a:Address>
<a:ReferenceParameters><w:ResourceURI>{cim}CIM_ComputerSystem</w:ResourceURI>
<w:SelectorSet><w:Selector Name="Name">ManagedSystem</w:Selector></w:SelectorSet></a:ReferenceParameters></n:ManagedElement>
</n:RequestPowerStateChange_INPUT></s:Body></s:Envelope>"""


def restart(host, user, password, port=16992):
    """Reset the machine, whatever it is doing: a kernel that has crashed cannot be asked to. Returns None, or why not.

    Intel's reference for CIM_PowerManagementService: 10 is a reset and 5 is off and on, both "always supported". The X201 (AMT 6.1) refused 5."""
    why = None
    for state in (10, 5):
        why = _power(host, user, password, port, state)
        if why is None:
            return None
    return why


def _power(host, user, password, port, state):
    """Ask for one power state. Returns None, or why not.

    One WS-Management request with a digest login. The names and the numbers are Intel's, as `sdague/amt` (Apache-2.0) sends them."""
    import re, urllib.error, urllib.request, uuid
    to = f"http://{host}:{port}/wsman"
    keys = urllib.request.HTTPPasswordMgrWithDefaultRealm()
    keys.add_password(None, to, user, password)
    web = urllib.request.build_opener(urllib.request.ProxyHandler({}), urllib.request.HTTPDigestAuthHandler(keys))
    body = RESTART.format(state=state, cim=CIM, to=to, id=uuid.uuid4(), anyone=ANYONE).encode()
    ask = urllib.request.Request(to, body, {"Content-Type": "application/soap+xml;charset=UTF-8"})
    try:
        with web.open(ask, timeout=10) as r:
            said = re.search(rb"ReturnValue>(\d+)<", r.read(65536))
    except urllib.error.HTTPError as e:
        return f"the machine's AMT answered {e.code} {e.reason}"
    except (OSError, ValueError) as e:
        return f"the machine's AMT did not answer: {e}"
    if said is None:
        return "the machine's AMT gave an answer without a result"
    return None if said[1] == b"0" else f"the machine's AMT refused it (result {said[1].decode()})"


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("host"); p.add_argument("--port", type=int, default=16994); p.add_argument("--user", default="admin")
    a = p.parse_args()
    password = getpass.getpass(f"AMT password for {a.user}@{a.host}: ")
    log = open(pathlib.Path(__file__).resolve().parent.parent / "build" / "amt_output.log", "wb", buffering=0)
    try: import msvcrt; keys = msvcrt if sys.stdin.isatty() else None
    except ImportError: keys = None
    lost = l = None
    while True:
        try:
            l = Link(a.host, a.port); login(l, a.user, password); start(l)
            print("amt: connected; Ctrl+] ends it", flush=True); lost = None
            return session(l, log, keys)
        except (Dropped, OSError) as why:
            if l: l.s.close()                         # it takes one session at a time
            if lost is None: lost = time.time(); print(f"\namt: {why} - trying again for up to 3 minutes", flush=True)
            if time.time() - lost > 180: raise SystemExit("amt: gave up")
            for _ in range(20):
                if keys and keys.kbhit() and keys.getwch() == "\x1d": raise SystemExit("amt: closed")
                time.sleep(0.1)


if __name__ == "__main__":
    main()
