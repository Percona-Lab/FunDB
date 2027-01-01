import java.sql.*;
import java.util.*;

/**
 * Prints all that a JDBC driver gets from a server with many options of connections: values, types, keys, errors, warnings and
 * metadata. run.sh compares what two servers give. Jdbc URL USER PASSWORD, where the URL names Connector/J of MySQL or of MariaDB.
 */
public class Jdbc {
    static final String DB = "driver_jdbc";
    static void out(String what, Object v) { System.out.println(what + ": " + v); }
    static final String[] MYSQL = {
        "", "&useServerPrepStmts=true&cachePrepStmts=true", "&rewriteBatchedStatements=true", "&connectionTimeZone=UTC", "&connectionTimeZone=Europe/Berlin&forceConnectionTimeZoneToSession=true",
        "&useCursorFetch=true&defaultFetchSize=2&connectionTimeZone=America/New_York&forceConnectionTimeZoneToSession=true", "&characterEncoding=latin1", "&characterEncoding=UTF-8", "&connectionCollation=utf8mb4_unicode_ci", "&sslMode=DISABLED", "&sslMode=REQUIRED",
        "&useCompression=true", "&allowMultiQueries=true", "&sessionVariables=sql_mode='ANSI',wait_timeout=100", "&useInformationSchema=false", "&cacheServerConfiguration=true&useLocalSessionState=true&elideSetAutoCommits=true",
        "&useAffectedRows=true", "&connectionAttributes=a:b", "&createDatabaseIfNotExist=true", "&maxRows=3", "&socketTimeout=5000&tcpKeepAlive=true"};
    static final String[] MARIADB = {
        "", "&useServerPrepStmts=true", "&useBulkStmts=true", "&useBulkStmts=false&useBulkStmtsForInserts=false", "&timezone=Europe/Berlin", "&timezone=UTC&useServerPrepStmts=true", "&defaultFetchSize=2&useServerPrepStmts=true",
        "&sslMode=disable", "&sslMode=trust", "&useCompression=true", "&allowMultiQueries=true", "&sessionVariables=sql_mode='ANSI',wait_timeout=100", "&useAffectedRows=true", "&cachePrepStmts=false&useServerPrepStmts=true",
        "&connectionAttributes=a:b", "&createDatabaseIfNotExist=true", "&socketTimeout=5000", "&tinyInt1isBit=false&yearIsDateType=false", "&connectionCollation=utf8mb4_unicode_ci", "&transactionIsolation=READ-COMMITTED"};
    interface Work { void run() throws Exception; }
    static void step(String name, Work w) {
        try { w.run(); } catch (SQLException e) { out(name + " FAILED", e.getErrorCode() + " " + e.getSQLState() + " " + first(e.getMessage())); }
        catch (Exception e) { out(name + " FAILED", e.getClass().getSimpleName() + " " + first(e.getMessage())); }
    }
    static String first(String s) { return s == null ? "" : s.split("\n")[0].replaceFirst("^\\(conn=\\d+\\) ", ""); }
    static void rows(String name, ResultSet r) throws SQLException {
        ResultSetMetaData m = r.getMetaData();
        for (int i = 1; i <= m.getColumnCount(); i++)
            System.out.println(new StringBuilder(name).append(" has ").append(m.getColumnLabel(i)).append(' ').append(m.getColumnTypeName(i)).append('(').append(m.getPrecision(i)).append(',').append(m.getScale(i)).append(")").append(m.isNullable(i)).append(m.isSigned(i) ? "s" : "").append(m.isAutoIncrement(i) ? "a" : "").append(" ").append(m.getColumnClassName(i)));
        while (r.next()) {
            StringBuilder b = new StringBuilder("   ");
            for (int i = 1; i <= m.getColumnCount(); i++) b.append(text(r.getObject(i))).append(" | ");
            System.out.println(b);
        }
    }
    static String text(Object o) { return o instanceof byte[] ? "0x" + HexFormat.of().formatHex((byte[]) o) : String.valueOf(o); }

