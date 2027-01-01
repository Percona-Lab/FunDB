/* Talks to examples/server.rs with libmysqlclient, for what other clients do not use: cursors,
 * parameters in pieces, lists of fields and the binary log.
 *
 *   cc library.c -lmysqlclient && ./a.out PORT */

#include <mysql.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void check(int fine, const char *what, MYSQL *c) {
    if (!fine) {
        printf("failed: %s: %s\n", what, mysql_error(c));
        exit(1);
    }
}

static long fetch_all(MYSQL *c, MYSQL_STMT *s) {
    long long n = 0;
    long sum = 0;
    MYSQL_BIND b[2] = {{0}};
    b[0].buffer_type = MYSQL_TYPE_LONGLONG;
    b[0].buffer = &n;
    b[1].buffer_type = MYSQL_TYPE_STRING;
    check(!mysql_stmt_bind_result(s, b), "bind result", c);
    int r;
    while ((r = mysql_stmt_fetch(s)) == 0 || r == MYSQL_DATA_TRUNCATED) sum += n;
    check(r == MYSQL_NO_DATA, "fetch", c);
    return sum;
}

int main(int argc, char **argv) {
    int port = atoi(argv[1]);
    enum mysql_ssl_mode modes[] = {SSL_MODE_DISABLED, SSL_MODE_REQUIRED};
    const char *compressions[] = {"uncompressed", "zlib", "zstd"};
    for (int i = 0; i < 6; i++) {
        MYSQL *c = mysql_init(NULL);
        mysql_options(c, MYSQL_OPT_SSL_MODE, &modes[i % 2]);
        mysql_options(c, MYSQL_OPT_COMPRESSION_ALGORITHMS, compressions[i / 2]);
        _Bool yes = 1;
        mysql_options(c, MYSQL_OPT_GET_SERVER_PUBLIC_KEY, &yes);
        check(mysql_real_connect(c, "127.0.0.1", "sha", "secret", "db", port, NULL, 0) != NULL, "connect", c);

        /* Cursors with several sizes of what is fetched at once. */
        for (unsigned long rows = 1; rows < 2000; rows *= 10) {
            MYSQL_STMT *s = mysql_stmt_init(c);
            unsigned long type = CURSOR_TYPE_READ_ONLY;
            check(!mysql_stmt_prepare(s, "rows ?", 6), "prepare", c);
            mysql_stmt_attr_set(s, STMT_ATTR_CURSOR_TYPE, &type);
            mysql_stmt_attr_set(s, STMT_ATTR_PREFETCH_ROWS, &rows);
            long long n = 1000;
            MYSQL_BIND b = {0};
            b.buffer_type = MYSQL_TYPE_LONGLONG;
            b.buffer = &n;
            check(!mysql_stmt_bind_param(s, &b), "bind", c);
            for (int again = 0; again < 2; again++) {
                check(!mysql_stmt_execute(s), "execute", c);
                check(fetch_all(c, s) == 499500, "sum", c);
            }
            check(!mysql_stmt_close(s), "close", c);
        }

        /* A parameter in pieces. */
        MYSQL_STMT *s = mysql_stmt_init(c);
        check(!mysql_stmt_prepare(s, "echo ?", 6), "prepare", c);
        MYSQL_BIND b = {0};
        b.buffer_type = MYSQL_TYPE_BLOB;
        check(!mysql_stmt_bind_param(s, &b), "bind", c);
        static char piece[1000000];
        memset(piece, 'p', sizeof piece);
        for (int n = 0; n < 20; n++) check(!mysql_stmt_send_long_data(s, 0, piece, sizeof piece), "long data", c);
        check(!mysql_stmt_execute(s), "execute", c);
        MYSQL_BIND out[4] = {{0}};
        long long length = 0;
        out[0].buffer_type = out[1].buffer_type = out[2].buffer_type = MYSQL_TYPE_NULL;
        out[3].buffer_type = MYSQL_TYPE_LONGLONG;
        out[3].buffer = &length;
        check(!mysql_stmt_bind_result(s, out), "bind result", c);
        int r = mysql_stmt_fetch(s);
        check(r == 0 || r == MYSQL_DATA_TRUNCATED, "fetch", c);
        check(length == 20000000, "length", c);
        mysql_stmt_close(s);

        MYSQL_RES *fields = mysql_list_fields(c, "t", "%");
        check(fields && mysql_num_fields(fields) == 2, "fields", c);
        check(!strcmp(mysql_fetch_field_direct(fields, 1)->def, "hello"), "default", c);
        mysql_free_result(fields);
        check(!mysql_query(c, "track"), "track", c);
        const char *data;
        size_t size;
        check(!mysql_session_track_get_first(c, SESSION_TRACK_GTIDS, &data, &size), "track", c);
        check(size == 40, "GTIDs", c);
        check(!mysql_set_server_option(c, MYSQL_OPTION_MULTI_STATEMENTS_ON), "option", c);
        check(mysql_stat(c) && !mysql_errno(c), "stat", c);
        check(!mysql_change_user(c, "native", "secret", "two"), "change user", c);
        check(!mysql_change_user(c, "sha", "secret", "two"), "change user", c);
        check(!mysql_reset_connection(c), "reset", c);

        MYSQL_RPL log = {0};
        log.file_name = "binlog.000001";
        log.file_name_length = 13;
        log.start_position = 4;
        log.server_id = 7;
        check(!mysql_binlog_open(c, &log), "binary log", c);
        unsigned long sizes[] = {0, 11, 20001, 17000001};
        for (int n = 0; n < 4; n++) {
            check(!mysql_binlog_fetch(c, &log), "event", c);
            check(n == 0 || log.size == sizes[n], "size of an event", c);
        }
        check(!mysql_binlog_fetch(c, &log) && log.size == 0, "end of the log", c);
        mysql_binlog_close(c, &log);
        mysql_close(c);
    }
    puts("libmysqlclient: all passed");
}
