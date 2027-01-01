"""Records what a real server answers, for `recorded.rs`: record.py PORT USER [LOG] > NAME.txt

USER has no password and all rights on the database `test`, whose tables `types` and `many` are
made anew. Each section is a connection, whose login is left out. Lines with `>` come from the
client and those with `<` from the server: the number of the packet and its bytes. The numbers of
prepared statements are written as if they began with 1. Of a server like MariaDB, only what MySQL
does not have is recorded.

LOG is the name of a finished binary log, of which there has to be a copy for the tests, too.
"""

import socket
import struct
import sys

PORT, USER = int(sys.argv[1]), sys.argv[2]
# PROTOCOL_41, TRANSACTIONS, SECURE_CONNECTION, MULTI_RESULTS, PLUGIN_AUTH
BASE = 1 << 9 | 1 << 13 | 1 << 15 | 1 << 17 | 1 << 19
LONG_PASSWORD, LOCAL, TRACK, NO_EOF, ATTRIBUTES = 1, 1 << 7, 1 << 23, 1 << 24, 1 << 27
USUAL = BASE | LONG_PASSWORD | NO_EOF
BULK, CACHE, UNIT = 4, 16, 32

PING, QUERY, DB, FIELDS, OPTION, RESET, USER_CHANGE = 14, 3, 2, 4, 27, 31, 17
DUMP, PREPARE, EXECUTE, LONG, CLOSE, RESET_STATEMENT, FETCH, MANY = 18, 22, 23, 24, 25, 26, 28, 250


class Connection:
    def __init__(self, title=None, capabilities=USUAL, extended=0, before=()):
        self.socket = socket.create_connection(("127.0.0.1", PORT))
        self.ids = {}
        self.silent = True
        _, self.greeting = self.read(5)
        head = struct.pack("<IIB19xI", capabilities | 8, 1 << 30, 45, extended)
        self.write(1, head + USER.encode() + b"\0\0test\0mysql_native_password\0")
        while True:
            number, answer = self.read(5)
            if answer[0] in (0, 255):
                break
            self.write(number + 1, b"")
        assert answer[0] == 0, answer
        for statement in before:
            self.ask(QUERY, statement)
        self.silent = title is None
        if title:
            print(f"\n== {title}: {capabilities:x} {extended:x}")

    def write(self, number, payload):
        self.socket.sendall(struct.pack("<I", len(payload))[:3] + bytes([number]) + payload)

    def read(self, wait=0.3):
        self.socket.settimeout(wait)
        bytes = b""
        while len(bytes) < 4 or len(bytes) < 4 + int.from_bytes(bytes[:3], "little"):
            have = 4 + int.from_bytes(bytes[:3], "little") if len(bytes) >= 4 else 4
            more = self.socket.recv(have - len(bytes))
            if not more:
                raise EOFError
            bytes += more
        return bytes[3], bytes[4:]

    def show(self, mark, number, payload):
        if not self.silent:
            print(mark, number, payload.hex())

    def ask(self, kind, data=b"", number=0):
        """Sends a command and takes everything that comes back."""
        data = data.encode() if isinstance(data, str) else data
        self.show(">", number, bytes([kind]) + data)
        if kind in (EXECUTE, LONG, CLOSE, RESET_STATEMENT, FETCH, MANY):
            real = self.ids.get(data[:4], data[:4])
            data = real + data[4:]
        self.write(number, bytes([kind]) + data)
        self.take(kind)

    def answer(self, number, payload):
        self.show(">", number, payload)
        self.write(number, payload)
        self.take()

    def take(self, kind=0):
        try:
            while True:
                number, payload = self.read()
                if kind == PREPARE and number == 1 and payload[0] == 0:
                    own = struct.pack("<I", len(self.ids) + 1)
                    self.ids[own] = payload[1:5]
                    payload = payload[:1] + own + payload[5:]
                self.show("<", number, payload)
                if kind == DUMP and number > 1 and payload[5] == 4:
                    return  # the log has ended, and the next one begins
        except TimeoutError:
            pass
        except EOFError:
            self.show("<", "end", b"")


def note(text):
    print("#", text)


def execute(id, flags=0, rest=b""):
    return struct.pack("<IBI", id, flags, 1) + rest


def number(n):
    return struct.pack("<I", n)


probe = socket.create_connection(("127.0.0.1", PORT))
size = probe.recv(4)
greeting = probe.recv(200)
end = greeting.index(0, 1)
is_mariadb = b"MariaDB" in greeting[:end]
print(f"# Recorded from {greeting[1:end].decode()} by record.py.")
# The number of the connection and the salt differ each time.
rest = greeting[end + 1 :]
print("greeting", (greeting[: end + 1] + bytes(12) + rest[12:31] + bytes(12) + rest[43:]).hex())
probe.close()

