"""Talks to examples/server.rs with PyMySQL and MySQL Connector/Python, with and without its C
library: python.py PORT SOCKET"""

import datetime
import decimal
import sys
import tempfile

import mysql.connector
import pymysql
import pymysql.cursors

port, socket = int(sys.argv[1]), sys.argv[2]
checks = 0


def same(got, want, what=""):
    global checks
    checks += 1
    if got != want:
        raise SystemExit(f"{what}: {str(got)[:300]!r} instead of {str(want)[:300]!r}")


def fails(number, do, *args, **named):
    try:
        do(*args, **named)
    except (pymysql.MySQLError, mysql.connector.Error) as e:
        same(getattr(e, "errno", None) or e.args[0], number, do)
    else:
        raise SystemExit(f"{do} {args} did not fail")


D = decimal.Decimal
span = datetime.timedelta
low = [-128, 0, -32768, -8388608, -2147483648, 0, -(2**63), 0, 7, -1.25, -1.7976931348623157e308,
       D("-" + "9" * 35 + "." + "9" * 30)]
high = [127, 255, 32767, 8388607, 2147483647, 2**32 - 1, 2**63 - 1, 2**64 - 1, 123456789, 0.1, 5e-324,
        D("9" * 35 + "." + "9" * 30)]


def check_types(rows, what):
    same(len(rows), 3, what)
    for got, want in zip(rows, (low, high)):
        for a, b in zip(got, want):
            if b == 2**64 - 1 and "pure=False prepared" in what:
                a %= 2**64  # this client makes it negative in the binary form
            same(abs(a - b) < 1e-7 if isinstance(b, float) and abs(b) == 0.1 else a == b, True, f"{what}: {a} {b}")
    one, two, none = rows
    same(two[12], datetime.date(9999, 12, 31), what)
    same(two[13], datetime.datetime(9999, 12, 31, 23, 59, 59, 999999), what)
    same(one[14], datetime.datetime(1970, 1, 1, 0, 0, 1), what)
    same(one[15], -span(hours=838, minutes=59, seconds=59), what)
    same(two[15], span(hours=26, microseconds=1), what)
    same((one[16], two[16]), (0, 2155), what)
    bits = two[17]
    same(bits if isinstance(bits, int) else int.from_bytes(bits, "big"), 0x3FF, what)
    same(two[18], "Grüße, 世界 🦀", what)
    same(bytes(one[19]), b"\0\xff\x01", what)
    same(two[21], "two", what)
    same(set(none), {None}, what)


def with_pymysql():
    def connect(**named):
        named = {"host": "127.0.0.1", "port": port, "user": "sha", "password": "secret", "local_infile": True, **named}
        return pymysql.connect(**named)

    for named in ({}, {"ssl": {"verify_mode": "none", "check_hostname": False}}, {"unix_socket": socket}, {"user": "native"}):
        c = connect(**named, client_flag=pymysql.constants.CLIENT.MULTI_STATEMENTS)
        q = c.cursor()
        q.execute("types")
        check_types(q.fetchall(), "PyMySQL")
        q.execute("rows 2; track; rows 1")
        same(len(q.fetchall()), 2)
        q.nextset()
        same((q.rowcount, q.lastrowid), (300, 1 << 40))
        q.nextset()
        same((len(q.fetchall()), q.nextset()), (1, None))
        fails(1146, q.execute, "fail")
        fails(1317, q.execute, "fail after 5000")
        q.execute("long 40000000")
        same(len(q.fetchone()[0]), 40000000)
        text = "y" * 20_000_000
        q.execute(text)
        same(q.fetchone()[1] == text, True)
        with tempfile.NamedTemporaryFile("w") as f:
            f.write("line\n" * 100_000)
            f.flush()
            q.execute(f"load data local infile '{f.name}' into table t")
            same((q.rowcount, q.lastrowid), (100_000, 500_000))
            fails(1062, q.execute, f"load data local infile '{f.name}' into table part")
        c.ping()
        c.select_db("one")
        fails(1049, c.select_db, "nothing")
        q.execute("x")
        same(q.fetchall(), (("one", "x"),))
        s = c.cursor(pymysql.cursors.SSCursor)
        s.execute("rows 200000")
        same(sum(r[0] for r in s), sum(range(200_000)))
        c.close()
    fails(1045, connect, password="wrong")
    fails(1045, connect, user="native", password="wrong")
    fails(1045, connect, user="gone")
    fails(1049, connect, database="nothing")


