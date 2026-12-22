#!/usr/bin/env python3
"""The product for real, on a throwaway machine (GitHub Actions; never a server with users): the panel is installed by
its own installer, every core is switched on in the panel one by one, a client in a network namespace connects through
each of them and opens a public site, then the settings, the firewall and the switches are used while it checks what is
left behind.

    sudo KANKI_LIVE_TEST=1 python3 scripts/cores_live.py <kanki-panel program>
"""
from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any, Callable

ROOT = Path(__file__).resolve().parent.parent
DOMAIN = "panel.kanki.test"
HOST_IP, CLIENT_IP = "10.99.0.1", "10.99.0.2"
PASSWORD = "live-test-password-1"
PANEL = "http://127.0.0.1:21000"
SITE = "https://www.cloudflare.com/cdn-cgi/trace"
# not under /tmp: the panel's service has a /tmp of its own, and the certificate program runs inside it
WORK = Path("/opt/kanki-live")
failures: list[str] = []


def run(args: list[str], timeout: int = 60, ok: bool = True, text_in: str | None = None) -> str:
    """Runs a program; its output (both streams). `ok`: a failure ends the test."""
    p = subprocess.run(args, input=text_in, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout, check=False)
    if ok and p.returncode != 0:
        print(p.stdout[-6000:])
        raise SystemExit(f"{' '.join(args)[:200]} ended with {p.returncode}")
    return p.stdout


def works(args: list[str], timeout: int = 60) -> bool:
    try:
        return subprocess.run(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=timeout, check=False).returncode == 0
    except subprocess.TimeoutExpired:
        return False


def check(name: str, good: bool, info: str = "") -> bool:
    print(("ok   " if good else "FAIL ") + name + ("" if good or not info else f"\n     {info}"), flush=True)
    if not good:
        failures.append(name)
    return good


def wait(what: str, test: Callable[[], Any], secs: int) -> Any:
    """Polls until `test` gives something true; None after `secs`."""
    end = time.monotonic() + secs
    while time.monotonic() < end:
        v = test()
        if v:
            return v
        time.sleep(3)
    print(f"     waited {secs} s for {what}")
    return None


def client(args: list[str], timeout: int = 40) -> tuple[bool, str]:
    """The same as `run`, from the client's network namespace."""
    try:
        p = subprocess.run(["ip", "netns", "exec", "cl", *args], text=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout, check=False)
        return p.returncode == 0, p.stdout
    except subprocess.TimeoutExpired:
        return False, "timed out"


# ---------------------------------------------------------------- the panel's API
class Api:
    def __init__(self) -> None:
        self.cookie = ""

    def call(self, method: str, path: str, body: Any = None) -> tuple[int, Any]:
        data = None if body is None else json.dumps(body).encode()
        rq = urllib.request.Request(PANEL + path, data=data, method=method, headers={"Content-Type": "application/json", "X-Kanki-Admin": "1", "Host": DOMAIN, "Cookie": self.cookie})
        try:
            with urllib.request.urlopen(rq, timeout=90) as r:
                raw, code, cookie = r.read(), r.status, r.headers.get("Set-Cookie", "")
        except urllib.error.HTTPError as e:
            raw, code, cookie = e.read(), e.code, ""
        except (urllib.error.URLError, TimeoutError, ConnectionError) as e:
            return 0, {"error": str(e)}
        if path == "/api/login" and cookie:
            self.cookie = cookie.split(";")[0]
        try:
            return code, json.loads(raw)
        except ValueError:
            return code, raw.decode(errors="replace")

    def must(self, method: str, path: str, body: Any = None) -> Any:
        code, v = self.call(method, path, body)
        # the panel starts itself anew when a core was installed: a question asked in that second is asked again
        end = time.monotonic() + 15
        while code == 0 and method == "GET" and time.monotonic() < end:
            time.sleep(0.5)
            code, v = self.call(method, path, body)
        if code not in (200, 201):
            raise SystemExit(f"{method} {path}: {code} {str(v)[:400]}")
        return v


api = Api()


def me() -> dict[str, Any]:
    return next(s for s in api.must("GET", "/api/servers")["servers"] if s["local"])


