//! What views may do, as attacks: nobody gets to more through a view than its definer may, and
//! whoever makes a view gets nothing that they could not have without it. The numbers of errors
//! are those of MySQL 9.7. They need a FoundationDB, which FDB_CLUSTER_FILE names.

mod common;

use common::*;
use fundb_mysql::session::Server;
use std::collections::HashMap;
use std::sync::Arc;

/// `small` may read all views, `more` may do everything with them, and `def` is their definer.
const SETUP: &str = "DROP USER IF EXISTS root, small, more, def; DROP ROLE IF EXISTS r; \
    CREATE USER root, small, more, def; CREATE ROLE r; GRANT ALL ON *.* TO root WITH GRANT OPTION; \
    CREATE DATABASE b; CREATE TABLE s.t (id INT PRIMARY KEY, secret VARCHAR(20), pub INT); \
    INSERT INTO s.t VALUES (1, 'hidden', 5), (2, 'more', 6); \
    CREATE TABLE s.o (id INT PRIMARY KEY, x INT); INSERT INTO s.o VALUES (1, 1); \
    GRANT SELECT ON b.* TO small; GRANT ALL ON b.* TO more; \
    CREATE DEFINER=def VIEW b.part AS SELECT id, pub FROM s.t; \
    CREATE DEFINER=def VIEW b.cond AS SELECT id, pub FROM s.t WHERE pub < 100 WITH CHECK OPTION; \
    CREATE DEFINER=def VIEW b.whole AS SELECT * FROM s.t; \
    CREATE DEFINER=def SQL SECURITY INVOKER VIEW b.inv AS SELECT * FROM s.t; \
    CREATE DEFINER=def VIEW b.two AS SELECT t.id, pub, x FROM s.t JOIN s.o ON t.id = o.id; \
    CREATE DEFINER=root VIEW b.over_inv AS SELECT * FROM b.inv; \
    CREATE DEFINER=def SQL SECURITY INVOKER VIEW b.inv_inv AS SELECT * FROM b.inv; \
    CREATE DEFINER=def VIEW b.nest AS SELECT * FROM b.part";

struct People {
    server: Arc<Server>,
    all: HashMap<String, Client>,
}

impl People {
    async fn new(name: &str) -> People {
        let server = server(name).await;
        client(&server).run(SETUP).await;
        let all = HashMap::new();
        People { server, all }
    }

    /// Runs lines like `who: statement => rows or the number of an error`. Sessions stay open.
    /// Without anything expected it only has to work.
    async fn go(&mut self, script: &str) {
        for line in script.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let (who, rest) = line.split_once(": ").unwrap();
            let (sql, expected) = rest.split_once(" => ").unwrap_or((rest, ""));
            if !self.all.contains_key(who) {
                let c = signed_in(&self.server, who).await;
                self.all.insert(who.into(), c);
            }
            let c = self.all.get_mut(who).unwrap();
            let got = match c.try_rows(sql).await {
                Ok(rows) => rows.join(", "),
                Err(e) => fundb_mysql::error::sent(&e).code.to_string(),
            };
            let fits = expected.is_empty() && got.parse::<u16>().is_err();
            assert!(fits || got == expected, "{line}\n got {got}");
        }
    }
}

