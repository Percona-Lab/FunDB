#!/bin/bash
# fetch.sh dir: downloads the tests of MySQL 8.4 (GPL) from their own repository
# into dir/mysql-test.
set -eu
dir=${1:?directory}
git -c advice.detachedHead=false clone -q --depth 1 --branch "${MYSQL_TAG:-mysql-8.4.6}" --filter=blob:none --sparse https://github.com/mysql/mysql-server "$dir"
git -C "$dir" sparse-checkout set mysql-test/t mysql-test/include
echo "$dir/mysql-test"