    static Connection open(String url, String more, String[] a) throws SQLException {
        if (url.contains(":mariadb:") && !more.contains("sslMode") && !more.isEmpty()) more += "&sslMode=trust"; // it refuses certificates that it cannot check
        return DriverManager.getConnection(url + "?allowPublicKeyRetrieval=true" + more, a[1], a[2]);
    }

    public static void main(String[] a) throws Exception {
        String base = a[0];
        try (Connection c = open(base, "&sslMode=" + (base.contains(":mariadb:") ? "trust" : "PREFERRED"), a); Statement s = c.createStatement()) { s.execute("DROP DATABASE IF EXISTS " + DB); s.execute("CREATE DATABASE " + DB); }
        String url = base + DB;
        for (String more : url.contains(":mariadb:") ? MARIADB : MYSQL) {
            System.out.println("==== " + more);
            step("connect", () -> { try (Connection c = open(url, more, a)) { work(c, more); } });
        }
        step("metadata", () -> { try (Connection c = open(url, "&useAffectedRows=false", a)) { metadata(c); } });
    }

    static void work(Connection c, String more) throws Exception {
        out("valid", c.isValid(2)); out("catalog", c.getCatalog()); out("isolation", c.getTransactionIsolation()); out("auto", c.getAutoCommit() + " " + c.isReadOnly());
        try (Statement s = c.createStatement()) {
            s.execute("DROP TABLE IF EXISTS js, j");
            s.execute("CREATE TABLE j (id BIGINT UNSIGNED AUTO_INCREMENT PRIMARY KEY, b BOOLEAN, t TINYINT UNSIGNED, i INT, d DECIMAL(10,3), f FLOAT, g DOUBLE, s VARCHAR(40), c CHAR(5), x TEXT, l LONGBLOB, v VARBINARY(10), bi BIT(9), e ENUM('a','b'), da DATE, ti TIME(3), dt DATETIME(6), ts TIMESTAMP NULL, y YEAR)");
            step("insert", () -> {
                try (PreparedStatement p = c.prepareStatement("INSERT INTO j (b,t,i,d,f,g,s,c,x,l,v,bi,e,da,ti,dt,ts,y) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)", Statement.RETURN_GENERATED_KEYS)) {
                    for (int k = 0; k < 3; k++) {
                        int n = 1;
                        p.setBoolean(n++, k == 1); p.setInt(n++, 200 + k); p.setInt(n++, -k); p.setBigDecimal(n++, new java.math.BigDecimal("12.3" + k)); p.setFloat(n++, 1.5f); p.setDouble(n++, 2.25);
                        p.setString(n++, "grün€ " + k); p.setString(n++, "c"); p.setString(n++, "text"); p.setBytes(n++, new byte[] {0, 1, -1, 39, 92}); p.setBytes(n++, new byte[] {5}); p.setInt(n++, 257); p.setString(n++, "b");
                        p.setDate(n++, java.sql.Date.valueOf("2026-03-29")); p.setTime(n++, Time.valueOf("10:20:30")); p.setTimestamp(n++, Timestamp.valueOf("2026-03-29 02:30:00.123456")); p.setObject(n++, java.time.LocalDateTime.of(2026, 7, 1, 12, 0)); p.setInt(n++, 2026);
                        p.addBatch();
                    }
                    out("batch", Arrays.toString(p.executeBatch()));
                    rows("keys", p.getGeneratedKeys());
                }
            });
            step("json", () -> {
                s.execute("CREATE TABLE js (id INT PRIMARY KEY, js JSON)");
                try (PreparedStatement p = c.prepareStatement("INSERT INTO js VALUES (1, ?)")) { p.setString(1, "{\"a\": [1, 2.5]}"); p.executeUpdate(); }
                rows("json", s.executeQuery("SELECT js, js->'$.a' FROM js"));
            });
            step("nulls", () -> { try (PreparedStatement p = c.prepareStatement("INSERT INTO j (i, s, dt) VALUES (?,?,?)")) { p.setNull(1, Types.INTEGER); p.setObject(2, null); p.setNull(3, Types.TIMESTAMP); out("n", p.executeUpdate()); } });
            step("select", () -> rows("all", s.executeQuery("SELECT * FROM j ORDER BY id")));
            step("prepared", () -> { try (PreparedStatement p = c.prepareStatement("SELECT id, s, dt, ts, d + 1, COUNT(*) OVER () FROM j WHERE id > ? AND (s LIKE ? OR s IS NULL) ORDER BY id LIMIT ?")) { p.setLong(1, 1); p.setString(2, "grün%"); p.setInt(3, 2);
                out("params", p.getParameterMetaData().getParameterCount()); rows("p", p.executeQuery()); rows("again", p.executeQuery()); } });
            step("updatable", () -> { try (Statement u = c.createStatement(ResultSet.TYPE_SCROLL_INSENSITIVE, ResultSet.CONCUR_UPDATABLE); ResultSet r = u.executeQuery("SELECT id, s FROM j WHERE id = 1")) { r.next(); r.updateString("s", "changed"); r.updateRow(); r.moveToInsertRow(); r.updateString("s", "new"); r.insertRow(); } rows("u", s.executeQuery("SELECT s FROM j ORDER BY id")); });
            step("update", () -> { out("same", s.executeUpdate("UPDATE j SET i = i")); out("info", s.getWarnings()); });
            step("transaction", () -> { c.setAutoCommit(false); c.setTransactionIsolation(Connection.TRANSACTION_READ_COMMITTED); s.executeUpdate("DELETE FROM j WHERE id = 1"); Savepoint p = c.setSavepoint("x"); s.executeUpdate("DELETE FROM j"); c.rollback(p); rows("left", s.executeQuery("SELECT COUNT(*) FROM j")); c.rollback(); c.setReadOnly(true); c.setReadOnly(false); c.setAutoCommit(true); });
            step("duplicate", () -> s.executeUpdate("INSERT INTO j (id) VALUES (2)"));
            step("syntax", () -> s.executeUpdate("SELEC 1"));
            step("warnings", () -> { s.executeQuery("SELECT CAST('1x' AS SIGNED)").close(); for (SQLWarning w = s.getWarnings(); w != null; w = w.getNextWarning()) out("w", w.getErrorCode() + " " + w.getMessage()); });
            step("large batch", () -> {
                try (PreparedStatement p = c.prepareStatement("INSERT INTO j (s, ts, dt, l, g, b) VALUES (?,?,?,?,?,?)", Statement.RETURN_GENERATED_KEYS)) {
                    Timestamp t = Timestamp.valueOf("2026-07-01 12:34:56.789");
                    for (int k = 1; k <= 500; k++) { p.setString(1, "é" + k); p.setTimestamp(2, t); p.setTimestamp(3, t); p.setBytes(4, new byte[] {0, (byte) k}); p.setDouble(5, k / 3.0); p.setBoolean(6, k % 2 == 0); p.addBatch(); }
                    out("counts", p.executeBatch().length); int n = 0; for (ResultSet r = p.getGeneratedKeys(); r.next();) n++; out("keys", n);
                }
                ResultSet r = s.executeQuery("SELECT * FROM j WHERE s = 'é7'"); r.next();
                out("read", r.getString("s") + " " + r.getTimestamp("ts") + " " + r.getTimestamp("dt") + " " + r.getBytes("l")[1] + " " + r.getDouble("g") + " " + r.getBoolean("b") + " " + r.getObject("dt", java.time.LocalDateTime.class));
                s.executeUpdate("DELETE FROM j WHERE s LIKE 'é%'");
            });
            step("stream", () -> { try (Statement t = c.createStatement(ResultSet.TYPE_FORWARD_ONLY, ResultSet.CONCUR_READ_ONLY)) { t.setFetchSize(Integer.MIN_VALUE); ResultSet r = t.executeQuery("SELECT id FROM j"); int n = 0; while (r.next()) n++; r.close(); out("n", n); } });
            step("max", () -> { s.setMaxRows(2); rows("m", s.executeQuery("SELECT id FROM j ORDER BY id")); s.setMaxRows(0); });
            step("timeout", () -> { s.setQueryTimeout(1); s.executeQuery("SELECT SLEEP(3)"); });
            s.setQueryTimeout(0);
            step("blob", () -> { byte[] big = new byte[3 << 20]; Arrays.fill(big, (byte) 7); try (PreparedStatement p = c.prepareStatement("UPDATE j SET l = ? WHERE id = 2")) { p.setBinaryStream(1, new java.io.ByteArrayInputStream(big)); out("b", p.executeUpdate()); } ResultSet r = s.executeQuery("SELECT l, LENGTH(l) FROM j WHERE id = 2"); r.next(); out("len", r.getBytes(1).length + " " + r.getInt(2)); });
            step("unicode", () -> rows("u", s.executeQuery("SELECT 'é€😀' AS a, CHAR_LENGTH('é€'), HEX('é'), @@character_set_client, @@character_set_results, @@collation_connection, @@time_zone")));
            if (more.contains("Multi")) step("multi", () -> { boolean r = s.execute("SELECT 1; UPDATE j SET i = 5; SELECT 2"); do { out("r", r + " " + s.getUpdateCount()); r = s.getMoreResults(); } while (r || s.getUpdateCount() != -1); });
            step("call", () -> { try (CallableStatement p = c.prepareCall("{call nothing(?)}")) { p.setInt(1, 1); p.execute(); } });
            step("escape", () -> rows("e", s.executeQuery("SELECT {fn CONCAT('a','b')}, {d '2026-01-02'}, {ts '2026-01-02 03:04:05'}")));
            step("schema", () -> { c.setCatalog(DB); out("now", c.getCatalog()); });
        }
    }

