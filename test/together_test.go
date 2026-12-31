package test

import (
	"strings"
	"testing"
	"time"
)

// TestFeaturesTogether uses features with each other that have tests of their own.
func TestFeaturesTogether(t *testing.T) {
	c := newCluster(t, 2)
	a, b := c.conns[0], c.conns[1]
	exec(t, a, "SET GLOBAL fundb_binlog = ON")
	exec(t, a, "CREATE DATABASE d")
	exec(t, a, "USE d")
	s := session(t, a)
	exec(t, s, "USE d")

	// A table with versions and places
	exec(t, s, "CREATE TABLE cars (id INT PRIMARY KEY, at POINT NOT NULL SRID 4326, note JSON, SPATIAL KEY (at)) WITH SYSTEM VERSIONING")
	exec(t, s, `INSERT INTO cars VALUES (1, ST_PointFromText('POINT(50 10)', 4326), '{"n": 1}'), (2, ST_PointFromText('POINT(51 11)', 4326), '{"n": 2}'), (3, ST_PointFromText('POINT(10 10)', 4326), NULL)`)
	time.Sleep(20 * time.Millisecond)
	before := single(t, s, "SELECT NOW(6)")
	time.Sleep(20 * time.Millisecond)
	near := " WHERE ST_Distance_Sphere(at, ST_PointFromText('POINT(50 10)', 4326)) < 200000 ORDER BY id"
	exec(t, s, "UPDATE cars SET at = ST_PointFromText('POINT(0 0)', 4326) WHERE id = 1")
	exec(t, s, "DELETE FROM cars WHERE id = 2")
	exec(t, s, "INSERT INTO cars VALUES (4, ST_PointFromText('POINT(50.1 10.1)', 4326), NULL)")
	want(t, s, []string{"4"}, "SELECT id FROM cars"+near)
	want(t, s, []string{"1", "2"}, "SELECT id FROM cars FOR SYSTEM_TIME AS OF TIMESTAMP'"+before+"'"+near)
	want(t, s, []string{"1|1", "2|2"}, "SELECT id, JSON_EXTRACT(note, '$.n') FROM cars FOR SYSTEM_TIME ALL"+strings.Replace(near, "ORDER", "AND note IS NOT NULL ORDER", 1))
	want(t, s, []string{"5"}, "SELECT COUNT(*) FROM cars FOR SYSTEM_TIME ALL")

	// XA with versions
	prepare(t, a, "'v'", "UPDATE d.cars SET note = '{}' WHERE id = 3", "DELETE FROM d.cars WHERE id = 4")
	want(t, b, []string{"5"}, "SELECT COUNT(*) FROM d.cars FOR SYSTEM_TIME ALL")
	exec(t, b, "XA COMMIT 'v'")
	want(t, b, []string{"1", "3"}, "SELECT id FROM d.cars ORDER BY id")
	want(t, b, []string{"6"}, "SELECT COUNT(*) FROM d.cars FOR SYSTEM_TIME ALL")
	want(t, b, []string{"3|NULL", "3|{}"}, "SELECT id, note FROM d.cars FOR SYSTEM_TIME ALL WHERE id = 3 ORDER BY note")

	// What is not possible
	exec(t, s, "SET system_versioning_alter_history = KEEP")
	fails(t, s, 1235, "ALTER TABLE cars PARTITION BY HASH (id) PARTITIONS 2")
	for _, q := range []string{
		"CREATE TABLE x (id INT PRIMARY KEY) WITH SYSTEM VERSIONING PARTITION BY HASH (id) PARTITIONS 2",
		"CREATE TABLE x (id INT, f DATE, u DATE, PERIOD FOR p (f, u), PRIMARY KEY (id, p WITHOUT OVERLAPS)) PARTITION BY HASH (id) PARTITIONS 2",
	} {
		fails(t, s, 1235, q)
	}
	exec(t, s, "CREATE TABLE parts (u UUID, i INET6, n INT, PRIMARY KEY (u)) PARTITION BY KEY (u) PARTITIONS 4")
	fails(t, s, 1235, "ALTER TABLE parts ADD SYSTEM VERSIONING")

	// An event fills the partitions with what a function in JavaScript returns.
	exec(t, s, "CREATE FUNCTION twice(n INT) RETURNS INT DETERMINISTIC LANGUAGE JAVASCRIPT AS $$ return n * 2; $$")
	exec(t, s, "CREATE PROCEDURE fill() BEGIN INSERT INTO parts SELECT UUID_v7(), '::1', twice(COUNT(*) + 1) FROM parts; END")
	exec(t, s, "CREATE EVENT e ON SCHEDULE EVERY 1 SECOND DO CALL fill()")
	time.Sleep(3500 * time.Millisecond)
	exec(t, s, "DROP EVENT e")
	want(t, s, []string{"2|4|1"}, "SELECT MIN(n), MIN(n) + 2, MAX(n) = 2 * COUNT(*) FROM parts")
	u := single(t, s, "SELECT u FROM parts WHERE n = 2")
	want(t, s, []string{"2|::1"}, "SELECT n, i FROM parts WHERE u = '"+u+"'")
	if plan := strings.Join(rows(t, s, "EXPLAIN FORMAT=TRADITIONAL SELECT n FROM parts WHERE u = '"+u+"'"), "\n"); strings.Contains(plan, "p0,p1") {
		t.Error(plan)
	}

	// Transactions with everything, prepared and long
	prepare(t, a, "'w'", "INSERT INTO d.parts VALUES ('00000000-0000-0000-0000-000000000001', '10::', d.twice(500))", "UPDATE d.cars SET at = ST_PointFromText('POINT(1 1)', 4326) WHERE id = 1")
	exec(t, b, "XA COMMIT 'w'")
	want(t, b, []string{"1000"}, "SELECT n FROM d.parts WHERE i = '10::'")
	exec(t, s, "SET GLOBAL fundb_long_transactions = ON")
	time.Sleep(7 * time.Second) // until there is enough history
	exec(t, s, "BEGIN")
	exec(t, s, "UPDATE cars SET at = ST_PointFromText('POINT(2 2)', 4326) WHERE id = 1")
	exec(t, s, "UPDATE parts SET n = 7 WHERE i = '10::'")
	time.Sleep(6 * time.Second)
	exec(t, s, "INSERT INTO cars SELECT 9, ST_PointFromText('POINT(3 3)', 4326), JSON_OBJECT('d', twice(4))")
	exec(t, s, "COMMIT")
	want(t, b, []string{`9|{"d": 8}`}, "SELECT id, note FROM d.cars WHERE id = 9")
	want(t, b, []string{"3"}, "SELECT COUNT(*) FROM d.cars FOR SYSTEM_TIME ALL WHERE id = 1 AND ST_Latitude(at) < 5")

	// Changes online
	exec(t, s, "ALTER TABLE cars ADD n INT DEFAULT 5, ADD KEY (n)")
	want(t, s, []string{"2"}, "SELECT COUNT(*) FROM cars FOR SYSTEM_TIME AS OF TIMESTAMP'"+before+"'"+strings.Replace(near, "ORDER", "AND n = 5 ORDER", 1))
	exec(t, s, "CREATE TABLE copy LIKE parts")
	exec(t, s, "INSERT INTO copy SELECT * FROM parts")
	exec(t, s, "ALTER TABLE copy REMOVE PARTITIONING")
	exec(t, s, "ALTER TABLE copy ADD SYSTEM VERSIONING")
	exec(t, s, "UPDATE copy SET n = n + 1")
	want(t, s, []string{"1"}, "SELECT (SELECT COUNT(*) FROM copy FOR SYSTEM_TIME ALL) = 2 * (SELECT COUNT(*) FROM parts)")
	nothingLeft(t, c.db)
	check(t, c.db, "d")
}