def with_connector(pure):
    what = f"Connector/Python, pure={pure}"

    def connect(**named):
        named = {"host": "127.0.0.1", "port": port, "user": "sha", "password": "secret", "allow_local_infile": True, "use_pure": pure, **named}
        return mysql.connector.connect(**named)

    for named in ({}, {"ssl_disabled": True}, {"unix_socket": socket}, {"user": "native"}, {"compress": True}, {"compress": True, "ssl_disabled": True}):
        c = connect(**named)
        q = c.cursor()
        q.execute("types")
        check_types(q.fetchall(), what)
        same(q.warning_count, 3)
        p = c.cursor(prepared=True)
        if not pure:  # the Python part reads YEAR as a text, and negative times with days wrongly
            p.execute("types")
            check_types(p.fetchall(), what + " prepared")
        args = [1, -(2**40), 1.5, "Grüße", b"\0\xff", None, D("-12.50"), datetime.date(2026, 12, 28), datetime.datetime(2026, 12, 28, 1, 2, 3, 4),
                "z" * 20_000]
        if pure:  # the C library sends times that are out of range, which MySQL 9.7 refuses, too
            args.append(span(days=1, hours=2))
        for _ in range(3):
            p.execute("echo " + "? " * len(args), args)
            rows = p.fetchall()
            same([r[2] for r in rows[:4]], ["1", str(-(2**40)), "1.5", "Grüße"], what)
            same([r[2] for r in rows[5:7]], [None, "-12.50"], what)
            same(rows[7][2][:10], "2026-12-28", what)
            same(rows[8][2], "2026-12-28 01:02:03.000004", what)
            same(rows[9][3], 20_000, what)
            if pure:
                same(rows[10][2], "26:00:00.000000", what)
        big = b"b" * 20_000_000
        p.execute("echo ? ?", (big, 5))
        same([r[3] for r in p.fetchall()], [20_000_000, 1], what)
        p.execute("rows ?", (100_000,))
        same(sum(r[0] for r in p), sum(range(100_000)), what)
        fails(1146, p.execute, "fail")
        q.execute("long 40000000")
        same(len(q.fetchone()[0]), 40_000_000, what)
        with tempfile.NamedTemporaryFile("w") as f:
            f.write("line\n" * 1_000_000)
            f.flush()
            q.execute(f"load data local infile '{f.name}' into table t")
            same((q.rowcount, q.lastrowid), (1_000_000, 5_000_000), what)
            fails(1062, q.execute, f"load data local infile '{f.name}' into table part")
        c.ping()
        c.cmd_reset_connection()
        q = c.cursor()
        q.execute("x")
        same(len(q.fetchall()), 1)
        for user, password in (("native", "secret"), ("sha", "secret"), ("root", ""), ("old", "former")):
            if "compress" in named and pure:
                continue  # it does not do this together
            if user == "old" and ("ssl_disabled" in named or "unix_socket" in named):
                continue  # this client cannot encrypt the password by itself
            c.cmd_change_user(user, password, "two")
            q = c.cursor()
            q.execute("x")
            same(q.fetchall(), [("two", "x")], what)
        if not ("compress" in named and pure):
            # Without encryption the C library does not ask for the key.
            open_line = not pure and "ssl_disabled" in named
            fails(2061 if open_line else 1045, c.cmd_change_user, "sha", "wrong", "two")
    fails(1045, connect, password="wrong")
    c = connect()
    q = c.cursor()
    q.add_attribute("one", 1)
    q.add_attribute("two", "zwei")
    q.execute("attributes")
    same(q.fetchall(), [("one", "1"), ("two", "zwei")], what)


with_pymysql()
with_connector(True)
if mysql.connector.HAVE_CEXT:
    with_connector(False)
print(f"python: {checks} checks passed{'' if mysql.connector.HAVE_CEXT else ', without the C library'}")
