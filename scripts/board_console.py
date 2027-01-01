#!/usr/bin/env python3
"""The serial console of a board under test: one program holds the port, logs it, and takes typing from two places.

A serial port has one owner. A terminal program that owns it can log, but nothing else can type. This owns the port
instead, and:

  - shows the board's output in its window, and sends what the operator types there;
  - writes the output to a log, each line stamped `[2026-12-26 22:24:45.664] `. One file, emptied each time
    this is opened and as long as the session makes it;
  - takes commands from a second program on this PC (`send`), and marks each one in the log.

    py scripts/board_console.py open                         # COM5, build/serial_output.log
    py scripts/board_console.py --name t630 open         # a second board beside it: its own window, and build/serial_output-t630.log
    py scripts/board_console.py open --port tcp:127.0.0.1:5555   # a QEMU `-serial tcp:...,server=on`
    py scripts/board_console.py open --port amt:<address>    # a machine with Intel AMT; asks for its password
    py scripts/board_console.py status
    py scripts/board_console.py send "drives check" --until "check: ok" --timeout 60
    py scripts/board_console.py key q
    py scripts/board_console.py put driver-0.1.0.gsp         # onto the board's disk, with no network

F10 or Ctrl+] in the window closes it, and so does `py scripts/board_console.py close` from any other. Every other
key goes to the board, Ctrl+C included.

What `send` refuses. A line that erases a disk, turns the machine off or resets it, removes a system file, or names
the WiFi keys is refused, unless the window was opened with `--allow-danger`. This guards against a mistake, not an
attacker: a script the board runs can still contain any of them. A line is also refused while the operator has one
half typed, because the two would join. `send` takes no `$`, no backslash, no bare yes or no, and no relative path
to a command that removes or replaces: this program cannot know what they would mean on the board.

Who may send. The listener is on 127.0.0.1 and wants a random token, new at each start, from
`build/board_console/`, which no other ordinary account may read. Without it a web page open on this PC could post a line to the port.

`put` types `download serial` for the operator and sends the file as short lines, each with a checksum and each answered
before the next (utilities/65_download.md). It is refused where `send` would be.

`send` exits 0 when the text was seen, 2 when refused, 3 on the timeout, 4 on a kernel panic.
"""
import argparse
import base64
import codecs
import collections
import datetime
import getpass
import hmac
import importlib
import json
import os
import queue
import re
import secrets
import socket
import sys
import threading
import time
import zlib

import amt_sol

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
STATE = os.path.join(ROOT, "build", "board_console", "state.json")
LOG = os.path.join(ROOT, "build", "serial_output.log")
QUIT = "\x1d"  # Ctrl+]
LINE_MAX = 512
KEYS = {"q": b"q", "enter": b"\r", "esc": b"\x1b", "ctrl-c": b"\x03", "pgup": b"\x1b[5~", "pgdn": b"\x1b[6~",
        "up": b"\x1b[A", "down": b"\x1b[B", "home": b"\x1b[H", "end": b"\x1b[F"}
# They bring back a line typed before, by anybody, which the check of a sent line never sees.
RECALLS = ("up", "down")

# The commands that change or remove a file they are given.
CHANGES = r"\b(delete|move|rename|write|copy|edit|fmt|seal)"
DANGER = [
    (r"\bdrives\s+(flash|reset|godspeed)\b", "it erases a disk"),
    (r"\b(reboot|shutdown)\b", "it stops the machine"),
    (r"^(?!\s*(read|dir|tree|find|count)\s[^|;]*$).*/system\b", "it could change system files"),
    (r"\.\.", "it names a path by `..`"),
    (r"\bcd\b", "it moves the operator's prompt"),
    (CHANGES + r"\b.*[\s,]/([\s,;|]|$)", "it names the whole disk"),
    (CHANGES + r"\s+(?!(append|prepend)\s+/)[^/\s]", "it names a file by a relative path"),
    (CHANGES + r"\b.*,\s*[^/\s]", "it names a file by a relative path"),
    (r"\b(copy|move|rename)\s+\S+\s+[^/\s]", "it names a file by a relative path"),
    (r"^\s*(y|yes|n|no)\s*$", "it answers a question that may be the operator's"),
    (r"wifi[./]keys", "it names the WiFi keys"),
]


LONE_ESC_S = 1.0    # how long nothing is sent after an Esc by itself


def refusal(line):
    """Why this line may not be sent, or None."""
    if len(line) > LINE_MAX:
        return f"the line is over {LINE_MAX} characters"
    if any(ord(c) < 32 or ord(c) > 126 for c in line):
        return "only plain printable characters may be sent"
    if "$" in line or "\\" in line:
        return "what a `$` or a backslash becomes is only known on the board; put it in a script"
    # The shell reads `drives 'flash'` as `drives flash`, and a closing quote ends a word there, so the line is looked
    # at with its quotes gone and again with each one a space.
    readings = [line.replace("'", by).replace('"', by) for by in ("", " ")]
    # `//system` and `/./system` are `/system` on the board.
    readings = [re.sub(r"/+", "/", re.sub(r"(/\.)+(?=[/\s,;|]|$)", "/", reading)) for reading in readings]
    for pattern, why in DANGER:
        if any(re.search(pattern, reading, re.IGNORECASE) for reading in readings):
            return f"{why}; open the window with --allow-danger to permit it"
    return None


