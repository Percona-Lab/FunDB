. /root/env.sh; export GOFLAGS=-mod=mod; mkdir -p /root/parse; cd /root/parse; mv /root/p_test.go .; cat > go.mod <<M
module parsebench
go 1.26
M
go mod edit -replace=github.com/pgplex/pgparser=/root/pgstudy/pgplex_pgparser -replace=github.com/namiri-tech/pgparser=/root/pgstudy/namiri-tech_pgparser -require=github.com/pgplex/pgparser@v0.0.0 -require=github.com/namiri-tech/pgparser@v0.0.0
go get github.com/pganalyze/pg_query_go/v18@v18.1.0 github.com/pingcap/tidb/pkg/parser@v0.0.0-20261228144328-31b56173b7e6 2>&1|tail -2; go mod tidy 2>&1|tail -2
go test -v -run Agree -bench All -benchtime 1s 2>&1|grep -vE '^(goos|goarch|pkg)'
for p in pgplex multigres; do echo "== $p refuses"; sed '/^=== acc/,$d' ${p}18.txt|head -14; done
ls /root/pgstudy/namiri-tech_pgparser/plpgsql; wc -l /root/pgstudy/namiri-tech_pgparser/plpgsql/*.go|tail -1
