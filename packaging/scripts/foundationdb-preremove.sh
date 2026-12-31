#!/bin/sh
# Before the removal of the package fundb-foundationdb. $1 is "remove" (.deb) or 0 (.rpm), other values are upgrades.
set -e
if [ -d /run/systemd/system ] && { [ "$1" = remove ] || [ "$1" = 0 ]; }; then
  systemctl disable --now foundationdb.service || :
fi
