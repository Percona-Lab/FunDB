#!/bin/bash
# tests-sync.sh: copy ~/fundb-rust to pgdev:/root/w/tests-src, build the Go program and the integration tests there
cd ~/fundb-rust; rsync -a --delete -e "ssh -F $HOME/fundb-pg-ops/ssh_config" --exclude .git --exclude target --exclude /build --exclude /third_party --exclude /rust . pgdev:/root/w/tests-src/
ssh -F ~/fundb-pg-ops/ssh_config pgdev ". /root/env.sh; cd /root/w/tests-src; mkdir -p build third_party /root/w/tests-out; ln -sfn /root/fundb/build/fdb build/fdb; ln -sfn /root/fundb/third_party/foundationdb third_party/foundationdb; export GOFLAGS='-buildvcs=false -p=4'; go vet ./test ./cmd/fundb ./internal/server ./internal/sql 2>&1 | head -${LINES_MAX:-60}; go build -o /root/w/tests-fundb ./cmd/fundb && go test -c -gcflags=-e -o /root/w/tests-it ./test && echo BUILT"
