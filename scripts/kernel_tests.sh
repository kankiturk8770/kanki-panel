#!/usr/bin/env bash
# The tests that need root, ufw, ipset and a kernel to change, each in a network namespace of its own: the firewall guard
# (also asked from outside which ports answer), the device limit's sets, the MTU rules, the isolation of the VPN's users,
# the guard of the CDN-only ports and Hysteria2's hopping.
#   sudo scripts/kernel_tests.sh "$(cargo test --no-run --message-format=json | jq -r 'select(.reason == "compiler-artifact" and .profile.test).executable')"
set -euo pipefail

bin=${1:?usage: kernel_tests.sh <the test program>}
[ -x "$bin" ] || { echo "$bin is not a program"; exit 2; }
log=$(mktemp)
declare -A pid=()

finish() {
  for p in "${pid[@]}"; do if kill -0 "$p" 2>/dev/null; then kill "$p"; fi; done
  for n in fwt lim; do if ip netns list | grep -qw "$n"; then ip netns del "$n"; fi; done
  if ip link show fwh >/dev/null 2>&1; then ip link del fwh; fi
  rm -f "$log"
}
trap finish EXIT

# one test by its whole name, in namespace $1; it must have run
one() {
  ip netns exec "$1" "$bin" "$2" --exact --ignored --nocapture | tee "$log.one"
  grep -q "test result: ok. 1 passed" "$log.one"
  rm -f "$log.one"
}

ip netns add lim
ip netns exec lim ip link set lo up
ip netns exec lim ip link add wg0 type dummy
one lim connlimit::tests::the_kernel_takes_the_sets_and_the_rule
one lim mtu::tests::mtu_live
one lim isolate::tests::the_kernel_keeps_the_users_off_the_private_networks
one lim xray::guard::tests::the_kernel_gets_the_cdn_guard_back
one lim hy2conf::tests::the_kernel_keeps_the_tunnels_ports_out_of_the_hopping

# the guard: listeners on 22 (SSH), 8443 and 9443 (tunnels) and 9999 (something else)
ip netns add fwt
ip link add fwh type veth peer name fwn
ip link set fwn netns fwt
ip addr add 10.200.0.1/24 dev fwh
ip link set fwh up
ip netns exec fwt ip addr add 10.200.0.2/24 dev fwn
ip netns exec fwt ip link set fwn up
ip netns exec fwt ip link set lo up
for p in 22 8443 9443 9999; do
  ip netns exec fwt python3 -c "
import socket
s = socket.create_server(('0.0.0.0', $p))
while True:
    s.accept()[0].close()" &
  pid[$p]=$!
done

can() { if timeout 2 bash -c "exec 3<>/dev/tcp/10.200.0.2/$1" 2>/dev/null; then echo open; else echo closed; fi; }

# $1 = when, $2… = what the four ports must be, asked again for a few seconds
ports() {
  local when=$1 want="${*:2}" got=""
  for _ in $(seq 1 10); do
    got="$(can 22) $(can 8443) $(can 9443) $(can 9999)"
    if [ "$got" = "$want" ]; then echo "$when: 22 8443 9443 9999 = $got"; return; fi
    sleep 0.5
  done
  echo "$when: 22 8443 9443 9999 = $got, expected $want"
  cat "$log"
  exit 1
}

said() {
  for _ in $(seq 1 120); do
    if grep -q "$1" "$log"; then return; fi
    if ! kill -0 "${pid[test]}" 2>/dev/null; then break; fi
    sleep 0.5
  done
  echo "the guard never said «$1»"
  cat "$log"
  exit 1
}

ports "before" open open open open
FW_HOLD=15 ip netns exec fwt "$bin" fw::guard_live --exact --ignored --nocapture > "$log" 2>&1 &
pid[test]=$!
said "GUARD ON"
ports "guard on" open open closed closed
# the deleted tunnel stops listening first (as Kanki does), so its port may close
kill "${pid[8443]}"
said "TUNNEL PORTS MOVED"
ports "another tunnel" open closed open closed
if ! wait "${pid[test]}"; then cat "$log"; exit 1; fi
grep -q "GUARD LIVE OK" "$log"
ports "guard off" open closed open open
echo "the firewall guard, the device limit, the MTU, the isolation, the CDN-only ports and the hopping: fine"
