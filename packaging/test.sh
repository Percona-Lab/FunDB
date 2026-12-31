#!/usr/bin/env bash
# Install the packages of build/packages on systems with systemd, each in a container, as somebody with a
# single server would: install, set up, use, upgrade, remove, purge, install again. The data has to stay.
#
#   packaging/test.sh [base image]...      debian:12, debian:13, ubuntu:22.04, ubuntu:24.04, rockylinux/rockylinux:9
#
# Needs Docker, and makes containers and images named fundb-package-test, which it deletes.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=$(realpath "${OUT:-build/packages}") NAME=${NAME:-fundb-package-test}
[ $# -gt 0 ] || set -- debian:12 debian:13 ubuntu:22.04 ubuntu:24.04 rockylinux/rockylinux:9
trap 'docker rm -fv $NAME > /dev/null 2>&1; docker rmi -f $NAME > /dev/null 2>&1' EXIT

for base; do
  echo "== $base"
  docker rm -fv "$NAME" > /dev/null 2>&1 || true
  docker build -q -t "$NAME" - > /dev/null 2>&1 <<D
FROM $base
RUN if command -v apt-get; then apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends systemd systemd-sysv dbus procps mariadb-client; \
  else dnf install -y systemd mariadb procps-ng; fi
CMD ["/sbin/init"]
D
  docker run -d --name "$NAME" --privileged --cgroupns private --memory 1500m --memory-swap 1500m --tmpfs /run --tmpfs /run/lock \
    -v "$OUT:/packages:ro" "$NAME" /sbin/init > /dev/null
  docker exec -i "$NAME" bash -s <<'T'
set -euo pipefail
until [[ $(systemctl is-system-running 2> /dev/null) =~ running|degraded ]]; do sleep 0.5; done
fail() { echo "FAILED: $*"; journalctl -u fundb -u foundationdb --no-pager | tail -20; exit 1; }
if command -v apt-get > /dev/null; then
  install() { DEBIAN_FRONTEND=noninteractive apt-get install -y "$@" /packages/*.deb > /tmp/out 2>&1 || { cat /tmp/out; exit 1; }; }
  again() { install --reinstall; }
  remove() { apt-get remove -y fundb fundb-foundationdb > /tmp/out 2>&1 || { cat /tmp/out; exit 1; }; }
  purge() { apt-get purge -y fundb fundb-foundationdb > /tmp/out 2>&1 || { cat /tmp/out; exit 1; }; }
else
  install() { dnf install -y /packages/*.rpm > /tmp/out 2>&1 || { cat /tmp/out; exit 1; }; }
  again() { rpm -U --force /packages/*.rpm > /tmp/out 2>&1 || { cat /tmp/out; exit 1; }; }
  remove() { dnf remove -y fundb fundb-foundationdb > /tmp/out 2>&1 || { cat /tmp/out; exit 1; }; }
  purge() { :; }
fi
sql() {
  for _ in $(seq 40); do
    MYSQL_PWD=$pw mysql --no-defaults --skip-ssl -S /run/fundb/fundb.sock -u root -N -e "$1" 2> /tmp/err && return
    sleep 0.5
  done
  cat /tmp/err; fail "$1"
}
install
[ "$(systemctl is-active fundb)" != active ] || fail "it runs before it is set up"
fundb-setup single | tail -4
. /etc/fundb/first-password; pw=$FUNDB_PASSWORD
[ "$(stat -c %a /etc/fundb/first-password)" = 600 ] || fail "everybody can read the password"
sql 'CREATE DATABASE t; CREATE TABLE t.t (a INT PRIMARY KEY, b TEXT); INSERT INTO t.t VALUES (1, "kept")'
[ "$(ps -o user= -C fundb)" = fundb ] && [ "$(ps -o user= -C fdbserver | sort -u)" != root ] || fail "it runs as root"
fundb-setup single > /dev/null; [ "$(sql 'SELECT b FROM t.t')" = kept ] || fail "a second setup"

echo 'FUNDB_OPTIONS="-listen 127.0.0.1:3307 -socket /run/fundb/fundb.sock"' > /etc/fundb/fundb.env
echo '# mine' >> /etc/foundationdb/foundationdb.conf
old=$(systemctl show -p MainPID fundb foundationdb)
again
[ "$old" != "$(systemctl show -p MainPID fundb foundationdb)" ] || fail "the upgrade has not restarted the services"
[ "$(sql 'SELECT b, @@port FROM t.t')" = $'kept\t3307' ] || fail "data or options after an upgrade"
grep -q '# mine' /etc/foundationdb/foundationdb.conf || fail "the upgrade has changed foundationdb.conf"

systemctl mask --runtime -q foundationdb fundb
old=$(systemctl show -p MainPID fundb foundationdb)
again
[ "$old" = "$(systemctl show -p MainPID fundb foundationdb)" ] || fail "the upgrade has restarted masked services"
systemctl unmask --runtime -q foundationdb fundb

remove
! pgrep fdbserver > /dev/null && ! pgrep -x fundb > /dev/null || fail "still there after the removal"
purge
ls /var/lib/foundationdb/data/4500/ | grep -q storage || fail "the data is gone"
install
[ -s /etc/foundationdb/fdb.cluster ] || fail "the cluster file is gone"
fundb-setup single > /dev/null
[ "$(sql 'SELECT b FROM t.t')" = kept ] || fail "data after remove, purge and install"
systemctl restart foundationdb; [ "$(sql 'SELECT b FROM t.t')" = kept ] || fail "restart"
echo "ok, $(. /etc/os-release; echo "$PRETTY_NAME"), $(mysql --version | cut -c1-60)"
T
done
