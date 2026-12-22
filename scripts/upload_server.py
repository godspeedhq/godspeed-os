#!/usr/bin/env python3
"""A server to `upload` to, for a PC on your network (utilities/67_upload.md, backlog/140).

    py scripts/upload_server.py                      # every address of this PC, port 8081
    py scripts/upload_server.py --save uploads       # and keep each file in ./uploads

then, on the board, `upload <file> to http://<this PC's address>:8081/<name>`.

It takes a `PUT` or a `POST` to any path and answers `201 Created` (a PUT) or `200 OK` (a POST) once the whole
body has arrived, and nothing else. A path that begins `/refuse` is answered `403` after its body is read, so a
refusal can be tried. Each upload is one line here: the method, the path, the bytes, how fast, and the SHA-256 of
what arrived, to hold against the file's. Nothing is kept unless `--save` names a folder; a saved file is named
by the path's last part, and an existing one is not replaced. The standard library only.
"""
import argparse
import hashlib
import http.server
import os
import socket
import sys
import time
import urllib.parse

CHUNK = 64 * 1024
# The most one upload takes: a bound on a typo and on a disk filled by accident.
MAX_BYTES = 1 << 32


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
            return self.answer(411, "a body needs a Content-Length")
        if n < 0 or n > MAX_BYTES:
            return self.answer(413, "too large")
        name = os.path.basename(path.rstrip("/")) or "upload.bin"
        out = None
        if self.save_to and not path.startswith("/refuse"):
            target = os.path.join(self.save_to, name)
            if os.path.exists(target):
                return self.answer(409, f"{name} is already there")
            out = open(target + ".partial", "wb")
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
        print(f"{self.client_address[0]}  {self.command} {path}  {got} of {n} bytes in {secs:.1f} s  ({rate(got, secs)})"
              f"  sha256 {digest.hexdigest()}", flush=True)
        if out:
            out.close()
            if got == n:
                os.replace(target + ".partial", target)
            else:
                os.remove(target + ".partial")
        if got < n:
            # The board stopped before the end: nobody is left to answer.
            self.close_connection = True
            return
        if path.startswith("/refuse"):
            return self.answer(403, "refused, as asked")
        self.answer(201 if self.command == "PUT" else 200, "taken")

    do_PUT = take
    do_POST = take

    def answer(self, status, text):
        body = (text + "\n").encode()
        self.send_response(status)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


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
    a = ap.parse_args()
    if a.save:
        os.makedirs(a.save, exist_ok=True)
        Upload.save_to = a.save
    srv = http.server.ThreadingHTTPServer((a.bind, a.port), Upload)
    where = this_pc() if a.bind == "0.0.0.0" else a.bind
    print(f"upload server on port {a.port}"
          + (f": on the board, upload <file> to http://{where}:{a.port}/<name>" if where else ""), flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
