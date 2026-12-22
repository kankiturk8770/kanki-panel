#!/usr/bin/env python3
"""What the settings do and what other people's apps make of our subscription, for real, on a throwaway machine (GitHub
Actions; never a server with users).

    sudo KANKI_LIVE_TEST=1 python3 scripts/options_live.py <kanki-panel program> <part>

Parts: xray-options (inbounds, outbounds, balancers, DNS, lists), core-options (AmneziaWG's generations, Hysteria2's
disguises and hopping), apps (mihomo and sing-box: MIHOMO and SINGBOX name the programs).
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

import cores_live as L
import life_live as F
from cores_live import WORK, api, check, run

WEB = f"http://{F.WEB_IP}/hello"


# ---------------------------------------------------------------- Xray
def more_inbounds(target: str) -> dict[str, dict[str, Any]]:
    keys = api.must("POST", "/api/xray/keys")
    reality = {"security": "reality", "dest": target, "names": target.split(":")[0], "private": keys["private"], "public": keys["public"], "short_ids": keys["short_id"], "fp": "chrome"}
    tls = {"security": "tls", "acme": True, "sni": L.DOMAIN}
    return {
        "TLS with ECH": dict(tls, protocol="vless", network="tcp", port=25001, more={"ech": "www.example.com", "curves": "X25519MLKEM768, X25519", "tls_max": "1.3", "ext": [{"name": "Relay", "host": "relay.example.com", "port": 8443}]}),
        "XHTTP REALITY with options": dict(reality, protocol="vless", network="xhttp", port=25002, x_padding="200-400", more={"xhttp": {"scMaxEachPostBytes": 500000, "noSSEHeader": True}, "headers": {"X-Test": "1"}, "sock": {"tcpKeepAliveIdle": 60, "tcpCongestion": "bbr"}}),
        "XHTTP in pieces": dict(protocol="vless", network="xhttp", security="none", vless_enc="random", port=25003, more={"mask": {"tcp": [{"type": "fragment", "settings": {"packets": "1-3", "length": "20-60", "delay": "1-3"}}]}}),
        "mKCP disguised": dict(protocol="vless", network="kcp", security="none", vless_enc="random", port=25004, more={"mask": {"udp": [{"type": "salamander", "settings": {"password": "live-test"}}]}, "kcp_cwnd": 2, "kcp_window": 4194304}),
    }


def xray_options(target: str) -> None:
    u = F.user("bystander")
    kinds = more_inbounds(target)
    for name, ib in kinds.items():
        code, v = api.call("POST", "/api/xray/inbounds", dict(ib, id="", enabled=True, remark=name, server="local", sniffing=True))
        check(f"Xray: {name} is saved, and Xray took it first", code == 200 and v.get("checked") is True, f"{code} {v}")
    code, v = api.call("POST", "/api/xray/inbounds", dict(kinds["XHTTP in pieces"], id="", enabled=True, remark="bad", port=25009, server="local", more={"json": {"streamSettings": {"network": "nothing"}}}))
    check("Xray: what it does not take is not saved", code == 400, f"{code} {v}")
    own = {
        "to the web": {"protocol": "tunnel", "port": 25005, "more": {"to": F.WEB_IP, "to_port": 80, "nets": "tcp"}},
        "a proxy": {"protocol": "mixed", "port": 25006, "more": {"user": "me", "pass": "my-secret-1"}},
    }
    for name, ib in own.items():
        code, v = api.call("POST", "/api/xray/inbounds", dict(ib, id="", enabled=True, remark=name, server="local", network="tcp", security="none"))
        check(f"Xray: {name} is saved", code == 200, f"{code} {v}")
    F.INBOUNDS.update({i["remark"]: i["id"] for i in api.must("GET", "/api/xray")["inbounds"]})
    for name in kinds:
        t = F.connects(name, u)
        with F.Client(name, u) as c:
            check(f"Xray: {name}: a client connects ({F.s(t)})", t is not None, c.said())

    def curl(*args: str) -> str:
        return L.client(["curl", "-4", "-sS", "-m", "6", *args], 12)[1]

    t = F.until(lambda: curl(f"http://{F.HOST}:25005/hello") == "hello", F.SOON)
    check(f"Xray: the tunnel to one address leads there ({F.s(t)})", t is not None)
    check("Xray: the proxy lets its one account in", curl("-x", f"socks5h://me:my-secret-1@{F.HOST}:25006", WEB) == "hello")
    check("Xray: … and nobody else", curl("-x", f"socks5h://{F.HOST}:25006", WEB) != "hello" and curl("-x", f"http://me:wrong@{F.HOST}:25006", WEB) != "hello")
    links = subscription(u, "v2rayNG/2.3")
    check("Xray: another address of an inbound is one more link", "@relay.example.com:8443" in links)
    ways(u)


def ways(u: dict[str, Any]) -> None:
    """Outbounds, a balancer, names of its own, rules: what a user's traffic really does."""
    say = {"tag": "test", "kind": "freedom", "try": True}
    v = api.must("POST", "/api/xray/outs/check", say)
    check(f"outbounds: a direct one is tried and works ({v})", v.get("ok") is True)
    v = api.must("POST", "/api/xray/outs/check", dict(say, kind="socks", address="127.0.0.1", port=9))
    check(f"outbounds: one that leads nowhere says why ({v})", v.get("ok") is False and "refused" in v.get("error", ""))
    outs = [
        {"tag": "cut", "kind": "freedom", "more": {"strategy": "UseIP", "frag": "1-3", "frag_len": "20-40", "frag_wait": "1-2"}},
        {"tag": "dead", "kind": "socks", "address": "127.0.0.1", "port": 9},
        {"tag": "no", "kind": "blackhole", "more": {"reply": True}},
    ]
    want = {
        "outs": outs,
        "balancers": [{"tag": "best", "members": ["cut", "dead"], "how": "leastPing", "fallback": "dead"}],
        "probe_url": WEB,
        "probe_every": 10,
        "dns_more": {"servers": [{"address": "localhost"}], "hosts": f"fixed.kanki.test {F.WEB_IP}\nblocked.kanki.test {F.WEB_IP}"},
        "rule_list": [{"name": "no", "domain": "full:blocked.kanki.test", "outbound": "no"}, {"name": "best", "domain": "domain:kanki.test", "outbound": "best"}],
    }
    v = api.must("PUT", "/api/xray", want)
    check("ways: Xray tried them before they were saved", v.get("checked") is True, str(v))
    code, v = api.call("PUT", "/api/xray", {"rules": '[{"type":"field","domain":["geosite:no-such-list"],"outboundTag":"direct"}]'})
    check("ways: a rule Xray does not take is not saved", code == 400, f"{code} {v}")
    way = F.VISION
    with F.Client(way, u) as c:
        t = F.until(lambda: c.curl("http://fixed.kanki.test/hello", secs=5)[1] == "hello", F.SOON + 30)
        check(f"ways: a name of its own goes through the balancer's best outbound ({F.s(t)})", t is not None, c.said())
        check("ways: a blocked name does not open", c.curl("http://blocked.kanki.test/hello", secs=5)[1] != "hello")
    api.must("PUT", "/api/xray", {"geo": "iran", "block_malware": True, "block_ads": True})
    conf = Path("/etc/kanki/xray/config.json")

    def there() -> bool:
        return '"geodata"' in conf.read_text(encoding="utf8") and L.active("kanki-xray")

    check("lists: the Iranian ones are on the server, and Xray runs with them", F.until(there, 180) is not None, run(["journalctl", "-u", "kanki-panel", "-u", "kanki-xray", "-n", "20", "--no-pager"], ok=False)[-1500:])
    t = F.connects(way, u)
    check(f"lists: a client connects ({F.s(t)})", t is not None)


