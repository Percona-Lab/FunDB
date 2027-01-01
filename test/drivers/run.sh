#!/usr/bin/env bash
# run.sh OUT [driver...]: run a program with each driver on FunDB and on a server to compare with, and compare all that it prints.
#
# FUNDB, MYSQL   host:port of the two servers, whose root has no password (127.0.0.1:3316 and 127.0.0.1:3317)
# WORK           where downloads stay (build/drivers)
# LIMIT          seconds for a program (600)
#
# A driver is a directory with a script `run` for a container: its first line names the image, HOST and PORT are those of the server,
# and the working directory stays from run to run. Drivers are downloaded, their licenses differ from that of FunDB. What cannot be
# equal is in `known`, a regular expression for lines in each line. Prints "driver, passed, 1" lines for the long regression.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
[ $# -gt 0 ] || { sed -n '2,11s/^# \?//p' "$0"; exit 2; }
OUT=$(realpath -m "$1"); shift
WORK=$(realpath -m "${WORK:-$HERE/../../build/drivers}")
[ $# -gt 0 ] || set -- $(cd "$HERE" && ls */run | xargs -n1 dirname)
mkdir -p "$OUT"
HELP='fetch() { f=${1##*/}; [ -s "$f" ] || curl -sSfLo "$f" "$1" || exit 1; echo "$2  $f" | sha256sum -c --quiet || { rm "$f"; exit 1; }; }'
one() { # driver, name of the server, host:port
  mkdir -p "$WORK/$1.$2"
  timeout -k 10 "${LIMIT:-600}" docker run --rm --network host -v "$HERE:/drivers:ro" -v "$WORK/$1.$2:/work" -w /work -e HOST="${3%:*}" -e PORT="${3##*:}" \
    "$(sed -n '1s/^# image: //p' "$HERE/$1/run")" bash -c "$HELP; . /drivers/$1/run" > "$OUT/$1.$2" 2> "$OUT/$1.$2.err" || echo "ended with $?" >> "$OUT/$1.$2"
}
for d in "$@"; do
  one "$d" mysql "${MYSQL:-127.0.0.1:3317}" & one "$d" fundb "${FUNDB:-127.0.0.1:3316}" & wait
  known=$(grep -v '^#' "$HERE/$d/known" 2> /dev/null | paste -sd '|')
  for s in mysql fundb; do grep -vE "${known:-^\$}" "$OUT/$d.$s" > "$OUT/$d.$s.compared"; done
  diff -U 2 "$OUT/$d.mysql.compared" "$OUT/$d.fundb.compared" > "$OUT/$d.diff"
  same=$((1 - $?))
  grep -q '^ended with' "$OUT/$d.mysql" && same=0
  printf '%s\t%d\t1\n' "$d" "$same"
done
