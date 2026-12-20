#!/usr/bin/env python3
"""A registry that is only a folder of files, served on this host, for `osdev test self-hosted-registry`
(backlog/fixed/113).

- THE NAME is `registry.10-0-2-2.sslip.io`, which public DNS (sslip.io) answers with 10.0.2.2, the address
  QEMU's user network gives this host. The guest resolves it through its ordinary DNS, exactly as it would a
  real domain; nothing in the OS is told it is a test. QEMU cannot hand the guest a DNS server of our own
  (its `dns=` may not be the host), so a public wildcard name is the honest way to a real lookup.
- THE CERTIFICATE is `osdev/fixtures/sim-registry.pem`, for that name, issued by a test root
  (`sim-registry-root.der`) that only the test puts in the guest's roots folder. ECDSA P-256 under a P-384
  root, the same shapes as the real chain.
- THE FILES are the folder's, made by godspeed-registry's `godspeed-trust publish`: each path is that file's
  bytes, or 404. A registry needs no service behind it, only files.

With `plain` after the folder it serves it over plain HTTP, no certificate at all: a lab's registry, reached
by the PC's IPv4 address (`http://10.0.2.2:<port>/`), which the signatures alone make trustworthy (backlog/fixed/114).

Each request is printed as one line, `served <status> <path>`, so the suite can show traffic went here.

    python scripts/simulated_registry.py <port> <folder> [plain]
"""
import os
import ssl
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FIXTURES = os.path.join(ROOT, "osdev", "fixtures")
# The folder served.
FOLDER = None
# The characters a registry path is made of (the `.gsp` path alphabet): nothing else is ever looked up.
PATH_CHARS = set("abcdefghijklmnopqrstuvwxyz0123456789._-/")


def from_folder(path):
    """The file at `path` under FOLDER: (200, bytes), or (404, why). A path that could leave it is 404."""
    rel = path.split("?", 1)[0].lstrip("/")
    if not rel or not set(rel) <= PATH_CHARS or any(p in ("", ".", "..") for p in rel.split("/")):
        return 404, b"not a registry path\n"
    full = os.path.join(FOLDER, *rel.split("/"))
    if not os.path.isfile(full):
        return 404, b"not found\n"
    with open(full, "rb") as f:
        return 200, f.read()


class Registry(BaseHTTPRequestHandler):
    # The guest keeps its connection open across requests (`Connection: keep-alive`, `https.rs`).
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        status, body = from_folder(self.path)
        kind = "application/octet-stream" if status == 200 else "text/plain"
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
        print("served %d %s" % (status, self.path), flush=True)

    def log_message(self, *args):
        pass


def main():
    global FOLDER
    plain = len(sys.argv) == 4 and sys.argv[3] == "plain"
    if len(sys.argv) != 3 and not plain:
        print(__doc__.strip().splitlines()[-1].strip())
        return 2
    port = int(sys.argv[1])
    FOLDER = os.path.abspath(sys.argv[2])
    if not os.path.isdir(FOLDER):
        print("not a folder: %s" % FOLDER, file=sys.stderr)
        return 2
    server = ThreadingHTTPServer(("127.0.0.1", port), Registry)
    if plain:
        print("listening on 127.0.0.1:%d, plain http, serving %s" % (port, FOLDER), flush=True)
        server.serve_forever()
        return 0
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    ctx.load_cert_chain(os.path.join(FIXTURES, "sim-registry.pem"), os.path.join(FIXTURES, "sim-registry.key"))
    server.socket = ctx.wrap_socket(server.socket, server_side=True)
    print("listening on 127.0.0.1:%d as registry.10-0-2-2.sslip.io, serving %s" % (port, FOLDER), flush=True)
    server.serve_forever()


if __name__ == "__main__":
    sys.exit(main())
