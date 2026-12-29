"""compare.py DIR PART...: for each part, how many of the tests that pass on MySQL
pass on FunDB, and to stderr which do not."""
import sys
import xml.etree.ElementTree as tree

folder = sys.argv[1]


def load(part, server):
    out = {}
    try:
        root = tree.parse(f"{folder}/{part}.{server}.xml")
    except (OSError, tree.ParseError) as e:
        print(f"{part} on {server}: {e}", file=sys.stderr)
        return out
    for case in root.iter("testcase"):
        bad = any(child.tag in ("failure", "error") for child in case)
        out[case.get("class", "") + "::" + case.get("name")] = not bad
    return out


for part in sorted(sys.argv[2:]):
    fundb, mysql = load(part, "fundb"), load(part, "mysql")
    wanted = [name for name, ok in mysql.items() if ok]
    good = [name for name in wanted if fundb.get(name)]
    for name in sorted(set(wanted) - set(good)):
        print(f"{part}: only on MySQL: {name}", file=sys.stderr)
    print(f"{part}\t{len(good)}\t{len(wanted)}")
