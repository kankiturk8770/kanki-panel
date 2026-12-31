#!/usr/bin/env bash
# The newest AmneziaWG for the oldest kernels a server can have: Ubuntu 22.04's from before February 2024. Its own dkms builds
# the package of the Amnezia PPA for them, set up by the functions of install.sh. Only on a throwaway machine with Ubuntu
# 22.04 (GitHub Actions): sudo scripts/old_kernels.sh
set -euo pipefail

here=$(cd "$(dirname "$0")/.." && pwd)
warn() { echo "[!] $*"; }
for f in awg_dkms next_kernel awg_source awg_install; do
  eval "$(awk -v n="$f" '!p && index($0, n "(){") == 1 { print; if ($0 ~ /}$/) exit; p = 1; next } p { print } p && /^}/ { exit }' "$here/install.sh")"
done

export DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1
kernels=(5.15.0-25-generic 5.15.0-91-generic)
apt-get update -qq
apt-get install -y -qq "${kernels[@]/#/linux-headers-}" >/dev/null
awg_source
awg_install
version=$(dpkg-query -W -f='${Version}' amneziawg-dkms)
log=$(mktemp)
trap 'rm -f "$log"' EXIT
for k in "${kernels[@]}"; do
  if ! dkms install -m amneziawg -v "$(basename /usr/src/amneziawg-* | cut -d- -f2)" -k "$k" >"$log" 2>&1; then
    cat "$log"
    tail -n 30 /var/lib/dkms/amneziawg/*/build/make.log
    exit 1
  fi
  echo "AmneziaWG $version for $k: $(modinfo -k "$k" -F filename amneziawg)"
done
