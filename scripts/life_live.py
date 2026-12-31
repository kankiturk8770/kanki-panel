#!/usr/bin/env python3
"""The life of an account, for real, on a throwaway machine (GitHub Actions; never a server with users). The panel and
every core run; accounts are made, used, run out, renewed, switched off, re-keyed, moved between protocols and devices
and deleted WHILE the cores run, and each time a real client says what a customer would see. In every core one bystander
keeps a download open from the first minute to the last: nothing the admin or another customer does may cut it.

    sudo KANKI_LIVE_TEST=1 python3 scripts/life_live.py <kanki-panel program> <part>

Parts (each on a machine of its own, all at once in Actions): wg, awg, hy2, xray, devices-kernel, devices-user, admin,
update (starts with the released program OLD and puts the given one in its place).
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path
from types import TracebackType
from typing import Any, Callable

import cores_live as L
from cores_live import WORK, api, check, run, works

# no private addresses: the panel and Xray treat those apart. Each is a network of its own (a device is a network to them)
HOST = "28.97.0.1"
WEB_IP = "28.99.0.2"
MB = 1_000_000
#: how long a change may take to reach a core
SOON = 75
#: … how long a second device on one place may go on, and how long it waits for the place of one that left
PLACE = 150
#: a customer who opens the app somewhere else waits no longer than this
AT_ONCE = 20

WEB = '''
import http.server, os, time
BLOCK = os.urandom(65536)
class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def do_GET(self):
        kind, _, n = self.path.strip("/").partition("/")
        if kind == "bytes":
            left = int(n)
            self.send_response(200); self.send_header("Content-Length", str(left)); self.end_headers()
            while left > 0:
                b = BLOCK[:min(left, 65536)]; self.wfile.write(b); left -= len(b)
        elif kind == "drip":
            self.send_response(200); self.send_header("Connection", "close"); self.end_headers()
            self.close_connection = True
            try:
                while True:
                    self.wfile.write((BLOCK * 4)[:int(n or 4000)]); self.wfile.flush(); time.sleep(0.2)
            except OSError: pass
        else:
            b = b"hello"
            self.send_response(200); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_POST(self):
        left = int(self.headers["Content-Length"])
        while left > 0: left -= len(self.rfile.read(min(left, 65536)))
        self.send_response(200); self.send_header("Content-Length", "2"); self.end_headers(); self.wfile.write(b"ok")
http.server.ThreadingHTTPServer(("0.0.0.0", 80), H).serve_forever()
'''


def add_network(ns: str, n: int) -> None:
    """A namespace beside the server, on a network of its own: 28.<n>.0.2, the server is .1"""
    if ns != "cl":
        run(["ip", "netns", "add", ns])
        run(["ip", "link", "add", f"v{ns}", "type", "veth", "peer", "name", "up0", "netns", ns])
        run(["ip", "addr", "add", f"28.{n}.0.1/24", "dev", f"v{ns}"])
        run(["ip", "link", "set", f"v{ns}", "up"])
        run(["ip", "-n", ns, "addr", "add", f"28.{n}.0.2/24", "dev", "up0"])
        run(["ip", "-n", ns, "link", "set", "up0", "up"])
        run(["ip", "-n", ns, "link", "set", "lo", "up"])
        run(["ip", "-n", ns, "route", "add", f"{HOST}/32", "via", f"28.{n}.0.1"])
        etc = Path(f"/etc/netns/{ns}")
        etc.mkdir(parents=True, exist_ok=True)
        (etc / "resolv.conf").write_text("nameserver 1.1.1.1\n", encoding="utf8")
        (etc / "hosts").write_text(f"127.0.0.1 localhost\n{HOST} {L.DOMAIN}\n", encoding="utf8")


def user(name: str) -> dict[str, Any]:
    return next(u for u in api.must("GET", "/api/users") if u["username"] == name)


def make(name: str, **more: Any) -> dict[str, Any]:
    body = {"username": name, "traffic_limit_gb": 10, "days": 5, "max_connections": 5, "tier": "vip", "protocols": ["xray", "hy2", "awg", "wg"], "nodes": ["local"], **more}
    api.must("POST", "/api/users", body)
    return user(name)


def edit(u: dict[str, Any], **more: Any) -> dict[str, Any]:
    api.must("PUT", f"/api/users/{u['id']}", more)
    return user(u["username"])


# ---------------------------------------------------------------- clients
class Client:
    """One device: a real client program of one core in a namespace, with the config the panel gave when it was made (it
    can be started again with that same one). `up` = it runs."""

    def __init__(self, way: str, u: dict[str, Any], ns: str = "cl") -> None:
        self.way, self.ns = way, ns
        self.proc: subprocess.Popen[bytes] | None = None
        self.dev = ""
        self.port = 1080
        self.name = f"{ns}-{re.sub(r'[^a-z0-9]+', '', way.lower())[:18]}"
        self.args: list[str] = []
        if way in ("wg", "awg"):
            self.text = config(u, {"wg": "wireguard", "awg": "amneziawg"}[way])
        elif way == "hy2":
            link = config(u, "hysteria2").strip()
            self.text = json.dumps({"server": link.split("#")[0], "socks5": {"listen": "127.0.0.1:1080"}}) if link else ""
        else:
            c, self.port = L.xray_client(u, INBOUNDS[way])
            self.text = json.dumps(c) if self.port else ""
        self.up = False
        self.start()

    def start(self) -> None:
        # (one that still runs would keep the port, and answer for the new one)
        self.close()
        self.up = bool(self.text)
        if not self.up:
            return
        if self.way in ("wg", "awg"):
            self._kernel()
            return
        conf = WORK / f"{self.name}.json"
        conf.write_text(self.text, encoding="utf8")
        exe = ["hysteria", "client"] if self.way == "hy2" else ["/usr/local/bin/kanki-xray", "run"]
        log = (WORK / f"{self.name}.log").open("w", encoding="utf8")
        self.proc = subprocess.Popen(["ip", "netns", "exec", self.ns, *exe, "-c", str(conf)], stdout=log, stderr=subprocess.STDOUT)
        self.args = ["--socks5-hostname", f"127.0.0.1:{self.port}"]
        time.sleep(1.5)

    def _kernel(self) -> None:
        f = {m[0].strip(): m[1].strip() for m in re.findall(r"^(\w+)\s*=\s*(.+)$", self.text, re.M)}
        conf = WORK / f"{self.name}.conf"
        conf.write_text("\n".join(x for x in self.text.splitlines() if not re.match(r"\s*(Address|DNS|MTU)\s*=", x)) + "\n", encoding="utf8")
        self.dev = f"c{self.way}"
        works(["ip", "-n", self.ns, "link", "del", self.dev])
        run(["ip", "-n", self.ns, "link", "add", self.dev, "type", {"wg": "wireguard", "awg": "amneziawg"}[self.way]])
        run(["ip", "netns", "exec", self.ns, self.way, "setconf", self.dev, str(conf)])
        run(["ip", "-n", self.ns, "addr", "add", f["Address"], "dev", self.dev])
        run(["ip", "-n", self.ns, "link", "set", self.dev, "mtu", f["MTU"], "up"])
        run(["ip", "-n", self.ns, "route", "replace", "default", "dev", self.dev])

    def curl(self, *args: str, secs: int = 15) -> tuple[bool, str]:
        try:
            p = subprocess.run(["ip", "netns", "exec", self.ns, "curl", "-4", "-sS", "-m", str(secs), *self.args, *args], text=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=secs + 10, check=False)
            return p.returncode == 0, p.stdout
        except subprocess.TimeoutExpired:
            return False, "timed out"

    def reaches(self) -> bool:
        return self.up and self.curl(f"http://{WEB_IP}/hello", secs=6)[1] == "hello"

    def get(self, n: int, secs: int = 120) -> int:
        """Downloads `n` bytes; how many came."""
        out = self.curl("-o", "/dev/null", "-w", "\n%{size_download}", f"http://{WEB_IP}/bytes/{n}", secs=secs)[1]
        return int(out.split()[-1]) if out.split() and out.split()[-1].isdigit() else 0

    def put(self, n: int) -> bool:
        f = WORK / f"up-{n}"
        if not f.exists():
            f.write_bytes(os.urandom(n))
        return self.curl("--data-binary", f"@{f}", "-H", "Expect:", f"http://{WEB_IP}/sink", secs=90)[1] == "ok"

    def drip(self, size: int = 4000) -> subprocess.Popen[bytes]:
        """A download that only ends when it is cut."""
        return subprocess.Popen(["ip", "netns", "exec", self.ns, "curl", "-4", "-sS", *self.args, "-o", "/dev/null", "--speed-limit", "100", "--speed-time", "20", f"http://{WEB_IP}/drip/{size}"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def browse(self) -> subprocess.Popen[bytes]:
        """Somebody who opens a page every second."""
        curl = " ".join(["curl", "-4", "-s", "-m", "4", *self.args, "-o", "/dev/null", f"http://{WEB_IP}/bytes/20000"])
        return subprocess.Popen(["ip", "netns", "exec", self.ns, "bash", "-c", f"while :; do {curl}; sleep 1; done"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def said(self) -> str:
        f = WORK / f"{self.name}.log"
        return f.read_text(encoding="utf8", errors="replace")[-1200:] if f.exists() else ""

    def close(self) -> None:
        if self.proc:
            self.proc.terminate()
            self.proc.wait(10)
            self.proc = None
        if self.dev:
            works(["ip", "-n", self.ns, "link", "del", self.dev])
            self.dev = ""

    def __enter__(self) -> "Client":
        return self

    def __exit__(self, t: type[BaseException] | None, e: BaseException | None, tb: TracebackType | None) -> None:
        self.close()


INBOUNDS: dict[str, str] = {}


def config(u: dict[str, Any], proto: str) -> str:
    code, v = api.call("GET", f"/api/config/{u['id']}/{proto}/text?sub={u['subscription_id']}&node=local")
    return str(v) if code == 200 else ""


def until(test: Callable[[], Any], secs: float, every: float = 2) -> float | None:
    """How long it took until `test` was true; None = not within `secs`."""
    t0 = time.monotonic()
    while True:
        if test():
            return time.monotonic() - t0
        if time.monotonic() - t0 > secs:
            return None
        time.sleep(every)


def connects(way: str, u: dict[str, Any], secs: float = SOON, ns: str = "cl") -> float | None:
    """How long until a new client of this account gets through (a new one each time, as an app that is opened again)."""

    def once() -> bool:
        with Client(way, u, ns) as c:
            return c.reaches()

    return until(once, secs, 3)


def refused(way: str, u: dict[str, Any], secs: float = SOON, ns: str = "cl") -> float | None:
    def once() -> bool:
        with Client(way, u, ns) as c:
            return not c.reaches()

    return until(once, secs, 3)


def again_refused(c: Client, secs: float = SOON) -> float | None:
    """How long until the config `c` was made with no longer gets in (started anew each time, the panel is not asked)."""

    def once() -> bool:
        c.start()
        out = not c.reaches()
        c.close()
        return out

    return until(once, secs, 3)


def s(t: float | None) -> str:
    return "never" if t is None else f"after {t:.0f} s"


# ---------------------------------------------------------------- what may not happen meanwhile
UNIT = {"hy2": "hysteria-server"}


def started(way: str) -> str:
    """When the core of this way was started: a new value = it was restarted, everyone on it was disconnected."""
    if way in ("wg", "awg"):
        return run(["ip", "-o", "link", "show", f"{way}0"], ok=False).split(":")[0]
    return run(["systemctl", "show", "-p", "ExecMainStartTimestampMonotonic", "--value", UNIT.get(way, "kanki-xray")]).strip()


class Bystander:
    """A customer who is just there: connected before anything happens, still connected after it."""

    def __init__(self, way: str, n: int) -> None:
        self.way = way
        ns = f"by{n}"
        add_network(ns, 110 + n)
        self.client = Client(way, user("bystander"), ns)
        check(f"{way}: the bystander is connected", until(self.client.reaches, 30) is not None, self.client.said())
        self.load = self.client.drip()

    def still(self, after: str) -> None:
        if not check(f"{self.way}: the bystander's download goes on after {after}", self.load.poll() is None, self.client.said()):
            self.load = self.client.drip()


# ---------------------------------------------------------------- the life of one account on one way in
def used(name: str) -> int:
    return int(user(name)["used_bytes"])


def settled(name: str, at_least: int, secs: int = 100) -> int:
    """The account's traffic once it has reached `at_least` and stands still."""
    until(lambda: used(name) >= at_least, secs)
    last = -1
    for _ in range(12):
        now = used(name)
        if now == last:
            break
        last = now
        time.sleep(17)
    return last