# ---------------------------------------------------------------- the machine
def prepare(program: str) -> None:
    WORK.mkdir(parents=True, exist_ok=True)
    shutil.copy(program, "/usr/local/bin/kanki-panel")
    os.chmod("/usr/local/bin/kanki-panel", 0o755)
    with open("/etc/hosts", "a", encoding="utf8") as f:
        f.write(f"127.0.0.1 {DOMAIN}\n")
    # a certificate authority of this test, trusted by the machine, and a certbot that signs with it
    run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "30", "-subj", "/CN=Kanki live test", "-keyout", str(WORK / "ca.key"), "-out", str(WORK / "ca.pem")])
    shutil.copy(WORK / "ca.pem", "/usr/local/share/ca-certificates/kanki-live.crt")
    run(["update-ca-certificates"])
    stub = Path("/usr/local/bin/certbot")
    stub.write_text(
        "#!/bin/bash\n# the live test's own certificate authority in place of Let's Encrypt\nset -e\nd=\nwhile [ $# -gt 0 ]; do case \"$1\" in -d) d=\"$2\"; shift;; esac; shift; done\n[ -n \"$d\" ] || exit 0\n"
        "l=/etc/letsencrypt/live/$d; mkdir -p \"$l\"\n"
        "openssl req -newkey rsa:2048 -nodes -subj \"/CN=$d\" -keyout \"$l/.key\" -out \"$l/.csr\" 2>/dev/null\n"
        f"openssl x509 -req -in \"$l/.csr\" -CA {WORK}/ca.pem -CAkey {WORK}/ca.key -CAcreateserial -days 80 -extfile <(echo \"subjectAltName=DNS:$d\") -out \"$l/.cert\" 2>/dev/null\n"
        f"cat \"$l/.cert\" {WORK}/ca.pem > \"$l/.full\"\n"
        "mv -f \"$l/.key\" \"$l/privkey.pem\"; mv -f \"$l/.cert\" \"$l/cert.pem\"; mv -f \"$l/.full\" \"$l/fullchain.pem\"\n",
        encoding="utf8",
    )
    stub.chmod(0o755)
    # the client: a namespace of its own, next to the server
    run(["ip", "netns", "add", "cl"])
    run(["ip", "link", "add", "vh0", "type", "veth", "peer", "name", "vc0", "netns", "cl"])
    run(["ip", "addr", "add", f"{HOST_IP}/24", "dev", "vh0"])
    run(["ip", "link", "set", "vh0", "up"])
    run(["ip", "-n", "cl", "addr", "add", f"{CLIENT_IP}/24", "dev", "vc0"])
    run(["ip", "-n", "cl", "link", "set", "vc0", "up"])
    run(["ip", "-n", "cl", "link", "set", "lo", "up"])
    Path("/etc/netns/cl").mkdir(parents=True, exist_ok=True)
    Path("/etc/netns/cl/resolv.conf").write_text("nameserver 1.1.1.1\n", encoding="utf8")
    # the client finds the server's domain at the server, not at itself
    Path("/etc/netns/cl/hosts").write_text(f"127.0.0.1 localhost\n{HOST_IP} {DOMAIN}\n", encoding="utf8")


CORE_PROGRAMS = ["wg", "awg", "hysteria", "kanki-xray"]


def install_panel() -> None:
    answers = ["1", DOMAIN, "admin@kanki.test", "2053", "admin", PASSWORD, HOST_IP, "Live", "21000", "", "Y"]
    env = dict(os.environ, KANKI_LOCAL_BIN="1", TERM="dumb")
    p = subprocess.run(["bash", str(ROOT / "install.sh")], input="\n".join(answers) + "\n", text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=900, check=False, env=env)
    if not check("the installer installs the panel", p.returncode == 0, p.stdout[-3000:]):
        raise SystemExit(1)
    have = [c for c in CORE_PROGRAMS if shutil.which(c)]
    check("the panel's install brings no core", not have, f"found: {have}")
    check("the panel answers", bool(wait("the panel", lambda: api.call("GET", "/api/me")[0] in (200, 401), 60)))
    code, v = api.call("POST", "/api/login", {"username": "admin", "password": PASSWORD})
    if not check("the admin signs in", code == 200 and bool(api.cookie), f"{code} {v}"):
        raise SystemExit(1)
    check("the web server serves it with its certificate", works(["curl", "-fsS", "-m", "15", "-o", "/dev/null", f"https://{DOMAIN}:2053/admin"]))


