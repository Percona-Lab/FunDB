#!/bin/bash
# my.sh SERVER < sql : runs statements on a reference
ssh -F $HOME/fundb-pg-ops/ssh_config rustb1 "export MYSQL_PWD=\$(cat /root/secret/ref); docker exec -i -e MYSQL_PWD $1 mysql -uroot -N -r --force --default-character-set=utf8mb4 ddl 2>&1"