# ---------------------------------------------------------------- AmneziaWG and Hysteria2
def core_options() -> None:
    u = F.user("bystander")
    for gen in (1, 2, 3):
        code, v = api.call("POST", "/api/servers/local/awg", {"gen": gen})
        if code != 200 and "at most" in str(v):
            print(f"     generation {gen}: {v}")
            continue
        check(f"awg: values of generation {gen} are taken", code == 200, f"{code} {v}")
        t = F.connects("awg", u)
        check(f"awg: generation {gen}: the new config works ({F.s(t)})", t is not None, F.config(u, "amneziawg"))
    api.must("PUT", "/api/settings", {"awg_sign": "quic", "awg_jc": "6", "awg_jmin": "50", "awg_jmax": "120"})
    t = F.connects("awg", u)
    check(f"awg: with a signature packet and more junk ({F.s(t)})", t is not None, F.config(u, "amneziawg"))
    for name, s in (
        ("Gecko", {"hy2_obfs_type": "gecko"}),
        ("no disguise, a site for strangers", {"hy2_obfs_type": "none", "hy2_masq": "https://www.example.org"}),
        ("ports to hop over", {"hy2_obfs_type": "", "hy2_masq": "", "hy2_hop": "24000-24050"}),
        ("Reno, names read", {"hy2_hop": "", "hy2_cc": "reno", "hy2_sniff": "1"}),
    ):
        api.must("PUT", "/api/settings", s)
        want = {"Gecko": "obfs=gecko", "no disguise, a site for strangers": "hysteria2://", "ports to hop over": "obfs=salamander", "Reno, names read": "obfs=salamander"}[name]
        hops = name == "ports to hop over"

        def there() -> bool:
            x = F.config(u, "hysteria2")
            nat = run(["iptables", "-t", "nat", "-S"], ok=False)
            return want in x and (name != "no disguise, a site for strangers" or "obfs=" not in x) and ("--dport 24000:24050" in nat) == hops

        check(f"hy2: {name}: the link and the firewall have it", F.until(there, 100) is not None, re.sub(r"//[^@]*@", "//…@", F.config(u, "hysteria2")) + "\n" + run(["iptables", "-t", "nat", "-S"], ok=False))
        t = F.connects("hy2", u)
        check(f"hy2: {name}: a client connects ({F.s(t)})", t is not None)
        if hops:
            # (this test's server has another address than the one it is reached at, as behind a tunnel: its links name one
            # port, so the ports are put into the client here)
            with F.Client("hy2", u) as c:
                c.text = c.text.replace(":8443/", ":24000-24050/")
                c.start()
                check("hy2: a client that hops over the ports gets through", "24000-24050" in c.text and F.until(c.reaches, F.SOON) is not None, c.said())


