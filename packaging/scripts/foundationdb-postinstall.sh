#!/bin/sh
# After the installation or an upgrade of the package fundb-foundationdb, .deb or .rpm.
set -e
case "$1" in abort-*) exit 0 ;; esac
nologin=$(command -v nologin || echo /bin/false)
getent group foundationdb > /dev/null || groupadd --system foundationdb
getent passwd foundationdb > /dev/null || useradd --system --gid foundationdb --home-dir /var/lib/foundationdb --no-create-home --shell "$nologin" foundationdb
mkdir -p /etc/foundationdb /var/lib/foundationdb/data /var/log/foundationdb
chown foundationdb:foundationdb /etc/foundationdb /var/lib/foundationdb /var/lib/foundationdb/data /var/log/foundationdb
chmod 0755 /etc/foundationdb
chmod 0750 /var/lib/foundationdb /var/lib/foundationdb/data /var/log/foundationdb
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload || :
  systemctl try-restart foundationdb.service || :
fi
if [ ! -e /etc/foundationdb/foundationdb.conf ]; then
  echo "For a FunDB with all its data on this machine: fundb-setup single"
  echo "For a cluster see https://github.com/Percona-Lab/FunDB/blob/main/docs/operations.md#installing"
fi
