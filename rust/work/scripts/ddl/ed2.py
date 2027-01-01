def sub(p,pairs):
    s=open(p).read()
    for a,b in pairs:
        assert s.count(a)==1,(p,a,s.count(a))
        s=s.replace(a,b)
    open(p,'w').write(s)
sub('steps/links.rs',[
("c.values.len()","c.members.len()"),
("        ColumnType::SmallInt | ColumnType::Int => v.kind != Kind::Null,\n",""),
("use fundb_store::{Access, Kind, Mark,","use fundb_store::{Access, Mark,"),
("use crate::run::{Node, Run};","use crate::run::{Node, Run, Step};"),
("/// The tables that a cascade has passed.","""/// The rows of a step that are to be changed. They are all read first if the changes become visible
/// for the reads of the statement.
pub(super) struct Source<'p> {
    step: Box<dyn Step + 'p>,
    first: bool,
    read: VecDeque<Chunk>,
}

impl<'p> Source<'p> {
    pub fn new(step: Box<dyn Step + 'p>, links: Option<&Links>) -> Source<'p> {
        Source {
            step,
            first: links.is_some_and(Links::flushes),
            read: VecDeque::new(),
        }
    }

    pub async fn next(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        if !self.first {
            return self.step.next(run).await;
        }
        // At the end there is one without rows, so that the step is not asked again.
        if self.read.is_empty() {
            while let Some(c) = self.step.next(run).await? {
                self.read.push_back(c);
            }
        }
        Ok(self.read.pop_front())
    }
}

/// The tables that a cascade has passed."""),
])
sub('steps/mod.rs',[("mod limit;\n","mod limit;\nmod links;\n"),
("pub use lookup::LookupJoin;","pub use links::{Action, Child, Linked, Links, Parent};\npub use lookup::LookupJoin;")])
sub('run.rs',[("    /// It has had a turn before.\n","    /// How often rows were changed because of foreign keys.\n    pub(crate) cascades: u64,\n    /// It has had a turn before.\n"),
("            turned: false,","            cascades: 0,\n            turned: false,")])
sub('steps/insert.rs',[
("use crate::error::{Raised, Result};","use crate::error::{Error, Raised, Result};\nuse crate::memory::Charge;"),
("use crate::run::{Next, Node, Run, Step};","use crate::run::{Next, Node, Run, Step};\nuse crate::steps::links::{Known, Links, Source};"),
("    pub access: Arc<Access>,\n}","    pub access: Arc<Access>,\n    /// What foreign keys demand. The table is the first one there.\n    pub links: Option<Box<Links>>,\n}"),
("            below: self.below.start(run)?,\n            stored: 0,\n","            below: Source::new(self.below.start(run)?, self.links.as_deref()),\n            stored: 0,\n            known: Known::default(),\n            charge: Charge::new(&run.account),\n"),
("    below: Box<dyn Step + 'p>,","    below: Source<'p>,"),
("    stored: u64,\n}","    stored: u64,\n    /// Rows to which others refer, which were found.\n    known: Known,\n    charge: Charge,\n}"),
("""        let (txn, batch) = run.changes()?;
        if let Clash::Fail = n.clash {
            batch.insert(txn, &n.table, &rows).await?;
""","""        if let Clash::Fail = n.clash {
            let bad = self.lacking(run, &rows).await?;
            let (txn, batch) = run.changes()?;
            if let Some(&(row, why)) = bad.first() {
                // Other errors of the rows before come first.
                if row > 0 {
                    batch.insert(txn, &n.table, &rows[..row * columns]).await?;
                    batch.checked(txn).await?;
                }
                return Err(Error::Raised(Box::new(why.clone())));
            }
            batch.insert(txn, &n.table, &rows).await?;
"""),
("""        for rows in rows.chunks(columns * AHEAD) {
            if rows.len() > columns {""","""        let entangled = n.links.as_ref().is_some_and(|l| l.entangled);
        for rows in rows.chunks(columns * if entangled { 1 } else { AHEAD }) {
            let bad = self.lacking(run, rows).await?;
            let mut bad = bad.into_iter().peekable();
            if rows.len() > columns {"""),
("""            for (row, more) in rows.chunks(columns).zip(&mut more) {
                self.store""","""            for (i, (row, more)) in rows.chunks(columns).zip(&mut more).enumerate() {
                if let Some((_, why)) = bad.next_if(|b| b.0 == i) {
                    if !n.links.as_ref().is_some_and(|l| l.lenient) {
                        return Err(Error::Raised(Box::new(why.clone())));
                    }
                    run.cx.warn(why.code, why.text.clone());
                    self.leave_out(run, row);
                    self.stored += 1;
                    continue;
                }
                self.store"""),
("""    /// Whether a row is the same as""","""    /// The rows that refer to ones that do not exist.
    async fn lacking(
        &mut self,
        run: &mut Run<'_>,
        rows: &[Value<'_>],
    ) -> Result<Vec<(usize, &'p Raised)>> {
        let Some(links) = &self.node.links else {
            return Ok(vec![]);
        };
        let bad = links.lacking(run, rows, &mut self.known).await?;
        self.charge.set(self.known.size())?;
        Ok(bad)
    }

    /// Counts a row that is not added. A warning says why.
    fn leave_out(&self, run: &mut Run<'_>, row: &[Value<'_>]) {
        run.cx.pass(u32::MAX);
        run.counts.duplicates += 1;
        if let Some((c, ..)) = self.node.auto {
            run.numbers.last = Some(row[c as usize].n);
        }
    }

    /// Whether a row is the same as"""),
("impl State<'_> {\n    /// Gives the rows","impl<'p> State<'p> {\n    /// Gives the rows"),
("""                run.cx.pass(u32::MAX);
                run.counts.duplicates += 1;
                if let Some((c, ..)) = n.auto {
                    run.numbers.last = Some(row[c as usize].n);
                }
            }
            Clash::Replace""","""                self.leave_out(run, row);
            }
            Clash::Replace"""),
("if conflicts.len() == 1 && self.is_same(&old, row) {","// Others can refer to it.\n                let links = n.links.as_deref();\n                let links = links.filter(|l| !l.tables[0].children.is_empty());\n                if links.is_none() && conflicts.len() == 1 && self.is_same(&old, row) {"),
("""                    let (txn, batch) = run.changes()?;
                    batch.delete(txn, t, &old)?;
""","""                    if let Some(links) = links {
                        links.apply(run, 0, &old, None).await?;
                    } else {
                        let (txn, batch) = run.changes()?;
                        batch.delete(txn, t, &old)?;
                    }
"""),
("""        let (txn, batch) = run.changes()?;
        batch.update(txn, &self.node.table, old, &new).await?;
        run.counts.updated += 1;
        self.note""","""        if let Some(links) = &self.node.links {
            if links.apply(run, 0, old, Some(&new)).await?.is_none() {
                return Ok(());
            }
        } else {
            let (txn, batch) = run.changes()?;
            batch.update(txn, &self.node.table, old, &new).await?;
        }
        run.counts.updated += 1;
        self.note"""),
])
s=open('steps/links.rs').read()
s=s.replace("""        // At the end there is one without rows, so that the step is not asked again.
        if self.read.is_empty() {
            while let Some(c) = self.step.next(run).await? {
                self.read.push_back(c);
            }
        }
        Ok(self.read.pop_front())""","""        if self.read.is_none() {
            let mut all = VecDeque::new();
            while let Some(c) = self.step.next(run).await? {
                all.push_back(c);
            }
            self.read = Some(all);
        }
        Ok(self.read.as_mut().and_then(VecDeque::pop_front))""").replace("    read: VecDeque<Chunk>,\n","    read: Option<VecDeque<Chunk>>,\n").replace("            read: VecDeque::new(),\n        }\n    }\n\n    pub async","            read: None,\n        }\n    }\n\n    pub async")
open('steps/links.rs','w').write(s)