class Unasked:
    """What the board printed, without the questions a terminal would answer.

    The answer to one arrives as if it had been typed, and would be sent to the board. A board asks none on purpose: a log line
    that begins with `c` after half a sequence is one, `ESC [` and then `c`, and 40 bytes came back (`backlog/fixed/264`).
    """
    ASKS = re.compile(r"\x1b(?:\[[0-9;:<=>?]*[ -/]*([cnx])|\[[0-9;:<=>?]*\$p|\[>[0-9]*q|Z)|\x05")
    PART = re.compile(r"\x1b(?:\[[0-9;:<=>?]*[ -/]*)?$")

    def __init__(self):
        self.held = ""

    def feed(self, text):
        text = self.held + text
        part = self.PART.search(text)
        # Half of one waits for the rest. One that never ends is not waited for: 64 is longer than any of these.
        cut = part.start() if part and len(text) - part.start() < 64 else len(text)
        self.held = text[cut:]
        # The letter is kept: it is the first of the line that ended the sequence.
        return self.ASKS.sub(lambda m: m.group(1) or "", text[:cut])


class Cleaner:
    """Drops escape sequences and control bytes from a stream, whatever the chunks it arrives in."""

    def __init__(self):
        self.state = 0  # 0 text, 1 after ESC, 2 inside a CSI sequence

    def feed(self, data):
        out = bytearray()
        for b in data:
            if self.state == 1:
                self.state = 2 if b == 0x5B else 0
            elif self.state == 2:
                if 0x40 <= b <= 0x7E:
                    self.state = 0
            elif b == 0x1B:
                self.state = 1
            elif b in (0x09, 0x0A) or (b >= 0x20 and b != 0x7F):
                out.append(b)
        return bytes(out)


class Log:
    """The log file: one session, however long, and never the reason a byte from the board is lost.

    Opened for each write, so emptying it in an editor while this runs is safe. Another program can hold the file for
    a moment (an editor, a virus scanner) and the write is then refused: what was to be written waits here and goes
    in the next one.
    """

    WAITING_MAX = 8 << 20

    def __init__(self, path, say=lambda text: None):
        self.path, self.say = path, say
        self.empty_first = True   # a session starts with an empty file
        self.clean = Cleaner()
        self.at_start = True
        self.waiting = bytearray()
        self.lost = 0
        self.refused_since = None
        self.told = False
        self.retry_at = 0.0

    def write(self, data):
        text = self.clean.feed(data)
        if text:
            self._add(text)
        self.flush()

    def mark(self, note):
        lead = b"" if self.at_start else b"\n"
        self._add(lead + f"## board_console: {note}\n".encode("ascii", "replace"))
        self.flush()

    def _add(self, text):
        stamp = datetime.datetime.now().strftime("[%Y-%m-%d %H:%M:%S.%f")[:-3].encode() + b"] "
        out = bytearray()
        for b in text:
            if self.at_start:
                out += stamp
                self.at_start = False
            if b == 0x0A:
                out += b"\r\n"
                self.at_start = True
            else:
                out.append(b)
        if len(self.waiting) + len(out) > self.WAITING_MAX:
            self.lost += len(out)
        else:
            self.waiting += out

    def flush(self, now_please=False):
        if not self.waiting or (time.monotonic() < self.retry_at and not now_please):
            return
        try:
            if self.empty_first and os.path.exists(self.path):
                os.truncate(self.path, 0)
            self.empty_first = False
            with open(self.path, "ab", buffering=0) as f:
                # One unbuffered write: what it took is taken off, so a failure repeats and drops nothing.
                del self.waiting[:f.write(self.waiting)]
        except OSError as e:
            now = time.monotonic()
            self.retry_at = now + 0.25   # the port is read by this thread too
            self.refused_since = self.refused_since or now
            if now - self.refused_since > 5 and not self.told:
                self.told = True
                self.say(f"cannot write the log: {e} - keeping the output and trying again")
            return
        self.retry_at = 0.0
        if self.told:
            self.say(f"the log is written again; {self.lost} byte(s) lost" if self.lost else "the log is written again")
        if self.lost:
            lost, self.lost = self.lost, 0
            self.mark(f"{lost} byte(s) not logged: the file could not be written")
        self.refused_since, self.told = None, False

    def close(self):
        end = time.monotonic() + 2
        while self.waiting and time.monotonic() < end:
            self.flush(now_please=True)
            time.sleep(0.05)


