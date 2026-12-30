"""phases.py DIR    TPC-C per phase of move.sh: throughput, latency, failures; the slowest 5 seconds; data moved"""
import re, sys
d = sys.argv[1]; m = [(int(a), b.strip()) for a, b in (l.split(" ", 1) for l in open(d + "/marks"))]
iv, er = {}, {}
for l in open(d + "/load"):
    x = re.match(r"(\d+) \[Current\] (\w+) - Takes\(s\): ([\d.]+), Count: (\d+), TPM: ([\d.]+), Sum\(ms\): [\d.]+, Avg\(ms\): ([\d.]+), .*?99th\(ms\): ([\d.]+), 99\.9th\(ms\): ([\d.]+)", l)
    if not x: continue
    t = int(x[1])
    if x[2] == "NEW_ORDER": iv[t] = (float(x[4]) * 60 / 5 , float(x[6]), float(x[7]))
    if x[2].endswith("_ERR"): er[t] = er.get(t, 0) + int(x[4])
    else: er.setdefault(t, 0)
w = [l.rstrip("\n").split("\t") for l in open(d + "/watch") if "error" not in l]
for (a, n), (b, _) in zip(m, m[1:]):
    v = [iv[t] for t in iv if a + 5 <= t <= b]; e = sum(er[t] for t in er if a + 5 <= t <= b)
    if not v: print(f"{n}: {b-a} s"); continue
    fl = [int(x[2]) for x in w if a <= int(x[0]) <= b]; q = [int(x[4]) for x in w if a <= int(x[0]) <= b]
    print(f"{n:9s} {b-a:5d} s  tpmC {sum(x[0] for x in v)/len(v):8.0f}  slowest 5 s {min(x[0] for x in v):7.0f}  avg {sum(x[1] for x in v)/len(v):6.1f} ms  p99 {sorted(x[2] for x in v)[len(v)//2]:6.0f} (worst {max(x[2] for x in v):.0f}) ms  errors {e}  in flight max {max(fl or [0])} MB  storage queue max {max(q or [0])} MB")
print("last:", *w[-1][7:])
