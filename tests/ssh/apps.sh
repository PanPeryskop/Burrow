#!/usr/bin/env bash
set -euo pipefail

command -v node >/dev/null || { echo "Node.js is missing" >&2; exit 1; }
command -v docker >/dev/null || { echo "Docker is missing" >&2; exit 1; }
command -v pm2 >/dev/null || npm install --global --silent pm2
static_busybox() {
  local b
  b=$(command -v busybox 2>/dev/null) || return 1
  ! ldd "$b" >/dev/null 2>&1
}
packages=()
command -v psql >/dev/null || packages+=(postgresql)
static_busybox || packages+=(busybox-static)
[ ${#packages[@]} = 0 ] || DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "${packages[@]}" >/dev/null

box=$(mktemp -d)
mkdir "$box/bin"
cp "$(command -v busybox)" "$box/bin/busybox"
for name in sh sleep echo; do ln -s busybox "$box/bin/$name"; done
docker rm -f burrow-live >/dev/null 2>&1 || true
tar -C "$box" -c . | docker import - burrow-live:used >/dev/null
tar -C "$box" -c . | docker import -c 'ENV SPARE=1' - burrow-live:spare >/dev/null
rm -rf "$box"
install -d -m 700 /etc/burrow-test/compose
echo "services: {}" > /etc/burrow-test/compose/compose.yml
docker run -d --network none --name burrow-live -v burrow-live:/data \
  -l com.docker.compose.project=burrow-live -l com.docker.compose.service=web \
  -l com.docker.compose.project.config_files=/etc/burrow-test/compose/compose.yml \
  burrow-live:used sh -c 'while true; do echo tick; sleep 1; done' >/dev/null

cluster=$(pg_lsclusters -h | head -1)
[ -n "$cluster" ] || { echo "PostgreSQL has no cluster" >&2; exit 1; }
read -r version name _ status _ <<<"$cluster"
[ "$status" = online ] || pg_ctlcluster "$version" "$name" start

for _ in $(seq 30); do
  if runuser -u postgres -- psql -Atc "select 1" >/dev/null 2>&1; then
    echo "Node $(node --version), pm2, Docker and PostgreSQL $version are ready"
    exit 0
  fi
  sleep 1
done
echo "PostgreSQL did not start" >&2
exit 1