many = "9" * 35 + "." + "9" * 30
COLUMNS = """tiny tinyint, utiny tinyint unsigned, small smallint, medium mediumint, `int` int,
uint int unsigned, big bigint, ubig bigint unsigned, filled int(8) unsigned zerofill,
`float` float, `double` double, `decimal` decimal(65,30), `date` date, `datetime` datetime(6),
`timestamp` timestamp null, `time` time(6), `year` year, `bit` bit(10), `char` varchar(100),
`blob` blob, `enum` enum('one','two'), ffilled float(10,3) unsigned zerofill,
dfilled decimal(10,3) unsigned zerofill, `set` set('a','b'), `binary` binary(3),
`long` longtext, c char(5) not null default 'x', primary key (c)"""
ROWS = [
    f"""-128, 0, -32768, -8388608, -2147483648, 0, -9223372036854775808, 0, 7, -1.25,
    -1.7976931348623157e308, -{many}, '0000-00-00', '0000-00-00', '1970-01-01 00:00:01',
    '-838:59:59', 0, 0, '', 0x00ff01, 'one', 1.5, 2.25, 'a,b', 'a', 'x', 'a'""",
    f"""127, 255, 32767, 8388607, 2147483647, 4294967295, 9223372036854775807,
    18446744073709551615, 123456789, 0.1, 5e-324, {many}, '9999-12-31',
    '9999-12-31 23:59:59.999999', '2038-01-19 03:14:07', '26:00:00.000001', 2155, 0x3ff,
    'Grüße, 世界 🦀', 0x0a, 'two', 0, 0, '', '', '', 'b'""",
    "null, " * 26 + "'c'",
]
setup = Connection()
for statement in (
    "set names utf8mb4, sql_mode = '', time_zone = '+00:00'",
    "drop table if exists types, many",
    f"create table types({COLUMNS}) charset utf8mb4 collate utf8mb4_unicode_ci",
    *(f"insert into types values ({row})" for row in ROWS),
    "create table many(id int primary key auto_increment, a int default 7, s varchar(5))",
):
    setup.ask(QUERY, statement)
NAMES = ("set names utf8mb4 collate utf8mb4_unicode_ci", "set time_zone = '+00:00'")

def mysql():
    c = Connection("commands")
    c.ask(PING)
    c.ask(DB, "test")
    c.ask(DB, "nothing")
    c.ask(DB)
    c.ask(RESET)
    c.ask(RESET, "more")
    note("SET_OPTION: on, off, unknown, short")
    for data in (b"\0\0", b"\1\0", b"\2\0", b"\0"):
        c.ask(OPTION, data)
    note("commands that there are not, and a packet without one")
    for kind in (0, 5, 15, 29, 0xEF):
        c.ask(kind)
    c.show(">", 0, b"")
    c.write(0, b"")
    c.take()
    note("the table of FIELD_LIST has no end")
    c.ask(FIELDS, "types")
    note("statements that there are not, and short packets")
    for kind, data in ((EXECUTE, execute(9)), (FETCH, number(9) + number(1)), (RESET_STATEMENT, number(9))):
        c.ask(kind, data)
    c.ask(CLOSE, number(9))
    c.ask(LONG, number(9) + b"\0\0x")
    c.ask(RESET_STATEMENT, b"\1\0")

    c = Connection("a packet with a wrong number")
    c.ask(PING, number=1)
    c = Connection("a change of the user that is cut")
    c.ask(USER_CHANGE, "lean\0\0")

    for title, eof in (("with EOF", 0), ("without EOF", NO_EOF)):
        c = Connection(f"values {title}", BASE | LONG_PASSWORD | eof, before=NAMES)
        c.ask(QUERY, "select * from types")
        c.ask(PREPARE, "select * from types")
        c.ask(EXECUTE, execute(1))
        note("several results")
        c.ask(OPTION, b"\0\0")
        c.ask(QUERY, "set @a = 1; select 1; set @a = 2; select * from nothing; set @a = 3")
        c = Connection(f"cursors {title}", BASE | LONG_PASSWORD | eof, before=NAMES)
        c.ask(PREPARE, "select tiny, small from types")
        for fetches in ((2, 1, 1, 1), (5, 1), (3, 1), (0, 1)):
            note(f"three rows, taken as {fetches}")
            c.ask(EXECUTE, execute(1, 1))
            for n in fetches:
                c.ask(FETCH, number(1) + number(n))
        c.ask(RESET_STATEMENT, number(1))
        c.ask(FETCH, number(1) + number(1))
        note("without rows")
        c.ask(PREPARE, "select tiny, small from types where false")
        c.ask(EXECUTE, execute(2, 1))
        c.ask(FETCH, number(2) + number(1))
        c.ask(FETCH, number(2) + number(1))

    c = Connection("wrong parameters")
    c.ask(PREPARE, "do ?")
    note("without types")
    c.ask(EXECUTE, execute(1, 0, b"\0\0"))
    c.ask(EXECUTE, execute(1))
    for what, type, value in (
        ("a date with month 13", 10, b"\4\xea\7\x0d\1"),
        ("a date with 7 bytes", 10, b"\7\xea\7\1\1\0\0\0"),
        ("a moment with second 60", 12, b"\7\xea\7\1\1\0\0\x3c"),
        ("a time with minute 60", 11, b"\x08\0\0\0\0\0\0\x3c\0"),
        ("the longest time", 11, b"\x08\1\x22\0\0\0\x16\x3b\x3b"),
        ("a longer time", 11, b"\x0c\1\x22\0\0\0\x16\x3b\x3b\1\0\0\0"),
    ):
        note(what)
        c.ask(EXECUTE, execute(1, 0, b"\0\1" + bytes([type, 0]) + value))

    c = Connection("attributes", USUAL | ATTRIBUTES)
    note("none, two sets")
    c.ask(QUERY, b"\0\1do 1")
    c.ask(QUERY, b"\0\2do 1")
    c.ask(PREPARE, "do ?")
    note("fewer values than parameters")
    c.ask(EXECUTE, execute(1, 8, b"\0"))
    tracks = (
        "set session_track_state_change = 1",
        "set session_track_transaction_info = 'CHARACTERISTICS'",
    )
    c = Connection("session tracking", USUAL | TRACK, before=tracks)
    c.ask(DB, "test")
    c.ask(QUERY, "set autocommit = 0")
    c.ask(QUERY, "set autocommit = 1")
    c.ask(QUERY, "start transaction read only")
    c.ask(QUERY, "commit")


    c = Connection("files", USUAL | LOCAL)
    note("the file, an empty packet at its end")
    c.ask(QUERY, "load data local infile 'name' into table many (a)")
    c.answer(2, b"1\n2\n")
    c.answer(3, b"3\n")
    c.answer(4, b"")


