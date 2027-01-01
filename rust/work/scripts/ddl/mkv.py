qs=open('/dev/stdin').read().strip().split('\n')
print("drop database if exists ddlv; create database ddlv; use ddlv;")
print("create table t (a int primary key, b varchar(20), c decimal(10,2), d datetime, f double, e int not null, inv int invisible);create table u (a int, x int, b varchar(10));create table w (a int, g int);")
for i,q in enumerate(qs):
    q=q.strip()
    if not q: continue
    n=f"v{i}"
    if q.startswith('!'): print(q[1:]+';'); continue
    if q.startswith('('+'cols'): 
        pass
    if '@@' in q: print(q.replace('@@',n)+';')
    else: print(f"create view {n} as {q};")
    print(f"show create view {n};")
print("drop database ddlv;")
