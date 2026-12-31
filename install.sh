#!/usr/bin/env bash
# =====================================================================
#  Kanki Panel installer
#  bash <(curl -fsSL https://raw.githubusercontent.com/kankiturk8770/kanki-panel/main/install.sh)
#  After install you can run:  kanki
# =====================================================================
set -e
Y='\033[1;33m'; R='\033[1;31m'; N='\033[0m'; G='\033[1;32m'; C='\033[1;36m'
# URL patterns (in a variable: inside [[ =~ ]] a backslash in a bracket is a plain character, so "\]" closed the
# bracket early and every address was refused). "]" first in a bracket is a literal "]".
HTTPS_HOST_PORT='^https://[]A-Za-z0-9.:[-]+:[0-9]{1,5}$'
say(){ echo -e "${Y}>> $*${N}"; }
ok(){ echo -e "${G}[ok] $*${N}"; }
warn(){ echo -e "${R}[!] $*${N}"; }
die(){ echo -e "${R}[x] $*${N}"; exit 1; }

# Kernel network settings for the cores (one file; the program keeps its own lines of it, netq.rs, the same values):
#   UDP (WireGuard, AmneziaWG, Hysteria2): a deeper receive queue and bigger socket buffers, so a burst of
#   packets waits instead of being dropped; conntrack sized for many users (the isolation rules track every
#   VPN connection); TCP (Xray, tunnels): fq + BBR when the kernel has it, a short backlog of unsent data, full
#   speed again after a pause, and a packet size that fits the path.
tune_net(){
  local f=/etc/sysctl.d/99-kanki.conf tmp
  tmp="$(mktemp)"
  local k
  # built into some kernels, a module in others: load it only when its settings are not there yet
  [ -e /proc/sys/net/netfilter/nf_conntrack_max ] || modprobe nf_conntrack \
    || die "the nf_conntrack kernel module is missing (the firewall rules need it)"
  grep -qw bbr /proc/sys/net/ipv4/tcp_available_congestion_control || modprobe tcp_bbr \
    || warn "no BBR module: TCP keeps its default congestion control"
  printf '%s\n' \
    net.ipv4.ip_forward=1 \
    net.core.netdev_max_backlog=16384 \
    net.core.rmem_default=1048576 \
    net.core.wmem_default=1048576 \
    net.core.rmem_max=16777216 \
    net.core.wmem_max=16777216 \
    net.ipv4.udp_rmem_min=16384 \
    net.ipv4.udp_wmem_min=16384 \
    net.ipv4.tcp_notsent_lowat=131072 \
    net.ipv4.tcp_slow_start_after_idle=0 \
    net.ipv4.tcp_mtu_probing=1 \
    net.netfilter.nf_conntrack_max=1048576 > "$tmp"
  # only what this kernel takes (no IPv6, no fq or no BBR is not an error): each one is tried first
  for k in net.ipv6.conf.all.forwarding=1 net.core.default_qdisc=fq net.ipv4.tcp_congestion_control=bbr; do
    if sysctl -q -w "$k" >/dev/null; then
      echo "$k" >> "$tmp"
    else
      warn "this kernel does not take $k: left out"
    fi
  done
  install -m 644 "$tmp" "$f"
  # up to 3.89 a second file held some of the same settings with other values
  rm -f "$tmp" /etc/sysctl.d/91-kanki-game.conf
  sysctl -q -p "$f" || die "the network settings in $f were not applied"
}
# not root (e.g. the "ubuntu" user of a cloud server): run again with sudo, keeping the KANKI_* settings
if [ "$(id -u)" != "0" ]; then
  command -v sudo >/dev/null || die "Please run as root (this server has no sudo)"
  say "Not root: running again with sudo ..."
  keep=()
  for v in KANKI_REPO KANKI_JOIN KANKI_PANEL KANKI_PANEL_PIN KANKI_TUNNEL KANKI_DOMAIN KANKI_EMAIL KANKI_SSL KANKI_MOVE KANKI_PORTS KANKI_LOCAL_BIN KANKI_UPDATE_PUBKEY KANKI_TUNNEL_REPO; do
    if [ -n "${!v:-}" ]; then keep+=("$v=${!v}"); fi
  done
  # started as a file (the "kanki" command): run that file. Started as `bash <(curl ...)` or
  # `curl ... | bash`: the script is a pipe sudo cannot reopen, so fetch it again into a file
  if [ -f "$0" ] && [ -r "$0" ]; then
    self="$0"
  else
    r="${KANKI_REPO:-}"; echo "$r" | grep -Eq '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$' || r="kankiturk8770/kanki-panel"
    self=$(mktemp) || die "mktemp failed"
    curl -fsSL "https://raw.githubusercontent.com/$r/main/install.sh" -o "$self" \
      || die "Could not download the installer again; run it as root (sudo -i)"
  fi
  exec sudo env "${keep[@]}" bash "$self" "$@"
fi
command -v apt-get >/dev/null || die "Only Ubuntu / Debian are supported"
# the port checks use `ss` (iproute2); a minimal image without it would see every port as free
command -v ss >/dev/null || { apt-get update -qq && apt-get install -y -qq iproute2; } >/dev/null 2>&1 || true

ENV_DIR=/etc/kanki; ENV=$ENV_DIR/kanki.env; BIN=/usr/local/bin/kanki-panel; TLS=$ENV_DIR/tls
mkdir -p "$ENV_DIR"; chmod 711 "$ENV_DIR"

rand(){ tr -dc 'A-Za-z0-9' </dev/urandom | head -c "${1:-24}"; }

# 3.69: the third-party programs installed as root are fixed releases whose SHA-256 is written here (the same
# values the panel program carries, src/core/release.rs); nothing is run before its hash matched, and no remote
# install script runs at all
HY2_VER=v2.14.1
CADDY_VER=2.11.9
CADDY_BIN=/usr/local/bin/caddy
pin_sha(){ # $1=name-arch: the SHA-256 of that release file
  case "$1" in
    hy2-amd64) echo 365d2ad2c8c3c5318930ed85f9ed2c204154af4159da327d44253f66fc200115;;
    hy2-arm64) echo 01dc94b66fbe0b59e8ccfcc9884bf86436f705aa85d5ad91b41e4392edc2ac18;;
    hy2-arm) echo 9bf65ae191a76abac803020cf6921c0e8d1d9207831dbd2fc326c432c78ab0c8;;
    hy2-386) echo 1e3a843c2ce629f884a7d4ba4f734afcf8f92be3822b9f055de14071ebc6c1c4;;
    caddy-amd64) echo 5b8cb7faf8726a2028ad96a66e54e6e81e8f361bc6175e5d22bbd997cc5177fb;;
    caddy-arm64) echo 5e377cff994fc9362a6fcf695c53f226cfca3a3ef85bd3a3687cf252d6310165;;
    caddy-armv7) echo 8c191dd2688c30dbe19793a0a3f532ede64547c5a70a47eebf7d8ab43a4d7514;;
    *) return 1;;
  esac
}
# $1=url $2=file $3=sha256: downloaded, kept only when its hash is the pinned one
fetch_pinned(){
  local url="$1" out="$2" want="$3" got
  curl -fsSL --connect-timeout 10 --max-time 300 -o "$out" "$url" 2>/dev/null || { rm -f "$out"; return 1; }
  got=$(sha256sum "$out" | cut -d' ' -f1)
  if [ "$got" != "$want" ]; then warn "$url: SHA-256 does not match the pinned release, not used"; rm -f "$out"; return 1; fi
}
rnum(){ shuf -i "$1"-"$2" -n 1; }
pubip(){ # the public IPv4; an error page from the lookup service is never taken for an address
  local ip; ip=$(curl -fs4 --max-time 8 https://api.ipify.org 2>/dev/null | tr -d '[:space:]')
  echo "$ip" | grep -Eq '^([0-9]{1,3}\.){3}[0-9]{1,3}$' || ip=$(hostname -I | awk '{print $1}')
  echo "$ip"; }
port_busy(){ ss -Htuln | awk '{print $5}' | grep -Eq "[:.]$1\$"; }
ask(){ # $1=var $2=prompt $3=default
  local v; read -rp "$2${3:+ [$3]}: " v; printf -v "$1" '%s' "${v:-$3}"; }
ask_port(){ # $1=var $2=prompt $3=default $4=proto(tcp/udp)
  local p
  while true; do
    ask p "$2" "$3"
    [[ "$p" =~ ^[0-9]+$ ]] && [ "$p" -ge 1 ] && [ "$p" -le 65535 ] || { warn "Invalid port"; continue; }
    if port_busy "$p"; then
      warn "Port $p is already in use:"; ss -tulnp | grep -E "[:.]$p " || true
      yes_no "Use it anyway (only if it is a Kanki service being reinstalled)?" N || continue
    fi
    break
  done
  printf -v "$1" '%s' "$p"; }
yes_no(){ local a; read -rp "$1 [${2:-Y}/$( [ "${2:-Y}" = Y ] && echo n || echo y )]: " a; a=${a:-${2:-Y}}; [[ "$a" =~ ^[Yy]$ ]]; }

# ---------------- GitHub repo (binary releases)
DEFAULT_REPO="kankiturk8770/kanki-panel"
REPO="${KANKI_REPO:-$(cat $ENV_DIR/repo 2>/dev/null || true)}"
# a missing or invalid value (e.g. just "kanki") falls back to the built-in repo
echo "$REPO" | grep -Eq '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$' || REPO="$DEFAULT_REPO"
# one-command node join: the panel (Nodes > Add node) prints a line that sets these two
KANKI_JOIN="${KANKI_JOIN:-}"; KANKI_PANEL="${KANKI_PANEL:-}"
# --cores=wg,awg,…: the cores chosen in the panel's «Add server» window (switched on when it joins)
for a in "$@"; do case "$a" in --cores=*) KANKI_CORES="${a#--cores=}" ;; esac; done
KANKI_CORES="${KANKI_CORES:-}"
# one-command tunnel server (Tunnels > + Server): KANKI_TUNNEL=ID:TOKEN
KANKI_TUNNEL="${KANKI_TUNNEL:-}"
# 3.69: the panel's certificate key from the join command (ca:sha256//… or self:sha256//…): every request to the
# panel checks it (curl --pinnedpubkey), and the agent starts with it as its pin (no trust on first use)
KANKI_PANEL_PIN="${KANKI_PANEL_PIN:-}"
PIN_OPTS=()
if [ -n "$KANKI_PANEL_PIN" ]; then
  case "${KANKI_PANEL_PIN%%:*}" in ca|self) ;; *) echo "KANKI_PANEL_PIN is malformed: copy the full command from the panel" >&2; exit 1;; esac
  printf '%s' "${KANKI_PANEL_PIN#*:}" | grep -Eq '^sha256//[A-Za-z0-9+/]{43}=$' || { echo "KANKI_PANEL_PIN is malformed: copy the full command from the panel" >&2; exit 1; }
  PIN_OPTS=(--pinnedpubkey "${KANKI_PANEL_PIN#*:}")
  # a self-signed panel: no CA can vouch for it, the key alone is checked
  if [ "${KANKI_PANEL_PIN%%:*}" = self ]; then PIN_OPTS+=(-k); fi
fi
envget(){ grep -m1 "^$1=" "$ENV" 2>/dev/null | cut -d= -f2-; }
free_port(){ # $1=var $2=preferred port: keep it when free, otherwise take a random free one (no questions)
  local p="$2"
  while port_busy "$p"; do p=$(rnum 20000 59999); done
  printf -v "$1" '%s' "$p"; }