class TcpPort:
    """A QEMU serial port served over TCP."""

    def __init__(self, host, port):
        self.sock = socket.create_connection((host, port), timeout=5)

    def read(self):
        self.sock.settimeout(0.01)
        try:
            data = self.sock.recv(4096)
        except (TimeoutError, BlockingIOError):
            return b""
        if not data:
            raise OSError("the other end closed the connection")
        return data

    def write(self, data):
        self.sock.settimeout(5)
        self.sock.sendall(data)

    def close(self):
        self.sock.close()


class AmtPort:
    """The serial port of a machine with Intel AMT, over the network (Serial-over-LAN, `amt_sol.py`)."""

    password = None      # asked for once, in `cmd_open`, and kept only here
    refused = False      # a refused login is not tried again: it would be the same wrong password each second

    def __init__(self, host):
        if AmtPort.refused:
            raise OSError("the login was refused - close this and open it again to retype the password")
        self.link = amt_sol.Link(host, 16994)
        try:
            amt_sol.login(self.link, "admin", AmtPort.password)
            amt_sol.start(self.link)
        except SystemExit as e:
            AmtPort.refused = True
            self.link.s.close()
            raise OSError(str(e)) from None
        except (amt_sol.Dropped, OSError) as e:
            self.link.s.close()
            raise OSError(str(e)) from None

    def read(self):
        try:
            return amt_sol.poll(self.link, 0.01)[0]
        except amt_sol.Dropped as e:
            raise OSError(str(e)) from None

    def write(self, data):
        amt_sol.send(self.link, data)

    def close(self):
        try:
            self.link.s.sendall(b"\x22" + bytes(7))      # it takes one session at a time, so end this one
        except OSError:
            pass
        self.link.s.close()


class ComPort:
    """A Windows serial port, 115200 8N1, no flow control, DTR and RTS on."""

    def __init__(self, name):
        import ctypes
        from ctypes import wintypes as w
        self.ct, self.w = ctypes, w
        k = self.k = ctypes.WinDLL("kernel32", use_last_error=True)
        k.CreateFileW.restype = w.HANDLE
        k.CreateFileW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID, w.DWORD, w.DWORD, w.HANDLE]
        for fn in ("ReadFile", "WriteFile"):
            getattr(k, fn).argtypes = [w.HANDLE, w.LPVOID, w.DWORD, ctypes.POINTER(w.DWORD), w.LPVOID]
        for fn in ("SetCommState", "SetCommTimeouts"):
            getattr(k, fn).argtypes = [w.HANDLE, w.LPVOID]
        k.CloseHandle.argtypes = [w.HANDLE]
        self.h = k.CreateFileW("\\\\.\\" + name, 0xC0000000, 0, None, 3, 0, None)
        if self.h == w.HANDLE(-1).value:
            self.h = None
            err = ctypes.get_last_error()
            if err == 5:
                raise OSError(f"{name} is in use by another program (close Tera Term)")
            raise OSError(f"{name}: {ctypes.FormatError(err).strip()}")
        try:
            # 9600 FIRST, THEN 115200, as Tera Term does it. A CH340 adapter here refuses 115200 ("a device attached to the
            # system is not functioning") unless 9600 was set just before: the same order gave the same answers three times
            # running, 2026-12-28. Tried again, since one refusal can leave it refusing the next.
            slow, fast = self.dcb(), self.dcb()
            slow.baud = 9600
            for _ in range(4):
                k.SetCommState(self.h, ctypes.byref(slow))
                done = k.SetCommState(self.h, ctypes.byref(fast))
                if done:
                    break
            self._check(done, "SetCommState")
            # Return at once with whatever is there, or after 10 ms with nothing.
            limits = (w.DWORD * 5)(0xFFFFFFFF, 0xFFFFFFFF, 10, 0, 1000)
            self._check(k.SetCommTimeouts(self.h, ctypes.byref(limits)), "SetCommTimeouts")
        except OSError:
            self.close()
            raise

    @staticmethod
    def dcb():
        import ctypes
        from ctypes import wintypes as w

        class DCB(ctypes.Structure):
            _fields_ = [("size", w.DWORD), ("baud", w.DWORD), ("flags", w.DWORD), ("reserved", w.WORD),
                        ("xon_lim", w.WORD), ("xoff_lim", w.WORD), ("bits", w.BYTE), ("parity", w.BYTE),
                        ("stop", w.BYTE), ("chars", ctypes.c_char * 5), ("reserved1", w.WORD)]

        d = DCB(size=ctypes.sizeof(DCB))
        k = ctypes.WinDLL("kernel32", use_last_error=True)
        k.BuildCommDCBW.argtypes = [w.LPCWSTR, w.LPVOID]
        if not k.BuildCommDCBW("baud=115200 parity=N data=8 stop=1 dtr=on rts=on", ctypes.byref(d)):
            raise OSError("BuildCommDCB refused the settings")
        return d

    def _check(self, ok, what):
        if not ok:
            raise OSError(f"{what}: {self.ct.FormatError(self.ct.get_last_error()).strip()}")

    def read(self):
        buf, n = self.ct.create_string_buffer(4096), self.w.DWORD(0)
        self._check(self.k.ReadFile(self.h, buf, 4096, self.ct.byref(n), None), "read")
        return buf.raw[:n.value]

    def write(self, data):
        n = self.w.DWORD(0)
        self._check(self.k.WriteFile(self.h, data, len(data), self.ct.byref(n), None), "write")
        if n.value != len(data):
            raise OSError("the port took no more bytes")

    def close(self):
        if self.h is not None:
            self.k.CloseHandle(self.h)
            self.h = None


