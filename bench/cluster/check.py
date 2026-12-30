#!/usr/bin/env python3
"""TPC-C consistency of a go-tpc database, read one warehouse at a time.
  check.py snapshot OUT HOST PORT DB [WAREHOUSES [PROCESSES]]
  check.py compare BEFORE AFTER
Every query covers one warehouse, so that it also runs within FunDB's 5 seconds and on one Vitess shard."""
import json, os, sys, time
from multiprocessing import Pool
import pymysql

def rows(cur, sql):
    for attempt in range(5):
        try:
            cur.execute(sql); return cur.fetchall()
        except pymysql.err.MySQLError as e:
            err = e; time.sleep(0.5)
    raise err

conn = None
def init(*a):
    global conn
    conn = pymysql.connect(host=a[0], port=int(a[1]), database=a[2], user=os.environ.get('DBUSER', 'tpcc'), password=open('/root/.pw').read().strip(), autocommit=True, read_timeout=300)
    if a[1] == '15306': conn.cursor().execute("SET workload='olap'")  # Vitess otherwise returns 10,000 rows at most

def one(w):
    cur = conn.cursor(); f = lambda x: float(x or 0)
    t, bad = {}, {}
    (wy,), = rows(cur, f'SELECT w_ytd FROM warehouse WHERE w_id={w}')
    d = rows(cur, f'SELECT d_id,d_ytd,d_next_o_id FROM district WHERE d_w_id={w}')
    t['warehouses'] = 1; t['w_ytd'] = f(wy); t['districts'] = len(d)
    t['d_ytd'] = sum(f(x[1]) for x in d); t['d_next_o_id'] = sum(x[2] for x in d)
    bad['c1 w_ytd = sum(d_ytd)'] = int(abs(t['w_ytd'] - t['d_ytd']) > .005)
    for k in ('customers','c_balance','c_ytd_payment','c_payment_cnt','c_delivery_cnt'): t[k] = 0
    for k in ('stock_rows','s_ytd','s_order_cnt','s_remote_cnt'): t[k] = 0
    for i in range(1, 11):
        r, = rows(cur, f'SELECT count(*),sum(c_balance),sum(c_ytd_payment),sum(c_payment_cnt),sum(c_delivery_cnt) FROM customer WHERE c_w_id={w} AND c_d_id={i}')
        for k, v in zip(('customers','c_balance','c_ytd_payment','c_payment_cnt','c_delivery_cnt'), r): t[k] += f(v)
        r, = rows(cur, f'SELECT count(*),sum(s_ytd),sum(s_order_cnt),sum(s_remote_cnt) FROM stock WHERE s_w_id={w} AND s_i_id>{(i-1)*10000} AND s_i_id<={i*10000}')
        for k, v in zip(('stock_rows','s_ytd','s_order_cnt','s_remote_cnt'), r): t[k] += f(v)
    r, = rows(cur, f'SELECT count(*),sum(h_amount) FROM history WHERE h_w_id={w}')
    t['h_count'], t['h_amount'] = f(r[0]), f(r[1])
    for k in ('o_count','o_ol_cnt','o_undelivered','no_count','ol_count','ol_quantity','ol_remote','ol_amount_delivered','ol_undelivered'): t[k] = 0
    for k in ('c2 d_next_o_id-1 = max(o_id)','c2 max(no_o_id) = max(o_id)','c3 new_order without gaps','c4/c6 o_ol_cnt = lines of each order','order lines without order','c7 delivered orders have delivered lines','c5 new_order rows = orders without carrier'): bad[k] = 0
    for did, _, nxt in d:
        o = {x[0]: x[1:] for x in rows(cur, f'SELECT o_id,o_ol_cnt,o_carrier_id FROM orders WHERE o_w_id={w} AND o_d_id={did}')}
        no = {x[0] for x in rows(cur, f'SELECT no_o_id FROM new_order WHERE no_w_id={w} AND no_d_id={did}')}
        ol = {}
        for oid, q, sw, amt, dl in rows(cur, f'SELECT ol_o_id,ol_quantity,ol_supply_w_id,ol_amount,ol_delivery_d IS NULL FROM order_line WHERE ol_w_id={w} AND ol_d_id={did}'):
            x = ol.setdefault(oid, [0, 0]); x[0] += 1; x[1] += dl
            t['ol_quantity'] += q; t['ol_remote'] += sw != w
            if not dl: t['ol_amount_delivered'] += float(amt)
        t['o_count'] += len(o); t['o_ol_cnt'] += sum(x[0] for x in o.values()); t['no_count'] += len(no)
        t['o_undelivered'] += sum(x[1] is None for x in o.values())
        t['ol_count'] += sum(x[0] for x in ol.values()); t['ol_undelivered'] += sum(x[1] for x in ol.values())
        m = max(o)
        bad['c2 d_next_o_id-1 = max(o_id)'] += nxt - 1 != m
        if no: bad['c2 max(no_o_id) = max(o_id)'] += max(no) != m; bad['c3 new_order without gaps'] += max(no) - min(no) + 1 != len(no)
        bad['c4/c6 o_ol_cnt = lines of each order'] += sum(ol.get(k, [0])[0] != x[0] for k, x in o.items())
        bad['order lines without order'] += len(set(ol) - set(o))
        bad['c7 delivered orders have delivered lines'] += sum(ol.get(k, [0, 0])[1] != (x[0] if x[1] is None else 0) for k, x in o.items())
        bad['c5 new_order rows = orders without carrier'] += len({k for k, x in o.items() if x[1] is None} ^ no)
    return t, bad

