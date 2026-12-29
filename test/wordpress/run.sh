#!/usr/bin/env bash
# Run WordPress' own PHPUnit tests that use the database on FunDB and on MySQL and
# compare which of them pass.
#
#   test/wordpress/run.sh WORK OUT
#
# WORK keeps the downloads: WordPress (GPL), PHPUnit and its polyfills. OUT gets
# result.tsv. FUNDB and MYSQL are host:port of the servers, both with user root;
# FUNDB_PASSWORD and MYSQL_PASSWORD their passwords (none). PHP runs in docker.
set -uo pipefail
WORK=$(realpath -m "${1:?}") OUT=$(realpath -m "${2:?}")
cd "$(dirname "$0")"
TAG=${WORDPRESS_TAG:-7.2.0} IMAGE=${PHP_IMAGE:-wordpress:cli-php8.3}
mkdir -p "$WORK" "$OUT"
if [ ! -d "$WORK/wp" ]; then
  git -c advice.detachedHead=false clone -q --depth 1 --branch "$TAG" https://github.com/WordPress/wordpress-develop "$WORK/wp" || exit 1
fi
[ -e "$WORK/phpunit.phar" ] || curl -fsSL -o "$WORK/phpunit.phar" https://phar.phpunit.de/phpunit-9.phar || exit 1
[ -d "$WORK/polyfills" ] || git -c advice.detachedHead=false clone -q --depth 1 --branch "${POLYFILLS_TAG:-1.1.4}" https://github.com/Yoast/PHPUnit-Polyfills "$WORK/polyfills" || exit 1
cp wp-tests-config.php "$WORK/wp/"
declare -A PARTS=(
  [db]="db db.php query query.php meta meta.php date date.php"
  [terms]="term term.php taxonomy taxonomy.php comment comment.php option user user.php"
  [posts]="post post.php media media.php cron.php canonical.php feed admin"
  [rest]="rest-api"
)
one() { # part, server name, host:port, password
  local conf=$OUT/$1.$2.conf.xml p t=/work/wp/tests/phpunit
  { echo "<phpunit bootstrap=\"$t/includes/bootstrap.php\" backupGlobals=\"false\"><testsuites><testsuite name=\"$1\">"
    for p in ${PARTS[$1]}; do
      if [ -d "$WORK/wp/tests/phpunit/tests/$p" ]; then echo "<directory suffix=\".php\">$t/tests/$p</directory>"
      elif [ -e "$WORK/wp/tests/phpunit/tests/$p" ]; then echo "<file>$t/tests/$p</file>"; fi
    done
    echo '</testsuite></testsuites><groups><exclude><group>ajax</group><group>ms-files</group><group>ms-required</group><group>external-http</group></exclude></groups></phpunit>'
  } > "$conf"
  docker run --rm --network host --user 0 -e T_HOST="$3" -e T_PASS="$4" -e T_DB="wpt_$1" -v "$WORK:/src:ro" -v "$OUT:/out" --entrypoint sh "$IMAGE" -c "
    php -r '[\$h, \$p] = explode(\":\", getenv(\"T_HOST\")); \$c = new mysqli(\$h, \"root\", getenv(\"T_PASS\"), \"\", (int) \$p); \$c->query(\"DROP DATABASE IF EXISTS \" . getenv(\"T_DB\")); \$c->query(\"CREATE DATABASE \" . getenv(\"T_DB\"));'
    mkdir -p /work/wp && cp -r /src/polyfills /src/phpunit.phar /work/ && cp -r /src/wp/src /src/wp/tests /src/wp/*.php /src/wp/*.json /work/wp/
    cd /work/wp && php -d memory_limit=2G ../phpunit.phar -c /out/$1.$2.conf.xml --log-junit /out/$1.$2.xml" > "$OUT/$1.$2.log" 2>&1
}
for part in "${!PARTS[@]}"; do
  one "$part" fundb "${FUNDB:-127.0.0.1:3306}" "${FUNDB_PASSWORD:-}" &
  one "$part" mysql "${MYSQL:-127.0.0.1:3307}" "${MYSQL_PASSWORD:-}" &
done
wait
python3 -I compare.py "$OUT" "${!PARTS[@]}" | tee "$OUT/result.tsv"