def life(way: str, by: Bystander) -> None:
    name = "l" + re.sub(r"[^a-z0-9]", "", way.lower())[-9:]
    run0 = started(way)
    u = make(name)
    t = connects(way, u)
    with Client(way, u) as c:
        if not check(f"{way}: an account made while the core runs connects ({s(t)})", t is not None, c.said()):
            return
        # what it moves is what is counted: no less, and no more than the protocol's own wrapping
        before = settled(name, 0)
        got, sent = c.get(20 * MB), c.put(5 * MB)
        counted = settled(name, before + 24 * MB) - before
        check(f"{way}: 25 MB moved are counted as {counted / MB:.1f} MB", got == 20 * MB and sent and 0.98 <= counted / (25 * MB) <= 1.12, f"came {got}, sent {sent}")
        # the volume ends in the middle of a download
        u = edit(u, traffic_limit_gb=(used(name) + 6 * MB) / 2**30)
        load = c.drip(200_000)
        t = until(lambda: load.poll() is not None, SOON + 45)
        over = used(name) - u["traffic_limit_gb"] * 2**30
        check(f"{way}: a running download ends when the volume does ({s(t)}, {max(over, 0) / MB:.0f} MB over)", t is not None)
        load.kill()
    check(f"{way}: without volume nothing connects", refused(way, u) is not None)
    u = edit(u, add_gb=5)
    t = connects(way, u)
    check(f"{way}: more volume lets it in again ({s(t)})", t is not None)
    u = edit(u, expires_ts=int(time.time()) - 60)
    t = refused(way, u)
    check(f"{way}: an account past its date is out ({s(t)})", t is not None)
    u = edit(u, days=3)
    t = connects(way, u)
    check(f"{way}: a renewal lets it in again ({s(t)})", t is not None)
    api.must("POST", f"/api/users/{u['id']}/disable")
    check(f"{way}: switched off it is out", refused(way, u) is not None)
    api.must("POST", f"/api/users/{u['id']}/enable")
    t = connects(way, u)
    check(f"{way}: switched on it is back ({s(t)})", t is not None)
    old = Client(way, u)
    check(f"{way}: the config of now works", until(old.reaches, 20) is not None, old.said())
    old.close()
    api.must("POST", f"/api/users/{u['id']}/regen")
    u = user(name)
    t = connects(way, u)
    check(f"{way}: with a new code the new config works ({s(t)})", t is not None)
    check(f"{way}: … and the old one no longer does", again_refused(old) is not None)
    last = Client(way, u)
    check(f"{way}: … the new one still does", until(last.reaches, 20) is not None, last.said())
    last.close()
    api.must("DELETE", f"/api/users/{u['id']}")
    check(f"{way}: a deleted account is out", again_refused(last) is not None)
    check(f"{way}: the core was never restarted for one account", started(way) == run0)
    by.still("another account's whole life")


