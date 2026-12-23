#!/usr/bin/env python3
"""A server to `upload` to, for a PC on your network (utilities/67_upload.md, backlog/fixed/140).

    py scripts/upload_server.py                      # every address of this PC, port 8081
    py scripts/upload_server.py --save uploads       # and keep each file in ./uploads

then, on the board, `upload <file> to http://<this PC's address>:8081/<name>`.

It takes a `PUT` or a `POST` to any path and answers `201 Created` (a PUT) or `200 OK` (a POST) once the whole
body has arrived, and nothing else. A path that begins `/refuse` is answered `403` after its body is read, so a
refusal can be tried. Each upload is one line here: the method, the path, the bytes, how fast, and the SHA-256 of
what arrived, to hold against the file's. Nothing is kept unless `--save` names a folder; a saved file is named
by the path's last part, and an existing one is not replaced. The standard library only.

`--tls <certificate> <key>` (two PEM files) serves `https://` instead, TLS 1.3 only. The board takes it only if the
certificate is ECDSA, names the host in the link, and reaches a root in the board's roots folder.
"""
import argparse
import hashlib
import http.server
import os
import re
import socket
import ssl
import sys
import time
import urllib.parse

CHUNK = 64 * 1024
# The most one upload takes: a bound on a typo and on a disk filled by accident.
MAX_BYTES = 1 << 32
# A name `--save` will write: letters, digits, `.`, `_` and `-`, not starting with `.`. Nothing that a
# filesystem reads as a folder, a drive (`C:x`) or a device, so a path from the network names a file in the
# folder and nowhere else.
SAFE_NAME = re.compile(r"[A-Za-z0-9_][A-Za-z0-9._-]{0,127}")
WINDOWS_DEVICES = {"con", "prn", "aux", "nul"} | {f"com{i}" for i in range(1, 10)} | {f"lpt{i}" for i in range(1, 10)}


def shown(text):
    """`text` with anything that is not printable written as an escape, so a path cannot move this terminal."""
    return "".join(c if c.isprintable() else f"\\x{ord(c):02x}" for c in text)


def rate(n, secs):
    per = n / secs if secs > 0 else 0
    return f"{per / (1 << 20):.1f} MiB/s"


class Upload(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "godspeed-upload-server"
    save_to = None

    def log_message(self, fmt, *args):
        pass

    def take(self):
        path = urllib.parse.urlsplit(self.path).path
        try:
            n = int(self.headers.get("Content-Length", ""))
        except ValueError:
            return self.answer(411, "a body needs a Content-Length", early=True)
        if n < 0 or n > MAX_BYTES:
            return self.answer(413, "too large", early=True)
        out = None
        if self.save_to and not path.startswith("/refuse"):
            name = path.rstrip("/").rsplit("/", 1)[-1] or "upload.bin"
            if not SAFE_NAME.fullmatch(name) or name.split(".")[0].lower() in WINDOWS_DEVICES:
                return self.answer(400, "a name to save is letters, digits, '.', '_' and '-'", early=True)
            target = os.path.join(self.save_to, name)
            partial = target + ".partial"
            try:
                # Made here or not at all: two uploads of one name never write one file.
                out = os.fdopen(os.open(partial, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0)), "wb")
            except FileExistsError:
                return self.answer(409, f"{name} is being uploaded already", early=True)
            if os.path.exists(target):
                out.close()
                os.remove(partial)
                return self.answer(409, f"{name} is already there", early=True)
        digest = hashlib.sha256()
        got = 0
        t0 = time.monotonic()
        try:
            while got < n:
                b = self.rfile.read(min(CHUNK, n - got))
                if not b:
                    break
                digest.update(b)
                if out:
                    out.write(b)
                got += len(b)
        except (ConnectionResetError, ConnectionAbortedError):
            pass
        secs = time.monotonic() - t0
        print(f"{self.client_address[0]}  {self.command} {shown(path)}  {got} of {n} bytes in {secs:.1f} s  ({rate(got, secs)})"
              f"  sha256 {digest.hexdigest()}", flush=True)
        if out:
            out.close()
            if got == n:
                try:
                    # A link, not a replace: it fails if the name appeared meanwhile, and nothing is overwritten.
                    os.link(partial, target)
                except FileExistsError:
                    got = -1
                os.remove(partial)
            else:
                os.remove(partial)
        if got == -1:
            return self.answer(409, "the name appeared while this upload ran; nothing was replaced")
        if got < n:
            # The board stopped before the end: nobody is left to answer.
            self.close_connection = True
            return
        if path.startswith("/refuse"):
            return self.answer(403, "refused, as asked")
        self.answer(201 if self.command == "PUT" else 200, "taken")

    do_PUT = take
    do_POST = take

    def answer(self, status, text, early=False):
        """Answer `status`. `early` is a refusal before the body was read: the connection is closed after it, since
        the unread body would otherwise be taken for the next request."""
        if early:
            self.close_connection = True
        body = (text + "\n").encode()
        self.send_response(status)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Server(http.server.ThreadingHTTPServer):
    def handle_error(self, request, client_address):
        """A connection that broke, one line: a client that refuses this server's certificate ends here."""
        print(f"{client_address[0]}  no upload: {type(sys.exc_info()[1]).__name__}: {shown(str(sys.exc_info()[1]))}", flush=True)


def this_pc():
    """The address other machines reach this PC at, as best it can tell, or None."""
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        s.connect(("192.0.2.1", 9))
        return s.getsockname()[0]
    except OSError:
        return None
    finally:
        s.close()


def main():
    ap = argparse.ArgumentParser(description="Take `upload`s from a board on your network.")
    ap.add_argument("--port", type=int, default=8081, help="the port to listen on (8081)")
    ap.add_argument("--bind", default="0.0.0.0", help="the address to listen on (every address of this PC)")
    ap.add_argument("--save", help="a folder to keep each uploaded file in (nothing is kept without it)")
    ap.add_argument("--tls", nargs=2, metavar=("CERT", "KEY"), help="serve https with this certificate and key (PEM)")
    a = ap.parse_args()
    if a.save:
        os.makedirs(a.save, exist_ok=True)
        Upload.save_to = a.save
    srv = Server((a.bind, a.port), Upload)
    if a.tls:
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.minimum_version = ssl.TLSVersion.TLSv1_3
        tls.load_cert_chain(a.tls[0], a.tls[1])
        # The handshake is made by the connection's own thread, on its first read, so a client that stalls in it
        # holds up nobody else.
        srv.socket = tls.wrap_socket(srv.socket, server_side=True, do_handshake_on_connect=False)
    where = this_pc() if a.bind == "0.0.0.0" else a.bind
    link = f"https://<the certificate's name>:{a.port}/<name>" if a.tls else f"http://{where}:{a.port}/<name>"
    print(f"upload server on port {a.port}" + (f": on the board, upload <file> to {link}" if where or a.tls else ""), flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
