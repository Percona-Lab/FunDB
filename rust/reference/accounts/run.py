#!/usr/bin/env python3
"""Runs the lines of `cases` and prints what a server says to each, so that the output for FunDB can
be compared with that for MySQL or MariaDB. Each line has its own connection: of the account in
brackets, or of root.

    run.py PORT [ROOT] < cases      the password of ROOT is in the environment, MYSQL_PWD
"""
import os
import subprocess
import sys

port, root = sys.argv[1], (sys.argv[2:] or ["root"])[0]
for line in sys.stdin:
    line = line.strip()
    if not line or line.startswith("#"):
        print(line)
        continue
    user, statement, env = root, line, dict(os.environ)
    if line.startswith("["):
        who, statement = line[1:].split("] ", 1)
        user, _, env["MYSQL_PWD"] = who.partition(":")
    args = ["mysql", "--no-defaults", "-h127.0.0.1", f"-P{port}", f"-u{user}", "--force", "-NB", "--connect-expired-password"]
    args += ["--get-server-public-key", "--show-warnings", "-e", statement]
    p = subprocess.run(args, env=env, capture_output=True, text=True, errors="replace")
    print(">", line)
    for out in (p.stdout + p.stderr).splitlines():
        if "Using a password" not in out:
            print("   ", out.replace(" at line 1", ""))