# ---------------------------------------------------------------- devices
def kept_out(c: Client) -> bool:
    """Three tries in a row fail (two phones on one WireGuard key take it from each other: one try says nothing)."""
    return not any(c.reaches() for _ in range(3))


def devices(way: str) -> None:
    """One device allowed: a second one at the same time is closed after a while, also when its app is opened again, and gets
    in once the first has left."""
    name = "d" + re.sub(r"[^a-z0-9]", "", way.lower())[-9:]
    u = make(name, max_connections=1)
    check(f"{way}: the first device connects", connects(way, u) is not None)
    # one WireGuard key has one address at a time: two devices keep taking it from each other, and no download of the first
    # lives through that, whatever the panel does. There, the first one opens pages and has to work again at the end
    one_key = way in ("wg", "awg")
    with Client(way, u, "cl") as a:
        load = a.browse() if one_key else a.drip()

        def first() -> bool:
            return load.poll() is None and until(a.reaches, 15) is not None

        time.sleep(35)
        with Client(way, u, "cl2") as b:
            other = b.browse() if one_key else b.drip()
            t = until(lambda: kept_out(b), PLACE + 20)
            check(f"{way}: a second device is kept out ({s(t)})", t is not None)
            check(f"{way}: … and the first one goes on", first(), a.said())
            other.kill()
            b.start()
            other = b.browse() if one_key else b.drip()
            t = until(lambda: kept_out(b), 60)
            check(f"{way}: … and the second stays out when its app is opened again ({s(t)})", t is not None)
            check(f"{way}: … and the first one still goes on", first(), a.said())
            other.kill()
        load.kill()
    t = connects(way, u, PLACE, "cl2")
    check(f"{way}: once the first has left, the second gets in ({s(t)})", t is not None)
    t = connects(way, u, AT_ONCE, "cl")
    check(f"{way}: … and the first one again ({s(t)})", t is not None)
    api.must("DELETE", f"/api/users/{u['id']}")


