# setup.sh: get pgdev ready; run from ~/fundb-pg-ops
cd ~/fundb-pg-ops; S="ssh -F ssh_config -o ConnectTimeout=5 pgdev"
until $S true 2>/dev/null; do sleep 5; done
$S 'cloud-init status --wait >/dev/null 2>&1; export DEBIAN_FRONTEND=noninteractive; apt-get update -qq; apt-get install -y -qq build-essential git rsync curl sysbench mysql-client >/dev/null 2>&1; V=1.27.5; curl -fsSL https://go.dev/dl/go$V.linux-amd64.tar.gz | tar -C /usr/local -xz; echo "export PATH=/usr/local/go/bin:\$PATH GOFLAGS=-buildvcs=false; export CGO_CFLAGS=-I/root/fundb/build/fdb/dist/include CGO_LDFLAGS=\"-L/root/fundb/build/fdb/dist/lib -lfdb_c -Wl,-rpath,/root/fundb/build/fdb/dist/lib\"" > /root/env.sh; . /root/env.sh; go version; which sysbench mysql gcc; git clone -q https://github.com/Percona-Lab/FunDB /root/fundb; mkdir -p /root/fundb/build/fdb'
rsync -azL -e "ssh -F ssh_config" ~/fundb-all2/build/fdb/dist pgdev:/root/fundb/build/fdb/
rsync -az -e "ssh -F ssh_config" --exclude .git ~/pgstudy/ pgdev:/root/pgstudy/
$S '. /root/env.sh; cd /root/fundb; git log -1 --oneline; ls build/fdb/dist/*; time go build -o /root/fundb-bin ./cmd/fundb; ls -la /root/fundb-bin; df -h / | tail -1'
echo SETUP DONE