#[tokio::test]
async fn reading() {
    let mut all = People::new("views_reading").await;
    all.go(
        "small: SELECT * FROM b.part => 1356
        root: GRANT SELECT (id, pub) ON s.t TO def
        small: SELECT * FROM b.part => 1|5, 2|6
        small: SELECT * FROM b.whole => 1356
        small: SELECT id FROM b.whole => 1, 2
        small: SELECT COUNT(*) FROM b.whole => 2
        small: SELECT id FROM b.whole WHERE secret LIKE 'h%' => 1356
        small: SELECT id FROM b.whole ORDER BY secret => 1356
        small: SELECT COUNT(*) FROM b.whole GROUP BY secret => 1356
        small: SELECT a.id FROM b.whole a JOIN b.whole c USING (secret) => 1356
        small: SELECT (SELECT secret) FROM b.whole => 1356
        small: WITH w AS (SELECT secret q FROM b.whole) SELECT q FROM w => 1356
        small: SELECT id FROM (SELECT * FROM b.whole) d => 1356
        small: SELECT * FROM b.nest => 1356
        root: GRANT SELECT ON b.part TO def
        small: SELECT * FROM b.nest => 1|5, 2|6
        small: SELECT * FROM b.over_inv => 1|hidden|5, 2|more|6
        small: SELECT * FROM b.inv => 1356
        small: SELECT * FROM b.inv_inv => 1356
        root: GRANT SELECT (id) ON s.t TO small
        small: SELECT id FROM b.inv => 1, 2
        small: SELECT id FROM b.inv_inv => 1, 2
        small: SELECT secret FROM b.inv => 1356
        small: SELECT secret FROM b.inv_inv => 1356
        root: CREATE USER IF NOT EXISTS few
        root: REVOKE ALL ON *.* FROM few
        root: GRANT SELECT (id) ON b.whole TO few
        few: SELECT id FROM b.whole => 1, 2
        few: SELECT secret FROM b.whole => 1143
        few: SELECT * FROM b.whole => 1142
        few: SELECT 1 FROM b.part => 1142
        root: CREATE DEFINER=def VIEW b.d AS SELECT DISTINCT id, secret FROM s.t
        root: CREATE DEFINER=def VIEW b.g AS SELECT id, MAX(secret) m FROM s.t GROUP BY id
        root: CREATE DEFINER=def VIEW b.sorted AS SELECT id, secret FROM s.t ORDER BY secret
        root: CREATE DEFINER=def VIEW b.lst AS SELECT secret q, (SELECT q) z, id FROM s.t
        root: CREATE DEFINER=def VIEW b.un AS SELECT id, secret FROM s.t UNION SELECT 1, 'a'
        root: CREATE DEFINER=def VIEW b.ex AS SELECT id FROM s.t WHERE EXISTS (SELECT x FROM s.o)
        root: CREATE DEFINER=def VIEW b.up AS SELECT id, UPPER(secret) u FROM s.t
        root: CREATE DEFINER=def VIEW b.cte AS WITH w AS (SELECT secret FROM s.t) SELECT 1 FROM w
        small: SELECT id FROM b.d => 1356
        small: SELECT id FROM b.g => 1356
        small: SELECT id FROM b.sorted => 1356
        small: SELECT z FROM b.lst => 1356
        small: SELECT id FROM b.un => 1356
        small: SELECT id FROM b.ex => 1356
        small: SELECT * FROM b.cte => 1356
        small: SELECT u FROM b.up => 1356
        small: SELECT * FROM b.part FOR UPDATE => 1142
        small: SELECT id FROM b.part FOR SHARE => 1, 2
        more: SELECT id FROM b.part FOR UPDATE => 1, 2",
    )
    .await;
}

/// Plans and prepared statements do not outlive the rights with which they were made.
#[tokio::test]
async fn rights_that_change() {
    let mut all = People::new("views_revoked").await;
    all.go(
        "root: GRANT SELECT ON s.t TO def
        small: PREPARE p FROM 'SELECT pub FROM b.part WHERE id = 1'
        small: EXECUTE p => 5
        small: EXECUTE p => 5
        small: SELECT pub FROM b.part WHERE id = 1 => 5
        root: REVOKE SELECT ON s.t FROM def
        small: EXECUTE p => 1356
        small: SELECT pub FROM b.part WHERE id = 1 => 1356
        root: GRANT SELECT ON s.* TO r
        root: GRANT r TO def
        small: EXECUTE p => 1356
        root: SET DEFAULT ROLE r TO def
        small: EXECUTE p => 5
        small: SELECT pub FROM b.part WHERE id = 1 => 5
        root: REVOKE SELECT ON s.* FROM r
        small: EXECUTE p => 1356
        root: GRANT SELECT ON s.* TO r
        small: EXECUTE p => 5
        root: SET DEFAULT ROLE NONE TO def
        small: EXECUTE p => 1356
        root: SET DEFAULT ROLE r TO def
        small: EXECUTE p => 5
        root: DROP ROLE r
        small: EXECUTE p => 1356
        root: GRANT SELECT ON s.t TO def
        small: EXECUTE p => 5
        root: REVOKE SELECT ON b.* FROM small
        small: EXECUTE p => 1142
        root: GRANT SELECT ON b.* TO small
        small: EXECUTE p => 5
        root: PREPARE p FROM 'SELECT pub FROM b.part WHERE id = 1'
        root: EXECUTE p => 5
        root: DROP USER def
        root: EXECUTE p => 1449
        small: EXECUTE p => 1045
        small: SELECT * FROM b.nest => 1045
        small: SELECT * FROM b.inv => 1356
        root: SELECT id FROM b.inv => 1, 2
        more: INSERT INTO b.part VALUES (3, 3) => 1045
        root: DELETE FROM b.part => 1449
        small: SHOW COLUMNS FROM b.part LIKE 'pub' => pub|int|YES||NULL|
        root: CREATE VIEW b.again AS SELECT * FROM b.part => 1449
        root: CREATE USER def
        root: GRANT SELECT ON s.t TO def
        small: EXECUTE p => 5",
    )
    .await;
}

