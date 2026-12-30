#!/usr/bin/env python3
"""Cross-shard query correctness (MySQL port of the PG study's chq.py): the 22 CH-benCHmark analytic queries + 12 targeted
cross-shard queries, run through one system and compared with the ground truth (same data, one unsharded MySQL).

  chq_my.py run LABEL HOST:PORT:DB [--timeout SEC] [--only q1,q2] [--kill HOST:PORT,...] [--init "SQL;"]
      runs every query once with the mysql client; writes /root/results-ch/LABEL/{qN.out,qN.err,result.json}
      LABEL "truth" is the reference (its sorted, normalized rows are kept as qN.sorted)
      --kill: after a client timeout, KILL the leftover statements of the benchmark users on these MySQL servers
      --init: session statements sent before the query (e.g. Vitess "set workload='olap';")
  chq_my.py report    summary over every LABEL -> /root/results-ch/summary.json
  chq_my.py reanalyse LABEL...

Verdicts: correct | WRONG (rows missing or extra) | precision (rows match only when numbers are rounded to 4 significant
digits) | WRONG-ORDER (right rows, ORDER BY violated) | error | timeout.
Numbers compare at 10 significant digits, text is right-trimmed; rows compare as multisets.
"""
import json, os, re, subprocess, sys, time
from decimal import Decimal, InvalidOperation, Context

BASE = "/root/results/chq"
Q = json.load(open("/root/ch_queries.json"))
PW = open("/root/.pw").read().strip()
ORDER = {  # ORDER BY keys as (output column index, descending)
    "q1": [(0, 0)], "q2": [(2, 0), (1, 0), (3, 0)], "q3": [(3, 1), (4, 0)], "q4": [(0, 0)], "q7": [(0, 0), (1, 0), (2, 0)],
    "q8": [(0, 0)], "q9": [(0, 0), (1, 1)], "q10": [(2, 1)], "q11": [(1, 1)], "q12": [(0, 0)], "q13": [(1, 1), (0, 1)],
    "q15": [(0, 0)], "q16": [(3, 1)], "q18": [(4, 1), (2, 0)], "q20": [(0, 0)], "q21": [(1, 1), (0, 0)], "q22": [(0, 0)],
    "x4": [(1, 1), (0, 0)], "x6": [(3, 1), (1, 0), (2, 0), (0, 0)], "x7": [(1, 1), (0, 0)], "x8": [(2, 0)], "x9": [(0, 0), (1, 0)], "x10": [(0, 0)],
}
NUM = re.compile(r"^-?\d+(\.\d+)?([eE][-+]?\d+)?$")
TS = re.compile(r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)(\.\d+)?$")
SEP = "\t"


def norm(field, prec=10):
    f = field.rstrip()
    m = TS.match(f)
    if m:
        frac = (m.group(2) or "").rstrip("0").rstrip(".")
        return m.group(1) + frac
    if NUM.match(f):
        try:
            d = Context(prec=prec).plus(Decimal(f)).normalize()
            return format(d, "f") if d == d.to_integral() or abs(d.adjusted()) < 12 else str(d)
        except InvalidOperation:
            pass
    return f


def key(v):
    return (0, Decimal(v), "") if NUM.match(v) else (1, Decimal(0), v.lower())


def sh(cmd):
    return subprocess.run(cmd, shell=True, capture_output=True, text=True)


def kill_left(kill):
    for hp in kill:
        h, port = hp.split(":")
        ids = sh(f"MYSQL_PWD={PW} mysql -h {h} -P {port} -utpcc -NBe \"select id from information_schema.processlist where "
                 f"command='Query' and user in ('tpcc','vt','spider') and time > 5 and info not like '%processlist%'\"").stdout.split()
        for i in ids:
            sh(f"MYSQL_PWD={PW} mysql -h {h} -P {port} -utpcc -e 'KILL {i}'")


