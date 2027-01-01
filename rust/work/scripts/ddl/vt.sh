#!/bin/bash
# vt.sh FILE [LINES]: what MySQL shows for the views of FILE
cd $(dirname $0); python3 mkv.py < $1 | ./my.sh my97 2>&1 | sed 's/CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`[^`]*` SQL SECURITY DEFINER VIEW `v[0-9]*` AS //; s/\tutf8mb4\tutf8mb4_[a-z0-9_]*$//' | grep -v "ERROR 1146.*'ddlv.v"
