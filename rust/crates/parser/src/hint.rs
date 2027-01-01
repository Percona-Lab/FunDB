//! The parser of optimizer hints. The grammar is hintparser.y of TiDB.

use crate::base::{Arg, Bytes, Error, P, Str, concat, itoa};
use crate::errs;
use crate::lexer::{HintLexer, Lexer};
use crate::tables::{HINT_ACTIONS, HINT_GOTOS, HINT_RULES, HINT_SET_WORDS, HINT_SETS, HINT_STATES};
use crate::{CiStr, HintSetVar, HintTable, HintTimeRange, RestoreCtx, SqlMode, TableOptimizerHint};

/// What a hint has besides tables and indexes.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum HintData {
    #[default]
    None,
    /// MAX_EXECUTION_TIME.
    Uint(u64),
    /// NTH_PLAN and MEMORY_QUOTA.
    Int(i64),
    Bool(bool),
    /// RESOURCE_GROUP.
    Str(Str),
    /// QUERY_TYPE and READ_FROM_STORAGE.
    Name(CiStr),
    SetVar(Box<HintSetVar>),
    TimeRange(Box<HintTimeRange>),
    Leading(P<LeadingList>),
}

/// Types that [`HintData`] can hold.
pub(crate) trait FromHint: Sized {
    fn peek(h: &HintData) -> Option<&Self>;
}

macro_rules! from_hint {
    ($($t:ty, $v:ident;)*) => {
        $(impl FromHint for $t {
            fn peek(h: &HintData) -> Option<&Self> {
                if let HintData::$v(x) = h { Some(x) } else { None }
            }
        })*
    };
}

from_hint! {
    u64, Uint;
    i64, Int;
    bool, Bool;
    Str, Str;
    CiStr, Name;
    HintSetVar, SetVar;
    HintTimeRange, TimeRange;
    P<LeadingList>, Leading;
}

/// The tables of LEADING, which can be in parentheses.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LeadingList {
    pub items: Vec<LeadingItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LeadingItem {
    Table(HintTable),
    List(LeadingList),
}

impl LeadingList {
    /// Writes the list. The name of the query block goes before the first table.
    pub(crate) fn restore_with_qb(
        &self,
        ctx: &mut RestoreCtx,
        name: &CiStr,
        parens: bool,
        _top: bool,
        on_table: bool,
    ) -> Result<(), Error> {
        if self.items.is_empty() {
            return Ok(());
        }
        if parens {
            ctx.write_plain("(");
        }
        let none = CiStr::default();
        let mut name = name;
        for (i, x) in self.items.iter().enumerate() {
            if i > 0 {
                ctx.write_plain(", ");
            }
            match x {
                LeadingItem::Table(t) => {
                    if i == 0 && !name.is_empty() && !on_table {
                        ctx.write_key_word("@");
                        ctx.write_name(name.o());
                        ctx.write_plain(" ");
                        name = &none;
                    }
                    t.restore(ctx);
                }
                LeadingItem::List(l) => {
                    l.restore_with_qb(ctx, name, true, false, on_table)?;
                    name = &none;
                }
            }
        }
        if parens {
            ctx.write_plain(")");
        }
        Ok(())
    }

    /// All tables in order.
    pub fn flatten(&self) -> Vec<HintTable> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<HintTable>) {
        for i in &self.items {
            match i {
                LeadingItem::Table(t) => out.push(t.clone()),
                LeadingItem::List(l) => l.collect(out),
            }
        }
    }
}

/// Most parentheses inside each other in a hint. LEADING is the only hint that can have them.
/// TiDB has the limit of statements, 10000, here too.
const MAX_HINT_DEPTH: usize = 200;

enum V {
    None,
    Word(Str),
    Number(u64),
    Hint(TableOptimizerHint),
    Hints(Vec<TableOptimizerHint>),
    Table(HintTable),
    Names(Vec<CiStr>),
    Leading(LeadingList),
    Item(LeadingItem),
}

struct Run<'a> {
    st: Vec<V>,
    lexer: HintLexer<'a>,
    result: Vec<TableOptimizerHint>,
}

