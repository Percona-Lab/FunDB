set -u
mkdir -p /root/known && cd /root/known
M=https://repo1.maven.org/maven2
[ -s cj.jar ] || curl -sfo cj.jar $M/com/mysql/mysql-connector-j/9.4.0/mysql-connector-j-9.4.0.jar
[ -s mdb.jar ] || curl -sfo mdb.jar $M/org/mariadb/jdbc/mariadb-java-client/3.5.6/mariadb-java-client-3.5.6.jar
cat > T.java <<'J'
import java.sql.*;
public class T { public static void main(String[] a) { for (String u : a) try (Connection c = DriverManager.getConnection(u, "root", System.getenv("P"))) {
 ResultSet r = c.createStatement().executeQuery("SELECT VERSION(), COUNT(*) FROM shop.t"); r.next(); System.out.println("OK " + u + " " + r.getString(1) + " " + r.getInt(2));
} catch (Exception e) { System.out.println("FAIL " + u + " " + e); } } }
J
docker pull -q eclipse-temurin:21-jdk; docker pull -q ghcr.io/percona-lab/fundb:27.1.1
P=$(openssl rand -hex 12)
docker run -d --name known-fundb -e FUNDB_PASSWORD=$P --memory 2g --cpus 2 ghcr.io/percona-lab/fundb:27.1.1
# clients share the network of the FunDB container
C="docker run --rm -e MYSQL_PWD=$P -e P=$P --network container:known-fundb --entrypoint"
img=$(docker inspect my97 --format '{{.Config.Image}}')
for i in $(seq 40); do $C mysql $img -h127.0.0.1 -uroot --get-server-public-key -e 'SELECT VERSION()' 2>err && break; sleep 2; done || cat err
cat err; docker logs known-fundb 2>&1 | tail -n 5
$C mysql $img -h127.0.0.1 -uroot --get-server-public-key -e "CREATE DATABASE shop; CREATE DATABASE blog; CREATE TABLE shop.t(a INT PRIMARY KEY); INSERT INTO shop.t VALUES(1),(2); CREATE TABLE blog.p(a INT PRIMARY KEY); INSERT INTO blog.p VALUES(7); SHOW DATABASES"
for o in "--all-databases" "--databases shop blog"; do $C mysqldump $img -h127.0.0.1 -uroot --get-server-public-key $o > d.sql 2> d.err; echo "mysqldump $o: exit $?, INSERTs $(grep -c '^INSERT' d.sql), lines $(wc -l < d.sql)"; cat d.err; done
$C java -v /root/known:/k eclipse-temurin:21-jdk -cp /k/cj.jar:/k/mdb.jar /k/T.java "jdbc:mysql://127.0.0.1:3306/shop" "jdbc:mysql://127.0.0.1:3306/shop?cacheServerConfiguration=true" "jdbc:mariadb://127.0.0.1:3306/shop"
docker rm -fv known-fundb