#[tokio::test]
async fn changing() {
    let mut all = People::new("views_changing").await;
    all.go(
        "small: INSERT INTO b.part VALUES (9, 9) => 1142
        small: UPDATE b.part SET pub = 1 => 1142
        small: DELETE FROM b.part => 1142
        root: GRANT INSERT, UPDATE, DELETE ON s.t TO def
        more: INSERT INTO b.part VALUES (3, 3)
        more: INSERT INTO b.cond VALUES (4, 4) => 1356
        more: UPDATE b.part SET pub = 4 WHERE id = 3 => 1356
        more: UPDATE b.part SET pub = pub + 1 => 1356
        more: UPDATE b.part SET pub = 4
        more: UPDATE b.cond SET pub = 4 => 1356
        more: DELETE FROM b.cond => 1356
        more: DELETE FROM b.part WHERE pub = 4 => 1356
        more: INSERT INTO b.part VALUES (3, 3) ON DUPLICATE KEY UPDATE pub = pub + 1 => 1356
        root: GRANT SELECT ON s.t TO def
        root: GRANT SELECT ON s.o TO def
        root: REVOKE INSERT, UPDATE, DELETE ON s.t FROM def
        more: INSERT INTO b.part VALUES (9, 9) => 1356
        more: INSERT INTO b.part () VALUES () => 1356
        more: REPLACE INTO b.part VALUES (3, 9) => 1356
        more: UPDATE b.part SET pub = 1 => 1356
        more: DELETE FROM b.part => 1356
        more: UPDATE b.part p JOIN b.cond c ON p.id = c.id SET p.pub = 1 => 1356
        more: DELETE p FROM b.part p JOIN b.cond c ON p.id = c.id => 1356
        root: GRANT INSERT (id, pub) ON s.t TO def
        more: INSERT INTO b.part VALUES (9, 9)
        more: INSERT INTO b.whole VALUES (10, 'x', 9) => 1356
        more: INSERT INTO b.whole (id) VALUES (10)
        more: INSERT INTO b.part VALUES (9, 9) ON DUPLICATE KEY UPDATE pub = 10 => 1356
        more: REPLACE INTO b.part VALUES (9, 9) => 1356
        root: GRANT UPDATE (pub), DELETE ON s.t TO def
        more: INSERT INTO b.part VALUES (9, 9) ON DUPLICATE KEY UPDATE pub = 10
        more: INSERT INTO b.part VALUES (9, 9) ON DUPLICATE KEY UPDATE id = 11 => 1356
        more: REPLACE INTO b.part VALUES (9, 9)
        more: UPDATE b.part SET pub = 1 WHERE id = 9
        more: UPDATE b.part SET id = 11 WHERE id = 9 => 1356
        more: UPDATE b.whole SET secret = 'a' WHERE id = 9 => 1356
        more: UPDATE b.two SET pub = 9
        more: UPDATE b.two SET x = 9 => 1356
        more: INSERT INTO b.two (id, pub) VALUES (30, 30)
        more: INSERT INTO b.two (x) VALUES (30) => 1356
        more: UPDATE b.nest SET pub = 3 WHERE id = 9 => 1356
        root: GRANT SELECT ON b.part TO def
        more: UPDATE b.nest SET pub = 3 WHERE id = 9 => 1356
        more: INSERT INTO b.nest VALUES (40, 1) => 1356
        more: DELETE FROM b.nest WHERE id = 9 => 1356
        root: GRANT UPDATE ON b.part TO def
        more: UPDATE b.nest SET pub = 3 WHERE id = 9
        more: DELETE FROM b.nest WHERE id = 9 => 1356
        more: DELETE FROM b.inv => 1356
        more: INSERT INTO b.inv VALUES (50, 'x', 9) => 1356
        more: INSERT INTO b.over_inv VALUES (50, 'x', 9)
        more: UPDATE b.inv_inv SET pub = 9 => 1356
        more: INSERT INTO s.t SELECT * FROM b.whole => 1142
        more: PREPARE p FROM 'DELETE FROM b.part WHERE id = ?'
        more: SET @id = 9
        more: EXECUTE p USING @id
        root: REVOKE DELETE ON s.t FROM def
        more: EXECUTE p USING @id => 1356
        root: SELECT id, secret FROM s.t => 1|hidden, 2|more, 3|NULL, 10|NULL, 30|NULL, 50|x",
    )
    .await;
}

