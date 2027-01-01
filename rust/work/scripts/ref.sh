#!/bin/bash
# ref.sh up|stop|start|sql NAME "SQL": MySQL 9.7 (my97, port 3397), MySQL 8.0 (my80, 3380), MariaDB 12.3 (ma123, 3323)
# as references, on 127.0.0.1 only. The password of root is in /root/secret/ref. Stop them while something is measured.
P=$(cat /root/secret/ref)
run() { docker run -d --name $1 -p 127.0.0.1:$2:3306 --memory 2g -e $3_ROOT_PASSWORD="$P" $4 --local-infile=1 > /dev/null; }
case $1 in
up) run my97 3397 MYSQL mysql:9.7; run my80 3380 MYSQL mysql:8.0; run ma123 3323 MARIADB mariadb:12.3 ;;
stop|start) docker $1 my97 my80 ma123 ;;
sql) c=mysql; [ $2 = ma123 ] && c=mariadb; docker exec -e MYSQL_PWD="$P" $2 $c -uroot -N -e "$3" ;;
esac