UNITS = {"wg": "wg-quick@wg0", "awg": "awg-quick@awg0", "hy2": "hysteria-server"}


def active(unit: str) -> bool:
    return works(["systemctl", "is-active", "--quiet", unit])


def switch_on(core: str) -> bool:
    """The core's switch in the panel: installs exactly that core."""
    others = [c for c in UNITS if c != core and not active(UNITS[c])]
    api.must("POST", "/api/servers/local/cores", {core: True})

    def there() -> Any:
        c = me()["switches"]["cores"][core]
        return "failed" if (c.get("setup") or {}).get("state") == "failed" else c.get("installed") and active(UNITS[core]) and "on"

    got = wait(f"{core} to be installed", there, 700)
    info = "" if got == "on" else json.dumps(me()["switches"]["cores"][core].get("setup"))[-1500:]
    good = check(f"{core}: its switch installs and starts it", got == "on", info)
    check(f"{core}: nothing else came with it", all(not active(UNITS[c]) for c in others))
    return good


def config(user: dict[str, Any], proto: str) -> str:
    q = urllib.parse.urlencode({"sub": user["subscription_id"], "node": "local"})
    code, v = api.call("GET", f"/api/config/{user['id']}/{proto}/text?{q}")
    if code != 200:
        check(f"{proto}: its config is given", False, f"{code} {v}")
        return ""
    return str(v)


def opens_site(extra: list[str], secs: int = 45) -> tuple[bool, str]:
    end, out = time.monotonic() + secs, ""
    while time.monotonic() < end:
        good, out = client(["curl", "-4", "-sS", "-m", "10", *extra, SITE], 15)
        if good and "ip=" in out:
            return True, out
        time.sleep(2)
    return False, out


def through_wireguard(core: str, user: dict[str, Any]) -> bool:
    """A WireGuard or AmneziaWG client: the handshake, a public site, a name over UDP, and what must stay closed."""
    text = config(user, {"wg": "wireguard", "awg": "amneziawg"}[core])
    if not text:
        return False
    f = {m[0].strip(): m[1].strip() for m in re.findall(r"^(\w+)\s*=\s*(.+)$", text, re.M)}
    keep = "\n".join(line for line in text.splitlines() if not re.match(r"\s*(Address|DNS|MTU)\s*=", line))
    conf = WORK / f"{core}.conf"
    conf.write_text(keep + "\n", encoding="utf8")
    dev = f"c{core}"
    run(["ip", "-n", "cl", "link", "add", dev, "type", {"wg": "wireguard", "awg": "amneziawg"}[core]])
    run(["ip", "netns", "exec", "cl", core, "setconf", dev, str(conf)])
    run(["ip", "-n", "cl", "addr", "add", f["Address"], "dev", dev])
    run(["ip", "-n", "cl", "link", "set", dev, "mtu", f["MTU"], "up"])
    run(["ip", "-n", "cl", "route", "replace", "default", "dev", dev])
    good, out = opens_site([])
    check(f"{core}: a client opens a site through it", good, out[-300:])
    check(f"{core}: UDP goes through it", client(["dig", "+time=4", "+tries=3", "+short", "@1.1.1.1", "example.com"])[1].strip() != "")
    check(f"{core}: big pages are not cut (MTU)", client(["curl", "-4", "-fsS", "-m", "30", "-o", "/dev/null", "https://www.wikipedia.org/"])[0])
    check(f"{core}: a user cannot reach the panel's own ports", not client(["curl", "-s", "-m", "4", "-o", "/dev/null", "http://10.66.0.1:21000/"], 8)[0] and not client(["curl", "-s", "-m", "4", "-o", "/dev/null", "http://10.67.0.1:21000/"], 8)[0])
    check(f"{core}: a user cannot reach the cloud's metadata", not client(["curl", "-s", "-m", "4", "-o", "/dev/null", "http://169.254.169.254/"], 8)[0])
    run(["ip", "-n", "cl", "link", "del", dev])
    return good


