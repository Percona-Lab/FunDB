def sub(p,pairs):
    s=open(p).read()
    for a,b,*n in pairs:
        n=n[0] if n else 1
        assert s.count(a)==n,(p,a,s.count(a))
        s=s.replace(a,b)
    open(p,'w').write(s)
sub('mysql/src/links.rs',[
("let number = first + at.saturating_sub(targets);\n                        self.refreshed(of, &all[at].rules, number, &k.columns)?","self.refreshed(of, &all[at].rules, first + at, &k.columns)?"),
("    /// Finds what foreign keys demand of the rows of some tables, and of all others that change\n    /// because of them. Functions find the first of those as number `first`.","    /// Finds what foreign keys demand of the rows of some tables, and of all others that change\n    /// because of them. Functions find all these from number `first` on."),
])
sub('mysql/src/write.rs',[("self.links.iter().flat_map(|l| &l.tables[l.targets..])","self.links.iter().flat_map(|l| &l.tables)"),
("    /// Adds the tables that can change because of foreign keys.","    /// Adds the tables that can change because of foreign keys, for functions.")])
sub('mysql/src/links.rs',[("            targets,\n            entangled,","            entangled,")])
sub('engine/src/steps/links.rs',[
("    /// How many of them are its own.\n    pub targets: usize,\n",""),
("                let (first, then): (Vec<_>, Vec<_>) = children\n                    .filter(|c| !c.1.is_empty())\n                    .partition(|c| stays(c.0));","""                // MySQL takes them in order, so the error can be one of what an earlier one does.
                let whole = !self.entangled || self.lenient;
                let before = |c: &Child| stays(c) && (whole || c.table == Some(path.table));
                let (first, then): (Vec<_>, Vec<_>) = children
                    .filter(|c| !c.1.is_empty())
                    .partition(|c| before(c.0));"""),
("""                let (txn, batch) = run.changes()?;
                for (old, new) in old.chunks_exact(width).zip(new.chunks_exact(width)) {
                    batch.update(txn, &t.table, old, new).await?;
                }
                for (c, which) in then {
                    let rows = (old, Some(new));
""","""                if let (Some(target), None) = (target, path.before)
                    && target.is_taken(run, (old, new)).await?
                {
                    continue;
                }
                changed += (old.len() / width) as u64;
                let (txn, batch) = run.changes()?;
                let mut done = Ok(());
                for (old, new) in old.chunks_exact(width).zip(new.chunks_exact(width)) {
                    done = batch.update(txn, &t.table, old, new).await;
                    if done.is_err() {
                        break;
                    }
                }
                if let Some(above) = path.before {
                    if done.is_ok() {
                        done = batch.checked(txn).await;
                    }
                    let parent = &self.tables[above.table].table.name;
                    let key = except.map(|k| &t.parents[k].columns[..]);
                    done = done.map_err(|e| clashes(e, t, parent, key.unwrap_or_default(), new));
                }
                done?;
                for (c, which) in then {
                    let rows = (old, Some(new));
                    if stays(c) {
                        let c = [(c, which)].into_iter();
                        self.refuse(run, c, old, width).await?;
                        continue;
                    }
"""),
("                changed += (old.len() / width) as u64;\n                let moved","                let moved"),
("        except: Option<usize>,\n    ) -> Work<'f> {","        except: Option<usize>,\n        target: Option<&'f Target>,\n    ) -> Work<'f> {"),
("self.change(run, &path, chunk.values(), &now, Some(c.key))","self.change(run, &path, chunk.values(), &now, Some(c.key), None)"),
("self.change(run, &path, old, new, None).await,","self.change(run, &path, old, new, None, target).await,"),
("""        n: usize,
        old: &[Value<'_>],
        new: Option<&[Value<'_>]>,
    ) -> Result<Option<u64>> {""","""        n: usize,
        old: &[Value<'_>],
        new: Option<&[Value<'_>]>,
        target: Option<&Target>,
    ) -> Result<Option<u64>> {"""),
("    /// ones. It returns how many were there, and nothing if that is refused with a warning.\n","    /// ones. It returns how many were there, and nothing if that is refused with a warning. A\n    /// `target` tells whether rows are to stay as they are if their key is taken.\n"),
("/// Computes again what depends","""/// The error of a row that cannot follow to another key, as its table has one with that already.
fn clashes(
    e: Failure,
    t: &Linked,
    parent: &str,
    columns: &[usize],
    rows: &[Value<'_>],
) -> Failure {
    let d = match &e {
        Failure::Duplicate(d) if Arc::ptr_eq(&d.table, &t.table) => d,
        _ => return e,
    };
    let def = &t.table.def;
    let (name, key) = match d.index {
        Some(i) => (&def.indexes[i].name[..], &def.indexes[i].columns),
        None => ("PRIMARY", &def.primary_key),
    };
    let is = |row: &&[Value<'_>]| key.iter().zip(&d.values).all(|(&c, v)| row[c] == v.get());
    let mut all = rows.chunks_exact(def.columns.len());
    let first = all.clone().next();
    let mut record = vec![];
    for (i, v) in values_of(all.find(is).or(first).unwrap_or_default(), columns)
        .iter()
        .enumerate()
    {
        if i > 0 {
            record.push(b'-');
        }
        v.write_text(&mut record);
    }
    let text = format!(
        "Foreign key constraint for table '{parent}', record '{}' would lead to a duplicate entry \\
         in table '{}', key '{name}'",
        String::from_utf8_lossy(&record),
        t.table.name
    );
    let why = Raised {
        code: 1761,
        text: text.into(),
    };
    Error::Raised(Box::new(why)).into()
}

/// Computes again what depends"""),
("use crate::chunk::Chunk;\n","use super::change::Target;\nuse crate::chunk::Chunk;\n"),
("use fundb_store::{Access, Mark,","use fundb_store::{Access, Failure, Mark,"),
])
sub('engine/src/steps/insert.rs',[("links.apply(run, 0, old, Some(&new)).await?","links.apply(run, 0, old, Some(&new), None).await?")])
sub('engine/src/steps/change.rs',[
("                    let done = links.apply(run, t.link, &old, Some(&now)).await?;","                    let done = links.apply(run, t.link, &old, Some(&now), None).await?;"),
("""            let new = new.next();
            if let (Some(l), Some(new)) = (&t.leave_out, new)
                && t.is_taken(run, l, (old, new)).await?
            {
                continue;
            }
            let Some(done) = links.apply(run, t.link, old, new).await? else {""","""            let Some(done) = links.apply(run, t.link, old, new.next(), Some(t)).await? else {"""),
("""    async fn is_taken(
        &self,
        run: &mut Run<'_>,
        (access, warn): &(Arc<Access>, Warn),
        (old, new): (&[Value<'_>], &[Value<'_>]),
    ) -> Result<bool> {
""","""    pub(super) async fn is_taken(
        &self,
        run: &mut Run<'_>,
        (old, new): (&[Value<'_>], &[Value<'_>]),
    ) -> Result<bool> {
        let Some((access, warn)) = &self.leave_out else {
            return Ok(false);
        };
"""),
("""                if let Some(l) = &targets[*n].leave_out
                    && targets[*n].is_taken(run, l, (&old, &new)).await?
                {""","""                if targets[*n].is_taken(run, (&old, &new)).await? {"""),
("""                    if let Some(l) = &t.leave_out
                        && t.is_taken(run, l, (old, new)).await?
                    {""","""                    if t.is_taken(run, (old, new)).await? {"""),
("whether a changed row has a key that another row has.","whether a changed row has a key that another row has, if it is to stay as it is then.") if False else ("    /// Whether a changed row has a key that another row has.","    /// Whether a changed row is to stay as it is, for another one has its key."),
])