# ---------------------------------------------------------------- other people's apps
def subscription(u: dict[str, Any], ua: str, q: str = "") -> str:
    """The account's one link as the app `ua` gets it (base64 is undone)."""
    import base64
    import urllib.request

    rq = urllib.request.Request(f"{L.PANEL}/sub/{u['code']}{q}", headers={"User-Agent": ua, "Host": L.DOMAIN})
    with urllib.request.urlopen(rq, timeout=30) as r:
        text = r.read().decode()
    try:
        return base64.b64decode(text, validate=True).decode()
    except ValueError:
        return text


class Program:
    def __init__(self, name: str, args: list[str]) -> None:
        self.log = WORK / f"{name}.log"
        self.p = subprocess.Popen(["ip", "netns", "exec", "cl", *args], stdout=self.log.open("w", encoding="utf8"), stderr=subprocess.STDOUT)

    def said(self) -> str:
        return self.log.read_text(encoding="utf8", errors="replace")[-1500:]

    def close(self) -> None:
        self.p.terminate()
        self.p.wait(10)


def opens(port: int, secs: int = 25) -> bool:
    return F.until(lambda: L.client(["curl", "-4", "-s", "-m", "6", "-x", f"http://127.0.0.1:{port}", WEB], 10)[1] == "hello", secs, 1) is not None