def with_proxy(name: str, args: list[str], port: int) -> bool:
    """A client program that offers a SOCKS port: a public site through it, and nothing private."""
    log = (WORK / f"{re.sub(r'[^a-z0-9]+', '-', name.lower())}.log").open("w", encoding="utf8")
    p = subprocess.Popen(["ip", "netns", "exec", "cl", *args], stdout=log, stderr=subprocess.STDOUT)
    try:
        time.sleep(2)
        socks = ["--socks5-hostname", f"127.0.0.1:{port}"]
        good, out = opens_site(socks)
        check(f"{name}: a client opens a site through it", good, out[-300:] + Path(log.name).read_text(encoding="utf8")[-2500:])
        if good:
            check(f"{name}: a user cannot reach the server's own ports", not client(["curl", "-s", "-m", "5", "-o", "/dev/null", *socks, "http://127.0.0.1:21000/"], 10)[0])
        return good
    finally:
        p.terminate()
        p.wait(10)
        log.close()


def through_hysteria(user: dict[str, Any], name: str = "hy2") -> bool:
    link = config(user, "hysteria2").strip()
    if not link:
        return False
    conf = WORK / "hy2.json"
    conf.write_text(json.dumps({"server": link.split("#")[0], "socks5": {"listen": "127.0.0.1:1080"}}), encoding="utf8")
    return with_proxy(name, ["hysteria", "client", "-c", str(conf)], 1080)


# ---------------------------------------------------------------- Xray
def make_inbounds(target: str) -> tuple[list[tuple[str, dict[str, Any]]], dict[str, str]]:
    """One inbound of every kind on this server: what they are, and their ids by name (those that were saved)."""
    keys = api.must("POST", "/api/xray/keys")
    reality = {"security": "reality", "dest": target, "names": target.split(":")[0], "private": keys["private"], "public": keys["public"], "short_ids": ",".join(keys.get("short_ids") or [keys["short_id"]]), "fp": "chrome"}
    kinds: list[tuple[str, dict[str, Any]]] = [
        ("VLESS TCP REALITY Vision", dict(reality, protocol="vless", network="tcp", flow="xtls-rprx-vision", port=24431)),
        ("VLESS XHTTP REALITY", dict(reality, protocol="vless", network="xhttp", mode="auto", port=24432)),
        ("VLESS gRPC REALITY", dict(reality, protocol="vless", network="grpc", port=24433)),
        ("VLESS WebSocket", {"protocol": "vless", "network": "ws", "security": "tls", "acme": True, "sni": DOMAIN, "port": 24434}),
        ("Trojan TCP TLS", {"protocol": "trojan", "network": "tcp", "security": "tls", "acme": True, "sni": DOMAIN, "port": 24435}),
        ("VMess HTTPUpgrade", {"protocol": "vmess", "network": "httpupgrade", "security": "none", "port": 24436}),
        ("VLESS XHTTP encrypted", {"protocol": "vless", "network": "xhttp", "mode": "auto", "security": "none", "vless_enc": "random", "port": 24439}),
        ("VLESS mKCP", {"protocol": "vless", "network": "kcp", "security": "none", "vless_enc": "random", "port": 24437}),
        ("Shadowsocks 2022", {"protocol": "shadowsocks", "network": "tcp", "security": "none", "ss_method": "2022-blake3-aes-128-gcm", "port": 24438}),
    ]
    for name, ib in kinds:
        code, v = api.call("POST", "/api/xray/inbounds", dict(ib, id="", enabled=True, remark=name, server="local", sniffing=True))
        check(f"Xray: {name} is saved", code == 200, f"{code} {v}")
    return kinds, {x["remark"]: x["id"] for x in api.must("GET", "/api/xray")["inbounds"]}