def stays(c: Client, what: str) -> None:
    """Two and a half minutes of use: whatever the panel makes of what was there before has happened by then."""
    load = c.drip()
    t = until(lambda: load.poll() is not None or not c.reaches(), 150, 10)
    check(f"{what}, and nothing cuts it in the next two and a half minutes", t is None, "" if t is None else f"cut after {t:.0f} s; {c.said()}")
    load.kill()


def switches(first: str, then: str) -> None:
    """A customer with one device closes one protocol and opens another: at once, and back at once."""
    u = make("mover", max_connections=1)
    check(f"{first} → {then}: connected with the first", connects(first, u) is not None)
    for now, new in ((first, then), (then, first)):
        with Client(now, u) as c:
            load = c.drip()
            time.sleep(40)
            load.kill()
        t = connects(new, u, AT_ONCE)
        check(f"{now} → {new}: the other protocol connects at once ({s(t)})", t is not None)
        with Client(new, u) as c:
            stays(c, f"{now} → {new}")
    api.must("DELETE", f"/api/users/{u['id']}")


def moves(way: str) -> None:
    """A phone with one place leaves the Wi-Fi: no goodbye, its old connections stay open on the server. On its new network
    it goes on at once, and nothing takes the place away from it afterwards."""
    u = make("walker", max_connections=1)
    check(f"{way}: the phone is connected at home", connects(way, u) is not None)
    old = Client(way, u, "cl")
    load = old.drip()
    time.sleep(40)
    check(f"{way}: … and in use", load.poll() is None and old.reaches(), old.said())
    run(["iptables", "-I", "INPUT", "-s", "28.97.0.2", "-j", "DROP"])
    try:
        t = connects(way, u, AT_ONCE, "cl2")
        check(f"{way}: on another network it connects at once ({s(t)})", t is not None)
        with Client(way, u, "cl2") as c:
            stays(c, f"{way}: on another network")
    finally:
        run(["iptables", "-D", "INPUT", "-s", "28.97.0.2", "-j", "DROP"])
        load.kill()
        old.close()
    api.must("DELETE", f"/api/users/{u['id']}")