def mariadb():
    M = USUAL & ~LONG_PASSWORD
    c = Connection("known columns", M, CACHE, before=NAMES)
    for _ in range(2):
        c.ask(QUERY, "select tiny, small from types")
    c.ask(PREPARE, "select tiny, small from types")
    for _ in range(2):
        c.ask(EXECUTE, execute(1))
    note("a cursor")
    c.ask(EXECUTE, execute(1, 1))
    c = Connection("known columns with EOF", M & ~NO_EOF, CACHE, before=NAMES)
    c.ask(PREPARE, "select tiny, small from types")
    c.ask(EXECUTE, execute(1))
    c = Connection("the latest statement", M)
    latest = 0xFFFFFFFF
    c.ask(EXECUTE, execute(latest))
    c.ask(PREPARE, "do 1")
    c.ask(EXECUTE, execute(latest))
    c.ask(CLOSE, number(latest))
    c.ask(EXECUTE, execute(latest))
    c = Connection("bulk operations", M, BULK | CACHE | UNIT)
    c.ask(PREPARE, "insert into many(a, s) values (?, ?)")
    types, sets = b"\3\0\xfe\0", b"\0\1\0\0\0\0\2hi" + b"\0\2\0\0\0\1" + b"\2\3"
    note("with types, without them, and with a result for each")
    c.ask(MANY, number(1) + b"\x80\0" + types + sets)
    c.ask(MANY, number(1) + b"\0\0" + sets)
    for _ in range(2):
        c.ask(MANY, number(1) + b"\xc0\0" + types + sets)
    note("no sets, a wrong indicator, other flags, a short packet")
    c.ask(MANY, number(1) + b"\x80\0" + types)
    c.ask(MANY, number(1) + b"\x80\0" + types + b"\x09\1\0\0\0")
    c.ask(MANY, number(1) + b"\x81\0" + types + sets)
    c.ask(MANY, number(9) + b"\x80\0" + types + sets)
    c.ask(PREPARE, "do 1")
    c.ask(MANY, number(2) + b"\x80\0")



def binary_log(name):
    for checksum in ("CRC32", "NONE"):
        c = Connection(f"a binary log with the checksum {checksum}")
        c.ask(QUERY, f"set @source_binlog_checksum = '{checksum}'")
        # From the beginning, without waiting for more.
        c.ask(DUMP, struct.pack("<IHI", 4, 1, 0) + name.encode())


mariadb() if is_mariadb else mysql()
if len(sys.argv) > 3:
    binary_log(sys.argv[3])
