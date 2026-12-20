#!/usr/bin/env bash
set -euo pipefail

dir=${1:?usage: sudo firewall.sh <folder for the client key> <command to run as the calling user>}
if [ -z "${BURROW_OWN_NET:-}" ]; then
  command -v ufw >/dev/null || DEBIAN_FRONTEND=noninteractive apt-get install -y -q ufw >/dev/null
  exec env BURROW_OWN_NET=1 unshare --net -- bash "$0" "$@"
fi
shift
here=$(cd "$(dirname "$0")" && pwd)

ip link set lo up
unshare --net sleep 900 &
server=$!
finish() {
  nsenter -t "$server" -n ufw --force reset >/dev/null 2>&1 || true
  kill "$(cat /etc/burrow-test/pid)" "$server" 2>/dev/null || true
}
trap finish EXIT
sleep 0.5

ip link add burrow0 type veth peer name burrow1 netns "$server"
ip addr add 10.77.0.1/24 dev burrow0
ip link set burrow0 up
BURROW_TEST_ADDRESS=10.77.0.2 nsenter -t "$server" -n bash -c '
  ip link set lo up
  ip addr add 10.77.0.2/24 dev burrow1
  ip link set burrow1 up
  bash "$1/server.sh" "$2" --with-sudo
  ufw allow 22922/tcp >/dev/null
  ufw --force enable >/dev/null
' bash "$here" "$dir"

runuser -u "${SUDO_USER:-nobody}" -- "$@"
