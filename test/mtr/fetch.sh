#!/bin/bash
# fetch.sh dir [mysql9.7|mysql8.0|mariadb [more directories]]: downloads the tests (GPL) of the
# database that a compatibility mode is about from their own repository, and
# prints the directory for -suite.
set -eu
dir=${1:?directory}
repo=https://github.com/mysql/mysql-server tests=mysql-test/t
case ${2:-mysql9.7} in
mysql9.7) tag=mysql-9.7.4 ;;
mysql8.0) tag=mysql-8.0.46 ;;
mariadb) tag=mariadb-13.1.2 repo=https://github.com/MariaDB/server tests=mysql-test/main ;;
*) echo "unknown mode $2" >&2; exit 1 ;;
esac
git -c advice.detachedHead=false clone -q --depth 1 --branch "${TAG:-$tag}" --filter=blob:none --sparse "$repo" "$dir"
git -C "$dir" sparse-checkout set "$tests" mysql-test/include "${@:3}"
[ -d "$dir/mysql-test/t" ] || ln -s main "$dir/mysql-test/t"
echo "$dir/mysql-test"