def mihomo(u: dict[str, Any], kinds: list[str]) -> None:
    conf = subscription(u, "clash-verge/v2.6.0")
    names = [json.loads(x) for x in re.findall(r"^  - name: (\".*\")\n    type: \"(?!select|url-test)", conf, re.M)]
    print("     mihomo:", names)
    check("mihomo: it gets everything it can run", len(names) == len(kinds) - 1 + 2, f"{names} of {kinds} + hy2 + awg")
    d = WORK / "mihomo"
    d.mkdir(exist_ok=True)
    (d / "config.yaml").write_text(conf + "external-controller: \"127.0.0.1:9090\"\n", encoding="utf8")
    p = Program("mihomo", [os.environ["MIHOMO"], "-d", str(d)])
    try:
        for n in names:
            pick = ["curl", "-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "PUT", "http://127.0.0.1:9090/proxies/KANKI", "-d", json.dumps({"name": n})]
            if not check(f"mihomo: «{n}» can be picked", F.until(lambda: L.client(pick)[1] == "204", 20, 1) is not None, p.said()):
                continue
            check(f"mihomo: «{n}» opens a page", opens(7890), p.said())
        said = p.said()
        check("mihomo: no warning of the config", "level=error" not in said and "deprecated" not in said.lower(), said)
    finally:
        p.close()


def sing_box(u: dict[str, Any]) -> None:
    conf = json.loads(subscription(u, "SFA/1.14.10 (Build 1; sing-box 1.14.10)"))
    names = [x for x in next(o for o in conf["outbounds"] if o["type"] == "urltest")["outbounds"]]
    print("     sing-box:", names)
    check("sing-box: it gets what it can run", len(names) >= 6, str(names))
    # no TUN in the test's namespace: a proxy port in its place
    conf["inbounds"] = [{"type": "mixed", "tag": "in", "listen": "127.0.0.1", "listen_port": 2081}]
    conf["route"].pop("auto_detect_interface")
    conf.pop("experimental")
    f = WORK / "sing-box.json"
    for n in names:
        conf["route"]["final"] = n
        f.write_text(json.dumps(conf), encoding="utf8")
        p = Program("sing-box", [os.environ["SINGBOX"], "run", "-c", str(f)])
        try:
            check(f"sing-box: «{n}» opens a page", opens(2081), p.said())
        finally:
            p.close()


def apps(kinds: list[str]) -> None:
    u = F.user("bystander")
    # every way in works before an app is asked
    for k in (*kinds, "hy2", "awg"):
        check(f"{k}: ready", F.connects(k, u) is not None)
    mihomo(u, kinds)
    sing_box(u)
    links = subscription(u, "v2rayNG/2.3.15").split("\n")
    check("a V2Ray app: every link, what is left first", len(links) >= len(kinds) + 2 and links[0].startswith("vless://00000000"), str([x.split("://")[0] for x in links]))
    check("Hiddify: no entry that is no server", not subscription(u, "HiddifyNext/5.9").startswith("vless://00000000"))


PARTS = ("xray-options", "core-options", "apps")


def main() -> int:
    if os.environ.get("KANKI_LIVE_TEST") != "1" or os.geteuid() != 0 or len(sys.argv) != 3 or sys.argv[2] not in PARTS:
        print(__doc__)
        return 2
    if Path("/etc/kanki").exists():
        print("Kanki is already on this machine: this test is only for an empty one")
        return 2
    part = sys.argv[2]
    L.HOST_IP, L.CLIENT_IP = F.HOST, "28.97.0.2"
    L.prepare(sys.argv[1])
    F.add_network("web", 99)
    run(["ip", "-n", "web", "route", "add", "default", "via", "28.99.0.1"])
    (WORK / "web.py").write_text(F.WEB, encoding="utf8")
    web = subprocess.Popen(["ip", "netns", "exec", "web", sys.executable, str(WORK / "web.py")])
    try:
        L.install_panel()
        api.must("PUT", "/api/servers/local", {"addr": F.HOST})
        F.make("bystander", max_connections=9, traffic_limit_gb=100)
        if part != "xray-options":
            for c in ("awg", "hy2"):
                L.switch_on(c)
        kinds: list[str] = []
        if part != "core-options":
            target = api.must("GET", "/api/xray")["targets"][0]
            api.must("POST", "/api/servers/local/cores", {"xray": True})
            made, ids = L.make_inbounds(target)
            F.INBOUNDS.update(ids)
            L.inbounds_run(made, ids)
            kinds = [k for k, _ in made]
        api.must("POST", "/api/nodes/local/sync")
        time.sleep(3)
        if part == "xray-options":
            xray_options(target)
        elif part == "core-options":
            core_options()
        else:
            apps(kinds)
        ev = [e for e in api.must("GET", "/api/events?limit=200&open=1")["events"] if e["kind"] != "no_report_bot"]
        check("no fault is open at the end", not ev, json.dumps(ev)[:800])
    finally:
        web.kill()
    print("\n" + ("everything works" if not L.failures else f"{len(L.failures)} failure(s): " + "; ".join(L.failures)))
    return 1 if L.failures else 0


if __name__ == "__main__":
    sys.exit(main())
