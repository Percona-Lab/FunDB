import subprocess,sys,re
lines=[l.rstrip('\n') for l in open('/root/w/ddl-exprs.txt') if l.strip()]
kind=sys.argv[2]
q="CREATE DATABASE IF NOT EXISTS ddl;USE ddl;\n"
for i,e in enumerate(lines):
    d={'default':f"z varchar(200) default ({e})",'check':f"constraint k check ({e})"}[kind]
    q+=f"SELECT '@@{i}';DROP TABLE IF EXISTS e;\nCREATE TABLE e (a int,b int,c int,s varchar(20),d datetime,j json,g point,{d});\nSHOW CREATE TABLE e;\n"
P=open('/root/secret/ref').read().strip()
import os
os.environ['MYSQL_PWD']=P
out=subprocess.run(['docker','exec','-i','-e','MYSQL_PWD',sys.argv[1],'mysql','-uroot','-N','-r','--default-character-set=utf8mb4','--force'],input=q.encode(),stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
t=out.stdout.decode(errors='replace')
for part in t.split('@@')[1:]:
    n,_,rest=part.partition('\n')
    m=re.search(r"DEFAULT \((.*)\)$|CHECK \((.*)\)$",rest,re.M)
    err=re.search(r"ERROR (\d+).*",rest)
    print(lines[int(n)],' => ',(m and (m.group(1) or m.group(2))) or (err and err.group(0)))
