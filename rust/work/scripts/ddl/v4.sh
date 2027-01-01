#!/bin/bash
cd $(dirname $0); (echo "drop database if exists ddlw; create database ddlw; use ddlw;"; cat $1; echo "drop database ddlw;") | ./my.sh ${2:-my97}
