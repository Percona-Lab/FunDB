"""Results of the regression suite. Each line has a part, a check, how much of the
check was right, out of how much, and perhaps a speed such as "1200 QPS" or "35 ms".

compare.py parse PART LOG                          the output of bench/small.sh as results
compare.py compare [-accept] EXPECTED RESULTS PARTS  what got better or worse
"""
import math
import re
import sys


def parse(part, log):
    group = ""
    for line in open(log, errors="replace"):
        line = line.rstrip("\n")
        if m := re.match(r"((?:h|c|q|ds)[\d._]+) +(.*)", line):
            name, rest = m.groups()
            good = "  same" in rest or rest.endswith("only FunDB")
            speed = re.match(r"([\d.]+ ms)", rest)
            lines.append((name, int(good), 1, speed.group(1) if speed else ""))
        elif m := re.match(r"(.{34}) (ok   |FAILED,?) *(.*)", line):
            name, status, value = m.group(1).strip(), m.group(2), m.group(3)
            # The queries before this line belong to it.
            for q, good, of, speed in lines:
                print(part, f"{name}: {q}", good, of, speed, sep="\t")
            lines.clear()
            speed = value.replace("tpmC: ", "") + (" tpmC" if "tpmC" in value else "")
            print(part, name, int(status.startswith("ok")), 1, speed if re.match(r"[\d.]+ \w+$", speed) else "", sep="\t")


def read(file):
    out = {}
    try:
        for line in open(file):
            f = line.rstrip("\n").split("\t")
            if len(f) >= 4 and not line.startswith("#"):
                out[f[0], f[1]] = (int(f[2]), int(f[3]), f[4] if len(f) > 4 else "")
    except FileNotFoundError:
        pass
    return out


def speed(text):
    m = re.match(r"([\d.]+) (.+)", text)
    if not m or float(m.group(1)) == 0:
        return None
    return float(m.group(1)), m.group(2)


def fewer(good, of, was, was_of):
    """How many right ones are missing among random checks, beyond what chance explains."""
    share = (good + was) / max(of + was_of, 1)
    spread = math.sqrt(share * (1 - share) * (1 / max(of, 1) + 1 / max(was_of, 1)))
    missing = was / max(was_of, 1) - good / max(of, 1)
    return missing * of if good < of and missing > 3 * spread or was == was_of and good < of else 0


def compare(accept, expected_file, results_file, parts):
    expected, now = read(expected_file), read(results_file)
    worse = better = 0
    slower = []
    for key in sorted(set(expected) | set(now)):
        if key[0] not in parts and key[0] != "server":
            continue
        name = f"{key[0]}: {key[1]}"
        if key not in now:
            if key[0] != "server":
                print(f"MISSING  {name}")
                worse += 1
            continue
        good, of, fast = now[key]
        if key not in expected:
            if good < of and key[0] != "mtr":
                print(f"FAILS    {name}, which is new: {good} of {of}")
                worse += 1
            continue
        was, was_of, was_fast = expected[key]
        # A test of MySQL's suite that runs into the time limit ends earlier or
        # later, so the statements that differ count.
        lost = (of - good) - (was_of - was) if key[0] == "mtr" else was - good
        if key[0] == "random":
            lost = fewer(good, of, was, was_of)
        if lost > 0:
            print(f"WORSE    {name}: {good} of {of} right, was {was} of {was_of}")
            worse += 1
        elif lost < 0:
            better += 1
        a, b = speed(fast), speed(was_fast)
        if a and b and a[1] == b[1]:
            ratio = a[0] / b[0] if a[1] == "ms" else b[0] / a[0]
            if ratio > 1.5 and (a[1] != "ms" or a[0] - b[0] > 20):
                slower.append(f"SLOWER   {name}: {fast}, was {was_fast}")
    print("\n".join(slower), end="\n" if slower else "")
    for part in parts:
        rows = [v for k, v in now.items() if k[0] == part]
        print(f"{part:12} {sum(g == o for g, o, _ in rows):5} of {len(rows):5} checks completely right")
    print(f"{worse} worse, {better} better, {len(slower)} much slower")
    if accept:
        expected = {k: v for k, v in expected.items() if k[0] not in parts} | now
        with open(expected_file, "w") as f:
            f.write("# part, check, right, of, speed on the machine it ran on; written by run.sh -accept\n")
            for k in sorted(expected):
                f.write("\t".join([*k, *map(str, expected[k])]).rstrip() + "\n")
    return worse


if sys.argv[1] == "parse":
    lines = []
    parse(sys.argv[2], sys.argv[3])
else:
    args = [a for a in sys.argv[2:] if a != "-accept"]
    sys.exit(1 if compare("-accept" in sys.argv, args[0], args[1], args[2].split(",")) and "-accept" not in sys.argv else 0)
