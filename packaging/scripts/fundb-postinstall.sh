#!/bin/sh
# After the installation or an upgrade of the package fundb, .deb or .rpm.
set -e
case "$1" in abort-*) exit 0 ;; esac
nologin=$(command -v nologin || echo /bin/false)
getent group fundb > /dev/null || groupadd --system fundb
getent passwd fundb > /dev/null || useradd --system --gid fundb --home-dir /var/lib/fundb --no-create-home --shell "$nologin" fundb
# The first server of a keyspace gives root this password. Later the file has no effect.
if [ ! -e /etc/fundb/first-password ] && [ ! -e /var/lib/fundb/fdb.cluster ]; then
  (umask 077; echo "FUNDB_PASSWORD=$(LC_ALL=C tr -dc A-Za-z0-9 < /dev/urandom | head -c 24)" > /etc/fundb/first-password)
fi
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload || :
  systemctl try-restart fundb.service || :
fi
