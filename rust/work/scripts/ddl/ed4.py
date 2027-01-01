def sub(p,pairs):
    s=open(p).read()
    for a,b,*n in pairs:
        n=n[0] if n else 1
        assert s.count(a)==n,(p,a,s.count(a))
        s=s.replace(a,b)
    open(p,'w').write(s)
sub('engine/src/steps/links.rs',[
("""        rows: &'f [Value<'f>],
    ) -> Work<'f> {
        Box::pin(async move {
            self.check_depth(path)?;
            let t = &self.tables[path.table];
            let width = t.table.def.columns.len();
            let mut gone = 0;""","""        rows: &'f [Value<'f>],
        instead: Option<&'f [Value<'f>]>,
    ) -> Work<'f> {
        Box::pin(async move {
            self.check_depth(path)?;
            let t = &self.tables[path.table];
            let width = t.table.def.columns.len();
            let mut gone = 0;"""),
("                let children = || t.children.iter().filter(|_| referred);","""                let stays = |c: &Child| instead.is_some_and(|new| same_key(rows, new, &c.parent));
                let children = || t.children.iter().filter(|c| referred && !stays(c));"""),
("    fn remove<'f>(","    /// Removes rows. What refers to one stays if the row that comes `instead` has the same key.\n    fn remove<'f>("),
("self.remove(run, &path, chunk.values())","self.remove(run, &path, chunk.values(), None)"),
("None => self.remove(run, &path, old).await,","None => self.remove(run, &path, old, None).await,"),
("            Err(Stop::Refused(why)) => Err(Error::Raised(Box::new(why))),\n            Err(Stop::Failed(e)) => Err(e),\n        }\n    }\n","""            Err(e) => Err(e.into()),
        }
    }

    /// Removes a row of the first table to which others can refer, for a new one that takes its
    /// place.
    pub(super) async fn give_way(
        &self,
        run: &mut Run<'_>,
        old: &[Value<'_>],
        new: &[Value<'_>],
    ) -> Result<()> {
        let path = Path {
            table: 0,
            before: None,
            read: 0,
        };
        self.remove(run, &path, old, Some(new)).await?;
        Ok(())
    }
"""),
("impl<E: Into<Error>> From<E> for Stop {","""impl From<Stop> for Error {
    fn from(s: Stop) -> Error {
        match s {
            Stop::Refused(why) => Error::Raised(Box::new(why)),
            Stop::Failed(e) => e,
        }
    }
}

impl<E: Into<Error>> From<E> for Stop {"""),
("    pub entangled: bool,\n","    pub entangled: bool,\n    /// What a row does can decide whether the next one finds the row to which it refers.\n    pub in_turn: bool,\n"),
])
sub('engine/src/steps/insert.rs',[
("        let entangled = n.links.as_ref().is_some_and(|l| l.entangled);\n        for rows in rows.chunks(columns * if entangled { 1 } else { AHEAD }) {","        let in_turn = n.links.as_ref().is_some_and(|l| l.in_turn);\n        for rows in rows.chunks(columns * if in_turn { 1 } else { AHEAD }) {"),
("""                // Others can refer to it.
                let links = n.links.as_deref();
                let links = links.filter(|l| !l.tables[0].children.is_empty());
                if links.is_none() && conflicts""","                if conflicts"),
("                    if let Some(links) = links {\n                        links.apply(run, 0, &old, None).await?;","                    if let Some(links) = &n.links {\n                        links.give_way(run, &old, row).await?;"),
("""                let (txn, batch) = run.changes()?;
                batch.insert_new(txn, t, row)?;
                run.counts.inserted += 1;
                run.counts.duplicates""","""                // The rows that have gone can be those to which it refers.
                if let Some(links) = n.links.as_ref().filter(|l| l.in_turn) {
                    let bad = links.lacking(run, row, &mut Known::default()).await?;
                    if let Some((_, why)) = bad.first() {
                        return Err(Error::Raised(Box::new((*why).clone())));
                    }
                }
                let (txn, batch) = run.changes()?;
                batch.insert_new(txn, t, row)?;
                run.counts.inserted += 1;
                run.counts.duplicates"""),
])
sub('mysql/src/links.rs',[
("        let mut entangled = false;\n","        let (mut entangled, mut in_turn) = (false, false);\n"),
("                    parent.access = Some(self.access(to, index, &columns[..1]));\n","                    parent.access = Some(self.access(to, index, &columns[..1]));\n                    in_turn |= does.adds && place(to).is_some();\n"),
("            entangled,\n            lenient,","            entangled,\n            in_turn,\n            lenient,"),
])
