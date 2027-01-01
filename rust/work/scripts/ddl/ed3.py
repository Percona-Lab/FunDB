def sub(p,pairs):
    s=open(p).read()
    for a,b,*n in pairs:
        n=n[0] if n else 1
        assert s.count(a)==n,(p,a,s.count(a))
        s=s.replace(a,b)
    open(p,'w').write(s)
sub('steps/change.rs',[
("use super::insert::Warn;","use super::insert::Warn;\nuse super::links::{Links, Source};"),
("    pub sets: Option<Vec<u32>>,\n}","    pub sets: Option<Vec<u32>>,\n    /// The number of the table in `Links`, if there are any.\n    pub link: usize,\n}"),
("    async fn apply(&mut self, run: &mut Run<'_>, targets: &[Target]) -> Result<()> {","    async fn apply(\n        &mut self,\n        run: &mut Run<'_>,\n        targets: &[Target],\n        links: Option<&Links>,\n    ) -> Result<()> {\n"),
("""            let mut now = old.clone();
""","""            let (mut now, mut updated) = (old.clone(), 0);
"""),
("""                now = new;
                run.counts.updated += 1;
            }
            if let Some((n, _)) = changes.first().filter(|_| now != old) {
                let (txn, batch) = run.changes()?;
                batch.update(txn, &targets[*n].table, &old, &now).await?;
            }
""","""                now = new;
                updated += 1;
            }
            if let Some((n, _)) = changes.first().filter(|_| now != old) {
                let t = &targets[*n];
                if let Some(links) = links {
                    let done = links.apply(run, t.link, &old, Some(&now)).await?;
                    updated *= done.unwrap_or_default();
                } else {
                    let (txn, batch) = run.changes()?;
                    batch.update(txn, &t.table, &old, &now).await?;
                }
            }
            run.counts.updated += updated;
"""),
("    pub targets: Vec<Target>,\n}","    pub targets: Vec<Target>,\n    /// What foreign keys demand.\n    pub links: Option<Box<Links>>,\n}",2),
("            &self.targets,\n            true,","            (&self.targets, self.links.as_deref()),\n            true,"),
("            &self.targets,\n            false,","            (&self.targets, self.links.as_deref()),\n            false,"),
("struct State<'p> {\n    below: Box<dyn Step + 'p>,\n    targets: &'p [Target],","struct State<'p> {\n    below: Source<'p>,\n    targets: &'p [Target],\n    links: Option<&'p Links>,"),
("        targets: &'p [Target],\n        updates","        (targets, links): (&'p [Target], Option<&'p Links>),\n        updates"),
("            below: below.start(run)?,\n            targets,","            below: Source::new(below.start(run)?, links),\n            targets,\n            links,"),
("""        while let Some(mut chunk) = self.below.next(run).await? {
""","""        while let Some(mut chunk) = self.below.next(run).await? {
            // With foreign keys the rows of each target, as they are and as they are to be.
            let mut linked = vec![(vec![], vec![]); self.links.map_or(0, |_| self.targets.len())];
"""),
("""                    if !self.updates {
                        let (txn""","""                    if !self.updates {
                        if let Some(l) = linked.get_mut(n) {
                            l.0.extend_from_slice(old);
                            continue;
                        }
                        let (txn"""),
("""                        &stamped[..]
                    };
""","""                        &stamped[..]
                    };
                    if let Some(l) = linked.get_mut(n) {
                        l.0.extend_from_slice(old);
                        l.1.extend_from_slice(new);
                        continue;
                    }
"""),
("""            let (txn, batch) = run.changes()?;
            batch.checked(txn).await?;
            let seen""","""            for (n, (old, new)) in linked.iter().enumerate() {
                self.linked(run, n, old, new).await?;
            }
            let (txn, batch) = run.changes()?;
            batch.checked(txn).await?;
            let seen"""),
("            j.apply(run, self.targets).await?;","            j.apply(run, self.targets, self.links).await?;"),
("    async fn rows(&mut self,","""    /// Changes or removes rows of a target and what refers to them.
    async fn linked(
        &self,
        run: &mut Run<'_>,
        n: usize,
        old: &[Value<'_>],
        new: &[Value<'_>],
    ) -> Result<()> {
        let (t, Some(links)) = (&self.targets[n], self.links) else {
            return Ok(());
        };
        let columns = t.table.def.columns.len();
        // Of rows that can be refused one by one the others stay.
        let step = match links.lenient {
            true => columns,
            false => old.len().max(1),
        };
        let mut new = new.chunks(step);
        for old in old.chunks(step) {
            let new = new.next();
            if let (Some(l), Some(new)) = (&t.leave_out, new)
                && t.is_taken(run, l, (old, new)).await?
            {
                continue;
            }
            let Some(done) = links.apply(run, t.link, old, new).await? else {
                continue;
            };
            match self.updates {
                true => run.counts.updated += done,
                // Rows of other tables than the first one count even if they have gone before.
                false if n > 0 => run.counts.deleted += (old.len() / columns) as u64,
                false => run.counts.deleted += done,
            }
        }
        Ok(())
    }

    async fn rows(&mut self,"""),
])