# ---------------------------------------------------------------- the admin's side
def every_inbound(kinds: list[str]) -> None:
    """An account made now gets into every kind of inbound, not only into the one the life was led on."""
    u = make("allkinds")
    for k in kinds:
        t = connects(k, u)
        with Client(k, u) as c:
            check(f"{k}: a new account connects ({s(t)})", t is not None, c.said())
    api.must("DELETE", f"/api/users/{u['id']}")


def inbound_changes(bys: list[Bystander]) -> None:
    """One inbound is changed, added, removed: whoever is on another one does not notice."""
    run0 = started("xray")
    x = {i["remark"]: i for i in api.must("GET", "/api/xray")["inbounds"]}
    ws = x["VLESS WebSocket"]
    api.must("POST", "/api/xray/inbounds", dict(ws, path="/another-path"))
    u = user("bystander")
    t = connects("VLESS WebSocket", u)
    check(f"Xray: a changed inbound works with its new settings ({s(t)})", t is not None)
    new = dict(ws, id="", remark="Added", port=24450, path="/added", tag="")
    code, v = api.call("POST", "/api/xray/inbounds", new)
    check("Xray: an inbound is added while it runs", code == 200, f"{code} {v}")
    INBOUNDS.update({i["remark"]: i["id"] for i in api.must("GET", "/api/xray")["inbounds"]})
    t = connects("Added", u)
    check(f"Xray: … and works ({s(t)})", t is not None)
    api.must("DELETE", f"/api/xray/inbounds/{INBOUNDS['Added']}")
    check("Xray: … and its port closes when it is deleted", until(lambda: ":24450 " not in run(["ss", "-Htln"]), SOON) is not None)
    check("Xray: none of it restarted Xray", started("xray") == run0)
    for b in bys:
        b.still("a change of another inbound")