def run(label, dsn, timeout, only, kill, init):
    h, port, db = dsn.split(":")
    d = os.path.join(BASE, label); os.makedirs(d, exist_ok=True)
    rf = os.path.join(d, "result.json")
    res = {"label": label, "dsn": dsn, "timeout": timeout, "init": init, "queries": {}}
    if os.path.exists(rf):
        res["queries"] = json.load(open(rf)).get("queries", {})
    env = dict(os.environ, MYSQL_PWD=PW)
    for q in (only or sorted(Q, key=lambda x: (x[0] == "x", int(x[1:])))):
        out, err = os.path.join(d, q + ".out"), os.path.join(d, q + ".err")
        t0 = time.time()
        with open(out, "w") as fo, open(err, "w") as fe:
            p = subprocess.run(["timeout", "-k", "10", str(timeout), "mysql", "-h", h, "-P", port, "-u" + os.environ.get("DBUSER", "tpcc"), "-D", db, "-B", "-N",
                                "--ssl-mode=DISABLED", "-e", (init or "") + Q[q]], stdout=fo, stderr=fe, env=env)
        el = time.time() - t0
        r = {"elapsed_s": round(el, 2), "rc": p.returncode}
        if p.returncode in (124, 137):
            r["status"] = "timeout"
            kill_left(kill)
        elif p.returncode != 0:
            r["status"] = "error"
            r["error"] = open(err).read().strip().splitlines()[-1][:300] if os.path.getsize(err) else f"rc {p.returncode}"
        else:
            r["status"] = "ok"
            r.update(analyse(q, out, d, label))
        res["queries"][q] = r
        print(f"{label} {q}: {r['status']} {r.get('verdict', '')} {el:.1f}s rows={r.get('rows', '-')} {r.get('error', '')[:150]}", flush=True)
        json.dump(res, open(rf, "w"), indent=1)
    return res


def rows_of(path, prec):
    with open(path) as f:
        return [SEP.join(norm(x, prec) for x in line.rstrip("\n").split(SEP)) for line in f]


def multiset_diff(a, b):
    from collections import Counter
    ca, cb = Counter(a), Counter(b)
    return sum((ca - cb).values()), sum((cb - ca).values()), list((ca - cb).elements())[:3], list((cb - ca).elements())[:3]


def analyse(q, out, d, label):
    rows = rows_of(out, 10)
    r = {"rows": len(rows)}
    if q in ORDER and rows:
        bad, prev = 0, None
        for line in rows:
            vals = line.split(SEP)
            k = [key(vals[i]) if i < len(vals) else (2, Decimal(0), "") for i, _ in ORDER[q]]
            if prev is not None:
                for (a, b), (_, desc) in zip(zip(prev, k), ORDER[q]):
                    if a == b:
                        continue
                    if (a > b) != bool(desc):
                        bad += 1
                    break
            prev = k
        r["order_violations"] = bad
    if label == "truth":
        r["verdict"] = "reference"
        return r
    tout = os.path.join(BASE, "truth", q + ".out")
    if not os.path.exists(tout):
        r["verdict"] = "no-truth"
        return r
    truth = rows_of(tout, 10)
    missing, extra, se, sg = multiset_diff(truth, rows)
    r.update({"truth_rows": len(truth), "missing": missing, "extra": extra})
    if missing or extra:
        m4, e4, _, _ = multiset_diff(rows_of(tout, 4), rows_of(out, 4))
        r["verdict"] = "precision" if not (m4 or e4) else "WRONG"
        r["sample_expected"] = [x.replace(SEP, " | ") for x in se]
        r["sample_got"] = [x.replace(SEP, " | ") for x in sg]
    elif r.get("order_violations"):
        r["verdict"] = "WRONG-ORDER"
    else:
        r["verdict"] = "correct"
    return r


def report():
    s = {}
    for label in sorted(os.listdir(BASE)):
        f = os.path.join(BASE, label, "result.json")
        if os.path.exists(f):
            s[label] = json.load(open(f))["queries"]
    json.dump(s, open(os.path.join(BASE, "summary.json"), "w"), indent=1)
    qs = sorted(Q, key=lambda x: (x[0] == "x", int(x[1:])))
    print("query  " + " ".join(l[:14].ljust(14) for l in s))
    for q in qs:
        cells = []
        for l in s:
            r = s[l].get(q, {})
            v = r.get("verdict") or r.get("status", "-")
            cells.append(f"{v[:7]} {r.get('elapsed_s', 0):>6.0f}s".ljust(14))
        print(q.ljust(7) + " ".join(cells))


def reanalyse(label):
    d = os.path.join(BASE, label); rf = os.path.join(d, "result.json"); res = json.load(open(rf))
    for q, r in res["queries"].items():
        if r.get("status") == "ok":
            for k in ("missing", "extra", "sample_expected", "sample_got", "order_violations", "truth_rows"):
                r.pop(k, None)
            r.update(analyse(q, os.path.join(d, q + ".out"), d, label))
            print(label, q, r["verdict"], r.get("rows"), r.get("truth_rows"), r.get("order_violations", ""), flush=True)
    json.dump(res, open(rf, "w"), indent=1)


if __name__ == "__main__":
    a = sys.argv[1:]
    if a[0] == "report":
        report(); sys.exit()
    if a[0] == "reanalyse":
        for l in a[1:]: reanalyse(l)
        sys.exit()
    opt = lambda n, dflt: a[a.index(n) + 1] if n in a else dflt
    run(a[1], a[2], int(opt("--timeout", "900")), [x for x in opt("--only", "").split(",") if x],
        [x for x in opt("--kill", "").split(",") if x], opt("--init", ""))