/// Gives the hints in a comment, and errors, which are warnings of the statement.
/// at is the line and the column where the comment begins.
pub(crate) fn parse(
    comment: &[u8],
    mode: SqlMode,
    at: (usize, usize),
) -> (Vec<TableOptimizerHint>, Vec<Error>) {
    let mut lexer = Lexer::new(comment.get(3..).unwrap_or(&[]), mode);
    lexer.in_bang_comment = true;
    lexer.origin = (at.0, at.1 + 3);
    lexer.max_depth = MAX_HINT_DEPTH;
    let mut r = Run {
        st: Vec::new(),
        lexer: HintLexer::new(lexer),
        result: Vec::new(),
    };
    let _ = r.run();
    let l = r.lexer.lexer;
    (r.result, if l.errs.is_empty() { l.warns } else { l.errs })
}

impl Run<'_> {
    /// Gives None after an error.
    fn run(&mut self) -> Option<()> {
        let mut states = vec![0u16];
        let mut state = 0usize;
        loop {
            let (tok, lit, number) = self.lexer.lex();
            loop {
                let s = &HINT_STATES[state];
                let (mark, to) = HINT_ACTIONS[s.base as usize + tok as usize];
                let action = if mark == s.mark {
                    to
                } else if HINT_SETS[s.set as usize * HINT_SET_WORDS + (tok >> 5) as usize]
                    >> (tok & 31)
                    & 1
                    == 1
                {
                    s.default
                } else {
                    0
                };
                if action > 0 {
                    state = action as usize;
                    break;
                }
                if action == 0 {
                    if state != 1 {
                        let e = self.lexer.errorf("", &[]);
                        self.lexer.lexer.errs.push(e);
                        return None;
                    }
                    return Some(());
                }
                let n = -i32::from(action) as usize;
                let rule = &HINT_RULES[n];
                let b = self.st.len() - rule.len as usize;
                states.truncate(states.len() - rule.len as usize);
                if rule.kind == 0 {
                    self.st.truncate(b + 1);
                } else {
                    let v = self.act(n, b)?;
                    self.st.truncate(b);
                    self.st.push(v);
                }
                let top = states[states.len() - 1] as usize;
                state =
                    HINT_GOTOS[HINT_STATES[top].goto_base as usize + rule.lhs as usize] as usize;
                states.push(state as u16);
            }
            states.push(state as u16);
            self.st.push(if tok == crate::tokens::h::HINT_INT_LIT {
                V::Number(number)
            } else {
                V::Word(lit.into_str())
            });
        }
    }

    fn take(&mut self, i: usize) -> V {
        self.st
            .get_mut(i)
            .map_or(V::None, |v| std::mem::replace(v, V::None))
    }

    fn word(&mut self, i: usize) -> Str {
        if let V::Word(s) = self.take(i) {
            s
        } else {
            Str::new()
        }
    }

    fn name(&mut self, i: usize) -> CiStr {
        CiStr::new(self.word(i))
    }

    fn number(&self, i: usize) -> u64 {
        if let Some(V::Number(n)) = self.st.get(i) {
            *n
        } else {
            0
        }
    }

    fn hint(&mut self, i: usize) -> TableOptimizerHint {
        if let V::Hint(h) = self.take(i) {
            h
        } else {
            TableOptimizerHint::default()
        }
    }

    fn hints(&mut self, i: usize) -> Vec<TableOptimizerHint> {
        if let V::Hints(h) = self.take(i) {
            h
        } else {
            Vec::new()
        }
    }

    fn names(&mut self, i: usize) -> Vec<CiStr> {
        if let V::Names(h) = self.take(i) {
            h
        } else {
            Vec::new()
        }
    }

    fn table(&mut self, i: usize) -> HintTable {
        if let V::Table(h) = self.take(i) {
            h
        } else {
            HintTable::default()
        }
    }

    fn item(&mut self, i: usize) -> Option<LeadingItem> {
        if let V::Item(x) = self.take(i) {
            Some(x)
        } else {
            None
        }
    }

    fn named(&mut self, b: usize, qb_name: CiStr, hint_data: HintData) -> V {
        V::Hint(TableOptimizerHint {
            hint_name: self.name(b),
            qb_name,
            hint_data,
            ..Default::default()
        })
    }

    fn warn(&mut self, e: Error) {
        self.lexer.lexer.warns.push(e);
    }

    /// The action of a rule. The numbers are the order of the rules in hintparser.y; the test below counts them.
    fn act(&mut self, rule: usize, b: usize) -> Option<V> {
        Some(match rule {
            // Start: OptimizerHintList
            1 => {
                self.result = self.hints(b);
                V::None
            }
            // OptimizerHintList: TableOptimizerHintOpt
            2 => match self.take(b) {
                V::Hint(h) => V::Hints(vec![h]),
                _ => V::Hints(Vec::new()),
            },
            // OptimizerHintList CommaOpt TableOptimizerHintOpt
            3 => {
                let mut l = self.hints(b);
                if let V::Hint(h) = self.take(b + 2) {
                    l.push(h);
                }
                V::Hints(l)
            }
            // StorageOptimizerHintOpt
            4 => self.take(b),
            5 => {
                let mut l = self.hints(b);
                l.extend(self.hints(b + 2));
                V::Hints(l)
            }
            // Hints that TiDB does not support.
            6..=8 | 11 | 15 | 28..=31 => {
                let name = self.word(b);
                self.warn(
                    errs::ERR_WARN_OPTIMIZER_HINT_UNSUPPORTED_HINT.with(&[Arg::S(name.as_bytes())]),
                );
                V::None
            }
            // name '(' tables or indexes ')'
            9 | 12 | 13 => {
                let mut h = self.hint(b + 2);
                h.hint_name = self.name(b);
                V::Hint(h)
            }
            // LEADING '(' QueryBlockOpt LeadingTableList ')'
            10 => {
                let l = if let V::Leading(l) = self.take(b + 3) {
                    l
                } else {
                    LeadingList::default()
                };
                let tables = l.flatten();
                V::Hint(TableOptimizerHint {
                    hint_name: self.name(b),
                    qb_name: self.name(b + 2),
                    tables,
                    hint_data: HintData::Leading(P::new(l)),
                    ..Default::default()
                })
            }
            // NO_SKIP_SCAN '(' ')' and WRITE_SLOW_LOG
            14 | 26 => self.named(b, CiStr::default(), HintData::None),
            // MAX_EXECUTION_TIME
            16 => {
                let (q, n) = (self.name(b + 2), self.number(b + 3));
                self.named(b, q, HintData::Uint(n))
            }
            // NTH_PLAN
            17 => {
                let (q, n) = (self.name(b + 2), self.number(b + 3));
                self.named(b, q, HintData::Int(n as i64))
            }
            // SET_VAR
            18 => {
                let v = HintSetVar {
                    var_name: self.word(b + 2),
                    value: self.word(b + 4),
                };
                self.named(b, CiStr::default(), HintData::SetVar(Box::new(v)))
            }
            // RESOURCE_GROUP
            19 => {
                let s = self.word(b + 2);
                self.named(b, CiStr::default(), HintData::Str(s))
            }
            // QB_NAME '(' Identifier ')' and hints without arguments
            20 | 25 => {
                let q = self.name(b + 2);
                self.named(b, q, HintData::None)
            }
            // QB_NAME '(' Identifier ',' ViewNameList ')'
            21 => {
                let tables = self.hint(b + 4).tables;
                V::Hint(TableOptimizerHint {
                    hint_name: self.name(b),
                    qb_name: self.name(b + 2),
                    tables,
                    ..Default::default()
                })
            }
            // MEMORY_QUOTA
            22 => {
                let (n, unit) = (self.number(b + 3), self.number(b + 4).max(1));
                if n > i64::MAX as u64 / unit {
                    self.warn(errs::ERR_WARN_MEMORY_QUOTA_OVERFLOW.with(&[Arg::I(i64::MAX)]));
                    return Some(V::None);
                }
                let q = self.name(b + 2);
                self.named(b, q, HintData::Int((n * unit) as i64))
            }
            // TIME_RANGE
            23 => {
                let v = HintTimeRange {
                    from: self.word(b + 2),
                    to: self.word(b + 4),
                };
                self.named(b, CiStr::default(), HintData::TimeRange(Box::new(v)))
            }
            // BooleanHintName '(' QueryBlockOpt HintTrueOrFalse ')'
            24 => {
                let mut h = self.hint(b + 3);
                h.hint_name = self.name(b);
                h.qb_name = self.name(b + 2);
                V::Hint(h)
            }
            // QUERY_TYPE
            27 => {
                let (q, t) = (self.name(b + 2), self.name(b + 3));
                self.named(b, q, HintData::Name(t))
            }
            // READ_FROM_STORAGE '(' QueryBlockOpt HintStorageTypeAndTableList ')'
            32 => {
                let mut l = self.hints(b + 3);
                let (name, qb) = (self.name(b), self.name(b + 2));
                for h in &mut l {
                    h.hint_name = name.clone();
                    h.qb_name = qb.clone();
                }
                V::Hints(l)
            }
            33 => V::Hints(vec![self.hint(b)]),
            34 => {
                let mut l = self.hints(b);
                l.push(self.hint(b + 2));
                V::Hints(l)
            }
            // HintStorageType '[' HintTableList ']'
            35 => {
                let mut h = self.hint(b + 2);
                h.hint_data = HintData::Name(self.name(b));
                V::Hint(h)
            }
            36 => V::Leading(LeadingList {
                items: vec![self.item(b)?],
            }),
            37 => {
                let i = self.item(b + 2)?;
                let mut v = self.take(b);
                if let V::Leading(l) = &mut v {
                    l.items.push(i);
                }
                v
            }
            38 => V::Item(LeadingItem::Table(self.table(b))),
            39 => match self.take(b + 1) {
                V::Leading(l) => V::Item(LeadingItem::List(l)),
                _ => V::None,
            },
            // QueryBlockOpt: empty
            40 => V::Word(Str::new()),
            42 | 44 | 63 => V::None,
            // PARTITION '(' PartitionList ')'
            45 => self.take(b + 2),
            46 => V::Names(vec![self.name(b)]),
            47 => {
                let mut l = self.names(b);
                l.push(self.name(b + 2));
                V::Names(l)
            }
            // HintTableListOpt: QueryBlockOpt
            49 => V::Hint(TableOptimizerHint {
                qb_name: self.name(b),
                ..Default::default()
            }),
            50 => V::Hint(TableOptimizerHint {
                tables: vec![self.table(b + 1)],
                qb_name: self.name(b),
                ..Default::default()
            }),
            51 | 54 => {
                let mut h = self.hint(b);
                h.tables.push(self.table(b + 2));
                V::Hint(h)
            }
            // HintTable: Identifier QueryBlockOpt PartitionListOpt
            52 => V::Table(HintTable {
                table_name: self.name(b),
                qb_name: self.name(b + 1),
                partition_list: self.names(b + 2),
                ..Default::default()
            }),
            53 => V::Table(HintTable {
                db_name: self.name(b),
                table_name: self.name(b + 2),
                qb_name: self.name(b + 3),
                partition_list: self.names(b + 4),
            }),
            55 => V::Hint(TableOptimizerHint {
                tables: vec![self.table(b)],
                ..Default::default()
            }),
            56 => V::Table(HintTable {
                table_name: self.name(b),
                qb_name: self.name(b + 1),
                ..Default::default()
            }),
            57 => V::Table(HintTable {
                qb_name: self.name(b),
                ..Default::default()
            }),
            // QueryBlockOpt HintTable CommaOpt IndexNameListOpt
            58 => {
                let mut h = self.hint(b + 3);
                h.tables = vec![self.table(b + 1)];
                h.qb_name = self.name(b);
                V::Hint(h)
            }
            59 => V::Hint(TableOptimizerHint::default()),
            61 => V::Hint(TableOptimizerHint {
                indexes: vec![self.name(b)],
                ..Default::default()
            }),
            62 => {
                let mut h = self.hint(b);
                h.indexes.push(self.name(b + 2));
                V::Hint(h)
            }
            // Value
            70 => V::Word(itoa(self.number(b))),
            71 => self.take(b + 1),
            72 => V::Word(concat(&[b"-", self.word(b + 1).view()])),
            73 => V::Word(itoa(self.number(b + 1))),
            74 => {
                let n = self.number(b + 1);
                if n > 1 << 63 {
                    let e = self.lexer.errorf("the Signed Value should be at the range of [-9223372036854775808, 9223372036854775807].", &[]);
                    self.lexer.lexer.errs.push(e);
                    return None;
                }
                V::Word(itoa((n as i64).wrapping_neg()))
            }
            75 => V::Number(1 << 20),
            76 => V::Number(1 << 30),
            77 | 78 => V::Hint(TableOptimizerHint {
                hint_data: HintData::Bool(rule == 77),
                ..Default::default()
            }),
            _ => self.take(b),
        })
    }
}
