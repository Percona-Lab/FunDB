#!/usr/bin/env python3
"""Asks a server what its system variables are and how SET treats them.

probe.py HOST:PORT USER OUT.json [PASSWORD in MYSQL_PWD]

The server should be one for this purpose: global variables are set to all kinds of values.
"""
import json
import os
import sys
import time

import pymysql

VALUES = """DEFAULT|NULL|'abc'|''|-1|0|1|2|3|4|5|6|7|8|63|64|100|1000|1023|1025|65535|65537|1000000|4294967295|4294967296
9223372036854775807|18446744073709551615|18446744073709551616|1.5|1e1|'1'|' 1'|'1.5'|'ON'|'off'|TRUE|ON|'DEFAULT'|'a,b'""".replace("\n", "|").split("|")

host, port = sys.argv[1].split(":")


def connect():
    for _ in range(600):
        try:
            return pymysql.connect(host=host, port=int(port), user=sys.argv[2], password=os.environ.get("MYSQL_PWD", ""),
                                   autocommit=True, read_timeout=40, charset="utf8mb4", init_command="SET time_zone = 'SYSTEM'")
        except pymysql.err.Error as e:
            time.sleep(0.2)
            last = e
    raise last


class Server:
    def __init__(self):
        self.c = connect()

    def ask(self, sql):
        """Rows, or the text of an error."""
        try:
            with self.c.cursor() as cur:
                cur.execute(sql)
                self.warned = cur._result.warning_count
                self.types = cur.description
                self.flags = cur._result.fields[0].flags if self.types else 0
                return [[v.decode("latin1") if isinstance(v, bytes) else v if v is None or isinstance(v, int) else str(v) for v in r]
                        for r in cur.fetchall()]
        except (pymysql.err.OperationalError, pymysql.err.InterfaceError) as e:
            if e.args[0] in (0, 2006, 2013, 4031):
                self.c = connect()
                return f"E{e.args[0]} gone"
            return f"E{e.args[0]} {e.args[1]}"
        except pymysql.err.Error as e:
            return f"E{e.args[0]} {e.args[1]}" if len(e.args) > 1 else f"E {e}"

    def value(self, name):
        rows = self.ask(f"SELECT {name}")
        if isinstance(rows, str):
            return rows
        self.signed = self.types[0][1] == 8 and not self.flags & 32 and self.types[0][3] > 1
        return [self.types[0][1], self.types[0][3], rows[0][0]] if rows else "no row"


def text(v):
    if v is None:
        return "NULL"
    return str(v) if isinstance(v, int) else "'" + v.replace("\\", "\\\\").replace("'", "''") + "'"


s = Server()
names = {}
for scope in "GLOBAL", "SESSION":
    for n, v in s.ask(f"SHOW {scope} VARIABLES"):
        names.setdefault(n, {})["show_" + scope.lower()] = v
only = os.environ.get("ONLY")
skip = set(os.environ.get("SKIP", "").split())
for i, (n, about) in enumerate(sorted(names.items())):
    if only and n not in only.split() or n in skip:
        continue
    s.c.close()
    s.c = connect()
    q = ".".join(f"`{p}`" for p in n.split(".")) if "." in n else n
    about["plain"] = s.value(f"@@{q}")
    about["signed"] = not isinstance(about["plain"], str) and s.signed
    for scope in "session", "global":
        name = f"@@{scope}.{q}"
        was = about[scope] = s.value(name)
        if isinstance(was, str):
            about["set_" + scope] = s.ask(f"SET {scope} {q} = DEFAULT") or "ok"
            continue
        back = text(was[2])
        done = about["set_" + scope] = {}
        for v in VALUES:
            r = s.ask(f"SET {scope} {q} = {v}")
            if isinstance(r, str):
                done[v] = r
                if r.startswith(("E1238 ", "E1621 ", "E1229 ", "E1228 ")):
                    break
                continue
            notes = s.ask("SHOW WARNINGS") if s.warned else []
            now = s.value(name)
            done[v] = [now if isinstance(now, str) else now[2]] + ([f"{w[0]} {w[1]} {w[2]}" for w in notes] if isinstance(notes, list) else [notes])
            r = s.ask(f"SET {scope} {q} = {back}")
            if isinstance(r, str):
                done["back"] = r
                s.ask(f"SET {scope} {q} = DEFAULT")
        one = done.get("1")
        if isinstance(one, list) and isinstance(one[0], str):  # a word for each number, or for each bit
            more = about["words_" + scope] = {}
            for numbers in range(64), [1 << b for b in range(64)]:
                for v in numbers:
                    r = s.ask(f"SET {scope} {q} = {v}")
                    if isinstance(r, str):
                        if v:
                            break
                        continue
                    now = s.value(name)
                    more[str(v)] = now if isinstance(now, str) else now[2]
            s.ask(f"SET {scope} {q} = {back}")
    if not isinstance(about["session"], str):
        for v in "DEFAULT", "0":
            r = s.ask(f"SELECT /*+ SET_VAR({n} = {v}) */ 1")
            about.setdefault("hint", {})[v] = s.ask("SHOW WARNINGS")
    print(i, n, file=sys.stderr)
    for what in "PERSIST", "PERSIST_ONLY":
        r = s.ask(f"SET {what} {q} = {text(about['global'][2]) if not isinstance(about['global'], str) else 'DEFAULT'}")
        about[what.lower()] = r if isinstance(r, str) else "ok"
    s.ask("RESET PERSIST")
json.dump(names, open(sys.argv[3], "w"), indent=0, sort_keys=True)
