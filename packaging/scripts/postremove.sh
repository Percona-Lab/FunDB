#!/bin/sh
# After the removal of a package. Data, configuration and users stay in any case, also after a purge.
[ ! -d /run/systemd/system ] || systemctl daemon-reload || :
if [ "$1" = purge ] || [ "$1" = remove ] || [ "$1" = 0 ]; then
  for dir in /var/lib/foundationdb /etc/foundationdb /var/lib/fundb /etc/fundb; do
    [ ! -e "$dir" ] || echo "$dir stays. Delete it yourself if you do not need it any more."
  done
fi
