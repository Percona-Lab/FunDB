#!/bin/bash
# vs.sh SEED COUNT: generated views, with the places where texts differ
cd $(dirname $0); ./st.sh $1 $2 views 1000 > vs.out; tail -3 vs.out | cut -c1-900; python3 - <<E
import re
t=open("vs.out").read().split("\nfundb: ")
for x in t:
    m=re.search(r'line "(.*)", right is "(.*)"',x,re.S)
    if not m: print("##",x[:200],"=>",x.split("\n  ")[-1][:300]); continue
    a,b=m.groups()
    i=next((i for i in range(min(len(a),len(b))) if a[i]!=b[i]),0)
    print("TEXT got:",a[max(0,i-50):i+70]," | right:",b[max(0,i-50):i+70])
E
