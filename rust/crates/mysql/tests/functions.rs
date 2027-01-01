//! Functions, as sessions see them.

mod common;

use common::*;

/// The limits that functions have for their results.
#[tokio::test(flavor = "multi_thread")]
async fn long_results() {
    let server = server("long").await;
    let mut c = client(&server);
    for (sql, size) in [
        ("EXPORT_SET(5, REPEAT('a', 1048576), 'b', '')", "2097214"),
        ("EXPORT_SET(5, REPEAT('a', 1048577), 'b', '')", "NULL"),
        ("QUOTE(REPEAT('a', 10000000))", "10000002"),
        ("QUOTE(REPEAT('''', 34000000))", "NULL"),
        ("RPAD('a', 16777216, 'b')", "16777216"),
        ("RPAD('a', 16777217, 'b')", "NULL"),
        ("LPAD(BINARY 'a', 16777217, 'b')", "16777217"),
        ("WEIGHT_STRING(REPEAT('a', 40000000))", "NULL"),
        ("HEX(REPEAT('a', 40000000))", "NULL"),
        (
            "MAKE_SET(3, REPEAT('a', 40000000), REPEAT('a', 40000000))",
            "NULL",
        ),
        (
            "CONCAT(REPEAT('a', 40000000), REPEAT('a', 40000000))",
            "NULL",
        ),
    ] {
        c.is(&format!("SELECT LENGTH({sql})"), &[size]).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn documents_of_mariadb() {
    let server = server("mariadb").await;
    client(&server)
        .run("SET GLOBAL fundb_compatibility = 'mariadb'")
        .await;
    let mut c = client(&server);
    c.run(
        r#"USE s; CREATE TABLE t (a INT PRIMARY KEY, j JSON); CREATE TABLE u (j JSON);
         INSERT INTO t VALUES (1, '{"n": 1,"n":2}'), (2, '[1, 2]'), (3, NULL)"#,
    )
    .await;
    c.fails("INSERT INTO t VALUES (4, '{')", 4025).await;
    c.is("SELECT j FROM t WHERE a = 1", &[r#"{"n": 1,"n":2}"#])
        .await;
    for (sql, row) in [
        ("JSON_ARRAYAGG(a ORDER BY a DESC LIMIT 2)", "[3,2]"),
        ("JSON_ARRAYAGG(j)", r#"[{"n": 1,"n":2},[1, 2],null]"#),
        ("JSON_ARRAYAGG(DISTINCT a % 2)", "[0,1]"),
        (
            "JSON_OBJECTAGG(a, a > 1)",
            r#"{"1":false, "2":true, "3":true}"#,
        ),
        ("GROUP_CONCAT(a ORDER BY a LIMIT 1, 1)", "2"),
        (r#"MIN(JSON_SCHEMA_VALID('{"TYPE":"number"}', '1'))"#, "1"),
        (
            r#"MIN(JSON_SCHEMA_VALID('{"required":["A"]}', '{"a":1}'))"#,
            "1",
        ),
        ("MIN('x' < DATE'2020-01-01')", "1"),
    ] {
        c.is(&format!("SELECT {sql} FROM t"), &[row]).await;
    }
    c.fails(r#"SELECT JSON_SCHEMA_VALID('{"type":"x"}', '1')"#, 4193)
        .await;
    c.fails("SELECT JSON_SCHEMA_VALID(j, '1') FROM t", 4195)
        .await;
    c.is(
        r#"SELECT * FROM JSON_TABLE('[{"a":300,"b":[1, 2]},{"a":"x"}]', '$[*]' COLUMNS
             (n FOR ORDINALITY, a TINYINT PATH '$.a', b JSON PATH '$.b')) t"#,
        &["1|127|[1, 2]", "2|0|NULL"],
    )
    .await;
    c.fails(
        "SELECT * FROM JSON_TABLE('[[1]]', '$[*]' COLUMNS (a INT PATH '$' ERROR ON ERROR)) t",
        4178,
    )
    .await;
}

/// Which texts count as numbers without a warning, and integers that are signed or not.
#[tokio::test(flavor = "multi_thread")]
async fn texts_as_numbers() {
    let server = server("silent").await;
    let mut c = client(&server);
    c.run(
        "USE s; CREATE TABLE t (i INT, u BIGINT UNSIGNED, v VARCHAR(20), KEY ((HEX(v))),
         x TEXT, e ENUM('one', 'two', 'three'));
         INSERT INTO t VALUES (2, 18446744073709551615, 'abc', 'text', 'three')",
    )
    .await;
    for (sql, row) in [
        ("COALESCE(v, v) + 0", "0"),
        ("IFNULL(v, v) | 1", "1"),
        ("SUM(GREATEST(v, 'a'))", "0"),
        ("BIT_AND(COALESCE(v, v))", "0"),
        ("MIN(v) + 0", "0"),
        ("COALESCE(v, v) = 0", "1"),
        ("ROUND(COALESCE(v, v))", "0"),
        ("(SELECT v FROM t) + 0", "0"),
        ("IF(u > i, u, i) >> 1", "9223372036854775807"),
        ("CAST(IF(u > i, u, i) AS SIGNED)", "-1"),
        ("x + 0", "0"),
        ("x <> 1", "1"),
        ("SUM(x)", "0"),
        ("IF(0, v, e) + 0", "3"),
        ("0.1 < CASE WHEN i THEN e ELSE v END", "1"),
        ("IF(1, DATE'2026-12-28', v) | 0", "20261228"),
        ("BIT_COUNT(CASE WHEN i THEN u ELSE i END)", "64"),
    ] {
        c.is(&format!("SELECT {sql} FROM t"), &[row]).await;
        c.is("SHOW WARNINGS", &[]).await;
    }
    for sql in [
        "v + 0",
        "IF(i, v, v) + 0",
        "MIN(v) OVER () + 0",
        "CONCAT(v) | 0",
    ] {
        c.is(&format!("SELECT {sql} FROM t"), &["0"]).await;
        let warnings = c.rows("SHOW WARNINGS").await;
        assert_eq!(warnings.len(), 1, "{sql}");
    }
}
