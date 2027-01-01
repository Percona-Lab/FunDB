//! Foreign keys, over sessions.

mod common;

use common::{client, server};

const TABLES: &str = "CREATE TABLE p (id INT PRIMARY KEY, u INT UNIQUE);
    CREATE TABLE c (id INT PRIMARY KEY, a INT, b INT, g INT AS (b * 2), KEY (g),
        CONSTRAINT k1 FOREIGN KEY (a) REFERENCES p (id) ON DELETE CASCADE ON UPDATE CASCADE,
        CONSTRAINT k2 FOREIGN KEY (b) REFERENCES p (u) ON DELETE SET NULL ON UPDATE CASCADE);
    CREATE TABLE r (id INT PRIMARY KEY, c INT, FOREIGN KEY (c) REFERENCES c (id));
    INSERT INTO p VALUES (1, 10), (2, 20), (3, 30);
    INSERT INTO c (id, a, b) VALUES (1, 1, 20), (2, 2, 10), (3, 3, NULL), (4, 1, NULL);
    INSERT INTO r VALUES (1, 3)";

#[tokio::test]
async fn actions() {
    let server = server("foreign").await;
    let mut c = client(&server);
    c.run(TABLES).await;
    c.fails("INSERT INTO c (id, a) VALUES (5, 1), (6, 9)", 1452).await;
    c.fails("UPDATE c SET b = 11", 1452).await;
    c.fails("DELETE FROM p WHERE id = 3", 1451).await;
    c.run("UPDATE p SET id = id + 5, u = u + 1 WHERE id < 3").await;
    let all = "SELECT id, a, b, g FROM c ORDER BY id";
    c.is(all, &["1|6|21|42", "2|7|11|22", "3|3|NULL|NULL", "4|6|NULL|NULL"]).await;
    c.is("SELECT id FROM c WHERE g = 42", &["1"]).await;
    c.run("DELETE FROM p WHERE id = 6").await;
    c.is(all, &["2|7|NULL|NULL", "3|3|NULL|NULL"]).await;
    c.run("DELETE FROM r; REPLACE INTO p VALUES (3, 31)").await;
    c.is("SELECT COUNT(*) FROM c WHERE a = 3", &["1"]).await;
    c.run("REPLACE INTO p VALUES (4, 31)").await;
    c.is(all, &["2|7|NULL|NULL"]).await;
    c.run("INSERT IGNORE INTO c (id, a) VALUES (8, 8), (9, 4)").await;
    c.is("SELECT id FROM c", &["2", "9"]).await;
    c.run("SET foreign_key_checks = 0; INSERT INTO c (id, a) VALUES (8, 8); DELETE FROM p").await;
    c.is("SELECT COUNT(*) FROM c", &["3"]).await;
    c.run("SET foreign_key_checks = 1").await;
    c.fails("UPDATE c SET a = 7 WHERE id = 8", 1452).await;
}

#[tokio::test]
async fn definitions() {
    let server = server("foreign_definitions").await;
    let mut c = client(&server);
    c.run(TABLES).await;
    let shown = c.rows("SHOW CREATE TABLE c").await;
    let text = "CONSTRAINT `k2` FOREIGN KEY (`b`) REFERENCES `p` (`u`) ON DELETE SET NULL ON UPDATE CASCADE";
    assert!(shown[0].contains(text), "{shown:?}");
    c.fails("DROP TABLE p", 3730).await;
    c.fails("TRUNCATE p", 1701).await;
    c.fails("DROP INDEX a ON c", 1091).await;
    c.fails("DROP INDEX k1 ON c", 1553).await;
    c.fails("DROP INDEX u ON p", 1553).await;
    c.fails("CREATE TABLE x (a BIGINT REFERENCES p (id))", 3780).await;
    c.fails("CREATE TABLE x (a INT REFERENCES nope (id))", 1824).await;
    c.fails("CREATE TABLE x (a INT, CONSTRAINT k1 FOREIGN KEY (a) REFERENCES p (id))", 1826).await;
    // What refers to a table follows it to another name.
    c.run("RENAME TABLE p TO q").await;
    c.fails("INSERT INTO c (id, a) VALUES (9, 9)", 1452).await;
    c.run("DELETE FROM q WHERE id = 2; CREATE TABLE p (id INT PRIMARY KEY); DROP TABLE p").await;
    c.is("SELECT COUNT(*) FROM c WHERE a = 2", &["0"]).await;
    c.run("DROP TABLE r, c, q").await;
}

/// Plans know what refers to their tables, also if that has come later.
#[tokio::test]
async fn later_children() {
    let server = server("foreign_later").await;
    let (mut a, mut b) = (client(&server), client(&server));
    a.run("CREATE TABLE p (id INT PRIMARY KEY); INSERT INTO p VALUES (1), (2), (3)").await;
    a.run("DELETE FROM p WHERE id = 1").await;
    b.run("CREATE TABLE c (id INT REFERENCES p (id)); INSERT INTO c VALUES (2), (3)").await;
    a.fails("DELETE FROM p WHERE id = 2", 1451).await;
    b.run("DROP TABLE c").await;
    a.run("DELETE FROM p WHERE id = 2").await;
    // The table to which a foreign key refers comes later.
    a.run("SET foreign_key_checks = 0; CREATE TABLE d (id INT REFERENCES later (id)); SET foreign_key_checks = 1").await;
    a.fails("INSERT INTO d VALUES (1)", 1452).await;
    b.run("CREATE TABLE later (id INT PRIMARY KEY); INSERT INTO later VALUES (1)").await;
    a.run("INSERT INTO d VALUES (1)").await;
}

