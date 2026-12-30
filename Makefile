FDB  := $(CURDIR)/build/fdb/dist
export CGO_CFLAGS  := -I$(FDB)/include
export CGO_LDFLAGS := -L$(FDB)/lib -lfdb_c -Wl,-rpath,$(FDB)/lib

.PHONY: build mcp fdb test unit vet fmt
build:            ## bin/fundb
	go build -o bin/fundb ./cmd/fundb
mcp:              ## bin/fundb-mcp, for AI agents; needs no FoundationDB
	CGO_ENABLED=0 go build -o bin/fundb-mcp ./cmd/fundb-mcp
fdb:              ## FoundationDB from third_party/foundationdb
	scripts/build-foundationdb.sh
vet:
	go vet ./...
unit:             ## tests that need no cluster
	go test ./internal/...
test: build       ## unit and integration tests; starts its own FoundationDB cluster
	go test -race ./internal/...
	scripts/with-cluster.sh go test -race -count=1 ./test/...
fmt:
	gofmt -l -w cmd internal test
