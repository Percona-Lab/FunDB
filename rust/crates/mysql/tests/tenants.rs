//! Tenants of an instance. They need a FoundationDB, which FDB_CLUSTER_FILE names.

mod common;

use common::*;
use fundb_mysql::session::Server;
use fundb_store::usage::Meters;
use std::sync::Arc;

/// The operator's server, where no tenant is left of an earlier run.
async fn operator(name: &str) -> Arc<Server> {
    let server = server(name).await;
    let mut c = client(&server);
    let left = "SELECT tenant_name FROM information_schema.fundb_tenants WHERE state<>'DROPPING'";
    for t in c.rows(left).await {
        c.run(&format!("DROP TENANT `{t}`")).await;
    }
    server
}

/// The server of a tenant.
async fn served(operator: &Arc<Server>, name: &str) -> Arc<Server> {
    let all = operator.db.tenants().await.unwrap();
    let t = all.iter().find(|t| t.name == name).unwrap();
    let meters: Meters<i64> = Meters::new(operator.db.clone());
    let db = operator.db.tenant(t.id, meters.of(&t.id, &t.limits));
    let server = Arc::new(operator.for_tenant(db));
    server.refresh().await.unwrap();
    server
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn statements() {
    let server = operator("tenants").await;
    let mut c = client(&server);
    c.run("DROP USER IF EXISTS staff, blog; CREATE USER staff")
        .await;
    c.run("CREATE TENANT shop ADMIN 'ann' IDENTIFIED BY 'one' PORT = 4001, MAX_STORAGE '10M'")
        .await;
    c.run(
        "CREATE TENANT `b l` COMPATIBILITY 'mariadb' USER 'blog' IDENTIFIED BY 'x' REQUEST_UNITS 9",
    )
    .await;
    for (sql, code) in [
        ("CREATE TENANT SHOP ADMIN 'a' IDENTIFIED BY 'b'", 1210),
        (
            "CREATE TENANT x ADMIN 'a' IDENTIFIED BY 'b' PORT 4001",
            1210,
        ),
        ("CREATE TENANT x ADMIN 'a' IDENTIFIED BY 'b' PORT 0", 1210),
        ("CREATE TENANT x USER 'a' IDENTIFIED BY 'b' PORT 4002", 1210),
        ("CREATE TENANT x USER 'blog' IDENTIFIED BY 'b'", 1210),
        ("CREATE TENANT x USER 'staff' IDENTIFIED BY 'b'", 1210),
        ("CREATE TENANT x USER 'a' IDENTIFIED BY ''", 1210),
        ("CREATE TENANT x PORT 4002", 1210),
        (
            "CREATE TENANT x ADMIN 'a' IDENTIFIED BY 'b' MAX_STORAGE '1X'",
            1210,
        ),
        (
            "CREATE TENANT x ADMIN 'a' IDENTIFIED BY 'b' ADMIN 'c' IDENTIFIED BY 'd'",
            1064,
        ),
        ("CREATE TENANT x ADMIN 'a' IDENTIFIED BY 'b' SUSPEND", 1064),
        ("ALTER TENANT shop", 1064),
        ("ALTER TENANT nobody SUSPEND", 1210),
        ("ALTER TENANT shop USER 'a' IDENTIFIED BY 'b'", 1210),
        ("ALTER TENANT `b l` ADMIN 'a' IDENTIFIED BY 'b'", 1210),
        ("ALTER TENANT `b l` PORT 4003", 1210),
        ("DROP TENANT nobody", 1210),
    ] {
        c.fails(sql, code).await;
    }
    c.run("CREATE TENANT IF NOT EXISTS shop ADMIN 'x' IDENTIFIED BY 'y'")
        .await;
    c.is("SHOW WARNINGS", &["Note|1210|Tenant 'shop' exists already"])
        .await;
    c.run("DROP TENANT IF EXISTS nobody").await;
    c.is("SHOW WARNINGS", &["Note|1105|Unknown tenant 'nobody'"])
        .await;
    let all = "SELECT tenant_name, port, user, state, compatibility, max_storage, request_units, \
        burst_request_units, burst_seconds FROM information_schema.fundb_tenants \
        WHERE state<>'DROPPING' ORDER BY tenant_id";
    let shop = "shop|4001|NULL|ACTIVE|mysql9.7|10485760|NULL|NULL|NULL";
    c.is(all, &[shop, "b l|NULL|blog|ACTIVE|mariadb|NULL|9|36|900"])
        .await;
    assert!(c.rows("SHOW TENANTS").await.len() >= 2);
    c.run("ALTER TENANT shop RENAME TO store SUSPEND PORT 4002 MAX_STORAGE 0")
        .await;
    let store = "store|4002|NULL|SUSPENDED|mysql9.7|NULL|NULL|NULL|NULL";
    c.is(all, &[store, "b l|NULL|blog|ACTIVE|mariadb|NULL|9|36|900"])
        .await;
    c.fails("ALTER TENANT store RENAME TO `B L`", 1210).await;
    // Whoever may not change the list sees nothing of it.
    let mut staff = signed_in(&server, "staff").await;
    staff.fails("DROP TENANT store", 1227).await;
    staff.is(all, &[]).await;
    assert!(staff.rows("SHOW TENANTS").await.is_empty());
    let hours = "SELECT tenant_name FROM information_schema.fundb_tenant_usage";
    staff.is(hours, &[]).await;
}

/// Two tenants and the operator say the same about different things. What is kept of statements
/// must not be that of somebody else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tenants_are_apart() {
    let server = operator("apart").await;
    let mut c = client(&server);
    c.run("CREATE TENANT a ADMIN 'root' IDENTIFIED BY 'x'; CREATE TENANT b USER 'u' IDENTIFIED BY 'x'")
        .await;
    let (a, b) = (served(&server, "a").await, served(&server, "b").await);
    for (i, s) in [&server, &a, &b].into_iter().enumerate() {
        let mut c = client(s);
        c.run("DROP DATABASE IF EXISTS d; CREATE DATABASE d; USE d; CREATE TABLE t (id INT)")
            .await;
        c.run(&format!("INSERT INTO t VALUES ({i})")).await;
    }
    for _ in 0..3 {
        for (i, s) in [&server, &a, &b].into_iter().enumerate() {
            let mut c = client(s);
            c.run("USE d").await;
            c.is("SELECT id FROM t", &[&i.to_string()]).await;
            c.run("SET @x = 1").await;
            let n = "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = 'd'";
            c.is(n, &["1"]).await;
        }
    }
    let count = "SELECT SUM(count_star) FROM performance_schema.events_statements_summary_by_digest \
        WHERE digest_text LIKE 'SET @%'";
    for s in [&server, &a, &b] {
        client(s).is(count, &["3"]).await;
    }
    let mut own = client(&a);
    own.is(
        "SELECT tenant_name FROM information_schema.fundb_tenants",
        &["a"],
    )
    .await;
    own.fails("CREATE TENANT x ADMIN 'a' IDENTIFIED BY 'b'", 1290)
        .await;
    own.fails("DROP TENANT b", 1290).await;
    // The only account of a tenant owns the data, and nothing else.
    let mut u = signed_in(&b, "u").await;
    u.run("CREATE TABLE d.more (id INT); DROP TABLE d.more")
        .await;
    for sql in ["CREATE USER x", "SET GLOBAL sort_buffer_size = 100000"] {
        u.fails(sql, 1227).await;
    }
    assert!(u.try_rows("GRANT SELECT ON *.* TO u").await.is_err());
    c.run("DROP TENANT a").await;
    // Its server may not know yet.
    own.fails("CREATE TABLE d.late (id INT)", 1053).await;
}
