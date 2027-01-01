#!/usr/bin/env python3
"""Makes the tables of system variables from what probe.py has found.

gen.py MODE PROBE.json FACTS.tsv OTHER-MODE-FACTS.tsv > crates/mysql/src/variables/MODE.txt

MODE is mysql97, mysql80 or mariadb. FACTS.tsv has the types and ranges that the server tells by itself, see README.md.
What the rules of crates/mysql/src/variables/table.rs do not explain is listed on stderr.
"""
import json
import re
import sys

mode, probe, facts, other = sys.argv[1:5]
found = json.load(open(probe))


def table(path):
    return {r[0].lower(): r for r in (line.rstrip("\n").split("\t") for line in open(path))}


facts, other = table(facts), table(other)
TYPES = {"Boolean": "flag", "BOOLEAN": "flag", "Integer": "int", "INT": "int", "BIGINT": "int", "BIGINT UNSIGNED": "int",
         "INT UNSIGNED": "int", "Numeric": "float", "DOUBLE": "float", "Enumeration": "enum", "ENUM": "enum", "Set": "set",
         "SET": "set", "FLAGSET": "switches", "String": "text", "VARCHAR": "text"}
# Each of these has rules of its own.
NAMED = re.compile("^(character_set_|collation_|default_collation|lc_|.*storage_engine$|time_zone$)")
NUMBERS = [v for v in found["sort_buffer_size" if "sort_buffer_size" in found else "x"]["set_global"] if re.fullmatch(r"-?\d+", v) and int(v) < 2**64]
# The probe cannot give them all their values.
WORDS = {"gtid_mode": "OFF,OFF_PERMISSIVE,ON_PERMISSIVE,ON", "enforce_gtid_consistency": "OFF,ON,WARN", "resultset_metadata": "NONE,FULL",
         "innodb_doublewrite": "OFF,ON,DETECT_AND_RECOVER,DETECT_ONLY", "internal_tmp_mem_storage_engine": "MEMORY,TempTable"}
# What only tells where the server of the probe is installed.
PLACES = re.compile("^/|^[0-9a-f]{12}(-|$|\\.)|^\\./|\\.pem$|mysqld|localhost")


def warnings(n, r):
    return [w for w in r[1:] if "Truncated incorrect" not in w]


def rounded(x, low, high, step):
    x = max(x, low)
    x = min(x, high)
    return max(low, x - x % step) if low >= 0 else x


def pick(n, v, kind, signed):
    """The range and the step that explain the answers."""
    f = facts.get(n)
    if f and mode == "mysql97":
        low, high = int(f[3] or 0), int(f[4] or 0)
    elif f and mode == "mysql80":
        low, high = int(f[1] or 0), int(f[2] or 0)
    elif f:
        low, high = [d if t in ("NULL", "") else int(float(t)) for t, d in ((f[4], 0), (f[5], 2**64 - 1))]
    if high > 2**53 and high & high - 1 == 0:  # was a float
        high -= 1
    if low > high:  # was negative
        low -= 2**32
    done = v["set_global"] if isinstance(v["set_global"], dict) and len(v["set_global"]) > 5 else v["set_session"]
    if isinstance(done, str) or len(done) < 5:
        return low, high, 1
    got = {int(x): int(done[x][0]) for x in NUMBERS if x in done and isinstance(done[x], list) and re.fullmatch(r"-?\d+", str(done[x][0]))}
    if got and high == 0:
        high = max(got.values())
    best = None
    for step in [1] + [2**i for i in range(1, 25)] + [10, 100, 1000]:
        # A maximum that is no multiple of the step is rounded, too.
        wrong = [x for x, y in got.items() if rounded(x, low, high, step) != y]
        if best is None or len(wrong) < len(best[1]):
            best = step, wrong
        if not wrong:
            break
    if best[1]:
        print(n, "int", low, high, best[0], [(x, done[str(x)]) for x in best[1]][:4], file=sys.stderr)
    return low, high, best[0]


