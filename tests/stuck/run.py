#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Put a stuck stand-in in a service's place on a board and see what the rest of the machine does (backlog/155 B).

    py scripts/board_console.py open --allow-danger                       # in a window of its own, first
    py tests/stuck/run.py --board visionfive --address <this PC> [fs:mute time:deaf ...]

The board must run a development image. For each stand-in: every command below must give the prompt back, on its own
or within `QUIT` seconds of `[q]`; another service's command must work; and after `restart <service>` the service must.
Prints one line for each command and a verdict.
"""
import argparse, functools, http.server, os, re, subprocess, sys, threading, time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
CONSOLE = os.path.join(ROOT, "scripts", "board_console.py")
PROMPT = "gsh>"
OWN, QUIT = 60, 5          # seconds a command may take by itself, and after [q]

# What to type while the service is stuck, and what shows it working once it is itself again.
USES = {
    "fs": (["dir /", "read /t.txt", "write /stuck-probe.txt hi", "find stuck-probe /"], ("dir /", "entries")),
    "block-driver": (["dir /", "write /stuck-probe.txt hi", "drives"], ("dir /", "entries")),
    "net-stack": (["net", "ping count 2 192.168.4.1", "net dns example.com"], ("net", "ping     ok")),
    "time": (["date", "write /stuck-probe.txt hi"], ("date", "20")),
    "nic-driver": (["net", "net list"], ("net", "ping     ok")),
}
ALL = ["time:mute", "time:wrong", "time:deaf", "net-stack:mute", "net-stack:wrong", "net-stack:deaf", "nic-driver:mute",
       "nic-driver:wrong", "fs:mute", "fs:wrong", "fs:deaf", "fs:late", "block-driver:mute", "block-driver:wrong",
       "block-driver:deaf"]


def console(what, text, timeout, until=PROMPT):
    r = subprocess.run([sys.executable, CONSOLE, what, text, "--until", until, "--timeout", str(timeout)],
                       capture_output=True, text=True, encoding="utf-8", errors="replace")
    return r.returncode == 0, r.stdout.replace("\r", "")


def said(out):
    """The command's own lines: the console carries every service's log too."""
    lines = [l for l in out.split("\n")[1:] if l.strip() and not re.match(r"(gsh>|[a-z0-9_-]+(\[\w+\])?:|\[)", l)]
    return (lines[-1] if lines else "").strip()[:90]


def ask(cmd):
    """Type it. (seconds, whether [q] was needed, whether the prompt came back, what it said)"""
    t = time.time()
    ok, out = console("send", cmd, OWN)
    took = time.time() - t
    if ok:
        return took, False, True, said(out)
    ok, more = console("key", "q", QUIT)
    return took, True, ok, said(out + more)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--board", required=True)
    p.add_argument("--address", required=True, help="this PC's address, as the board reaches it")
    p.add_argument("--no-build", action="store_true", help="the stand-ins are built and on the board already")
    p.add_argument("what", nargs="*", default=ALL)
    a = p.parse_args()
    where = os.path.join(ROOT, "build", "services", a.board)
    if not a.no_build:
        for w in a.what:
            svc, how = w.split(":")
            subprocess.run(["cargo", "run", "-q", "-p", "osdev", "--", "service-file", svc, "--board", a.board,
                            "--stuck", how], cwd=ROOT, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=where)
        handler.log_message = lambda *_: None
        srv = http.server.ThreadingHTTPServer(("", 8084), handler)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        for w in a.what:
            f = w.replace(":", "-") + ".gsp"
            ok, out = console("send", f"download http://{a.address}:8084/{f}", 60)
            if "downloaded" not in out and "speed" not in out:
                sys.exit(f"{f} did not reach the board:\n{out[-600:]}")
    bad = 0
    for w in a.what:
        svc, how = w.split(":")
        cmds, (check, want) = USES[svc]
        ok, out = console("send", f"restart {svc} with {w.replace(':', '-')}.gsp", 60)
        print(f"== {svc} is {how}: {'put in place' if 'restarted' in out else said(out) or 'NO ANSWER'}", flush=True)
        time.sleep(2)
        for c in cmds + ["status"]:
            took, q, back, line = ask(c)
            word = "HUNG" if not back else "needed [q]" if q else "ok"
            bad += not back
            print(f"   {c:<28} {took:6.1f} s  {word:<11} {line}", flush=True)
        console("send", f"restart {svc}", 60)
        for n in range(8):
            time.sleep(3)
            _, out = console("send", check, 30)
            if want in out: break
        else:
            bad += 1
            n = -1
        print(f"   itself again: {'NO' if n < 0 else f'{check!r} works after about {3 * (n + 1)} s'}", flush=True)
    print(f"stuck: {'PASS' if not bad else f'FAIL ({bad})'}")
    sys.exit(bad != 0)


if __name__ == "__main__":
    main()
