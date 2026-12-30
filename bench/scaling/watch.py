#!/usr/bin/env python3
"""watch.py OUT [SECONDS]   every SECONDS one line about the FoundationDB cluster: time, committed transactions/s, data in flight and queued to
move (MB), largest storage queue (MB) and lag (s), what limits, then per machine stored GB and CPU of the storage processes in % of a core"""
import json, subprocess, sys, time
out, every = open(sys.argv[1], "a", buffering=1), float(sys.argv[2]) if len(sys.argv) > 2 else 5
while True:
    t = time.time()
    try:
        c = json.loads(subprocess.run(["/root/fdb/bin/fdbcli", "-C", "/root/fdb.cluster", "--timeout", "10", "--exec", "status json"], capture_output=True, text=True).stdout)["cluster"]
        m, q, lag = {}, 0, 0
        for p in c["processes"].values():
            z = p["locality"]["zoneid"]
            for r in p["roles"]:
                if r["role"] == "storage":
                    a = m.setdefault(z, [0, [], 0]); a[0] += r["stored_bytes"] / 1e9; a[1].append(round(100 * p["cpu"]["usage_cores"])); a[2] += r["total_queries"]["hz"]
                    q = max(q, (r["input_bytes"]["counter"] - r["durable_bytes"]["counter"]) / 1e6); lag = max(lag, r["data_lag"]["seconds"])
        d = c["data"]["moving_data"]
        print("\t".join(map(str, [round(t), round(c["workload"]["transactions"]["committed"]["hz"]), round(d["in_flight_bytes"] / 1e6), round(d["in_queue_bytes"] / 1e6), round(q), round(lag, 1),
              c["qos"]["performance_limited_by"]["name"], *[f"{z}={v[0]:.1f}GB/{'+'.join(map(str, v[1]))}%/{v[2]:.0f}r" for z, v in sorted(m.items())]])), file=out)
    except Exception as e:
        print(round(t), "error", repr(e)[:80], file=out)
    time.sleep(max(0, every - (time.time() - t)))