def open_port(spec):
    if spec.startswith("tcp:"):
        _, host, port = spec.split(":")
        return TcpPort(host, int(port))
    if spec.startswith("amt:"):
        return AmtPort(spec[4:])
    return ComPort(spec)


class Console:
    def __init__(self, args):
        self.args = args
        self.log = Log(args.log, self.say)
        self.lock = threading.Lock()
        self.tx = collections.deque()      # one byte each, or a ("mark", note)
        self.after_esc = False             # an Esc was the last thing sent: `[A` after it would be the Up key
        self.half_typed = False            # the operator has touched the line since the last Enter
        self.listeners = []
        self.up = False
        self.last_rx = None
        self.stop = threading.Event()
        self.screen = queue.Queue(maxsize=4000)

    def say(self, text):
        self.show(f"\r\n[board_console] {text}\r\n".encode())

    def show(self, data):
        # Selecting text in a Windows console stops its output. The port must not stop with it, so the screen
        # has its own thread, and falls behind by dropping. The log never drops.
        try:
            self.screen.put_nowait(data)
        except queue.Full:
            pass

    def run_screen(self):
        # Decoded here, not written as bytes: Python's console writer never returns from a write that ends part
        # way through a UTF-8 character, and a board prints raw bytes.
        text = codecs.getincrementaldecoder("utf-8")("replace")
        asked = Unasked()
        while True:
            sys.stdout.write(asked.feed(text.decode(self.screen.get())))
            sys.stdout.flush()

    def run_port(self):
        told = None
        while not self.stop.is_set():
            # A USB serial adapter that has stopped holds the call that sets its speed, for as long as it is plugged in.
            slow = threading.Timer(3, self.say, (f"{self.args.port} is there and does not answer: unplug the serial "
                                                 "adapter and plug it in again",))
            slow.daemon = True
            slow.start()
            try:
                port = open_port(self.args.port)
            except OSError as e:
                if str(e) != told:
                    told = str(e)
                    self.say(f"cannot open {self.args.port}: {e} - trying again each second")
                self.stop.wait(1)
                continue
            finally:
                slow.cancel()
            told = None
            self.up = True
            self.log.mark(f"{self.args.port} open")
            self.say(f"{self.args.port} open, logging to {self.args.log}. F10 or Ctrl+] closes it.")
            try:
                self.pump(port)
            except OSError as e:
                with self.lock:
                    lost = sum(1 for item in self.tx if isinstance(item, int))
                    self.tx.clear()
                note = f"{self.args.port} lost: {e}" + (f"; {lost} typed byte(s) not sent" if lost else "")
                self.log.mark(note)
                self.say(note)
            finally:
                self.up = False
                port.close()
            self.stop.wait(1)

    def pump(self, port):
        next_tx = 0.0
        while not self.stop.is_set():
            data = port.read()
            if data:
                self.last_rx = time.monotonic()
                self.log.write(data)
                self.show(data)
                with self.lock:
                    for q in self.listeners:
                        q.put(data)
            else:
                self.log.flush()
            if time.monotonic() < next_tx:
                continue
            with self.lock:
                item = self.tx.popleft() if self.tx else None
            if isinstance(item, tuple):
                self.log.mark(item[1])
                self.say(item[1])
            elif isinstance(item, bytes):
                # A line of `put`: shorter than what every board keeps, and nothing follows until it is answered.
                port.write(item)
                if item == KEYS["esc"]:
                    # The board waits a moment to see whether an Esc begins a longer key, and would take the next character with it.
                    next_tx = time.monotonic() + LONE_ESC_S
            elif item is not None:
                port.write(bytes([item]))
                next_tx = time.monotonic() + self.args.pace / 1000

    def operator(self, data):
        with self.lock:
            for b in data:
                # Any other key may leave something on the line: a letter, Tab, an arrow that recalls one.
                # Backspace is not counted back to empty, because this cannot see what is there.
                self.half_typed = b not in (0x0D, 0x03)
            # An Esc by itself goes as one item, which `pump` leaves a pause after.
            self.tx.extend([data] if data == KEYS["esc"] else data)

    def run_keyboard(self):
        """Read keys until F10, Ctrl+], or `close`."""
        import msvcrt
        special = {"H": b"\x1b[A", "P": b"\x1b[B", "M": b"\x1b[C", "K": b"\x1b[D", "G": b"\x1b[H", "O": b"\x1b[F",
                   "I": b"\x1b[5~", "Q": b"\x1b[6~", "S": b"\x1b[3~"}
        while not self.stop.is_set():
            # Asked before it is read, so `close` from another window is not held up by a key nobody presses.
            if not msvcrt.kbhit():
                time.sleep(0.01)
                continue
            c = msvcrt.getwch()
            if c == QUIT:
                return
            if c in ("\x00", "\xe0"):
                name = msvcrt.getwch()
                if name == "D":  # F10
                    return
                seq = special.get(name)
                if seq:
                    self.operator(seq)
                continue
            self.operator(c.encode("utf-8", "ignore"))

    def serve(self, listener, token):
        while True:
            try:
                conn, _ = listener.accept()
            except OSError:
                return
            threading.Thread(target=self.client, args=(conn, token), daemon=True).start()

    def feed(self, f):
        """The lines of a `put`, sent as they come. One that is not a line of a file is not sent."""
        try:
            while line := f.readline(LINE_MAX):
                if not re.fullmatch(rb"\d{1,20} [A-Za-z0-9+/=]{4,128} [0-9a-f]{8}\n", line):
                    return
                with self.lock:
                    self.tx.append(line[:-1] + b"\r")
        except (OSError, ValueError):
            pass

    def client(self, conn, token):
        q = None
        try:
            conn.settimeout(5)
            f = conn.makefile("rb")
            try:
                req = json.loads(f.readline(8192))
                good = hmac.compare_digest(str(req["token"]).encode(), token.encode())
            except (ValueError, KeyError, TypeError):
                return
            if not good:
                return

            def answer(**kv):
                conn.sendall(json.dumps(kv).encode() + b"\n")

            if req.get("op") == "status":
                quiet = None if self.last_rx is None else round(time.monotonic() - self.last_rx, 1)
                answer(ok=True, port=self.args.port, open=self.up, log=self.args.log, quiet_secs=quiet,
                       allow_danger=self.args.allow_danger, operator_half_typed=self.half_typed)
                return
            if req.get("op") == "close":
                answer(ok=True)
                self.stop.set()
                return
            if req.get("op") == "restart":
                if not self.args.port.startswith("amt:"):
                    return answer(ok=False, why="only a machine with Intel AMT can be restarted from here")
                if not self.args.allow_danger:
                    return answer(ok=False, why="the window was not opened with --allow-danger")
                self.say("asked to switch the machine off and on")
                # Read again from the file, so a mended one is used without opening this window, and typing the password, again.
                why = importlib.reload(amt_sol).restart(self.args.port[4:], "admin", AmtPort.password)
                return answer(ok=why is None, why=why)
            if req.get("op") == "key":
                name = req.get("text")
                if name not in KEYS:
                    return answer(ok=False, why=f"the keys are {', '.join(KEYS)}")
                data, note, why = KEYS[name], f"sent key {name}", None
                if name in RECALLS and not self.args.allow_danger:
                    why = "it can put an earlier command on the line, which Enter would run unchecked; open the window with --allow-danger to permit it"
            elif req.get("op") == "send":
                line = str(req.get("text", ""))
                data, note = line.encode("ascii", "ignore") + b"\r", f"sent: {line}"
                why = None if self.args.allow_danger else refusal(line)
                if self.args.allow_danger and (len(line) > LINE_MAX or not line.isprintable() or not line.isascii()):
                    why = "only plain printable characters may be sent"
            else:
                return answer(ok=False, why="unknown request")
            q = queue.Queue()
            with self.lock:
                if why is None and not self.up:
                    why = f"{self.args.port} is not open"
                if why is None and self.half_typed and data.endswith(b"\r"):
                    why = "the operator has a line half typed"
                if why is None and self.after_esc and data[:1] in (b"[", b"O") and not self.args.allow_danger:
                    why = "an Esc was the last thing sent, and the board would take the two together as one key"
                if why is None and self.after_esc and req["op"] == "send" and not self.args.allow_danger:
                    # Should the pause after an Esc ever be too short, the board would lose the first character.
                    why = refusal(line[1:])
                if why is None:
                    self.after_esc = data == KEYS["esc"]
                    self.listeners.append(q)
                    self.tx.append(("mark", note))
                    self.tx.extend([data] if self.after_esc else data)
            if why:
                shown = note.encode("ascii", "replace").decode()[:120]
                if req["op"] == "send":
                    self.say(f"refused ({shown}): {why}")
                return answer(ok=False, why=why)
            answer(ok=True)
            if req.get("feed"):
                threading.Thread(target=self.feed, args=(f,), daemon=True).start()
            conn.settimeout(5)
            while not self.stop.is_set():
                try:
                    conn.sendall(q.get(timeout=1))
                except queue.Empty:
                    # A client that has gone is only seen by looking.
                    conn.setblocking(False)
                    try:
                        if conn.recv(1) == b"":
                            return
                    except BlockingIOError:
                        pass
                    conn.settimeout(5)
        except OSError:
            pass
        finally:
            with self.lock:
                if q in self.listeners:
                    self.listeners.remove(q)
            conn.close()