/// A row cannot get a parent that is about to go, whoever is first.
#[tokio::test]
async fn at_the_same_time() {
    let server = server("foreign_race").await;
    let (mut a, mut b) = (client(&server), client(&server));
    a.run("CREATE TABLE p (id INT PRIMARY KEY); CREATE TABLE c (id INT PRIMARY KEY, p INT REFERENCES p (id))").await;
    for mode in ["PESSIMISTIC", "OPTIMISTIC"] {
        a.run(&format!("SET fundb_lock_mode = '{mode}'; INSERT INTO p VALUES (1), (2)")).await;
        b.run(&format!("SET fundb_lock_mode = '{mode}'; SET innodb_lock_wait_timeout = 1")).await;
        a.run("BEGIN; INSERT INTO c VALUES (1, 1)").await;
        b.run("BEGIN").await;
        let first = b.try_rows("DELETE FROM p WHERE id = 1").await;
        a.run("COMMIT").await;
        let second = b.try_rows("COMMIT").await;
        assert!(first.is_err() || second.is_err(), "{mode}");
        b.run("ROLLBACK").await;
        a.run("BEGIN; DELETE FROM p WHERE id = 2").await;
        b.run("BEGIN").await;
        let first = b.try_rows("INSERT INTO c VALUES (2, 2)").await;
        a.run("COMMIT").await;
        let second = b.try_rows("COMMIT").await;
        assert!(first.is_err() || second.is_err(), "{mode}");
        b.run("ROLLBACK").await;
        a.is("SELECT COUNT(*) FROM c LEFT JOIN p ON p.id = c.p WHERE p.id IS NULL", &["0"]).await;
        a.run("DELETE FROM c; DELETE FROM p").await;
    }
}

/// Trees of a table that refers to itself, and more rows than are done together.
#[tokio::test]
async fn many_rows() {
    let server = server("foreign_many").await;
    let mut c = client(&server);
    c.run("CREATE TABLE p (id INT PRIMARY KEY);
        CREATE TABLE c (id INT PRIMARY KEY, p INT REFERENCES p (id) ON DELETE CASCADE ON UPDATE CASCADE);
        CREATE TABLE t (id INT PRIMARY KEY, up INT REFERENCES t (id) ON DELETE CASCADE);
        SET cte_max_recursion_depth = 10000;
        INSERT INTO p WITH RECURSIVE n AS (SELECT 1 AS i UNION ALL SELECT i + 1 FROM n WHERE i < 3000) SELECT i FROM n;
        INSERT INTO c SELECT id, id % 1500 + 1 FROM p;
        INSERT INTO t SELECT id, NULLIF(id DIV 2, 0) FROM p ORDER BY id").await;
    c.run("UPDATE p SET id = id + 10000 WHERE id <= 1400").await;
    c.is("SELECT COUNT(*), SUM(p > 10000) FROM c", &["3000|2800"]).await;
    c.run("DELETE FROM p WHERE id > 10700").await;
    c.is("SELECT COUNT(*), SUM(p > 10000) FROM c", &["1600|1400"]).await;
    c.run("DELETE FROM t WHERE id = 2").await;
    c.is("SELECT COUNT(*), MAX(up) FROM t", &["1024|1023"]).await;
}

/// Errors do not tell of tables that an account may not see.
#[tokio::test]
async fn rights() {
    let server = server("foreign_rights").await;
    let mut root = client(&server);
    root.run("DROP USER IF EXISTS fk1; CREATE USER fk1; CREATE TABLE p (id INT PRIMARY KEY);
        CREATE TABLE c (id INT PRIMARY KEY, p INT REFERENCES p (id)); INSERT INTO p VALUES (1);
        INSERT INTO c VALUES (1, 1); GRANT INSERT, CREATE ON s.c TO fk1; GRANT CREATE ON s.x TO fk1").await;
    let mut u = signed_in(&server, "fk1").await;
    let short = "Cannot add or update a child row: a foreign key constraint fails";
    let text = |e: Result<Vec<String>, fundb_engine::Error>| e.unwrap_err().to_string();
    let told = text(u.try_rows("INSERT INTO s.c VALUES (2, 7)").await);
    assert!(told.ends_with(short), "{told}");
    u.fails("CREATE TABLE s.x (a INT REFERENCES s.p (id))", 1142).await;
    u.fails("CREATE TABLE s.x (a INT, FOREIGN KEY (a) REFERENCES s.p (id))", 1142).await;
    root.run("GRANT DELETE ON s.p TO fk1").await;
    let mut u = signed_in(&server, "fk1").await;
    let told = text(u.try_rows("INSERT INTO s.c VALUES (2, 7)").await);
    assert!(told.contains("REFERENCES `p` (`id`)"), "{told}");
}