def inbounds_run(kinds: list[tuple[str, dict[str, Any]]], by_name: dict[str, str]) -> bool:
    """Every saved inbound listens."""

    def running() -> bool:
        s = next((x for x in api.must("GET", "/api/xray")["servers"] if x["server"] == "local"), {})
        st = s.get("status") or {}
        ports = run(["ss", "-Htuln"])
        return bool(st.get("active")) and all(f":{ib['port']} " in ports for n, ib in kinds if n in by_name)

    up = wait("Xray with every inbound", running, 300)
    return check("Xray: installed, checked and listening on every inbound", bool(up), run(["journalctl", "-u", "kanki-xray", "-u", "kanki-panel", "-n", "25", "--no-pager"], ok=False)[-2500:])


def xray_client(user: dict[str, Any], inbound: str) -> tuple[dict[str, Any], int]:
    """The client config the panel gives for one inbound, as this test needs it, and its SOCKS port (0 = none given)."""
    code, v = api.call("GET", f"/api/xray/inbounds/{inbound}/client/{user['id']}")
    if code != 200:
        return {"error": f"{code} {v}"}, 0
    conf: dict[str, Any] = v["config"]
    port = next(i["port"] for i in conf["inbounds"] if i["protocol"] == "socks")
    # the client keeps private addresses to itself; without that rule they reach the server, which must refuse them
    (conf.get("routing") or {}).pop("rules", None)
    conf["log"] = {"loglevel": "info"}
    for o in conf["outbounds"]:
        # Xray knows only the public authorities: it is told of this test's own
        if (o.get("streamSettings") or {}).get("security") == "tls":
            o["streamSettings"]["tlsSettings"]["certificates"] = [{"usage": "verify", "certificateFile": str(WORK / "ca.pem")}]
    return conf, int(port)


def xray_inbounds(user: dict[str, Any], target: str) -> None:
    kinds, by_name = make_inbounds(target)
    if not inbounds_run(kinds, by_name):
        return
    conf = json.loads(Path("/etc/kanki/xray/config.json").read_text(encoding="utf8"))
    rs = [i["streamSettings"]["realitySettings"] for i in conf["inbounds"] if (i.get("streamSettings") or {}).get("security") == "reality"]
    check("Xray: a stranger's connection to a REALITY target is slowed down", bool(rs) and all(r.get("limitFallbackDownload") and r.get("limitFallbackUpload") for r in rs))
    for name in [n for n, _ in kinds if n in by_name]:
        client_conf, port = xray_client(user, by_name[name])
        if not check(f"Xray: {name} gives a client config", port > 0, str(client_conf)[:400]):
            continue
        f = WORK / "xc.json"
        f.write_text(json.dumps(client_conf), encoding="utf8")
        with_proxy(f"Xray {name}", ["/usr/local/bin/kanki-xray", "run", "-c", str(f)], port)
    seen = client(["openssl", "s_client", "-connect", f"{HOST_IP}:24435", "-servername", DOMAIN, "-verify_return_error", "-verify_hostname", DOMAIN, "-brief"], 15)
    check("Xray: a TLS inbound shows the domain's own certificate", seen[0], seen[1][-500:])
    # the port of a deleted inbound closes
    api.must("DELETE", f"/api/xray/inbounds/{by_name['VLESS WebSocket']}")
    check("Xray: a deleted inbound's port is closed", bool(wait("the port to close", lambda: ":24434 " not in run(["ss", "-Htln"]), 90)))


# ---------------------------------------------------------------- settings, firewall, switches
def hysteria_settings(user: dict[str, Any]) -> None:
    api.must("PUT", "/api/settings", {"hy2_idle": "60", "hy2_udp_idle": "90", "hy2_down": "80", "hy2_ignore_bw": "1"})
    conf = Path("/etc/hysteria/config.yaml")
    got = wait("Hysteria's settings", lambda: "maxIdleTimeout: 60s" in conf.read_text(encoding="utf8"), 90)
    check("hy2: its settings reach the server and it still runs", bool(got) and bool(wait("Hysteria", lambda: active("hysteria-server"), 20)))
    through_hysteria(user, "hy2 with settings")


