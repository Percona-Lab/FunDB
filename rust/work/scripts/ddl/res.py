import re
def res(p, picks):
    s=open(p).read(); it=iter(picks)
    def f(m):
        x=next(it); a,b=m.group(1),m.group(2)
        return {'o':a,'t':b,'ot':a+b,'to':b+a}.get(x,x) if x in('o','t','ot','to') else x
    s,n=re.subn(r'<<<<<<< HEAD\n(.*?)=======\n(.*?)>>>>>>> [^\n]*\n',f,s,flags=re.S)
    assert n==len(picks),(p,n)
    open(p,'w').write(s)
res('rust/crates/mysql/src/ddl/run.rs',["""        let c = self.server.db.catalog().await?;
        if let Some(t) = c.table(&schema, &name) {
            may_drop_index(&c, t, &index)?;
        }
        match self.definer().drop_index((&schema, &name), &index).await {
"""])
res('rust/crates/mysql/src/statement.rs',["""        let literals = given.literals as u8;
        let unchecked = !vars.foreign_keys as u8;
        key.push(
            serializable as u8
                | literals << 1
                | (locked as u8) << 2
                | (zoned as u8) << 3
                | unchecked << 4,
        );
"""])
res('rust/crates/store/src/ddl.rs',["use crate::failure::{Failure, Result};\nuse crate::foreign;\n","use crate::txn::Txn;\n",'t',"""            for table in s.tables.keys() {
                let t = d.table((name, table))?;
                d.drop_table(&t)?;
"""])
res('rust/crates/store/src/failure.rs',['t','t'])
res('rust/crates/store/src/lib.rs',['ot'])
res('rust/reference/statements/main.go',["	wrong, made, failed := map[string]int{}, map[string]int{}, map[string]int{}\n","""	if *results != "" {
		var out strings.Builder
		for _, name := range slices.Sorted(maps.Keys(made)) {
			fmt.Fprintf(&out, "%s\\t%d\\t%d\\n", name, same[name], made[name])
		}
		if err := os.WriteFile(*results, []byte(out.String()), 0o644); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
	}
	fmt.Println("same:", same, "of them errors:", failed)
"""])
res('test/regression/run.sh',['t'])
