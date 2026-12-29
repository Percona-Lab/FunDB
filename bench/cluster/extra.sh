cd /root; mv sys.sh.new sys.sh
export WARM=180
for s in fundb vitess tidb; do TWO=1 TAG=two HOSTS=10.77.0.10,10.77.0.20 RUNS="256:300 512:300" bash main.sh $s; done
nb() { ssh -n $1 'printf "[mysqld]\nskip_log_bin\ngtid_mode=OFF\nenforce_gtid_consistency=OFF\n" > /etc/mysql/conf.d/zzz-nobinlog.cnf'; }
nb n1; nb 10.77.0.10; TAG=nobinlog RUNS="64:300 256:300" bash main.sh single single16
rm -f /etc/mysql/conf.d/zzz-nobinlog.cnf; ssh -n n1 rm -f /etc/mysql/conf.d/zzz-nobinlog.cnf; echo extras finished >> results/main.log