need_repo(){
  [ -n "$REPO" ] || REPO="$DEFAULT_REPO"
  echo "$REPO" > $ENV_DIR/repo
}

# 3.69: the release signature (minisign) of the program is kept next to it, so the panel can hand it to the
# agents that update from it (they check it with the key built into them). Checked here too when this machine
# has minisign and the public key was given (KANKI_UPDATE_PUBKEY); a signature that does not match stops.
keep_sig(){ # $1=folder with kanki-panel $2=url of its .minisig ($3 $4 = server id and token, with DL_HDR)
  local o=(); if [ -n "${PIN_SIG:-}" ]; then o=("${PIN_OPTS[@]}"); fi
  if [ -n "${DL_HDR:-}" ]; then o+=(-H "X-Kanki-Id: $3" -H "X-Kanki-Token: $4"); fi
  # a release without its signature is only acceptable when this machine was not asked to check one
  if ! curl -fsL "${o[@]}" --max-time 30 -o "$1/kanki-panel.minisig" "$2" 2>/dev/null; then
    rm -f "$1/kanki-panel.minisig"
    if [ -n "${KANKI_UPDATE_PUBKEY:-}" ]; then return 1; fi
    return 0
  fi
  if [ -n "${KANKI_UPDATE_PUBKEY:-}" ] && command -v minisign >/dev/null; then
    minisign -Vq -P "$KANKI_UPDATE_PUBKEY" -m "$1/kanki-panel" -x "$1/kanki-panel.minisig" || return 1
  fi
  install -m 600 "$1/kanki-panel.minisig" "$ENV_DIR/kanki-panel.minisig"
}

# The program from the panel itself (a new server is given a token for it): works where GitHub is
# filtered, and the server runs exactly the panel's version. Fails quietly so GitHub is tried next.
download_from_panel(){
  local id="" t="" q base="${KANKI_PANEL%/}"
  [ -n "$base" ] || return 1
  if [ -n "$KANKI_TUNNEL" ]; then id="${KANKI_TUNNEL%%:*}"; t="${KANKI_TUNNEL#*:}"; else t="$KANKI_JOIN"; fi
  [ -n "$t" ] || return 1
  # the token travels in headers, never in the URL (URLs end up in logs)
  local hdr=(-H "X-Kanki-Id: $id" -H "X-Kanki-Token: $t")
  q="arch=$(uname -m)"
  say "Downloading Kanki from the panel ($base) ..."
  local d; d=$(mktemp -d) || return 1
  curl -fsL "${PIN_OPTS[@]}" "${hdr[@]}" --retry 2 --max-time 300 -o "$d/kanki-panel" "$base/dl/kanki-panel?$q" 2>/dev/null || { rm -rf "$d"; return 1; }
  curl -fsL "${PIN_OPTS[@]}" "${hdr[@]}" --max-time 30 -o "$d/kanki-panel.sha256" "$base/dl/kanki-panel.sha256" 2>/dev/null || { rm -rf "$d"; return 1; }
  (cd "$d" && sha256sum -c kanki-panel.sha256 >/dev/null 2>&1) || { warn "The panel's copy did not check out; trying GitHub"; rm -rf "$d"; return 1; }
  DL_HDR=1 PIN_SIG=1 keep_sig "$d" "$base/dl/kanki-panel.minisig" "$id" "$t" || { warn "The panel's copy has a wrong signature; trying GitHub"; rm -rf "$d"; return 1; }
  install -m 755 "$d/kanki-panel" "$BIN"
  rm -rf "$d"
}

# the `kanki` menu command: this installer itself
install_menu(){
  local tmp; tmp=$(mktemp /usr/local/bin/.kanki.XXXXXX) || return 0
  # write to a temp file and rename: the running script keeps reading its old copy
  # (writing over it in place made bash read the new text mid-run: "syntax error near ')'")
  if { [ -n "${KANKI_PANEL:-}" ] && curl -fsSL "${PIN_OPTS[@]}" "${KANKI_PANEL%/}/dl/install.sh" -o "$tmp" 2>/dev/null && bash -n "$tmp" 2>/dev/null; } \
     || { curl -fsSL "https://raw.githubusercontent.com/$REPO/main/install.sh" -o "$tmp" 2>/dev/null && bash -n "$tmp" 2>/dev/null; } \
     || { [ -f "$0" ] && [ -r "$0" ] && cp "$0" "$tmp" && bash -n "$tmp" 2>/dev/null; }; then
    chmod +x "$tmp" && mv -f "$tmp" /usr/local/bin/kanki
  else
    rm -f "$tmp"
  fi
}

download_bin(){
  # started by the server's own agent (Install VPN in the panel): the program is already here
  if [ "${KANKI_LOCAL_BIN:-}" = 1 ] && [ -x "$BIN" ]; then
    ok "Using the Kanki program already on this server ($($BIN version))"; install_menu; return 0
  fi
  if download_from_panel; then install_menu; ok "$($BIN version)"; return 0; fi
  say "Downloading Kanki Panel from $REPO ..."
  local base="https://github.com/$REPO/releases/download/latest"
  say "URL: $base/kanki-panel"
  # a private folder of our own (a fixed /tmp name could be a link someone else made)
  local d; d=$(mktemp -d) || die "mktemp failed"
  curl -fL --retry 3 --max-time 600 -o "$d/kanki-panel" "$base/kanki-panel" \
    || die "Download failed. The repo must be public and the GitHub Actions build must have succeeded."
  # no checksum file = no installation (a missing file must not silently skip the check)
  curl -fsL --retry 3 --max-time 60 "$base/kanki-panel.sha256" -o "$d/kanki-panel.sha256" \
    || die "Could not download kanki-panel.sha256, aborting (the binary was not verified)"
  (cd "$d" && sha256sum -c kanki-panel.sha256 >/dev/null) || die "Checksum mismatch, aborting"
  keep_sig "$d" "$base/kanki-panel.minisig" || die "Signature mismatch, aborting"
  keep_prev "$d/kanki-panel"
  install -m 755 "$d/kanki-panel" "$BIN"
  rm -rf "$d"
  install_menu
  ok "$($BIN version)"
}

# the program that ran until now stays next to the new one (`kanki` › Go back to the previous version)
# keep_prev <the new program>: the same one installed once more changes nothing about the way back
keep_prev(){
  if [ -x "$BIN" ] && ! cmp -s "$BIN" "$1" && "$BIN" version >/dev/null 2>&1; then cp -pf "$BIN" "$BIN.prev"; fi
}

# only what the program itself needs; each core brings its own packages when it is installed
base_packages(){
  say "Installing base packages ..."
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq
  apt-get install -y -qq curl iptables ipset openssl ca-certificates tar >/dev/null
  tune_net
  getent group kankitls >/dev/null || groupadd kankitls
}

iface_rules(){ # $1=subnet
  local ETH; ETH=$(ip route show default | awk '{print $5; exit}')
  echo "PostUp = iptables -t nat -A POSTROUTING -s $1 -o $ETH -j MASQUERADE; iptables -A FORWARD -s $1 -j ACCEPT; iptables -A FORWARD -d $1 -j ACCEPT
PostDown = iptables -t nat -D POSTROUTING -s $1 -o $ETH -j MASQUERADE; iptables -D FORWARD -s $1 -j ACCEPT; iptables -D FORWARD -d $1 -j ACCEPT"
}

setup_wireguard(){
  say "Setting up WireGuard on UDP $WG_PORT ..."
  if ! command -v wg-quick >/dev/null; then
    apt-get install -y -qq wireguard-tools >/dev/null 2>&1 || true
    if ! command -v wg-quick >/dev/null; then warn "WireGuard could not be installed; skipping it"; WG_PORT=""; return; fi
  fi
  mkdir -p /etc/wireguard
  if [ ! -f /etc/wireguard/wg0.conf ]; then
    cat > /etc/wireguard/wg0.conf <<EOF
[Interface]
Address = 10.66.0.1/16
ListenPort = $WG_PORT
PrivateKey = $(wg genkey)
$(iface_rules 10.66.0.0/16)
EOF
    chmod 600 /etc/wireguard/wg0.conf
  else
    local cur; cur=$(conf_port /etc/wireguard/wg0.conf)
    if [ -n "$cur" ] && [ "$cur" != "$WG_PORT" ]; then
      warn "WireGuard keeps its port $cur (users' files use it); to move it run 'kanki', option 8"; WG_PORT=$cur
    fi
  fi
  if systemctl enable -q --now wg-quick@wg0; then ok "WireGuard is running"; else warn "WireGuard failed to start"; fi
}

AWG_CONF=/etc/amnezia/amneziawg/awg0.conf

# What dkms has to know to build AmneziaWG's module: the kernels of Ubuntu 22.04 from before 5.15.0-94 have timer_delete()
# under its older name only, and the module does not expect that of them. A file somebody else wrote is left alone.
awg_dkms(){
  local f=/etc/dkms/amneziawg.conf
  if [ -e "$f" ] && ! grep -q '^# Kanki' "$f"; then return; fi
  mkdir -p "${f%/*}"
  cat > "$f" <<'EOF'
# Kanki: the older 5.15 kernels of Ubuntu have timer_delete() under its older name only
if [[ $kernelver == 5.15.* ]] && grep -qs UTS_UBUNTU_RELEASE_ABI "$kernel_source_dir/include/generated/utsrelease.h" \
  && ! grep -qw timer_delete "$kernel_source_dir/include/linux/timer.h"; then
  MAKE[0]="make -C $kernel_source_dir M=$dkms_tree/$module/$module_version/build KCFLAGS=-Dtimer_delete=del_timer"
fi
EOF
}

# The kernel this server starts with after a reboot (nothing where it is not its own, as in a container)
next_kernel(){ find /boot -maxdepth 1 -name 'vmlinuz-*' -printf '%f\n' | sed 's/^vmlinuz-//' | sort -V | tail -n1; }

# Where AmneziaWG's packages come from, the official Amnezia PPA, and what its module is built with: the headers of the
# kernel that runs and of the next one (some clouds name them otherwise: dkms says so)
awg_source(){
  local k
  awg_dkms
  apt-get install -o DPkg::Lock::Timeout=300 -y -qq dkms gnupg software-properties-common >/dev/null || return 1
  for k in $(printf '%s\n' "$(uname -r)" "$(next_kernel)" | sort -u); do
    apt-get install -o DPkg::Lock::Timeout=300 -y -qq "linux-headers-$k" >/dev/null 2>&1 || warn "No package linux-headers-$k"
  done
  if ! grep -rqs 'amnezia/ppa' /etc/apt/sources.list /etc/apt/sources.list.d; then
    add-apt-repository -y ppa:amnezia/ppa >/dev/null || return 1
  fi
  apt-get update -qq
}

awg_install(){ apt-get install -o DPkg::Lock::Timeout=300 -y -qq amneziawg-dkms amneziawg-tools >/dev/null; }

