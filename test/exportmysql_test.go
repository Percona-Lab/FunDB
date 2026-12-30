package test

import (
	"database/sql"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// exportTables have values of all kinds that are written in some special way.
var exportTables = []string{
	`CREATE TABLE t (id INT PRIMARY KEY, v VARCHAR(40), b VARBINARY(20), d DECIMAL(10,2), f FLOAT, g DOUBLE, dt DATETIME(3), ts TIMESTAMP NULL, da DATE, ti TIME, y YEAR, bi BIT(12), e ENUM('a','b,c'), s SET('x','y'), j JSON, z INT(6) ZEROFILL, fd DOUBLE(10,3), u BIGINT UNSIGNED)`,
	`INSERT INTO t VALUES (1,'plain',x'00410a5c09',12.50,1.5,1e20,'2024-02-29 12:34:56.789','2024-01-02 03:04:05','2024-02-29','-12:34:56',2024,b'101000001010','b,c','x,y','{"a": [1, "x\\ty"], "b": null}',42,3.14159,18446744073709551615)`,
	`INSERT INTO t VALUES (2,'tab\there',x'ff',-0.05,-1e-7,0.1,'0001-01-01 00:00:00',NULL,'9999-12-31','838:59:59',1901,0,'a','','"q"',1,-1,0)`,
	`INSERT INTO t VALUES (3,'new\nline \\ back "quoted" ''single'', comma','',0,0,0,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL)`,
	`INSERT INTO t VALUES (4,'',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL)`,
	`INSERT INTO t VALUES (5,NULL,'nNtr0b',NULL,3.4e38,NULL,NULL,NULL,NULL,'00:00:00',2155,b'1',NULL,'y','[]',NULL,NULL,1)`,
	`INSERT INTO t VALUES (6,'ünï € 😀',NULL,99999999.99,16777216,123456789.125,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL)`,
	`INSERT INTO t VALUES (7,'0123.e+-n',x'0d0a','1','2','3',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL)`,
	`CREATE TABLE e1 (a TINYTEXT, b TEXT, c CHAR(5), d VARCHAR(5) CHARACTER SET latin1, k SMALLINT, l MEDIUMINT UNSIGNED, m BIGINT, n FLOAT, o DOUBLE, p TINYINT(1))`,
	`INSERT INTO e1 VALUES ('aé','b','c','d',-1,2,-3,4.5,5.5,1),(NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL)`,
}

// exports are statements in which @ stands for the file.
var exports = []string{
	`SELECT * FROM t ORDER BY id DESC LIMIT 2 INTO OUTFILE '@' FOR UPDATE`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY ',' ENCLOSED BY '"' LINES TERMINATED BY '\r\n'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY ',' OPTIONALLY ENCLOSED BY '"' LINES TERMINATED BY '\r\n'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY ',' OPTIONALLY ENCLOSED BY '"' ESCAPED BY '' LINES STARTING BY '>>' TERMINATED BY '\n'`,
	`SELECT * FROM t INTO OUTFILE '@' COLUMNS ESCAPED BY '"' TERMINATED BY '||'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY 'n'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY '1'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY '0' ENCLOSED BY '0'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY ',' ENCLOSED BY 'n'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY '0' OPTIONALLY ENCLOSED BY 'n'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY '0'`,
	`SELECT * FROM t INTO OUTFILE '@' LINES TERMINATED BY ''`,
	`SELECT * FROM t INTO OUTFILE '@' LINES TERMINATED BY 'xyz' STARTING BY 'a'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY ''`,
	`SELECT id,v,b,d,f,g,dt,ts,da,ti,y,e,s,z,fd,u FROM t INTO OUTFILE '@' FIELDS TERMINATED BY ''`,
	`SELECT id,b FROM t INTO OUTFILE '@' FIELDS TERMINATED BY '' ESCAPED BY ''`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY 0x7c ENCLOSED BY X'27' LINES TERMINATED BY 0x0a0a`,
	`SELECT v,b FROM t INTO OUTFILE '@' CHARACTER SET latin1`,
	`SELECT v FROM t WHERE id <> 5 INTO OUTFILE '@' CHARACTER SET binary`,
	`SELECT v FROM t INTO OUTFILE '@' CHARACTER SET ascii`,
	`SELECT b FROM t WHERE id=1 INTO DUMPFILE '@'`,
	`SELECT v, id, b, NULL, d FROM t WHERE id=1 INTO DUMPFILE '@'`,
	`SELECT b FROM t WHERE id=100 INTO DUMPFILE '@'`,
	`SELECT b FROM t WHERE id=100 INTO OUTFILE '@'`,
	`SELECT 1, 'a', NULL, 1.5, 1=1, NOW() > 1, x'41', 0x4142, -1e0 INTO OUTFILE '@'`,
	`SELECT 1 UNION SELECT 2 INTO OUTFILE '@'`,
	`SELECT 1 UNION (SELECT 2) ORDER BY 1 DESC LIMIT 1 INTO OUTFILE '@'`,
	`(SELECT 1) INTO OUTFILE '@'`,
	`TABLE t INTO OUTFILE '@'`,
	`TABLE t ORDER BY id LIMIT 1 INTO OUTFILE '@'`,
	`VALUES ROW(1,'a'),ROW(2,'b') INTO OUTFILE '@'`,
	`WITH c AS (SELECT id FROM t) SELECT * FROM c INTO OUTFILE '@'`,
	`SELECT COUNT(*), SUM(d), AVG(id), MAX(v) FROM t INTO OUTFILE '@'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY '' OPTIONALLY ENCLOSED BY '"'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY '' ENCLOSED BY '"'`,
	`SELECT v,b FROM t INTO OUTFILE '@' FIELDS TERMINATED BY '1'`,
	`SELECT id,u FROM t INTO OUTFILE '@' FIELDS TERMINATED BY 'n'`,
	`SELECT id,u FROM t INTO OUTFILE '@' FIELDS TERMINATED BY '0'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY '\\' ENCLOSED BY '\\'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY ',' ENCLOSED BY '"' ESCAPED BY '"' LINES TERMINATED BY '"'`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY 'n' ESCAPED BY ''`,
	`SELECT * FROM t INTO OUTFILE '@' FIELDS TERMINATED BY '€' LINES TERMINATED BY 'ï'`,
	`SELECT 1.5e0/3, 1/3, SUM(id), MAX(da), MIN(ti), CAST(d AS CHAR), HEX(b), v LIKE 'a%', IF(id=1,1,'x') FROM t GROUP BY id INTO OUTFILE '@' FIELDS TERMINATED BY ',' OPTIONALLY ENCLOSED BY '"'`,
	`SELECT id, v FROM t ORDER BY v DESC, id INTO OUTFILE '@'`,
	`SELECT DISTINCT bi, e FROM t ORDER BY 1, 2 INTO OUTFILE '@'`,
	`SELECT a, c FROM e1 INTO OUTFILE '@' FIELDS TERMINATED BY ''`,
	`SELECT b FROM e1 INTO OUTFILE '@' FIELDS TERMINATED BY ''`,
	`SELECT c, k FROM e1 INTO OUTFILE '@' FIELDS TERMINATED BY '' LINES TERMINATED BY ''`,
}

// TestExportAgainstMySQL compares the files byte by byte with those of MySQL.
func TestExportAgainstMySQL(t *testing.T) {
	dsn := os.Getenv("MYSQL_DSN")
	if dsn == "" {
		t.Skip("set MYSQL_DSN to compare with MySQL")
	}
	my, err := sql.Open("mysql", dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer my.Close()
	my.SetMaxOpenConns(1)
	dir := strings.TrimSuffix(one(t, my, "SELECT COALESCE(@@secure_file_priv, 'NULL')"), "/")
	if dir == "NULL" || dir == "" {
		t.Skip("MySQL has no directory for files")
	}
	c := open(t, true)
	c.SetMaxOpenConns(1)
	schema := one(t, c, "SELECT DATABASE()")
	exec(t, my, "DROP DATABASE IF EXISTS "+schema)
	exec(t, my, "CREATE DATABASE "+schema)
	defer exec(t, my, "DROP DATABASE "+schema)
	exec(t, my, "USE "+schema)
	loadFile(t, "x", "")
	for _, q := range exportTables {
		exec(t, my, q)
		exec(t, c, q)
	}
	prefix := fmt.Sprintf("fundb-%d-", time.Now().UnixNano()) // MySQL never removes them
	for i, q := range exports {
		name := fmt.Sprint(prefix, i)
		a := exec(t, my, strings.Replace(q, "@'", dir+"/"+name+"'", 1))
		b := exec(t, c, strings.Replace(q, "@'", name+"'", 1))
		n, _ := a.RowsAffected()
		if m, _ := b.RowsAffected(); m != n {
			t.Errorf("%s: %d rows, want %d", q, m, n)
		}
		var want sql.NullString
		if err := my.QueryRow("SELECT LOAD_FILE(?)", dir+"/"+name).Scan(&want); err != nil || !want.Valid {
			t.Fatal("MySQL cannot read its file: ", err)
		}
		got, _ := os.ReadFile(filepath.Join(loadDirectory, name))
		if string(got) != want.String {
			t.Errorf("%s:\n%.500q, want\n%.500q", q, got, want.String)
		}
	}
}