def bbr() -> None:
    now = run(["sysctl", "-n", "net.ipv4.tcp_congestion_control", "net.core.default_qdisc", "net.core.rmem_max", "net.core.netdev_max_backlog"]).split()
    check("BBR and the UDP buffers are set", now[:2] == ["bbr", "fq"] and int(now[2]) >= 16777216 and int(now[3]) >= 16384, " ".join(now))
    files = [p.name for p in Path("/etc/sysctl.d").glob("*kanki*")]
    check("one file holds the kernel's settings", files == ["99-kanki.conf"], str(files))


def rules() -> set[str]:
    return {line.split()[0] for line in run(["ufw", "status"], ok=False).splitlines() if " ALLOW " in line and "(v6)" not in line}


def firewall(user: dict[str, Any], up: set[str]) -> None:
    api.must("POST", "/api/firewall/local/guard", {"on": True})

    def confirmed() -> bool:
        x = next(s for s in api.must("GET", "/api/firewall")["servers"] if s["id"] == "local")
        return bool(x["on"] and x["confirmed"])

    check("firewall: on, and the panel confirms the server still works", bool(wait("the firewall", confirmed, 200)), str(api.must("GET", "/api/firewall")["servers"][0])[:600])
    open_now = rules()
    check("firewall: SSH and the panel stay open", {"22/tcp", "2053/tcp"} <= open_now, str(open_now))
    known = {"22", "80", "2053"} | {str(p) for p in me()["ports"].values()} | {str(p) for p in range(24431, 24440)}
    extra = sorted(r for r in open_now if r.split("/")[0] not in known)
    check("firewall: nothing else is open", not extra, str(extra))
    if "awg" in up:
        through_wireguard("awg", user)
    if "hy2" in up:
        through_hysteria(user, "hy2 behind the firewall")
    api.must("POST", "/api/firewall/local/guard", {"on": False})
    check("firewall: off again", bool(wait("ufw off", lambda: "inactive" in run(["ufw", "status"], ok=False), 60)))


def switch_off(core: str) -> None:
    port = me()["ports"].get(core)
    api.must("POST", "/api/servers/local/cores", {core: False})
    check(f"{core}: its switch stops it", bool(wait(f"{core} to stop", lambda: not active(UNITS[core]), 90)))
    if port:
        check(f"{core}: its port is closed", bool(wait("the port to close", lambda: f":{port} " not in run(["ss", "-Huln"]), 60)))


def main() -> int:
    if os.environ.get("KANKI_LIVE_TEST") != "1" or os.geteuid() != 0 or len(sys.argv) != 2:
        print(__doc__)
        return 2
    if Path("/etc/kanki").exists():
        print("Kanki is already on this machine: this test is only for an empty one")
        return 2
    prepare(sys.argv[1])
    install_panel()
    api.must("PUT", "/api/servers/local", {"addr": HOST_IP})
    api.must("PUT", "/api/settings", {"default_tier": "vip"})
    api.must("POST", "/api/users", {"username": "live1", "traffic_limit_gb": 10, "days": 5, "max_connections": 5, "tier": "vip", "protocols": ["xray", "hy2", "awg", "wg"], "nodes": ["local"]})
    user = next(u for u in api.must("GET", "/api/users") if u["username"] == "live1")
    up = {c for c in ("wg", "awg", "hy2") if switch_on(c)}
    api.must("POST", "/api/nodes/local/sync")
    for c in ("wg", "awg"):
        if c in up:
            through_wireguard(c, user)
    if "hy2" in up:
        through_hysteria(user)
        hysteria_settings(user)
    bbr()
    x = api.must("GET", "/api/xray")
    api.must("POST", "/api/servers/local/cores", {"xray": True})
    xray_inbounds(user, x["targets"][0])
    used = wait("the traffic to be counted", lambda: next(u for u in api.must("GET", "/api/users") if u["username"] == "live1")["used_bytes"] > 0, 120)
    check("the user's traffic is counted", bool(used))
    firewall(user, up)
    for c in sorted(up):
        switch_off(c)
    ev = api.must("GET", "/api/events?limit=200")["events"]
    check("the log holds what was done", any(e["kind"] == "action" for e in ev))
    print("\n" + ("everything works" if not failures else f"{len(failures)} failure(s): " + "; ".join(failures)))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