for n, v in sorted(found.items()):
    f = facts.get(n)
    kind = f and len(f) > 5 and TYPES[f[2]] or f and mode == "mysql97" and TYPES[f[2]] or None
    if kind is None and n in other:
        kind = TYPES[other[n][2]]
    both = [v[s] for s in ("global", "session") if not isinstance(v[s], str)]
    if kind is None:
        kind = "flag" if v.get("show_session", v.get("show_global")) in ("ON", "OFF") and both[0][0] == 8 else "int" if both[0][0] == 8 else "float" if both[0][0] == 5 else "text"
    scope = "b" if len(both) == 2 else "g" if not isinstance(v["global"], str) else "s"
    sets = {s: v["set_" + s] for s in ("global", "session")}
    first = {s: x if isinstance(x, str) else x["DEFAULT"] for s, x in sets.items()}
    main = "session" if scope == "s" else "global"
    flags = ""
    if str(first[main]).startswith("E1238"):
        flags += "r"
    if scope == "b" and str(first["session"]).startswith("E1621"):
        flags += "p"
    if any("3637" not in str(x) and x != [] or x == [] for x in v.get("hint", {}).values()) and "3637" not in str(v.get("hint")) and "hint" in v:
        flags += "h"
    if v.get("signed"):
        flags += "n"
    if str(first[main]).startswith("E1230"):
        flags += "d"
    value = first[main][0] if isinstance(first[main], list) else both[0][2]
    done = sets[main] if isinstance(sets[main], dict) else {}
    words = sorted(v.get("words_" + main, v.get("words_session", {})).items(), key=lambda w: int(w[0]))
    args = ""
    if kind == "enum" and (NAMED.match(n) or n == "mysqlx_compression_algorithms"):
        kind = "text"
    if n in WORDS and mode != "mariadb":
        kind, args = "enum", WORDS[n]
    elif kind == "enum" and mode == "mariadb":
        args = f[7]
    elif kind in ("text", "enum") and words and not NAMED.match(n) and not any("," in w for _, w in words):
        kind = "enum"
        args = ",".join(w for x, w in words[:next((i for i, (x, _) in enumerate(words) if int(x) != i), len(words))])
    elif kind == "enum":
        args = f[7] if f and len(f) > 7 else str(value)
    elif kind in ("set", "switches"):
        if "=" in str(value):
            kind, args = "switches", ",".join(p.split("=")[0] for p in str(value).split(",") if p.split("=")[0] != "default")
        elif f and len(f) > 7 and f[7] != "NULL":
            args = f[7]
        else:
            bits = [w for x, w in words if int(x) & int(x) - 1 == 0 and int(x)]
            args = ",".join(dict.fromkeys(bits))
        if f and len(f) > 7 and kind == "switches":
            args = ",".join(x for x in f[7].split(",") if x != "default")
    elif kind == "int":
        args = "%d %d %d" % pick(n, v, kind, False)
    elif kind == "float":
        ends = [done.get(x) for x in ("-1", "18446744073709551615")]
        args = " ".join(str(e[0]) if isinstance(e, list) else "-" for e in ends)
    elif kind == "text":
        null = done.get("NULL")
        args = "null" if isinstance(null, list) and null[0] is None else "empty" if isinstance(null, list) else ""
    if isinstance(value, str) and PLACES.search(value) or n in ("hostname", "version", "version_comment", "server_uuid", "build_id", "version_source_revision"):
        print(n, "has", value, file=sys.stderr)
        value = ""
    note = ""
    ok = [warnings(n, r) for x, r in done.items() if isinstance(r, list) and x not in ("DEFAULT", "back")]
    if ok and all(ok) and len({w[0] for w in ok}) == 1:
        level, code, text = ok[0][0].split(" ", 2)
        note = code + " " + text.replace(n, "@")
    print("\t".join([n, scope + flags, kind, "\\N" if value is None else str(value), args, note]).rstrip("\t"))