    static void metadata(Connection c) throws Exception {
        DatabaseMetaData m = c.getMetaData();
        try (Statement s = c.createStatement()) {
            s.execute("CREATE TABLE j2 (id INT, k BIGINT UNSIGNED NOT NULL COMMENT 'of j', n VARCHAR(10) DEFAULT 'q', gen INT GENERATED ALWAYS AS (id + 1) STORED, UNIQUE KEY u (n, id), KEY k (k)) COMMENT='the second'");
            step("foreign key", () -> s.execute("ALTER TABLE j2 ADD CONSTRAINT fk FOREIGN KEY (k) REFERENCES j (id) ON DELETE CASCADE"));
            step("view", () -> s.execute("CREATE VIEW jv AS SELECT id, s FROM j"));
        }
        out("product", m.getDatabaseProductName() + " " + m.getDatabaseMajorVersion() + " " + m.getUserName().replaceAll("@.*", ""));
        step("catalogs", () -> { ResultSet r = m.getCatalogs(); while (r.next()) if (r.getString(1).matches(DB + "|information_schema|mysql")) out("catalog", r.getString(1)); });
        step("tables", () -> rows("tables", m.getTables(DB, null, "%", null)));
        step("views", () -> rows("views", m.getTables(DB, null, "j%", new String[] {"VIEW"})));
        step("system", () -> { ResultSet r = m.getTables("information_schema", null, "TABLES", null); while (r.next()) out("system", r.getString(3) + " " + r.getString(4)); });
        step("columns", () -> rows("columns", m.getColumns(DB, null, "j%", "%")));
        step("index", () -> rows("index", m.getIndexInfo(DB, null, "j2", false, false)));
        step("keys", () -> rows("primary", m.getPrimaryKeys(DB, null, "j")));
        step("imported", () -> rows("imported", m.getImportedKeys(DB, null, "j2")));
        step("exported", () -> rows("exported", m.getExportedKeys(DB, null, "j")));
        step("cross", () -> rows("cross", m.getCrossReference(DB, null, "j", DB, null, "j2")));
        step("procedures", () -> rows("procedures", m.getProcedures(DB, null, "%")));
        step("procedurecolumns", () -> rows("procedure columns", m.getProcedureColumns(DB, null, "%", "%")));
        step("functions", () -> rows("functions", m.getFunctions(DB, null, "%")));
        step("version", () -> rows("version columns", m.getVersionColumns(DB, null, "j")));
        step("best", () -> rows("best", m.getBestRowIdentifier(DB, null, "j", 0, true)));
        step("privileges", () -> rows("privileges", m.getTablePrivileges(DB, null, "j")));
        step("types", () -> rows("types", m.getTypeInfo()));
        step("keywords", () -> out("keywords", m.getSQLKeywords().length() > 100));
        step("client", () -> rows("client", m.getClientInfoProperties()));
    }
}