if sys.argv[1] == 'snapshot':
    out, args = sys.argv[2], sys.argv[3:6]; W = int((sys.argv[6:7] or [200])[0]); t0 = time.time()
    T, B = {}, {}
    with Pool(int((sys.argv[7:8] or [12])[0]), init, args) as p:
        for t, b in p.imap_unordered(one, range(1, W + 1)):
            for k, v in t.items(): T[k] = T.get(k, 0) + v
            for k, v in b.items(): B[k] = B.get(k, 0) + v
    json.dump({'total': T, 'bad': B}, open(out, 'w'), indent=1)
    print(f'{time.time()-t0:.0f}s, violations {sum(B.values())}', {k: v for k, v in B.items() if v})
else:
    b, a = (json.load(open(x)) for x in sys.argv[2:4]); A = a['total']; d = {k: A[k] - b['total'][k] for k in A}
    C = [('w_ytd = history', d['w_ytd'], d['h_amount']), ('d_ytd = history', d['d_ytd'], d['h_amount']),
         ('c_ytd_payment = history', d['c_ytd_payment'], d['h_amount']), ('c_payment_cnt = history rows', d['c_payment_cnt'], d['h_count']),
         ('d_next_o_id = orders', d['d_next_o_id'], d['o_count']), ('order lines = o_ol_cnt', d['ol_count'], d['o_ol_cnt']),
         ('s_order_cnt = order lines', d['s_order_cnt'], d['ol_count']), ('s_ytd = ol_quantity', d['s_ytd'], d['ol_quantity']),
         ('s_remote_cnt = remote lines', d['s_remote_cnt'], d['ol_remote']),
         ('c_delivery_cnt = delivered orders', d['c_delivery_cnt'], d['o_count'] - d['o_undelivered']),
         ('c_balance = delivered amount - payments', d['c_balance'], d['ol_amount_delivered'] - d['h_amount']),
         ('undelivered orders = new_order rows', A['o_undelivered'], A['no_count'])] + \
        [(k + ' unchanged', A[k], b['total'][k]) for k in ('warehouses', 'districts', 'customers', 'stock_rows')]
    bad = [(n, l, r) for n, l, r in C if abs(l - r) > .01] + [(k, v, 0) for k, v in a['bad'].items() if v]
    for x in bad: print('FAIL', x)
    print(f"{len(C) + len(a['bad'])} checks, {len(bad)} failed; +{d['o_count']:.0f} orders, +{d['h_count']:.0f} payments, +{d['ol_remote']:.0f} remote lines")
