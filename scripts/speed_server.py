#!/usr/bin/env python3
"""A speed test server for a PC on your network, for `net speed` (utilities/40_net.md 2a, backlog/fixed/119).

    py scripts/speed_server.py              # every address of this PC, port 8080
    py scripts/speed_server.py --port 9000

then, on the board, `net speed <this PC's address>:8080`, or a line in `net speed config edit`.

It answers the two requests Cloudflare's speed test answers, and nothing else:

- `GET /__down?bytes=N`: N zero bytes, with their length said first.
- `POST /__up`: the body read to its end and thrown away, then an empty 200.

Plain http, on purpose: with the internet out of the path and no decrypting on the board, the figure is the
board's network path alone, which is what tells a slow GodspeedOS from a slow line. The standard library only,
so any Python on any PC runs it. Each request is one line here: what moved, and how fast this end saw it.
"""
import argparse
import http.server
import socket
import sys
import time
import urllib.parse

# The most one download sends: far past what a 15 s test moves on a gigabit link, and a bound on a typo.
MAX_BYTES = 1 << 30
CHUNK = 64 * 1024
ZEROS = bytes(CHUNK)


def rate(n, secs):
    per = n / secs if secs > 0 else 0
    return f"{per / (1 << 20):.1f} MiB/s, {per * 8 / 1e6:.0f} Mbit/s"


class Speed(http.server.BaseHTTPRequestHandler):
    # Kept alive between requests, as `net speed` sends its latency requests and its download on one connection.
    protocol_version = "HTTP/1.1"
    server_version = "godspeed-speed-server"

    def log_message(self, fmt, *args):
        pass

    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        if url.path.rstrip("/").split("/")[-1] != "__down":
            return self.nothing(404)
        q = urllib.parse.parse_qs(url.query)
        try:
            n = int(q.get("bytes", ["0"])[0])
        except ValueError:
            return self.nothing(400)
        if n < 0 or n > MAX_BYTES:
            return self.nothing(400)
        self.send_response(200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(n))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        t0 = time.monotonic()
        sent = 0
        try:
            while sent < n:
                k = min(CHUNK, n - sent)
                self.wfile.write(ZEROS[:k])
                sent += k
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            self.close_connection = True
        if n > 0:
            secs = time.monotonic() - t0
            print(f"{self.client_address[0]}  download  {sent} of {n} bytes in {secs:.1f} s  ({rate(sent, secs)})", flush=True)

    def do_POST(self):
        if urllib.parse.urlsplit(self.path).path.rstrip("/").split("/")[-1] != "__up":
            return self.nothing(404)
        try:
            n = int(self.headers.get("Content-Length", "0"))
        except ValueError:
            return self.nothing(411)
        t0 = time.monotonic()
        got = 0
        try:
            while got < n:
                b = self.rfile.read(min(CHUNK, n - got))
                if not b:
                    break
                got += len(b)
        except (ConnectionResetError, ConnectionAbortedError):
            pass
        secs = time.monotonic() - t0
        print(f"{self.client_address[0]}  upload    {got} of {n} bytes in {secs:.1f} s  ({rate(got, secs)})", flush=True)
        if got < n:
            # The board stopped at its time cap and closed: there is nobody to answer.
            self.close_connection = True
            return
        self.nothing(200)

    def nothing(self, status):
        self.send_response(status)
        self.send_header("Content-Length", "0")
        self.end_headers()


def this_pc():
    """The address other machines on the network reach this PC at, as best this PC can tell, or None. A UDP
    socket 'connected' to an outside address sends nothing; it only makes the OS pick the route."""
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        s.connect(("192.0.2.1", 9))
        return s.getsockname()[0]
    except OSError:
        return None
    finally:
        s.close()


def main():
    ap = argparse.ArgumentParser(description="Answer `net speed` from a PC on your network.")
    ap.add_argument("--port", type=int, default=8080, help="the port to listen on (8080)")
    ap.add_argument("--bind", default="0.0.0.0", help="the address to listen on (every address of this PC)")
    a = ap.parse_args()
    try:
        srv = http.server.ThreadingHTTPServer((a.bind, a.port), Speed)
    except OSError as e:
        print(f"speed server: could not listen on {a.bind}:{a.port}: {e}", file=sys.stderr)
        return 1
    me = this_pc() if a.bind == "0.0.0.0" else a.bind
    where = f"{me}:{a.port}" if me else f"<this PC's address>:{a.port}"
    print(f"speed server: listening on {a.bind}:{a.port}. On the board: net speed {where}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