def panel_restart(bys: list[Bystander]) -> None:
    """The panel's program restarts (every update does it): the cores and everyone on them go on, and logins too."""
    u = make("restart")
    for way in ("hy2", "VLESS TCP REALITY Vision"):
        connects(way, u)
    with Client("VLESS TCP REALITY Vision", u) as c:
        before = settled("restart", 0)
        c.get(10 * MB)
        run(["systemctl", "restart", "kanki-panel"])
        t = connects("hy2", u, 40)
        check(f"a restart of the panel: Hysteria2 logins go on ({s(t)})", t is not None and t < 15)
        c.get(10 * MB)
        L.wait("the panel", lambda: api.call("GET", "/api/me")[0] == 200, 60)
        counted = settled("restart", before + 19 * MB) - before
        check(f"… the traffic of that moment is counted once ({counted / MB:.1f} of 20 MB)", 0.98 <= counted / (20 * MB) <= 1.08)
    # Xray itself is restarted by the admin: the bytes from right before it count
    with Client("VLESS TCP REALITY Vision", u) as c:
        before = settled("restart", 0)
        run0 = started("xray")
        c.get(10 * MB)
        api.must("POST", "/api/xray/servers/local/repair")
        check("Xray restarts when the admin asks for it", until(lambda: started("xray") != run0, 60) is not None)
    check("… everyone gets in again", connects("VLESS TCP REALITY Vision", u, 30) is not None)
    counted = settled("restart", before + 9 * MB) - before
    check(f"… and no byte is lost or counted twice ({counted / MB:.1f} of 10 MB)", 0.98 <= counted / (10 * MB) <= 1.08)
    for b in bys:
        if b.way in ("wg", "awg", "hy2"):
            b.still("restarts of the panel and of Xray")
    api.must("DELETE", f"/api/users/{u['id']}")


def awg_values() -> dict[str, str]:
    """The values every AmneziaWG config of this server shares with it, as they stand in its own config."""
    t = Path("/etc/amnezia/amneziawg/awg0.conf").read_text(encoding="utf8")
    return {k: v for k, v in re.findall(r"^(S[1-4]|H[1-4]|HeaderProtectionKey|RandomTrailers|ContentPaddingAddition)\s*=\s*(.+?)\s*$", t.split("[Peer]")[0], re.M)}


def moved_to_31(b: Bystander, old: dict[str, str]) -> None:
    """A server with older values got the 3.1 ones: a config from before is over, the one of now is not."""
    now = awg_values()
    check("awg: a server with older values has the 3.1 ones after the update", all(now.get(k) for k in ("HeaderProtectionKey", "RandomTrailers", "ContentPaddingAddition")), f"{sorted(old)} -> {sorted(now)}")
    check("awg: … a config from before no longer gets in", until(lambda: b.load.poll() is not None, 60) is not None and not b.client.reaches())
    b.client.close()
    b.client = Client("awg", user("bystander"), b.client.ns)
    check("awg: … and the bystander is back with the config of now", until(b.client.reaches, 30) is not None, b.client.said())
    b.load = b.client.drip()


def update(new: str, bys: list[Bystander]) -> None:
    """The panel of the last release is replaced by this one while customers of every core are connected, as «Update» does.
    Nobody is cut off, with one exception: the owner has every server with older AmneziaWG values moved to 3.1, once."""
    ways = [b.way for b in bys]
    old = awg_values()
    u = user("bystander")
    # 4.2 and older took an account made while Xray runs without a word and did not let it in before Xray's next restart
    stuck = make("stuck")
    # a key of WireGuard is one device: a second client with the bystander's own would take its connection, for longer than
    # its download waits. So who comes back with an old config there is an account of its own.
    before = make("before")
    time.sleep(40)
    runs = {way: started(way) for way in ways}
    moved = used("bystander")
    run(["install", "-m", "755", new, "/usr/local/bin/kanki-panel.new"])
    run(["mv", "/usr/local/bin/kanki-panel.new", "/usr/local/bin/kanki-panel"])
    run(["systemctl", "restart", "kanki-panel"])
    check("update: the new panel answers", L.wait("the panel", lambda: api.call("GET", "/api/me")[0] == 200, 90) is not None)
    # everything the new version looks at, repairs and writes at its start and in its first rounds
    time.sleep(150)
    for b in bys:
        if b.way == "awg" and "HeaderProtectionKey" not in old:
            moved_to_31(b, old)
        else:
            b.still("the update")
    shared = awg_values()
    for way in ways:
        check(f"{way}: the core was not restarted by the update", started(way) == runs[way])
        t = connects(way, before if way in ("wg", "awg") else u, 30)
        check(f"{way}: the old config still works ({s(t)})", t is not None)
    for way in ways[-2:]:
        t = connects(way, stuck, 100)
        check(f"{way}: an account the old version had left outside gets in ({s(t)})", t is not None)
    n = make("after")
    for way in ways:
        t = connects(way, n)
        check(f"{way}: an account made after the update connects ({s(t)})", t is not None)
        check(f"{way}: … and Xray, or the core, still runs as it did", started(way) == runs[way])
    grown = used("bystander") - moved
    check(f"update: the traffic goes on being counted, once ({grown / MB:.0f} MB in about four minutes)", 2 * MB < grown < 60 * MB)
    for b in bys:
        b.still("the first accounts of the new version")
    check("awg: its values did not change again", awg_values() == shared)


