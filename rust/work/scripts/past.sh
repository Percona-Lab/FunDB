# past.sh DIR TIMES: builds and repeats the test past on rustgate; with the new test alone against the old source if OLD=1
E="ssh -F $HOME/fundb-pg-ops/ssh_config"; rsync -a --delete --exclude target -e "$E" $1/rust/ rustgate:/root/w/past-src/
$E rustgate bash -s -- $2 <<'Y'
. /root/env.sh; cd /root/w/past-src; export CARGO_TARGET_DIR=/root/w/st-target CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
b() { cargo test -j12 --release -p fundb-fdb --test past --no-run 2>&1 | grep -oE "\(/[^)]*past-[0-9a-f]*\)|^error.*" | tr -d '()'; }
sed -i.new 's/self.o.limit = limit;/let _ = limit;/' crates/fdb/src/range.rs; B=$(b); cp $B /root/w/past-old; mv crates/fdb/src/range.rs.new crates/fdb/src/range.rs; touch crates/fdb/src/range.rs; B=$(b); cp $B /root/w/past-new
echo "== without the fix"; FDB_TEST_PORT=17990 /root/w/wc.sh /root/w/past-old limit 2>&1 | grep -E "left|right|test result" | cut -c1-200
echo "== with it"; FDB_TEST_PORT=17990 /root/w/wc.sh /root/w/past-new limit 2>&1 | grep -E "left|right|test result" | cut -c1-200
IN=/root/w/past-src/crates/fdb bash /root/w/loop.sh /root/w/past-new 12 $1 17000
Y
