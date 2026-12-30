package sql

import (
	"strings"
	"testing"
)

func TestDigestText(t *testing.T) {
	d := &digester{}
	for in, want := range map[string]string{
		"SELECT c FROM sbtest1 WHERE id=5":                                    "SELECT c FROM sbtest1 WHERE id = ?",
		"select  `c` from\n `sbtest1` -- why\n where id = ? ;":                "SELECT c FROM sbtest1 WHERE id = ?",
		"select count( * ), sum(k) from t where a in (1) and b in(1,'x', -3)": "SELECT COUNT(*), SUM(k) FROM t WHERE a IN (...) AND b IN (...)",
		"insert into t(a,b) values (1,'a''b'),(2,null) , (3,\"c\\\"d\")":      "INSERT INTO t(a, b) VALUES (...), ...",
		"insert into t values (1),(2)":                                        "INSERT INTO t VALUES (?), ...",
		"insert into t values (now(),1),(now(),2)":                            "INSERT INTO t VALUES (NOW(), ?), (NOW(), ?)",
		"select a-1, a - -1, -1, 1.5e-3+.5, x'41', _utf8mb4'x', t1.2a":        "SELECT a - ?, a - ?, ... + ?, ..., t1.2a",
		"update `a b`.t set x=x+1,y=NULL where z is null or z<=>null":         "UPDATE `a b`.t SET x = x + ?, y = ? WHERE z IS NULL OR z <=> NULL",
		"select /*+ hint */ 1 /*!80000 , 2 */ # end":                          "SELECT ...",
		"select @@global.sql_mode, @a:=3, a.`select` from x a limit 5,10":     "SELECT @@global.sql_mode, @a := ?, a.select FROM x a LIMIT ...",
		"select * from t where (a,b) in ((1,2),(3,4)) and c = true":           "SELECT * FROM t WHERE (a, b) IN ((...), ...) AND c = ?",
		"select if(a>1,2,3), left(b,2) from a left join b using(x)":           "SELECT IF(a > ?, ...), LEFT(b, ?) FROM a LEFT JOIN b USING (x)",
		"": "", "'": "?", "/*": "", "select '\\": "SELECT ?", "((": "((", ")": ")", "`": "`", "@": "@", "0": "?", "1e": "?", ".": ".",
	} {
		if got := string(d.normalize(in, 0)); got != want {
			t.Errorf("%s\n got %s\nwant %s", in, got, want)
		}
	}
	long := "insert into t values " + strings.Repeat("(1,'abc',now()),", 1000) + "(1,2,3)"
	if n := len(d.normalize(long, 0)); n > maxDigestText {
		t.Errorf("%d bytes", n)
	}
	if got := string(d.normalize("insert into t values "+strings.Repeat("(1,'abc'),", 1000)+"(1,2)", 0)); got != "INSERT INTO t VALUES (...), ..." {
		t.Error(got)
	}
}

func FuzzDigestText(f *testing.F) {
	for _, s := range []string{"select 1", "'\\", "/*!", "a.1e-", "((1),(2))", "-1", "`a``b`", "x'"} {
		f.Add(s)
	}
	d := &digester{}
	f.Fuzz(func(t *testing.T, s string) { d.normalize(s, 0) })
}

func BenchmarkDigestText(b *testing.B) {
	d := &digester{}
	for b.Loop() {
		d.normalize("SELECT c FROM sbtest1 WHERE id=5012345", 0)
	}
}
