# setup-build.sh HOST: get a build machine for the Rust port ready; run from ~/fundb-pg-ops
S="ssh -F ssh_config -o ConnectTimeout=5 $1"
until $S true 2>/dev/null; do sleep 5; done
$S 'cloud-init status --wait >/dev/null 2>&1; export DEBIAN_FRONTEND=noninteractive; apt-get update -qq; apt-get install -y -qq build-essential git rsync curl sysbench mysql-client docker.io cmake clang python3-pymysql >/dev/null 2>&1
mkdir -p /root/fundb/build/fdb/dist /root/w /root/secret; chmod 700 /root/secret
curl -fsSL https://go.dev/dl/go1.27.5.linux-amd64.tar.gz | tar -C /usr/local -xz
curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --default-toolchain 1.101.0 --profile default >/dev/null 2>&1
umask 077; openssl rand -hex 16 > /root/secret/ref'
rsync -az -e "ssh -F ssh_config" dist/ $1:/root/fundb/build/fdb/dist/
ssh -F ssh_config pgdev 'cat /root/env.sh' | $S 'cat > /root/env.sh; echo "export PATH=\$PATH:/root/.cargo/bin FDB_LIB_DIR=/root/fundb/build/fdb/dist/lib LD_LIBRARY_PATH=/root/fundb/build/fdb/dist/lib" >> /root/env.sh'
ssh -F ssh_config pgdev 'cat /root/w/wc.sh' | $S 'cat > /root/w/wc.sh; chmod +x /root/w/wc.sh'
ssh -F ssh_config rustbench 'cat /root/ref.sh' | $S 'cat > /root/ref.sh; chmod +x /root/ref.sh'
ssh -F ssh_config rustbench 'tar -C /root/eng/release -cz .' | $S 'mkdir -p /root/go27; tar -C /root/go27 -xz'
$S 'bash /root/ref.sh up; . /root/env.sh; rustc --version; go version; FDB_TEST_PORT=14599 /root/w/wc.sh true | tail -n 2; sleep 25; bash /root/ref.sh sql my97 "SELECT VERSION()"; bash /root/ref.sh sql ma123 "SELECT VERSION()"; df -h / | tail -n 1; ls /root/go27/*'
echo DONE $1