PARTS = ("wg", "awg", "hy2", "xray", "devices-kernel", "devices-user", "admin", "update")
VISION = "VLESS TCP REALITY Vision"


def main() -> int:
    if os.environ.get("KANKI_LIVE_TEST") != "1" or os.geteuid() != 0 or len(sys.argv) != 3 or sys.argv[2] not in PARTS:
        print(__doc__)
        return 2
    if Path("/etc/kanki").exists():
        print("Kanki is already on this machine: this test is only for an empty one")
        return 2
    part = sys.argv[2]
    cores, xray = {
        "wg": (["wg"], False),
        "awg": (["awg"], False),
        "hy2": (["hy2"], False),
        "xray": ([], True),
        "devices-kernel": (["wg", "awg"], False),
        "devices-user": (["hy2"], True),
        "admin": (["wg", "awg", "hy2"], True),
        "update": (["wg", "awg", "hy2"], True),
    }[part]
    L.HOST_IP, L.CLIENT_IP = HOST, "28.97.0.2"
    L.prepare(os.environ["OLD"] if part == "update" else sys.argv[1])
    add_network("cl2", 98)
    add_network("web", 99)
    run(["ip", "-n", "web", "route", "add", "default", "via", "28.99.0.1"])
    (WORK / "web.py").write_text(WEB, encoding="utf8")
    web = subprocess.Popen(["ip", "netns", "exec", "web", sys.executable, str(WORK / "web.py")])
    try:
        L.install_panel()
        api.must("PUT", "/api/servers/local", {"addr": HOST})
        make("bystander", max_connections=9, traffic_limit_gb=100)
        cores = [c for c in cores if L.switch_on(c)]
        kinds: list[str] = []
        if xray:
            targets = api.must("GET", "/api/xray")["targets"]
            api.must("POST", "/api/servers/local/cores", {"xray": True})
            made, ids = L.make_inbounds(targets[0])
            INBOUNDS.update(ids)
            L.inbounds_run(made, ids)
            kinds = [k for k, _ in made]
        api.must("POST", "/api/nodes/local/sync")
        if part == "xray":
            bys = [Bystander(VISION, 0), Bystander("Shadowsocks 2022", 1)]
            life(VISION, bys[0])
            life("Shadowsocks 2022", bys[1])
            every_inbound(kinds)
            inbound_changes(bys)
        elif part == "devices-kernel":
            devices("wg")
            devices("awg")
            moves("wg")
            switches("wg", "awg")
        elif part == "devices-user":
            devices("hy2")
            devices(VISION)
            moves("hy2")
            moves(VISION)
            switches("hy2", VISION)
        elif part == "admin":
            bys = [Bystander(w, i) for i, w in enumerate([*cores, VISION])]
            switches("wg", VISION)
            switches("awg", "hy2")
            panel_restart(bys)
        elif part == "update":
            update(sys.argv[1], [Bystander(w, i) for i, w in enumerate([*cores, VISION, "Shadowsocks 2022"])])
        else:
            life(part, Bystander(part, 0))
        # (without a report bot the panel says so: that is no fault of this machine)
        ev = [e for e in api.must("GET", "/api/events?limit=200&open=1")["events"] if e["kind"] != "no_report_bot"]
        check("no fault is open at the end", not ev, json.dumps(ev)[:800])
    finally:
        web.kill()
    print("\n" + ("everything works" if not L.failures else f"{len(L.failures)} failure(s): " + "; ".join(L.failures)))
    return 1 if L.failures else 0


if __name__ == "__main__":
    sys.exit(main())