# Can the newest module be built on this server? Its package takes the one that works off the disk before it builds its own,
# so a copy is built first. Where it cannot be, the package is held back, from an update of the whole system too.
awg_fits(){
  local have d r=0
  have=$(dpkg-query -W -f='${Version}' amneziawg-dkms || true)
  if [ "$have" = "$(apt-cache policy amneziawg-dkms | awk '$1 == "Candidate:" { print $2 }')" ]; then return 0; fi
  d=$(mktemp -d)
  (
    cd "$d" && mkdir tree && apt-get download -o APT::Sandbox::User=root -qq amneziawg-dkms && dpkg-deb -x ./*.deb . \
      && dkms build --dkmstree "$d/tree" --sourcetree "$d/usr/src" -k "$(uname -r)" "$(basename usr/src/amneziawg-* | tr - /)"
  ) >"$d/log" 2>&1 || r=1
  if [ "$r" = 0 ]; then
    apt-mark unhold amneziawg-dkms >/dev/null
  else
    find "$d" \( -name log -o -name make.log \) -exec tail -n 12 {} +
    if [ -n "$have" ]; then apt-mark hold amneziawg-dkms >/dev/null; fi
  fi
  rm -rf "$d"
  return "$r"
}

setup_amneziawg(){
  say "Installing AmneziaWG (kernel module from the official Amnezia PPA) ..."
  if ! command -v awg >/dev/null && ! { awg_source && awg_install; }; then warn "The packages of AmneziaWG were not installed (see above)"; fi
  if ! command -v awg >/dev/null; then warn "AmneziaWG could not be installed; skipping it"; AWG_PORT=""; return; fi
  mkdir -p "$(dirname "$AWG_CONF")"
  if [ ! -f "$AWG_CONF" ]; then
    local values key
    # of the newest generation this server's AmneziaWG takes: made (and tried out) by the program itself
    if ! values=$("$BIN" awg-values) || ! key=$(awg genkey); then
      warn "AmneziaWG has no values to start with; skipping it"; AWG_PORT=""; return
    fi
    ( umask 077; cat > "$AWG_CONF" <<EOF
[Interface]
Address = 10.67.0.1/16
ListenPort = $AWG_PORT
PrivateKey = $key
$values
$(iface_rules 10.67.0.0/16)
EOF
    )
  else
    local cur; cur=$(conf_port "$AWG_CONF")
    if [ -n "$cur" ] && [ "$cur" != "$AWG_PORT" ]; then
      warn "AmneziaWG keeps its port $cur (users' files use it); to move it run 'kanki', option 8"; AWG_PORT=$cur
    fi
  fi
  if systemctl enable -q --now awg-quick@awg0; then ok "AmneziaWG is running"; else warn "AmneziaWG failed to start (the server may need a reboot)"; fi
}

# The newest AmneziaWG on a server that runs an older one: the program asks for it when the one here does not know the
# newest values. Nothing changes where it cannot be built. Only the users' interface is stopped for it, for a moment; a
# tunnel of this server on the same module would be cut with it, so there the next reboot brings the new one.
renew_amneziawg(){
  local loaded new others next run=""
  [ -f "$AWG_CONF" ] || die "AmneziaWG is not set up on this server"
  export DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1
  say "Updating AmneziaWG ..."
  awg_source || die "What AmneziaWG is built with could not be installed (see above)"
  awg_fits || die "The newest AmneziaWG cannot be built for this server's kernel ($(uname -r)): the one it has stays"
  awg_install || die "The packages of AmneziaWG could not be updated (see above)"
  new=$(modinfo -F srcversion amneziawg) || die "The module of AmneziaWG was not built for this kernel ($(uname -r)): dkms status"
  loaded=""; if [ -f /sys/module/amneziawg/srcversion ]; then loaded=$(cat /sys/module/amneziawg/srcversion); fi
  if [ "$loaded" = "$new" ]; then ok "AmneziaWG is current"; return; fi
  # (failed: it did not come up after a reboot, as its module was not there)
  case "$(systemctl is-active awg-quick@awg0)" in active|failed) run=1 ;; esac
  if [ -n "$loaded" ]; then
    others=$(ip -o link show type amneziawg | awk -F': ' '$2 != "awg0" && $2 != "kanki-try" { print $2 }' | paste -sd' ')
    if [ -n "$others" ]; then
      next=$(next_kernel)
      if [ -n "$next" ] && ! modinfo -k "$next" amneziawg >/dev/null; then
        die "Do not restart this server yet: its tunnel ($others) needs AmneziaWG, which is not built for the kernel it would start with ($next)"
      fi
      die "Restart this server once to finish: its tunnel ($others) uses the AmneziaWG that runs now"
    fi
    if [ -n "$run" ]; then systemctl stop awg-quick@awg0; fi
    if ! modprobe -r amneziawg; then
      if [ -n "$run" ]; then systemctl start awg-quick@awg0; fi
      die "Restart this server once to finish: the AmneziaWG that runs now is in use"
    fi
  fi
  modprobe amneziawg || die "The new module of AmneziaWG does not load"
  if [ -n "$run" ]; then systemctl start awg-quick@awg0 || die "AmneziaWG does not start: journalctl -u awg-quick@awg0"; fi
  ok "AmneziaWG is up to date"
}

tls_perms(){
  chgrp kankitls "$TLS" $TLS/*.pem; chmod 750 "$TLS"; chmod 640 $TLS/*.pem
}

# The certificate of $1 goes to $TLS now and at every renewal. The same script as domain.rs (tls_hook): the new files take
# the place of the old ones whole; Caddy is told to read them, Hysteria2 sees them by itself (nobody is disconnected).
cert_hook(){ # $1=domain
  local hook=/etc/letsencrypt/renewal-hooks/deploy/kanki.sh
  getent group kankitls >/dev/null || groupadd kankitls
  mkdir -p "${hook%/*}" "$TLS"
  cat > "$hook" <<EOF
#!/bin/sh
set -e
for f in privkey fullchain; do
  cp -L /etc/letsencrypt/live/$1/\$f.pem $TLS/\$f.pem.new
  chgrp kankitls $TLS/\$f.pem.new; chmod 640 $TLS/\$f.pem.new
done
for f in privkey fullchain; do mv -f $TLS/\$f.pem.new $TLS/\$f.pem; done
systemctl reload caddy || true
EOF
  chmod +x "$hook"
  sh "$hook"
}

get_cert(){ # $1=domain $2=email; CERT_SOFT=1: a failure warns and returns 1 instead of stopping the install
  say "Getting an SSL certificate for $1 ..."
  apt-get install -y -qq certbot >/dev/null
  port_busy 80 && warn "Port 80 is busy; certbot needs it free for a moment" || true
  certbot certonly --standalone -n --agree-tos -m "$2" -d "$1" \
    --pre-hook "systemctl stop caddy 2>/dev/null || true" --post-hook "systemctl start caddy 2>/dev/null || true" \
    || { [ -n "${CERT_SOFT:-}" ] && { warn "SSL failed: a self-signed certificate is used. The domain must point DIRECTLY (no Cloudflare proxy) to this server and port 80 must be open; then press «Try SSL again» in the panel."; return 1; }
         die "SSL failed. The domain must point DIRECTLY (no Cloudflare proxy) to this server and port 80 must be open."; }
  cert_hook "$1"
  tls_perms
  ok "SSL ready (auto renew enabled)"
}

self_signed(){
  mkdir -p "$TLS"
  openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=kanki-node" -keyout $TLS/privkey.pem -out $TLS/fullchain.pem >/dev/null 2>&1
  tls_perms
}

# 3.69: the pinned Hysteria2 release, its SHA-256 checked before it is installed (no get.hy2.sh: a remote script
# run as root); the service is the one the official installer makes (hy2_unit)
hy2_have(){ /usr/local/bin/hysteria version 2>/dev/null | awk '/^Version:/{print $2; exit}'; }
hy2_install(){
  if [ "$(hy2_have)" = "$HY2_VER" ]; then return 0; fi
  # another version already runs here: a release that cannot be fetched now is no reason to stop
  hy2_fetch || command -v hysteria >/dev/null
}
hy2_fetch(){
  local a f want u
  case "$(uname -m)" in x86_64|amd64) a=amd64;; aarch64|arm64) a=arm64;; armv7*|armv6*) a=arm;; i?86) a=386;; *) return 1;; esac
  want=$(pin_sha "hy2-$a") || return 1
  f=$(mktemp -p /var/lib/kanki 2>/dev/null || mktemp) || return 1
  for u in "https://github.com/apernet/hysteria/releases/download/app%2F$HY2_VER/hysteria-linux-$a" "https://download.hysteria.network/app/$HY2_VER/hysteria-linux-$a"; do
    if fetch_pinned "$u" "$f" "$want"; then
      install -Dm755 "$f" /usr/local/bin/hysteria && hy2_unit
      rm -f "$f"; return 0
    fi
  done
  rm -f "$f"; return 1
}
# The service the official installer makes (user "hysteria", the same unit), for when only the
# program itself could be downloaded
hy2_unit(){
  id hysteria >/dev/null 2>&1 || useradd --system --home-dir /var/lib/hysteria --create-home --shell /usr/sbin/nologin hysteria
  cat > /etc/systemd/system/hysteria-server.service <<'EOF'
[Unit]
Description=Hysteria Server Service (config.yaml)
After=network.target

[Service]
Type=simple
ExecStart=/usr/local/bin/hysteria server --config /etc/hysteria/config.yaml
WorkingDirectory=~
User=hysteria
Group=hysteria
Environment=HYSTERIA_LOG_LEVEL=info
CapabilityBoundingSet=CAP_NET_ADMIN CAP_NET_BIND_SERVICE CAP_NET_RAW
AmbientCapabilities=CAP_NET_ADMIN CAP_NET_BIND_SERVICE CAP_NET_RAW
NoNewPrivileges=true

[Install]
WantedBy=multi-user.target
EOF
  systemctl daemon-reload
}
# What Kanki adds to that service (hy2.rs writes the same file, UNIT_MORE): started again after a crash, many open files,
# and only what it needs of the system
hy2_more(){
  local d=/etc/systemd/system/hysteria-server.service.d
  mkdir -p "$d"
  cat > "$d/kanki.conf" <<'EOF'
# written by Kanki
[Unit]
StartLimitIntervalSec=0

[Service]
Restart=on-failure
RestartSec=2
RestartSteps=6
RestartMaxDelaySec=60
LimitNOFILE=1048576
Environment=HYSTERIA_LOG_LEVEL=error
WorkingDirectory=/
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
PrivateDevices=true
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectKernelLogs=true
ProtectControlGroups=true
ProtectClock=true
ProtectHostname=true
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK
RestrictNamespaces=true
RestrictRealtime=true
RestrictSUIDSGID=true
LockPersonality=true
MemoryDenyWriteExecute=true
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallErrorNumber=EPERM
EOF
  systemctl daemon-reload
}
setup_hysteria(){ # $1=auth url
  say "Installing Hysteria2 on UDP $HY2_PORT ..."
  hy2_install || { warn "Hysteria2 could not be installed"; HY2_PORT=""; return; }
  # the program without its service would look installed but never run
  systemctl cat hysteria-server.service >/dev/null 2>&1 || hy2_unit
  systemctl cat hysteria-server.service >/dev/null 2>&1 || { warn "Hysteria2 has no service on this server; it is not used"; HY2_PORT=""; return; }
  hy2_more
  id hysteria >/dev/null 2>&1 && usermod -aG kankitls hysteria
  mkdir -p /etc/hysteria
  cat > /etc/hysteria/config.yaml <<EOF
listen: :$HY2_PORT
tls:
  cert: $TLS/fullchain.pem
  key: $TLS/privkey.pem
obfs:
  type: salamander
  salamander:
    password: $HY2_OBFS
auth:
  type: http
  http:
    url: $1
trafficStats:
  listen: 127.0.0.1:$HY2_STATS_PORT
  secret: $HY2_SECRET
acl:
  inline:
    - reject(127.0.0.0/8)
    - reject(::1)
    - reject(::/128)
    - reject(localhost)
    - reject(0.0.0.0/8)
    - reject(10.0.0.0/8)
    - reject(100.64.0.0/10)
    - reject(169.254.0.0/16)
    - reject(172.16.0.0/12)
    - reject(192.168.0.0/16)
    - reject(fc00::/7)
    - reject(fe80::/10)
    - reject(ff00::/8)
EOF
  # its own user reads it, no one else (it holds the obfs password and the stats secret)
  if getent group hysteria >/dev/null; then chown root:hysteria /etc/hysteria/config.yaml && chmod 640 /etc/hysteria/config.yaml; fi
  systemctl enable -q hysteria-server.service 2>/dev/null || true
  if systemctl restart hysteria-server.service; then ok "Hysteria2 is running"; else warn "Hysteria2 failed to start"; fi
}

# The pinned Caddy release from GitHub, its SHA-256 checked before anything of it runs. The distribution's package is
# years older (Ubuntu 24.04: 2.6.2) and is only the last resort where GitHub cannot be reached. The program goes to
# /usr/local/bin, so a package of the same name never writes over it, and its service is Kanki's own unit.
caddy_have(){ "$CADDY_BIN" version 2>/dev/null | cut -d' ' -f1; }
caddy_current(){ [ -x "$CADDY_BIN" ] && [ "$(caddy_have)" = "v$CADDY_VER" ]; }
# The Caddy in front of the panel or the node on the pinned release: replaced and restarted only when it is another one
update_caddy(){
  if [ ! -f /etc/caddy/Caddyfile ] || [ ! -f "$ENV" ]; then return 0; fi
  if caddy_current; then ok "Caddy v$CADDY_VER is current"; return 0; fi
  say "Updating Caddy to v$CADDY_VER ..."
  install_caddy
  systemctl restart caddy || { journalctl -u caddy -n 15 --no-pager; return 1; }
  ok "Caddy: $(caddy_have)"
}
caddy_pinned(){ # true when /usr/local/bin/caddy is the pinned release afterwards
  local ca d want
  if caddy_current; then return 0; fi
  case "$(uname -m)" in x86_64|amd64) ca=amd64;; aarch64|arm64) ca=arm64;; armv7*) ca=armv7;; *) return 1;; esac
  want=$(pin_sha "caddy-$ca") || return 1
  d=$(mktemp -d) || return 1
  if fetch_pinned "https://github.com/caddyserver/caddy/releases/download/v$CADDY_VER/caddy_${CADDY_VER}_linux_$ca.tar.gz" "$d/c.tgz" "$want" \
     && tar -xzf "$d/c.tgz" -C "$d" caddy && [ -f "$d/caddy" ] && [ ! -L "$d/caddy" ] && chmod 755 "$d/caddy" && "$d/caddy" version >/dev/null 2>&1; then
    install -m 755 "$d/caddy" "$CADDY_BIN"; rm -rf "$d"; return 0
  fi
  rm -rf "$d"; return 1
}

install_caddy(){
  local bin="$CADDY_BIN"
  if ! caddy_pinned; then
    command -v caddy >/dev/null || { apt-get update -qq; apt-get install -y -qq caddy >/dev/null 2>&1 || true; }
    bin=$(command -v caddy) || die "Caddy could not be installed (GitHub cannot be reached and there is no package)"
    warn "The pinned Caddy v$CADDY_VER could not be downloaded; using $("$bin" version | cut -d' ' -f1) for now"
  fi
  id caddy >/dev/null 2>&1 || useradd --system --home /var/lib/caddy --create-home --shell /usr/sbin/nologin caddy
  usermod -aG kankitls caddy
  mkdir -p /etc/caddy
  caddy_unit "$bin"
}

caddy_unit(){ # $1=the program
  cat > /etc/systemd/system/caddy.service <<EOF
# written by Kanki
[Unit]
Description=Caddy
After=network-online.target
Wants=network-online.target

[Service]
Type=notify
User=caddy
Group=caddy
ExecStart=$1 run --environ --config /etc/caddy/Caddyfile
ExecReload=$1 reload --config /etc/caddy/Caddyfile --force
TimeoutStopSec=5s
Restart=on-failure
RestartSec=2
LimitNOFILE=1048576
PrivateTmp=true
ProtectSystem=full
AmbientCapabilities=CAP_NET_BIND_SERVICE

[Install]
WantedBy=multi-user.target
EOF
  systemctl daemon-reload
}

setup_caddy(){ # $1=site address $2=upstream port
  say "Setting up the Caddy web server ($1) ..."
  install_caddy
  cat > /etc/caddy/Caddyfile <<EOF
{
  auto_https off
}
$1 {
  tls $TLS/fullchain.pem $TLS/privkey.pem
  @blocked path /hy2/*
  respond @blocked 404
  header {
    Strict-Transport-Security "max-age=31536000"
    X-Content-Type-Options nosniff
    Referrer-Policy no-referrer
    -Server
  }
  reverse_proxy 127.0.0.1:$2
}
EOF
  systemctl enable -q caddy
  if systemctl restart caddy; then ok "Caddy is running"; else journalctl -u caddy -n 15 --no-pager; warn "Caddy failed to start (is the port free?)"; fi
}

open_ports(){
  if command -v ufw >/dev/null && ufw status | grep -q "^Status: active"; then
    for p in "$@"; do if [ -n "${p%%/*}" ]; then ufw allow "$p" >/dev/null || true; fi; done
  fi
}

# bin_secret <secret> <command> [args...]: runs the panel binary with the secret on stdin (not in the process
# list); a binary from before 3.68 only takes it as an argument
bin_secret(){
  local sec="$1" cmd="$2"; shift 2
  if "$BIN" features 2>/dev/null | grep -q '^stdin-secrets$'; then
    case "$cmd" in
      reset-admin) printf '%s\n' "$sec" | "$BIN" "$cmd" "$@" - ;;
      *) printf '%s\n' "$sec" | "$BIN" "$cmd" - "$@" ;;
    esac
  else
    case "$cmd" in
      reset-admin) "$BIN" "$cmd" "$@" "$sec" ;;
      *) "$BIN" "$cmd" "$sec" "$@" ;;
    esac
  fi
}

unit_file(){ # $1=name $2=args
  local f="/etc/systemd/system/$1.service"
  # the rules from Restart= to LimitNOFILE= are the program's own too (services.rs, SERVICE_RULES)
  cat > "$f.new" <<EOF
[Unit]
Description=Kanki ($1)
After=network-online.target wg-quick@wg0.service
StartLimitIntervalSec=0

[Service]
ExecStart=$BIN $2
Restart=on-failure
# the program ends with 0 when it wants to be started again (an update, a restored backup)
RestartForceExitStatus=0
RestartSec=2
RestartSteps=6
RestartMaxDelaySec=60
LimitNOFILE=1048576
# its own /tmp, and nothing it starts can gain privileges (setuid); UMask stays default: the panel writes
# files other services read (Caddyfile for caddy, Hysteria's config for hysteria) and sets their modes itself
PrivateTmp=true
NoNewPrivileges=true

[Install]
WantedBy=multi-user.target
EOF
  mv -f "$f.new" "$f"
}

service(){ # $1=name $2=args
  unit_file "$1" "$2"
  systemctl daemon-reload
  systemctl enable -q "$1"
  systemctl restart "$1"
}

# The services an older installer made get today's unit; one that starts something else is not ours to change
renew_units(){
  local s a f
  while read -r s a; do
    f="/etc/systemd/system/$s.service"
    if [ -f "$f" ] && grep -qxF "ExecStart=$BIN $a" "$f"; then unit_file "$s" "$a"; fi
  done <<< "kanki-panel serve
kanki-node node
kanki-tunnel tunnel-agent"
  systemctl daemon-reload
}

# The three cores, by number; $1 = the default ("" = none: the main server runs only the panel and its
# agent). Sets CORES (wg,awg,…).
pick_cores(){
  local d="$1" v n
  echo
  echo "  Which VPN cores should this server run?"
  echo "    0) None: only the panel / the server agent (monitoring)"
  echo "    1) WireGuard     2) AmneziaWG     3) Hysteria2"
  read -rp "  Numbers, comma separated (like 1,2 or 1,2,3) [${d:-0}]: " v
  v="${v:-${d:-0}}"; CORES=""
  for n in $(echo "$v" | tr ', ' '  '); do
    case "$n" in
      1) CORES="$CORES,wg" ;; 2) CORES="$CORES,awg" ;; 3) CORES="$CORES,hy2" ;;
      0) ;; *) warn "Unknown choice: $n (skipped)" ;;
    esac
  done
  CORES="${CORES#,}"
  echo "  Cores: ${CORES:-none}"
}
has_core(){ [[ ",$CORES," == *",$1,"* ]]; }

ask_protocols(){
  # a reinstall offers the ports this server already uses (users' files point at them)
  local dw da dh
  dw=$(conf_port /etc/wireguard/wg0.conf); da=$(conf_port /etc/amnezia/amneziawg/awg0.conf); dh=$(envget HY2_PORT)
  pick_cores "$1"
  WG_PORT=""; AWG_PORT=""; HY2_PORT=""
  if has_core wg; then ask_port WG_PORT "WireGuard UDP port" "${dw:-51820}"; fi
  if has_core awg; then ask_port AWG_PORT "AmneziaWG UDP port" "${da:-51821}"; fi
  if has_core hy2; then ask_port HY2_PORT "Hysteria2 UDP port" "${dh:-8443}"; fi
  return 0
}

conf_port(){ awk -F' *= *' '/^ListenPort/{gsub(/[^0-9]/,"",$2); print $2; exit}' "$1" 2>/dev/null || true; }

# A reinstall keeps the Hysteria2 password and secret and the node token: the users' Hysteria2 links
# and the panel's access to this node keep working. New ones only on a first install.
keep_secrets(){
  local v hy=/etc/hysteria/config.yaml
  v=$(envget HY2_OBFS); [ -n "$v" ] || v=$(awk '/salamander:/{f=1;next} f&&/password:/{print $2; exit}' $hy 2>/dev/null || true)
  [ -n "$v" ] && HY2_OBFS=$v
  v=$(envget HY2_SECRET); [ -n "$v" ] || v=$(awk '/trafficStats:/{f=1;next} f&&/secret:/{print $2; exit}' $hy 2>/dev/null || true)
  [ -n "$v" ] && HY2_SECRET=$v
  v=$(envget HY2_STATS_PORT); [[ "$v" =~ ^[0-9]+$ ]] && HY2_STATS_PORT=$v
  if [ "$(envget MODE)" = node ]; then v=$(envget NODE_TOKEN); [ -n "$v" ] && NODE_TOKEN=$v; fi
  return 0
}

# =====================================================================
install_panel(){
  echo; say "Main panel installation"
  need_repo
  ask DOMAIN "Panel domain (must point directly to this server's IP)"
  [ -n "$DOMAIN" ] || die "Domain is required"
  ask EMAIL "Email for SSL"
  ask_port HTTPS_PORT "Panel HTTPS port" 2053
  ask ADMIN_USER "Admin username" admin
  while true; do
    read -rsp "Admin password (min 12 chars): " ADMIN_PASS; echo
    [ ${#ADMIN_PASS} -ge 12 ] && break; warn "Too short"
  done
  ask ENDPOINT "Public host/IP users connect to (empty = same as panel domain)" "$DOMAIN"
  ask LOCAL_NAME "Name of this server shown to users (e.g. Germany)" Main
  ask_port PANEL_PORT "Internal panel port (local only, behind HTTPS)" "$(rnum 20000 29999)"
  # no VPN core here, ever by itself: the panel's own server only runs the panel. One can be switched on later in the
  # panel (Servers), which installs just that one
  CORES=""; WG_PORT=""; AWG_PORT=""; HY2_PORT=""
  read -rsp "Telegram sales bot token (empty = no bot): " BOT_TOKEN; echo
  BOT_ADMINS=""; [ -n "$BOT_TOKEN" ] && ask BOT_ADMINS "Bot admin numeric ID(s), comma separated"

  HY2_STATS_PORT=$(rnum 30000 39999); HY2_OBFS=$(rand 20); HY2_SECRET=$(rand 24); keep_secrets
  echo; say "Summary"
  echo "  Domain: $DOMAIN  HTTPS: $HTTPS_PORT  Endpoint: $ENDPOINT  Server: $LOCAL_NAME"
  echo "  Only the panel is installed here; VPN servers are added in the panel (Servers)."
  echo "  Bot: $([ -n "$BOT_TOKEN" ] && echo yes || echo no)"
  yes_no "Start installation?" Y || exit 0
  base_packages; download_bin
  get_cert "$DOMAIN" "$EMAIL"
  umask 077
  cat > $ENV <<EOF
MODE=panel
DOMAIN=$DOMAIN
ENDPOINT=$ENDPOINT
HTTPS_PORT=$HTTPS_PORT
PANEL_BIND=127.0.0.1
PANEL_PORT=$PANEL_PORT
ADMIN_USER=$ADMIN_USER
ADMIN_PASS=$(bin_secret "$ADMIN_PASS" hash-password)
LOCAL_NAME=$LOCAL_NAME
BOT_TOKEN=$BOT_TOKEN
BOT_ADMINS=$BOT_ADMINS
HY2_PORT=$HY2_PORT
HY2_OBFS=$HY2_OBFS
HY2_SECRET=$HY2_SECRET
HY2_STATS_PORT=$HY2_STATS_PORT
CORES=$CORES
DATA_DIR=/var/lib/kanki
EOF
  umask 022
  setup_caddy "https://$DOMAIN:$HTTPS_PORT" "$PANEL_PORT"
  service kanki-panel serve
  open_ports 80/tcp "$HTTPS_PORT/tcp"
  echo; ok "Installation complete!"
  echo -e "   Panel:  ${C}https://$DOMAIN:$HTTPS_PORT/admin${N}"
  echo -e "   Login:  ${C}$ADMIN_USER${N} / (the password you entered)"
  [ -n "$BOT_TOKEN" ] && echo "   Bot:    send /start to your bot in Telegram"
  echo "   Manage: run 'kanki' any time"
}

install_node(){
  echo; say "Node installation (extra server)"
  need_repo
  if [ -n "$KANKI_JOIN" ]; then
    # join mode: nothing is asked; only the cores chosen in the panel are installed, each on the port the panel picked
    # (a random free one if it is busy here)
    DOMAIN="${KANKI_DOMAIN:-}"; EMAIL="${KANKI_EMAIL:-}"
    if [ -n "$DOMAIN" ] && [ -z "$EMAIL" ]; then EMAIL="admin@$DOMAIN"; fi
    # the panel picks ports no other server of it uses (a tunnel entry can then carry them all)
    local pw=51820 pa=51821 ph=8443
    # (an invite made before 3.85 still carries a fourth port: it is ignored)
    if [[ "${KANKI_PORTS:-}" =~ ^[0-9]+,[0-9]+,[0-9]+(,[0-9]+)?$ ]]; then IFS=, read -r pw pa ph _ <<< "$KANKI_PORTS"; fi
    free_port NODE_PUBLIC_PORT 2096; free_port NODE_PORT "$(rnum 20000 29999)"
    CORES="${KANKI_CORES:-}"; WG_PORT=""; AWG_PORT=""; HY2_PORT=""
    if has_core wg; then free_port WG_PORT "$pw"; fi
    if has_core awg; then free_port AWG_PORT "$pa"; fi
    if has_core hy2; then free_port HY2_PORT "$ph"; fi
    say "Cores of this server: ${CORES:-none yet} (one switched on later in the panel is installed then)"
  else
    ask DOMAIN "Node domain (recommended for TLS; empty = self-signed certificate)"
    EMAIL=""; [ -n "$DOMAIN" ] && ask EMAIL "Email for SSL"
    ask_port NODE_PUBLIC_PORT "Node API port (HTTPS)" 2096
    ask_port NODE_PORT "Internal agent port (local only)" "$(rnum 20000 29999)"
    ask_protocols ""
  fi
  HY2_STATS_PORT=$(rnum 30000 39999); HY2_OBFS=$(rand 20); HY2_SECRET=$(rand 24); NODE_TOKEN=$(rand 48); INSECURE=""; keep_secrets
  base_packages; download_bin
  # KANKI_SSL=0 (the panel's «without SSL»): no certbot; a joining server never stops on a failed SSL
  if [ -n "$DOMAIN" ] && [ "${KANKI_SSL:-1}" != 0 ]; then
    if [ -n "$KANKI_JOIN" ]; then CERT_SOFT=1 get_cert "$DOMAIN" "$EMAIL" || { self_signed; INSECURE=1; }; else get_cert "$DOMAIN" "$EMAIL"; fi
  else self_signed; INSECURE=1; fi
  # each core on its own: one that cannot be installed is said and left out, it never stops the others; the panel
  # sees which are here and asks for a missing one again
  if [ -n "$WG_PORT" ]; then setup_wireguard; fi
  if [ -n "$AWG_PORT" ]; then setup_amneziawg; fi
  if [ -n "$HY2_PORT" ]; then setup_hysteria "http://127.0.0.1:$NODE_PORT/hy2/auth"; fi
  umask 077
  cat > $ENV <<EOF
MODE=node
DOMAIN=$DOMAIN
NODE_BIND=127.0.0.1
NODE_PORT=$NODE_PORT
NODE_PUBLIC_PORT=$NODE_PUBLIC_PORT
NODE_TOKEN=$NODE_TOKEN
HY2_PORT=$HY2_PORT
HY2_OBFS=$HY2_OBFS
HY2_SECRET=$HY2_SECRET
HY2_STATS_PORT=$HY2_STATS_PORT
HY2_INSECURE=$INSECURE
CORES=$CORES
DATA_DIR=/var/lib/kanki
EOF
  umask 022
  setup_caddy "https://:$NODE_PUBLIC_PORT" "$NODE_PORT"
  service kanki-node node
  open_ports "$NODE_PUBLIC_PORT/tcp" "${WG_PORT:+$WG_PORT/udp}" "${AWG_PORT:+$AWG_PORT/udp}" "${HY2_PORT:+$HY2_PORT/udp}"
  if [ -n "$KANKI_JOIN" ]; then node_ready && register_node || return 1; return 0; fi
  IP=$(pubip)
  echo; ok "Node installed! In the panel go to Nodes > Add node and enter:"
  echo -e "   API address:  ${C}https://${DOMAIN:-$IP}:$NODE_PUBLIC_PORT${N}"
  echo -e "   Endpoint:     ${C}${DOMAIN:-$IP}${N}"
  echo -e "   Node token:   ${C}saved in $ENV${N} (show it once with: grep '^NODE_TOKEN=' $ENV)"
  [ -n "$INSECURE" ] && echo -e "   ${Y}No domain: tick 'Self-signed certificate' when adding the node.${N}"
  echo "   Tip: allow port $NODE_PUBLIC_PORT only from the main panel IP for extra safety."
}

set_env(){ # $1=name $2=value: one line of the settings file, replaced or added (the file is swapped whole)
  local tmp; tmp=$(mktemp "$ENV_DIR/.env.XXXXXX") || return 1
  grep -v "^$1=" "$ENV" > "$tmp" || true
  printf '%s=%s\n' "$1" "$2" >> "$tmp"
  chmod 600 "$tmp" && mv -f "$tmp" "$ENV"
}

# One more core on a server that already runs Kanki, asked by the panel (a core switched on that is not here yet):
# KANKI_ADD_CORE=wg|awg|hy2 KANKI_ADD_PORT=<port>. Only that core is touched. Ends with an error when it does not run,
# so the panel can say why.
add_core(){
  local core="$KANKI_ADD_CORE" port="${KANKI_ADD_PORT:-}" unit local_port
  [ -f "$ENV" ] || die "Kanki is not installed on this server"
  case "$core" in wg|awg|hy2) ;; *) die "unknown core: $core";; esac
  valid_port "$port" || die "$port is not a port"
  WG_PORT=""; AWG_PORT=""; HY2_PORT=""
  base_packages
  case "$core" in
    wg) free_port WG_PORT "$port"; setup_wireguard; port="$WG_PORT"; unit=wg-quick@wg0 ;;
    awg) free_port AWG_PORT "$port"; setup_amneziawg; port="$AWG_PORT"; unit=awg-quick@awg0 ;;
    hy2)
      free_port HY2_PORT "$port"
      HY2_STATS_PORT=$(rnum 30000 39999); HY2_OBFS=$(rand 20); HY2_SECRET=$(rand 24); keep_secrets
      if [ "$(envget MODE)" = node ]; then local_port=$(envget NODE_PORT); else local_port=$(envget PANEL_PORT); fi
      setup_hysteria "http://127.0.0.1:$local_port/hy2/auth"; port="$HY2_PORT"; unit=hysteria-server
      set_env HY2_OBFS "$HY2_OBFS"; set_env HY2_SECRET "$HY2_SECRET"; set_env HY2_STATS_PORT "$HY2_STATS_PORT"
      set_env HY2_PORT "$HY2_PORT" ;;
  esac
  [ -n "$port" ] || die "$core could not be installed (see above)"
  systemctl is-active --quiet "$unit" || { journalctl -u "$unit" -n 15 --no-pager || true; die "$core was installed but does not start (see above)"; }
  open_ports "$port/udp"
  ok "$core runs on UDP $port"
  # the program reads Hysteria2's settings when it starts
  if [ "$core" = hy2 ]; then
    if [ "$(envget MODE)" = node ]; then systemctl restart kanki-node; else systemctl restart kanki-panel; fi
  fi
}

# `systemctl restart` returns before the agent listens: the panel's first call then met Caddy's 502 and the
# join failed until the command was run again. Waits (at most NODE_READY_MAX seconds) for any answer from the
# agent itself on its local port.
NODE_READY_MAX=60
node_ready(){
  local i code
  for ((i = 0; i < NODE_READY_MAX; i++)); do
    code=$(curl -s -m 2 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$NODE_PORT/agent/info" || true)
    if [ -n "$code" ] && [ "$code" != 000 ]; then return 0; fi
    sleep 1
  done
  warn "The Kanki node agent did not start in ${NODE_READY_MAX}s: journalctl -u kanki-node -n 30"
  return 1
}

register_node(){ # tells the panel about this node; needs DOMAIN NODE_PUBLIC_PORT NODE_TOKEN INSECURE KANKI_PANEL KANKI_JOIN
  local host name ins body res
  host="${DOMAIN:-$(pubip)}"
  name="$(hostname | tr -cd 'A-Za-z0-9._-')"; name="${name:-node}"
  ins=false; [ -n "$INSECURE" ] && ins=true
  body="{\"token\":\"$KANKI_JOIN\",\"name\":\"$name\",\"address\":\"https://$host:$NODE_PUBLIC_PORT\",\"endpoint\":\"$host\",\"node_token\":\"$NODE_TOKEN\",\"insecure\":$ins}"
  say "Telling the panel about this node ..."
  # the tokens go only over a checked certificate (or the plain http:// address the panel gave)
  res=$(curl -sS "${PIN_OPTS[@]}" -m 90 -X POST -H 'Content-Type: application/json' -d "$body" "$KANKI_PANEL/join/register" 2>&1) || {
    # only to say why: the panel answers when its certificate is not checked (nothing is sent)
    if curl -sk -m 15 -o /dev/null "$KANKI_PANEL/" 2>/dev/null; then
      res="the panel's certificate cannot be checked from this server, so the tokens were not sent ($res)"
    fi; }
  if echo "$res" | grep -q '"ok":true'; then
    echo; ok "Done! This server is now a node of $KANKI_PANEL (open Nodes in the panel)."
  else
    echo; warn "The node is installed but the panel did not accept it: $res"
    echo "   1) Open TCP port $NODE_PUBLIC_PORT in this server's firewall (cloud panel too), then run the same command again."
    echo "   2) Or add it by hand in the panel: Nodes > Add node > manual, with these values:"
    echo -e "      API address:  ${C}https://$host:$NODE_PUBLIC_PORT${N}"
    echo -e "      Endpoint:     ${C}$host${N}"
    echo -e "      Node token:   ${C}saved in $ENV${N} (show it once with: grep '^NODE_TOKEN=' $ENV)"
    [ -n "$INSECURE" ] && echo "      (tick 'Self-signed certificate')"
    return 1
  fi
}

join_node(){
  [ -n "$KANKI_PANEL" ] || die "KANKI_PANEL is missing. Copy the full command from the panel (Nodes > Add node)."
  KANKI_PANEL="${KANKI_PANEL%/}"
  echo; say "Joining the panel $KANKI_PANEL"
  if [ -x "$BIN" ] && [ "$(envget MODE)" = node ]; then
    say "This server already runs the Kanki node agent, so it is only registered again."
    DOMAIN=$(envget DOMAIN); NODE_PUBLIC_PORT=$(envget NODE_PUBLIC_PORT); NODE_TOKEN=$(envget NODE_TOKEN)
    INSECURE=""; if [ -n "$(envget HY2_INSECURE)" ]; then INSECURE=1; fi
    register_node
  else
    install_node
  fi
}

install_tunnel_agent(){
  [ -n "$KANKI_PANEL" ] || die "KANKI_PANEL is missing. Copy the full command from the panel (Servers > Add server)."
  KANKI_PANEL="${KANKI_PANEL%/}"
  local id="${KANKI_TUNNEL%%:*}" tok="${KANKI_TUNNEL#*:}" ins="" code
  { [ -n "$id" ] && [ -n "$tok" ] && [ "$id" != "$tok" ]; } || die "KANKI_TUNNEL must look like ID:TOKEN. Copy the full command from the panel."
  echo; say "Installing the Kanki server agent for $KANKI_PANEL"
  [ -n "$KANKI_JOIN" ] || say "Only the server agent (Xray, firewall guard) is installed here: no VPN, no web panel."
  need_repo
  command -v curl >/dev/null || { apt-get update -qq; apt-get install -y -qq curl ca-certificates >/dev/null; }
  download_bin
  # any HTTP answer means the panel is reachable; only a TLS problem needs the insecure flag
  code=$(curl -s "${PIN_OPTS[@]}" -m 15 -o /dev/null -w '%{http_code}' -X POST -H 'Content-Type: application/json' -d '{}' "$KANKI_PANEL/tunnel/agent" 2>/dev/null || true)
  # 3.69: with the panel's pin from the command the agent checks exactly that key (a self-signed panel included)
  if [ -n "$KANKI_PANEL_PIN" ]; then
    [ "${KANKI_PANEL_PIN%%:*}" = self ] && ins=1
    if [ -z "$code" ] || [ "$code" = "000" ]; then warn "This server cannot reach $KANKI_PANEL with the pinned certificate right now. The agent keeps trying by itself."; fi
  elif [ -z "$code" ] || [ "$code" = "000" ]; then
    code=$(curl -sk -m 15 -o /dev/null -w '%{http_code}' -X POST -H 'Content-Type: application/json' -d '{}' "$KANKI_PANEL/tunnel/agent" 2>/dev/null || true)
    if [ -n "$code" ] && [ "$code" != "000" ]; then ins=1; warn "The panel's certificate is not trusted from here; continuing without checking it."
    else warn "This server cannot reach $KANKI_PANEL right now. The agent keeps trying by itself."; fi
  fi
  mkdir -p "$ENV_DIR" /var/lib/kanki
  umask 077
  printf 'PANEL_URL=%s\nAGENT_ID=%s\nAGENT_TOKEN=%s\nINSECURE=%s\nPANEL_PIN=%s\n' "$KANKI_PANEL" "$id" "$tok" "$ins" "$KANKI_PANEL_PIN" > "$ENV_DIR/tunnel.env"
  # the pin of the command replaces one an earlier install took on first contact
  if [ -n "$KANKI_PANEL_PIN" ]; then rm -f "$ENV_DIR/panel.pin"; fi
  umask 022
  rm -f /etc/sysctl.d/90-kanki-tunnel.conf
  tune_net
  service kanki-tunnel tunnel-agent
  sleep 4
  if systemctl is-active --quiet kanki-tunnel; then
    echo; ok "The server agent is connected to the panel (Servers shows it as Connected)."
    if [ -z "$KANKI_JOIN" ]; then
      echo "   Tunnels need the kanki-tunnel agent too: Tunnels › Tunnel agents in the panel gives its command."
    fi
  else
    journalctl -u kanki-tunnel -n 20 --no-pager || true
    die "The tunnel agent did not start (see above)."
  fi
}

# One command for a whole server (Servers > Add server in the panel): the server agent (Xray, firewall
# guard) and the VPN part with the cores ticked there, nothing else. Nothing is typed here. The agent goes first: when the VPN part cannot be finished
# (a package mirror filtered, a firewall), the server still shows in the panel and the VPN part can be
# installed again from there with one button.
install_server(){
  install_tunnel_agent
  echo; say "Installing the VPN part (${KANKI_CORES:-no core yet}) ..."
  local rc
  set +e
  ( set -e; KANKI_LOCAL_BIN=1; join_node )
  rc=$?
  set -e
  echo
  if [ "$rc" = 0 ]; then
    ok "Server ready. The cores chosen in the panel are installed; others can be switched on there any time."
  else
    warn "The VPN part was not finished (see above). Xray works on this server."
    echo "   Fix the cause, then press Install VPN on this server in the panel (Servers), or run the same command again."
  fi
}

# 4.0: tunnels run on kanki-tunnel (its own program and installer). These two menu entries fetch that installer from
# its repository (KANKI_TUNNEL_REPO, default kankiturk8770/kanki-tunnel), check that it parses, and run it.
tunnel_installer(){ # $@ = kanki-tunnel installer arguments
  local r="${KANKI_TUNNEL_REPO:-kankiturk8770/kanki-tunnel}" f
  echo "$r" | grep -Eq '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$' || die "KANKI_TUNNEL_REPO must look like owner/name"
  command -v curl >/dev/null || { apt-get update -qq; apt-get install -y -qq curl ca-certificates >/dev/null; }
  f=$(mktemp) || die "mktemp failed"
  curl -fsSL --connect-timeout 20 -m 120 "https://raw.githubusercontent.com/$r/main/install.sh" -o "$f" \
    || { rm -f "$f"; die "Could not download the kanki-tunnel installer from $r"; }
  bash -n "$f" || { rm -f "$f"; die "The kanki-tunnel installer from $r does not parse"; }
  local rc=0
  bash "$f" "$@" || rc=$?
  rm -f "$f"
  return "$rc"
}

install_tunnel_controller(){
  local url
  say "The kanki-tunnel controller: the panel and every tunnel agent talk to it (one per installation)."
  ask url "Its public address, like https://tunnel.example.com:7443 (or https://IP:7443)" ""
  [[ "$url" =~ $HTTPS_HOST_PORT ]] || die "The address must look like https://host:port"
  tunnel_installer controller --public-url "$url"
  echo; ok "Controller installed. In the panel: Tunnels › ⋯ › Tunnel controller: its address, admin key and pin."
}

install_tunnel_agent_kt(){
  local url pin join
  say "A kanki-tunnel agent runs this server's tunnels. The panel gives the whole command in Tunnels › Tunnel agents;"
  say "running that command is the same as this."
  ask url "Controller address (https://host:port)" ""
  ask pin "Controller certificate pin" ""
  ask join "Join token (kt1....)" ""
  [[ "$url" =~ $HTTPS_HOST_PORT ]] || die "The address must look like https://host:port"
  [[ "$join" =~ ^kt1\.[a-z0-9][a-z0-9-]{0,31}\.[A-Za-z0-9_-]{32}$ ]] || die "The join token must look like kt1.ID.TOKEN"
  [[ "$pin" =~ ^[0-9A-Fa-f:]{64,95}$ ]] || die "The pin is the controller's SHA-256 pin (64 hex digits)"
  tunnel_installer agent --url "$url" --pin "$pin" --join "$join"
}

# The programs beside Kanki's own, brought to the releases pinned here (asked by the panel's «Update all»): Caddy in
# front of the panel or the node, and Hysteria2 where it is installed. Each is replaced only when its version differs,
# and only then restarted; the old Hysteria2 comes back when the new one does not run with this server's config.
update_deps(){
  [ -f "$ENV" ] || [ -f "$ENV_DIR/tunnel.env" ] || die "Kanki is not installed on this server"
  tune_net
  getent group kankitls >/dev/null || groupadd kankitls
  update_caddy || die "Caddy does not start"
  if [ -x /usr/local/bin/hysteria ] && [ -f /etc/hysteria/config.yaml ]; then
    if [ "$(hy2_have)" = "$HY2_VER" ]; then ok "Hysteria2 $HY2_VER is current"
    else
      say "Updating Hysteria2 from $(hy2_have) to $HY2_VER ..."
      cp -pf /usr/local/bin/hysteria /usr/local/bin/hysteria.prev
      hy2_fetch || die "Hysteria2 $HY2_VER could not be downloaded; the old one keeps running"
      if systemctl is-active --quiet hysteria-server; then
        systemctl restart hysteria-server || true
        sleep 3
        if ! systemctl is-active --quiet hysteria-server; then
          journalctl -u hysteria-server -n 15 --no-pager
          mv -f /usr/local/bin/hysteria.prev /usr/local/bin/hysteria; systemctl restart hysteria-server
          die "Hysteria2 $HY2_VER does not run with this server's config; the old one is back"
        fi
      fi
      rm -f /usr/local/bin/hysteria.prev
      ok "Hysteria2: $(hy2_have)"
    fi
  fi
  ok "Done"
}

# The system's own packages (asked in the panel, one server at a time). No service is restarted by it: what needs a
# restart (the kernel, libc) waits for the reboot the admin asks for when it suits the users.
os_upgrade(){
  export DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1
  say "Updating the system's packages ..."
  apt-get update -qq
  if command -v awg >/dev/null; then
    awg_dkms
    if modinfo amneziawg >/dev/null 2>&1 && ! awg_fits; then
      warn "The newest AmneziaWG cannot be built for this server's kernel ($(uname -r)): the one it has stays"
    fi
  fi
  apt-get -y -qq -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold upgrade
  apt-get -y -qq autoremove
  if [ -f /var/run/reboot-required ]; then warn "The system asks for a reboot to finish"; fi
  ok "The system's packages are current"
}

restart_kanki(){
  local s
  for s in kanki-panel kanki-node kanki-tunnel; do
    if [ -f "/etc/systemd/system/$s.service" ]; then systemctl restart "$s"; fi
  done
}

update(){
  need_repo
  download_bin
  renew_units
  update_caddy || warn "Caddy did not start"
  restart_kanki
  tune_net
  ok "Updated to $($BIN version)"
  if grep -q '^MODE=node' $ENV 2>/dev/null && ! grep -q '^NODE_BIND=' $ENV; then
    warn "This node uses the old plain-HTTP API. Reinstall it (option 2) to get TLS."
  fi
}

# Back to the program that ran before the last update. The database stays as it is; the copy the panel made right
# before that update is in DATA_DIR/before-update.db
rollback(){
  local now
  [ -x "$BIN.prev" ] || die "There is no previous version on this server"
  "$BIN.prev" version >/dev/null 2>&1 || die "The previous version does not start on this server"
  now="$($BIN version 2>/dev/null || echo "a program that does not start")"
  yes_no "Go back from $now to $("$BIN.prev" version)?" Y || exit 0
  cp -pf "$BIN" "$BIN.next"; mv -f "$BIN.prev" "$BIN"; mv -f "$BIN.next" "$BIN.prev"
  rm -f /var/lib/kanki/update-pending.json
  restart_kanki
  ok "Now running $($BIN version)"
}

set_bot(){
  [ -x "$BIN" ] || die "Panel is not installed"
  grep -q '^MODE=panel' $ENV 2>/dev/null || die "The bot runs on the main panel server only"
  echo "Plans, prices, payments and trials are managed inside the bot (Admin panel button)."
  read -rsp "Bot token from @BotFather (empty = remove bot): " T; echo
  A=""; [ -n "$T" ] && ask A "Admin numeric Telegram ID(s), comma separated"
  bin_secret "$T" set-bot "$A"
  systemctl restart kanki-panel && ok "Done. Send /start to your bot."
}

reset_admin(){
  ask U "New admin username" admin
  while true; do read -rsp "New password (min 12 chars): " P; echo; [ ${#P} -ge 12 ] && break; warn "Too short"; done
  bin_secret "$P" reset-admin "$U"
  systemctl restart kanki-panel && ok "Admin login reset (2FA disabled, all sessions logged out)"
}

valid_port(){ [[ "$1" =~ ^[0-9]{1,5}$ ]] && [ "$1" -ge 1 ] && [ "$1" -le 65535 ]; }

change_ports(){
  [ -f "$ENV" ] || die "Kanki is not installed on this server"
  local WGC=/etc/wireguard/wg0.conf AWGC=/etc/amnezia/amneziawg/awg0.conf HYC=/etc/hysteria/config.yaml
  local cw ca ch np
  cw=$(awk -F' *= *' '/^ListenPort/{print $2; exit}' $WGC 2>/dev/null || true)
  ca=$(awk -F' *= *' '/^ListenPort/{print $2; exit}' $AWGC 2>/dev/null || true)
  ch=$(grep -E '^HY2_PORT=' $ENV | cut -d= -f2 || true)
  echo "Current ports:  WireGuard ${cw:-off}   AmneziaWG ${ca:-off}   Hysteria2 ${ch:-off}   (all UDP)"
  echo "Leave a question empty to keep the port. Users' old WireGuard/AmneziaWG files stop working after a change; subscription links update by themselves."
  ask np "New WireGuard port" "$cw"
  if [ -n "$cw" ] && [ "$np" != "$cw" ]; then
    if ! valid_port "$np"; then warn "$np is not a port (1-65535), WireGuard left as it was"
    elif port_busy "$np"; then warn "Port $np is in use, WireGuard left as it was"; else
      sed -i "s/^ListenPort *=.*/ListenPort = $np/" $WGC && systemctl restart wg-quick@wg0 && ok "WireGuard -> $np"; open_ports "$np/udp"; fi
  fi
  ask np "New AmneziaWG port" "$ca"
  if [ -n "$ca" ] && [ "$np" != "$ca" ]; then
    if ! valid_port "$np"; then warn "$np is not a port (1-65535), AmneziaWG left as it was"
    elif port_busy "$np"; then warn "Port $np is in use, AmneziaWG left as it was"; else
      sed -i "s/^ListenPort *=.*/ListenPort = $np/" $AWGC && systemctl restart awg-quick@awg0 && ok "AmneziaWG -> $np"; open_ports "$np/udp"; fi
  fi
  ask np "New Hysteria2 port" "$ch"
  if [ -n "$ch" ] && [ "$np" != "$ch" ]; then
    if ! valid_port "$np"; then warn "$np is not a port (1-65535), Hysteria2 left as it was"
    elif port_busy "$np"; then warn "Port $np is in use, Hysteria2 left as it was"; else
      sed -i "s/^listen: .*/listen: :$np/" $HYC && sed -i "s/^HY2_PORT=.*/HY2_PORT=$np/" $ENV && systemctl restart hysteria-server && ok "Hysteria2 -> $np"; open_ports "$np/udp"; fi
  fi
  systemctl restart kanki-panel 2>/dev/null || true
  systemctl restart kanki-node 2>/dev/null || true
  ok "Done. The panel shows the new ports within a minute. If a cloud firewall is used, open the new UDP ports there too."
}

status(){
  local s st
  for s in kanki-panel kanki-node kanki-tunnel kanki-tunnel-controller kanki-tunnel-agent kanki-xray caddy wg-quick@wg0 awg-quick@awg0 hysteria-server; do
    st=$(systemctl is-active "$s" 2>/dev/null || true)
    # not installed, or installed and switched off on purpose: not shown
    if [ "$st" != active ] && ! systemctl is-enabled --quiet "$s" 2>/dev/null; then continue; fi
    printf "  %-26s %s\n" "$s" "$st"
  done
  if [ -x "$BIN" ]; then echo "  version: $($BIN version)"; fi
  if [ -x "$BIN.prev" ]; then echo "  previous version kept: $("$BIN.prev" version 2>/dev/null || echo "does not start")"; fi
  if [ -f /var/run/reboot-required ]; then echo "  the system asks for a reboot (kernel or library updates)"; fi
}

uninstall(){
  yes_no "Remove the panel, database and settings?" N || exit 0
  # every Kanki service (they restart by themselves, so a deleted program would keep failing)
  local k
  for k in kanki-panel kanki-node kanki-tunnel kanki-emergency kanki-dns kanki-xray; do
    systemctl disable --now "$k" 2>/dev/null || true
    rm -f "/etc/systemd/system/$k.service"; rm -rf "/etc/systemd/system/$k.service.d"
  done
  # Hysteria2 tunnels made by the agent: stop them so their ports are free
  for u in /etc/systemd/system/kanki-hy2-*.service; do [ -e "$u" ] || continue; n=$(basename "$u" .service)
    systemctl disable --now "$n" 2>/dev/null || true; [ -f "/etc/kanki/hy2tun/$n-down.sh" ] && sh "/etc/kanki/hy2tun/$n-down.sh" 2>/dev/null; rm -f "$u"; done
  rm -rf /etc/kanki/hy2tun; systemctl daemon-reload 2>/dev/null || true
  rm -f /etc/systemd/system/kanki-panel.service /etc/systemd/system/kanki-node.service /etc/systemd/system/kanki-tunnel.service /etc/sysctl.d/90-kanki-tunnel.conf "$ENV_DIR/tunnel.env" "$BIN" "$BIN.prev" /usr/local/bin/kanki
  rm -rf /var/lib/kanki
  # the certificate stays: Caddy and Hysteria2 (left untouched) still read it, and certbot renews it there
  find "$ENV_DIR" -mindepth 1 -maxdepth 1 ! -name tls -exec rm -rf {} + 2>/dev/null || true
  systemctl daemon-reload
  ok "Removed (WireGuard / AmneziaWG / Hysteria2 / Caddy were left untouched; the certificate in $TLS was kept for them)"
}

# =====================================================================
# The server files and database of a backup unpacked in $1/x put in place on this server, and every
# service set up from them (keys, ports, certificate, Caddy in front of the panel's own port).
# $2 = the old server's IP when moving (empty for a backup file).
restore_bundle(){
  local W=$1 OLD=$2
  # everything of a panel installed here before stops first: the restored one takes its place
  systemctl stop kanki-panel 2>/dev/null || true
  systemctl stop wg-quick@wg0 awg-quick@awg0 hysteria-server 2>/dev/null || true
  ip link del wg0 2>/dev/null || true; ip link del awg0 2>/dev/null || true
  # the server files, exactly as they were (keys, configs, certificate)
  local f
  for f in $ENV $ENV_DIR/repo /etc/wireguard/wg0.conf /etc/amnezia/amneziawg/awg0.conf /etc/hysteria/config.yaml $TLS/fullchain.pem $TLS/privkey.pem; do
    if [ -f "$W/x/files$f" ] && [ ! -L "$W/x/files$f" ]; then
      mkdir -p "$(dirname "$f")"
      # Hysteria2 runs as its own user: its config and the certificate must stay readable for it
      # (the same modes a normal install and the renewal hook give them)
      case "$f" in
        /etc/hysteria/config.yaml) if getent group hysteria >/dev/null; then install -m 640 -o root -g hysteria "$W/x/files$f" "$f"; else install -m 644 "$W/x/files$f" "$f"; fi;;
        $TLS/*.pem) getent group kankitls >/dev/null || groupadd kankitls; install -m 640 -g kankitls "$W/x/files$f" "$f";;
        *) install -m 600 "$W/x/files$f" "$f";;
      esac
    fi
  done
  need_repo
  # an address that named the old server becomes the domain
  if [ -n "$OLD" ] && [ "$(envget ENDPOINT)" = "$OLD" ]; then sed -i "s|^ENDPOINT=.*|ENDPOINT=$(envget DOMAIN)|" "$ENV"; fi
  sed -i '/^MOVED_FROM=/d; /^RESTORED_AT=/d' "$ENV"; if [ -n "$OLD" ]; then echo "MOVED_FROM=$OLD" >> "$ENV"; fi
  echo "RESTORED_AT=$(date +%s)" >> "$ENV"
  local DATA; DATA=$(envget DATA_DIR); DATA=${DATA:-/var/lib/kanki}
  mkdir -p "$DATA"; chmod 700 "$DATA"
  install -m 600 "$W/x/kanki.db" "$DATA/kanki.db"; rm -f "$DATA/kanki.db-wal" "$DATA/kanki.db-shm"
  if [ -d "$W/x/apps" ]; then rm -rf "$DATA/apps"; mkdir -p "$DATA/apps"; find "$W/x/apps" -maxdepth 1 -type f -exec cp {} "$DATA/apps/" \;; fi
  # the certificates of self-signed nodes as first seen (the panel keeps trusting exactly those)
  if [ -d "$W/x/nodepins" ]; then mkdir -p "$DATA/nodepins"; find "$W/x/nodepins" -maxdepth 1 -type f -name '*.pin' -exec cp {} "$DATA/nodepins/" \;; fi
  # the certificates of the other domains (Xray, DNS …), as they were
  "$BIN" restore-files "$W/x" 2>/dev/null | sed 's/^/   /' || true
  ok "Database, settings, keys and app files restored"
  DOMAIN=$(envget DOMAIN); HTTPS_PORT=$(envget HTTPS_PORT); PANEL_PORT=$(envget PANEL_PORT); HY2_PORT=$(envget HY2_PORT)
  WG_PORT=$(grep -m1 '^ListenPort' /etc/wireguard/wg0.conf 2>/dev/null | awk -F= '{gsub(/ /,"",$2);print $2}')
  AWG_PORT=$(grep -m1 '^ListenPort' /etc/amnezia/amneziawg/awg0.conf 2>/dev/null | awk -F= '{gsub(/ /,"",$2);print $2}')
  # the network rules of the configs name the old server's network card: use this one's
  local ETH c; ETH=$(ip route show default | awk '{print $5; exit}')
  for c in /etc/wireguard/wg0.conf /etc/amnezia/amneziawg/awg0.conf; do
    [ -f "$c" ] && [ -n "$ETH" ] && sed -i -E "s/ -o [A-Za-z0-9._@-]+ -j MASQUERADE/ -o $ETH -j MASQUERADE/g" "$c"
  done
  [ -f /etc/wireguard/wg0.conf ] && setup_wireguard
  [ -f /etc/amnezia/amneziawg/awg0.conf ] && setup_amneziawg
  if [ -n "$HY2_PORT" ] && [ -f /etc/hysteria/config.yaml ]; then
    say "Installing Hysteria2 on UDP $HY2_PORT ..."
    if hy2_install; then
      hy2_more
      id hysteria >/dev/null 2>&1 && usermod -aG kankitls hysteria
      systemctl enable -q hysteria-server.service 2>/dev/null || true
    else
      warn "Hysteria2 could not be installed"
    fi
  else
    # Hysteria2 was off on the backed up server: one left by an install here would hold its port
    systemctl disable -q --now hysteria-server.service 2>/dev/null || true
  fi
  # a fresh certificate when the domain already points here; else the one from the old server
  apt-get install -y -qq certbot >/dev/null 2>&1 || true
  mkdir -p "$TLS"
  # Caddy holds port 80: it steps aside while certbot answers (and for every renewal, which keeps these hooks)
  if certbot certonly --standalone -n --agree-tos --register-unsafely-without-email -d "$DOMAIN" \
       --pre-hook "systemctl stop caddy 2>/dev/null || true" --post-hook "systemctl start caddy 2>/dev/null || true" >/dev/null 2>&1; then
    cert_hook "$DOMAIN"
    ok "New SSL certificate for $DOMAIN"
  else
    warn "No new certificate yet ($DOMAIN does not point here yet, or port 80 is closed): the old server's certificate is used for now"
  fi
  [ -f $TLS/fullchain.pem ] && tls_perms
  if [ -n "$HY2_PORT" ]; then systemctl restart hysteria-server.service 2>/dev/null || true; fi
  setup_caddy "https://$DOMAIN:$HTTPS_PORT" "$PANEL_PORT"
  service kanki-panel serve
  open_ports 80/tcp "$HTTPS_PORT/tcp" "${WG_PORT:+$WG_PORT/udp}" "${AWG_PORT:+$AWG_PORT/udp}" "${HY2_PORT:+$HY2_PORT/udp}"
  say "Checking the panel ..."
  local up=0
  for _ in $(seq 1 30); do curl -fs -o /dev/null "http://127.0.0.1:$PANEL_PORT/admin" && { up=1; break; }; sleep 1; done
  [ "$up" = 1 ] || die "The panel did not start here (journalctl -u kanki-panel -n 30)"
  ok "The panel runs on this server"
}

# Move the whole panel here from another server (the old panel's Backup › Move to a new server
# prints this command). KANKI_MOVE=domain|https port|old server IP|one-time token|passphrase
move_panel(){
  local D P OLD T PASS W=/root/kanki-move
  IFS='|' read -r D P OLD T PASS <<< "$KANKI_MOVE"
  [ -n "$D" ] && [ -n "$P" ] && [ -n "$OLD" ] && [ -n "$T" ] && [ -n "$PASS" ] || die "The move command is incomplete: copy it again from the old panel"
  echo; say "Moving the Kanki panel $D here from $OLD"
  if [ -f "$ENV" ] && grep -q '^MODE=panel' "$ENV"; then yes_no "A Kanki panel is already installed here. Replace it with the one being moved?" N || exit 0; fi
  need_repo; base_packages; download_bin
  rm -rf "$W"; mkdir -p "$W"; chmod 700 "$W"
  say "Downloading the full backup from the old server ..."
  # by the old server's IP: the domain may already point here
  # the token goes in a header (never in a URL a proxy logs); a panel from before 3.68 only reads it from the URL
  local URL="https://$D:$P/move/bundle" OLDURL="https://$D:$P/move/bundle?t=$T"
  local K=""
  if ! curl -fsS --retry 3 --max-time 900 --resolve "$D:$P:$OLD" -H "X-Kanki-Move: $T" -o "$W/b.kbk" "$URL" \
     && ! curl -fsS --retry 3 --max-time 900 --resolve "$D:$P:$OLD" -o "$W/b.kbk" "$OLDURL"; then
    # the token is sent without a checked certificate only when the admin says so here
    curl -sk --max-time 20 --resolve "$D:$P:$OLD" -o /dev/null "https://$D:$P/" 2>/dev/null \
      || die "Could not download the backup from $OLD:$P. Is the old panel still running? Is the command older than 30 minutes (make a new one)?"
    warn "The old server answers, but its certificate for $D cannot be checked from here."
    yes_no "Download the backup anyway without checking the certificate?" N || die "Stopped: nothing was moved"
    K=k
    curl -fsSk --retry 2 --max-time 900 --resolve "$D:$P:$OLD" -H "X-Kanki-Move: $T" -o "$W/b.kbk" "$URL" \
      || curl -fsSk --retry 2 --max-time 900 --resolve "$D:$P:$OLD" -o "$W/b.kbk" "$OLDURL" \
      || die "Could not download the backup from $OLD:$P. Is the command older than 30 minutes (make a new one)?"
  fi
  # 3.69: opened and unpacked by the panel program (authenticated, no link or path out of the folder)
  KANKI_BK_PASS="$PASS" "$BIN" backup-unpack "$W/b.kbk" "$W/x" >/dev/null \
    || die "The backup could not be opened (wrong or damaged): make a new command in the old panel"
  [ -f "$W/x/kanki.db" ] && [ -f "$W/x/files$ENV" ] || die "The backup has no database or settings"
  ok "Backup downloaded ($(du -h "$W/b.kbk" | cut -f1))"
  restore_bundle "$W" "$OLD"
  # the old panel stops (no two panels for the same nodes and bot)
  if curl -fsS -X POST --max-time 20 --resolve "$D:$P:$OLD" -H "X-Kanki-Move: $T" "https://$D:$P/move/done" >/dev/null 2>&1 \
     || curl -fsS -X POST --max-time 20 --resolve "$D:$P:$OLD" "https://$D:$P/move/done?t=$T" >/dev/null 2>&1 \
     || { [ "$K" = k ] && curl -fsSk -X POST --max-time 20 --resolve "$D:$P:$OLD" -H "X-Kanki-Move: $T" "https://$D:$P/move/done" >/dev/null 2>&1; }; then
    ok "The old panel ($OLD) was told to stop"
  else
    warn "The old panel could not be told: stop it there with: systemctl disable --now kanki-panel"
  fi
  rm -rf "$W"
  local ME; ME=$(pubip)
  echo; ok "Move complete!"
  echo -e "   Panel:  ${C}https://$DOMAIN:$HTTPS_PORT/admin${N}  (the same username and password as before)"
  echo "   The domain $DOMAIN must point to this server: ${ME:-the IP of this server}"
  echo "   Nodes and tunnel servers find the panel by its domain by themselves; this server's VPN uses the same keys, so the users' configs keep working."
}

# Restore the whole panel from a backup file (.kbk, or .tar.gz) uploaded to this server, also when
# the old server is gone. A panel installed here before is replaced.
restore_file(){
  local W=/root/kanki-restore F PASS
  echo; say "Restore the panel from a backup file"
  ask F "Path of the backup file on this server" "$(find /root -maxdepth 1 -type f \( -name '*.kbk' -o -name '*.tar.gz' \) -printf '%T@ %p\n' 2>/dev/null | sort -rn | head -1 | cut -d' ' -f2-)"
  [ -f "$F" ] || die "No file at $F: upload the backup to /root first (SFTP), then run this again"
  need_repo; base_packages; download_bin
  rm -rf "$W"; mkdir -p "$W"; chmod 700 "$W"
  PASS=""
  case "$(head -c 8 "$F")" in
    Salted__|KANKIBK2) read -rsp "Backup passphrase: " PASS; echo;;
  esac
  # 3.69: opened and unpacked by the panel program (authenticated, no link or path out of the folder)
  KANKI_BK_PASS="$PASS" "$BIN" backup-unpack "$F" "$W/x" >/dev/null \
    || { rm -rf "$W"; die "Wrong passphrase or damaged file"; }
  [ -f "$W/x/kanki.db" ] && [ -f "$W/x/files$ENV" ] || { rm -rf "$W"; die "The backup has no database or settings"; }
  # made on another server: its IP is replaced in the panel's addresses (see meta.json of the backup)
  local OLDIP ME0; OLDIP=$(grep -o '"ip":"[0-9.]*"' "$W/x/meta.json" 2>/dev/null | cut -d'"' -f4); ME0=$(pubip)
  [ -n "$OLDIP" ] && [ "$OLDIP" = "$ME0" ] && OLDIP=""
  restore_bundle "$W" "$OLDIP"
  rm -rf "$W"
  local ME; ME=$(pubip)
  echo; ok "Restore complete!"
  echo -e "   Panel:  ${C}https://$DOMAIN:$HTTPS_PORT/admin${N}  (the username and password of the backed up panel)"
  echo "   The domain $DOMAIN must point to this server: ${ME:-the IP of this server}"
}

if [ -n "${KANKI_ADD_CORE:-}" ]; then add_core; exit $?; fi
if [ -n "${KANKI_AWG_RENEW:-}" ]; then renew_amneziawg; exit $?; fi
if [ -n "${KANKI_DEPS:-}" ]; then update_deps; exit $?; fi
if [ -n "${KANKI_OS_UPGRADE:-}" ]; then os_upgrade; exit $?; fi
if [ -n "${KANKI_MOVE:-}" ]; then move_panel; exit $?; fi
if [ -n "$KANKI_TUNNEL" ] && [ -n "$KANKI_JOIN" ]; then install_server; exit $?; fi
if [ -n "$KANKI_TUNNEL" ]; then install_tunnel_agent; exit $?; fi
if [ -n "$KANKI_JOIN" ]; then join_node; exit $?; fi

echo -e "${Y}"
echo "  =================================="
echo "        KANKI PANEL INSTALLER"
echo "  =================================="
echo -e "${N}"
echo "  1) Install main panel"
echo "  2) Install node (extra server)"
echo "  3) Update"
echo "  4) Telegram sales bot (set / change)"
echo "  5) Reset admin login"
echo "  6) Status"
echo "  7) Uninstall"
echo "  8) Change WireGuard / AmneziaWG / Hysteria2 ports"
echo "  9) Restore the panel from a backup file"
echo " 10) Install the tunnel controller (kanki-tunnel)"
echo " 11) Install a tunnel agent (kanki-tunnel, join token from the panel)"
echo " 12) Go back to the previous version"
read -rp "  Choose: " CH
case "$CH" in
  1) install_panel ;;
  2) install_node ;;
  3) update ;;
  4) set_bot ;;
  5) reset_admin ;;
  6) status ;;
  7) uninstall ;;
  8) change_ports ;;
  9) restore_file ;;
  10) install_tunnel_controller ;;
  11) install_tunnel_agent_kt ;;
  12) rollback ;;
  *) die "Invalid choice" ;;
esac