def windows_console():
    """Escape sequences on, and Ctrl+C a key like any other. Returns what puts it back."""
    import ctypes
    k = ctypes.windll.kernel32
    k.GetStdHandle.restype = ctypes.c_void_p
    saved = []
    for which, clear, add in ((-10, 0x1, 0), (-11, 0, 0x5)):
        h, mode = ctypes.c_void_p(k.GetStdHandle(which)), ctypes.c_uint32()
        if k.GetConsoleMode(h, ctypes.byref(mode)):
            saved.append((h, mode.value))
            k.SetConsoleMode(h, (mode.value & ~clear) | add)
    k.SetConsoleOutputCP(65001)
    sys.stdout.reconfigure(encoding="utf-8", errors="replace", newline="")
    return lambda: [k.SetConsoleMode(h, m) for h, m in saved]


def cmd_open(args):
    if ask({"op": "status"}) is not None:
        sys.exit("board_console: one is open already - `py scripts/board_console.py status`")
    if args.port.startswith("amt:"):
        AmtPort.password = getpass.getpass(f"AMT password for admin@{args.port[4:]}: ")
    con = Console(args)
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen(4)
    token = secrets.token_hex(16)
    home = os.path.dirname(STATE)
    if os.name == "nt" and sys.version_info < (3, 13):
        sys.exit("board_console: needs Python 3.13 or later, which can create a private folder")
    # Always a new folder: one already there may be another account's, or grant one something. A stranger's file in it
    # stops this here.
    try:
        os.remove(STATE)
    except FileNotFoundError:
        pass
    os.makedirs(os.path.dirname(home), exist_ok=True)
    try:
        if os.path.lexists(home):
            os.rmdir(home)
        os.mkdir(home, 0o700)
    except OSError as e:
        sys.exit(f"board_console: cannot start {home} afresh: {e}")
    if os.name == "nt":
        # `os.mkdir` with 0o700 makes the folder private as it is created, from Python 3.13 on; an older one ignores the
        # mode. This then leaves only this user named. Windows itself and its administrators can still read it.
        import subprocess
        who = f"{os.environ['USERDOMAIN']}\\{os.environ['USERNAME']}"
        r = subprocess.run(["icacls", home, "/inheritance:r", "/grant:r", f"{who}:(OI)(CI)F"], capture_output=True, text=True)
        if r.returncode:
            sys.exit(f"board_console: cannot make {home} private: {r.stderr.strip()}")
    with os.fdopen(os.open(STATE, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as f:
        json.dump({"port": listener.getsockname()[1], "token": token, "pid": os.getpid()}, f)
    restore = windows_console() if os.name == "nt" and not args.no_keyboard else (lambda: None)
    for target, a in ((con.run_screen, ()), (con.serve, (listener, token))):
        threading.Thread(target=target, args=a, daemon=True).start()
    port = threading.Thread(target=con.run_port, daemon=True)
    port.start()
    try:
        if args.no_keyboard:
            con.stop.wait()
        else:
            con.run_keyboard()
    except KeyboardInterrupt:
        pass
    finally:
        con.say("closing")
        con.stop.set()
        port.join(3)
        con.log.close()
        restore()
        listener.close()
        try:
            os.remove(STATE)
        except OSError:
            pass
        # The screen thread may be held by text selected in the window, and a normal exit would wait for it. The
        # log is closed after every write, so nothing is lost.
        os._exit(0)


def connect():
    try:
        with open(STATE) as f:
            state = json.load(f)
        return socket.create_connection(("127.0.0.1", state["port"]), timeout=5), state["token"]
    except (OSError, ValueError, KeyError):
        return None, None


def ask(req):
    """One question, its answer, and the connection closed. None when no console is open."""
    conn, token = connect()
    if conn is None:
        return None
    with conn:
        try:
            conn.settimeout(30)       # a machine's AMT has ten seconds for each of two answers
            conn.sendall(json.dumps(dict(req, token=token)).encode() + b"\n")
            return json.loads(conn.makefile("rb").readline())
        except (OSError, ValueError):
            return None


def cmd_status(_args):
    got = ask({"op": "status"})
    if got is None:
        sys.exit("board_console: no console is open")
    for key, value in got.items():
        if key != "ok":
            print(f"{key:20} {value}")


def cmd_close(_args):
    if ask({"op": "close"}) is None:
        sys.exit("board_console: no console is open")
    end = time.monotonic() + 10
    while os.path.exists(STATE):
        if time.monotonic() > end:
            sys.exit("board_console: it was told to close and has not")
        time.sleep(0.1)
    print("closed")


def found_at(text, want, after):
    """Where `want` is in `text`, or -1. On another drive the prompt names it, `gsh:HOLIDAY>`, and that is a prompt too."""
    if want.strip() == "gsh>" and (m := re.compile(r"gsh(:[^>\r\n]{1,13})?>").search(text, after)):
        return m.start()
    return text.find(want, after)


def cmd_send(args):
    sys.stdout.reconfigure(errors="replace")
    for u in args.until:
        if re.search(r"\\[\[\]().*+?|]|\.\*|[^|]\|[^|]", u):
            print(f"board_console: --until takes plain text, and `{u}` is looked for letter by letter. Give --until twice for either of two texts",
                  file=sys.stderr)
    conn, token = connect()
    if conn is None:
        sys.exit("board_console: no console is open")
    conn.sendall(json.dumps({"op": args.op, "text": args.text, "token": token}).encode() + b"\n")
    head = b""
    while not head.endswith(b"\n"):
        b = conn.recv(1)
        if not b:
            sys.exit("board_console: the console closed the connection")
        head += b
    got = json.loads(head)
    if not got["ok"]:
        print(f"refused: {got['why']}", file=sys.stderr)
        sys.exit(2)
    clean, text, shown, found = Cleaner(), "", 0, False
    end = time.monotonic() + args.timeout
    # With nothing to wait for, the output of the next `--timeout` seconds is the answer.
    while (left := end - time.monotonic()) > 0:
        conn.settimeout(left)
        try:
            data = conn.recv(4096)
        except TimeoutError:
            break
        if not data:
            print("\nboard_console: the console closed", file=sys.stderr)
            sys.exit(3)
        text += clean.feed(data).decode("utf-8", "replace")
        sys.stdout.write(text[shown:])
        sys.stdout.flush()
        shown = len(text)
        if "KERNEL PANIC" in text:
            sys.exit(4)
        # The board echoes the line, so what is waited for is looked for after it.
        after = text.find("\n")
        if after >= 0:
            seen = [i for u in args.until if (i := found_at(text, u, after)) >= 0]
            if seen and "\n" in text[min(seen):]:
                return
            if seen:
                # Seen, in a line still arriving: a moment for the rest. A prompt never ends its line.
                end = min(end, time.monotonic() + 1)
                found = True
    if args.until and not found:
        print(f"\nboard_console: not seen in {args.timeout} s: {' | '.join(args.until)}", file=sys.stderr)
        sys.exit(3)


def cmd_put(args):
    """Send a file: ask the board for it, then its lines, a few ahead of what the board says it has, going back when one is lost.

    20 KB through Intel AMT: 31 s one line at a time, 17 s with two on their way, 10 s with four, 6 s with eight."""
    sys.stdout.reconfigure(errors="replace")
    with open(args.file, "rb") as f:
        whole = f.read()
    # Packed where that is less to send. 4 KiB (2**12) is as far back as the board's unpacker reaches (`inflate.rs`).
    packer = zlib.compressobj(9, zlib.DEFLATED, -12)
    data = packer.compress(whole) + packer.flush()
    unpack = f" unpack {len(whole)}"
    if len(data) >= len(whole):
        data, unpack = whole, ""
    name = args.to or "/users/default/" + os.path.basename(args.file)
    if not whole:
        sys.exit("board_console: the file is empty")
    if not re.fullmatch(r"/[A-Za-z0-9._/-]+", name):
        sys.exit(f"board_console: name it with --to, by a full path of plain letters, digits and . _ - (it was {name}; Git Bash turns /a into C:/...)")
    conn, token = connect()
    if conn is None:
        sys.exit("board_console: no console is open")
    line = f"download serial {len(data)} to {name}{unpack}"
    conn.sendall(json.dumps({"op": "send", "text": line, "feed": True, "token": token}).encode() + b"\n")
    head = b""
    while not head.endswith(b"\n"):
        if not (b := conn.recv(1)):
            sys.exit("board_console: the console closed the connection")
        head += b
    got = json.loads(head)
    if not got["ok"]:
        print(f"refused: {got['why']}", file=sys.stderr)
        sys.exit(2)
    answers = re.compile(r"\+(\d+) of %d\b" % len(data))
    DISK = 3556   # the shell's `IO_CHUNK`
    clean, text, read, at, again, shown = Cleaner(), "", 0, -1, 0, 0.0
    start = heard = time.monotonic()
    sent, nxt, same = 0.0, 0, 0
    while True:
        conn.settimeout(0.02)
        try:
            more = conn.recv(4096)
            if not more:
                sys.exit("\nboard_console: the console closed")
            text += clean.feed(more).decode("utf-8", "replace")
        except TimeoutError:
            pass
        now = time.monotonic()
        done = re.search(r"saved \S+, \d+ bytes", text)
        failed = re.search(r"download: [^\n]+\n", text)
        if done or failed:
            print(f"\n{(done or failed).group(0).strip()} ({now - start:.0f} s, {again} line(s) sent again)")
            sys.exit(0 if done else 3)
        # Every answer in turn. One that says the same as the last answered a line it could not use, because the one
        # before it was lost: go back to there. An answer still arriving, its size not here yet, is read next time.
        for m in answers.finditer(text, read):
            read = m.end()
            new = int(m.group(1))
            if new > at:
                at, heard, same = new, now, 0
                nxt = max(nxt, at)
            elif new == at:
                same += 1
        if len(text) > 8000:
            cut = min(read, len(text) - 4000)
            text, read = text[cut:], read - cut
        if now - heard > 30:
            sys.exit("\nboard_console: the board " + ("does not answer" if at < 0 else "stopped answering"))
        if at < 0:
            continue
        # Gone back to once for each loss: the lines already on their way are answered the same way too, and are waited out.
        if nxt > at and ((same > 0 and now - sent > 0.25) or now - sent > args.resend):
            again += (nxt - at + 95) // 96
            nxt, same = at, 0
        conn.settimeout(5)
        # Nothing is sent while the board writes to its disk, every DISK bytes: it looks for a `q` then, and would find one
        # in the file. So a line that begins past the next write waits for the answer that comes after it.
        while nxt < len(data) and nxt < min(at + 96 * args.ahead, (at // DISK + 1) * DISK):
            body = f"{nxt} {base64.b64encode(data[nxt:nxt + 96]).decode()}"
            conn.sendall(f"{body} {zlib.crc32(body.encode()):08x}\n".encode())
            nxt = min(nxt + 96, len(data))
            sent = now
        if now - shown > 0.5:
            shown = now
            lit = 40 * at // len(data)
            print(f"\r[{'#' * lit}{'-' * (40 - lit)}] {100 * at // len(data)}%  {at} of {len(data)} bytes", end="", flush=True)


def cmd_restart(args):
    got = ask({"op": "restart"})
    if got is None:
        sys.exit("board_console: none is open")
    if not got.get("ok"):
        sys.exit(f"board_console: refused: {got.get('why') or 'the window is an older board_console.py - open it again'}")
    print("board_console: it is starting again")


def main():
    p = argparse.ArgumentParser(description="The serial console of a board under test.")
    p.add_argument("--name", default=os.environ.get("GODSPEED_BOARD", ""),
                   help="which board, when more than one console is open: letters, digits and - (or set GODSPEED_BOARD)")
    sub = p.add_subparsers(dest="cmd", required=True)
    o = sub.add_parser("open", help="own the port: show it, log it, take typing")
    o.add_argument("--port", default="COM5", help="COM5, tcp:127.0.0.1:<port> for QEMU, or amt:<address>")
    o.add_argument("--log", help="default: build/serial_output.log, or build/serial_output-<name>.log")
    o.add_argument("--pace", type=int, default=20, help="ms between bytes sent, so a small receive buffer keeps up")
    o.add_argument("--allow-danger", action="store_true", help="let `send` erase disks and stop the machine")
    o.add_argument("--no-keyboard", action="store_true", help="take no typing in the window")
    o.set_defaults(fn=cmd_open)
    s = sub.add_parser("status", help="is a console open, and is the board talking")
    s.set_defaults(fn=cmd_status)
    e = sub.add_parser("close", help="close the open console, from any window")
    e.set_defaults(fn=cmd_close)
    r = sub.add_parser("restart", help="switch a machine with Intel AMT off and on, even one that has crashed")
    r.set_defaults(fn=cmd_restart)
    for name, what in (("send", "type a line, and Enter"), ("key", "press one of: " + ", ".join(KEYS))):
        c = sub.add_parser(name, help=what)
        c.add_argument("text")
        c.add_argument("--until", action="append", default=[], help="stop when this plain text is seen (may be repeated: any of them)")
        c.add_argument("--timeout", type=float, default=10)
        c.set_defaults(fn=cmd_send, op=name)
    u = sub.add_parser("put", help="send a file to the board's disk over this console, with no network")
    u.add_argument("file")
    u.add_argument("--to", help="its full path on the board (default: /users/default/<name>)")
    u.add_argument("--resend", type=float, default=2, help="seconds without an answer before a line is sent again")
    u.add_argument("--ahead", type=int, default=8, help="lines sent before the board has answered them")
    u.set_defaults(fn=cmd_put)
    for c in sub.choices.values():      # after the command too, where it is as likely to be typed
        c.add_argument("--name", default=argparse.SUPPRESS, help=argparse.SUPPRESS)
    args = p.parse_args()
    if args.name:
        if not re.fullmatch(r"[A-Za-z0-9-]{1,32}", args.name):
            p.error("--name takes letters, digits and -, at most 32")
        global STATE
        STATE = os.path.join(ROOT, "build", f"board_console-{args.name}", "state.json")
    if args.cmd == "open" and not args.log:
        args.log = LOG if not args.name else os.path.join(ROOT, "build", f"serial_output-{args.name}.log")
    args.fn(args)


if __name__ == "__main__":
    main()
