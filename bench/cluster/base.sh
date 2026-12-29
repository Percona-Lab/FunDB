set -e; hostnamectl set-hostname $1
grep -q 10.77.0.10 /etc/hosts || printf '10.77.0.10 router\n10.77.0.20 router2\n10.77.0.11 n1\n10.77.0.12 n2\n10.77.0.13 n3\n10.77.0.14 n4\n' >> /etc/hosts
sed -i "/^127.0.1.1/d" /etc/hosts
systemctl disable --now unattended-upgrades apt-daily.timer apt-daily-upgrade.timer 2>/dev/null || true
export DEBIAN_FRONTEND=noninteractive; while fuser /var/lib/dpkg/lock-frontend >/dev/null 2>&1; do sleep 1; done
apt-get update -qq; apt-get install -y -qq sysstat chrony python3-pymysql curl gnupg jq fio rsync iperf3 mysql-client-core-8.0 >/dev/null
printf 'vm.swappiness=1\nnet.core.somaxconn=32768\nnet.ipv4.tcp_syncookies=0\nnet.ipv4.ip_local_port_range=10000 65000\nfs.file-max=1000000\n' > /etc/sysctl.d/90-bench.conf; sysctl -q --system
mkdir -p /etc/systemd/system.conf.d; printf '[Manager]\nDefaultLimitNOFILE=1048576\n' > /etc/systemd/system.conf.d/n.conf; printf '* - nofile 1048576\nroot - nofile 1048576\n' > /etc/security/limits.d/n.conf
echo never > /sys/kernel/mm/transparent_hugepage/enabled
[ -f /root/.pw ] || openssl rand -hex 12 > /root/.pw
echo base done $1