#[tokio::test]
async fn making() {
    let mut all = People::new("views_making").await;
    all.go(
        "more: CREATE VIEW b.m AS SELECT id FROM s.t => 1142
        more: CREATE VIEW b.m AS SELECT id FROM s.nothing => 1142
        more: CREATE VIEW s.m AS SELECT 1 => 1142
        small: CREATE VIEW b.m AS SELECT 1 => 1142
        root: GRANT SELECT (id) ON s.t TO more
        more: CREATE VIEW b.m AS SELECT id FROM s.t
        small: SELECT * FROM b.m => 1, 2
        more: CREATE VIEW b.m2 AS SELECT secret FROM s.t => 1143
        more: CREATE VIEW b.m2 AS SELECT id FROM s.t WHERE secret = 'x' => 1143
        more: CREATE VIEW b.m2 AS SELECT * FROM s.t => 1142
        more: CREATE VIEW b.m2 AS SELECT (SELECT MAX(x) FROM s.o) q => 1142
        more: CREATE VIEW b.m2 AS SELECT secret FROM b.inv => 1356
        more: CREATE DEFINER=root VIEW b.m2 AS SELECT id FROM s.t => 1227
        more: CREATE DEFINER=root@localhost VIEW b.m2 AS SELECT id FROM s.t => 1227
        more: CREATE DEFINER=nobody VIEW b.m2 AS SELECT id FROM s.t => 1227
        more: CREATE DEFINER=more VIEW b.m2 AS SELECT id FROM s.t
        more: CREATE DEFINER=CURRENT_USER VIEW b.m3 AS SELECT id FROM s.t
        more: ALTER VIEW b.whole AS SELECT id FROM s.t => 1227
        more: ALTER DEFINER=root VIEW b.m AS SELECT id FROM s.t => 1227
        more: ALTER DEFINER=CURRENT_USER VIEW b.whole AS SELECT id FROM s.t
        more: CREATE OR REPLACE VIEW b.part AS SELECT id FROM s.t
        more: SELECT definer FROM information_schema.views WHERE table_name IN ('whole','part','m3') => more@%, more@%, more@%
        root: GRANT SYSTEM_USER ON *.* TO root
        root: GRANT SET_ANY_DEFINER ON *.* TO more
        more: CREATE DEFINER=root VIEW b.m4 AS SELECT id FROM s.t => 1227
        more: CREATE DEFINER=nobody VIEW b.m4 AS SELECT id FROM s.t => 1227
        more: CREATE DEFINER=def VIEW b.m4 AS SELECT secret FROM s.t => 1143
        more: CREATE DEFINER=def VIEW b.m4 AS SELECT id FROM s.t
        root: GRANT ALLOW_NONEXISTENT_DEFINER ON *.* TO more
        more: CREATE DEFINER=nobody VIEW b.m5 AS SELECT id FROM s.t
        more: SHOW WARNINGS => Note|1449|The user specified as a definer ('nobody'@'%') does not exist
        small: SELECT * FROM b.m5 => 1045",
    )
    .await;
}

#[tokio::test]
async fn showing() {
    let mut all = People::new("views_showing").await;
    let own = "SELECT view_definition <> '', is_updatable, definer FROM information_schema.views \
        WHERE table_name = 'part'";
    all.go(&format!(
        "small: SHOW CREATE VIEW b.part => 1142
        small: SHOW CREATE TABLE b.part => 1142
        small: SELECT COUNT(*) FROM information_schema.views WHERE view_definition <> '' => 0
        small: {own} => 0|YES|def@%
        root: GRANT SHOW VIEW ON b.part TO small
        small: SHOW CREATE VIEW b.part
        small: {own} => 1|YES|def@%
        root: CREATE USER IF NOT EXISTS shown
        root: REVOKE ALL ON *.* FROM shown
        root: GRANT SHOW VIEW ON b.* TO shown
        shown: SHOW CREATE VIEW b.part => 1142
        shown: SHOW CREATE TABLE b.part
        shown: DROP VIEW b.part => 1142
        root: GRANT SELECT (id) ON b.part TO shown
        shown: SHOW CREATE VIEW b.part"
    ))
    .await;
}
