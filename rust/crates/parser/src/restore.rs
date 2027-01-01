//! Writing syntax trees as SQL.

use crate::base::{Bytes, Error, Str, contains, deep, replace_all, to_lower, to_upper};
use crate::mysql;
use crate::{
    AnalyzeOptionType, Expr, MaskingPolicyRestrictOps, Op, PriorityEnum, SelectField, TableName,
    TableOption, TableOptionType,
};

/// How SQL is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreFlags(pub u64);

impl RestoreFlags {
    pub const RESTORE_STRING_SINGLE_QUOTES: Self = Self(1);
    pub const RESTORE_STRING_DOUBLE_QUOTES: Self = Self(1 << 1);
    pub const RESTORE_STRING_ESCAPE_BACKSLASH: Self = Self(1 << 2);
    pub const RESTORE_KEY_WORD_UPPERCASE: Self = Self(1 << 3);
    pub const RESTORE_KEY_WORD_LOWERCASE: Self = Self(1 << 4);
    pub const RESTORE_NAME_UPPERCASE: Self = Self(1 << 5);
    pub const RESTORE_NAME_LOWERCASE: Self = Self(1 << 6);
    pub const RESTORE_NAME_DOUBLE_QUOTES: Self = Self(1 << 7);
    pub const RESTORE_NAME_BACK_QUOTES: Self = Self(1 << 8);
    pub const RESTORE_SPACES_AROUND_BINARY_OPERATION: Self = Self(1 << 9);
    pub const RESTORE_BRACKET_AROUND_BINARY_OPERATION: Self = Self(1 << 10);
    pub const RESTORE_STRING_WITHOUT_CHARSET: Self = Self(1 << 11);
    pub const RESTORE_STRING_WITHOUT_DEFAULT_CHARSET: Self = Self(1 << 12);
    pub const RESTORE_TIDB_SPECIAL_COMMENT: Self = Self(1 << 13);
    pub const SKIP_PLACEMENT_RULE_FOR_RESTORE: Self = Self(1 << 14);
    pub const RESTORE_WITH_TTL_ENABLE_OFF: Self = Self(1 << 15);
    pub const RESTORE_WITHOUT_SCHEMA_NAME: Self = Self(1 << 16);
    pub const RESTORE_WITHOUT_TABLE_NAME: Self = Self(1 << 17);
    pub const RESTORE_BRACKET_AROUND_BETWEEN_EXPR: Self = Self(1 << 19);
    pub const RESTORE_SKIP_REDUNDANT_PARENTHESES: Self = Self(1 << 20);
    pub const RESTORE_FOR_EXPRESSION_KEY: Self = Self(1 << 21);

    /// Strings in single quotes, key words in upper case, names in back quotes.
    pub const DEFAULT: Self = Self(1 | 1 << 3 | 1 << 8);

    pub fn has(self, f: Self) -> bool {
        self.0 & f.0 != 0
    }

    pub(crate) fn without(self, f: Self) -> Self {
        Self(self.0 & !f.0)
    }

    pub(crate) fn has_without_schema_name_flag(self) -> bool {
        self.has(Self::RESTORE_WITHOUT_SCHEMA_NAME)
    }

    pub(crate) fn has_without_table_name_flag(self) -> bool {
        self.has(Self::RESTORE_WITHOUT_TABLE_NAME)
    }

    pub(crate) fn has_restore_bracket_around_binary_operation(self) -> bool {
        self.has(Self::RESTORE_BRACKET_AROUND_BINARY_OPERATION)
    }

    pub(crate) fn has_restore_bracket_around_between_expr(self) -> bool {
        self.has(Self::RESTORE_BRACKET_AROUND_BETWEEN_EXPR)
    }

    pub(crate) fn has_restore_skip_redundant_parentheses(self) -> bool {
        self.has(Self::RESTORE_SKIP_REDUNDANT_PARENTHESES)
    }

    pub(crate) fn has_tidb_special_comment_flag(self) -> bool {
        self.has(Self::RESTORE_TIDB_SPECIAL_COMMENT)
    }

    pub(crate) fn has_skip_placement_rule_for_restore_flag(self) -> bool {
        self.has(Self::SKIP_PLACEMENT_RULE_FOR_RESTORE)
    }

    pub(crate) fn has_restore_with_ttl_enable_off(self) -> bool {
        self.has(Self::RESTORE_WITH_TTL_ENABLE_OFF)
    }

    pub(crate) fn has_restore_for_expression_key(self) -> bool {
        self.has(Self::RESTORE_FOR_EXPRESSION_KEY)
    }
}

impl std::ops::BitOr for RestoreFlags {
    type Output = Self;
    fn bitor(self, x: Self) -> Self {
        Self(self.0 | x.0)
    }
}

impl std::ops::BitOrAssign for RestoreFlags {
    fn bitor_assign(&mut self, x: Self) {
        self.0 |= x.0;
    }
}

impl std::ops::BitAndAssign for RestoreFlags {
    fn bitand_assign(&mut self, x: Self) {
        self.0 &= x.0;
    }
}

/// Where SQL is written to, and what is known on the way.
#[derive(Debug, Clone)]
pub struct RestoreCtx {
    pub flags: RestoreFlags,
    pub out: Vec<u8>,
    /// A database that is left out before names of tables.
    pub default_db: Str,
    pub(crate) parent: (u8, Side),
    pub(crate) in_unary: bool,
    pub(crate) cte_names: Vec<Str>,
}

/// The side of an operator that an expression is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    None,
    Left,
    Right,
}

impl RestoreCtx {
    pub fn new(flags: RestoreFlags) -> Self {
        Self {
            flags,
            out: Vec::new(),
            default_db: Str::new(),
            parent: (0, Side::None),
            in_unary: false,
            cte_names: Vec::new(),
        }
    }

    /// What was written, as text.
    pub fn into_string(self) -> String {
        String::from_utf8(self.out)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    }

    pub(crate) fn write_key_word(&mut self, s: impl Bytes) {
        let s = s.view();
        if self.flags.has(RestoreFlags::RESTORE_KEY_WORD_UPPERCASE) {
            self.changed(s, |s| to_upper(s), |c| c.to_ascii_uppercase());
        } else if self.flags.has(RestoreFlags::RESTORE_KEY_WORD_LOWERCASE) {
            self.changed(s, |s| to_lower(s), |c| c.to_ascii_lowercase());
        } else {
            self.out.extend_from_slice(s);
        }
    }

    fn changed(&mut self, s: &[u8], all: impl Fn(&[u8]) -> Str, one: impl Fn(&u8) -> u8) {
        if s.is_ascii() {
            self.out.extend(s.iter().map(one));
        } else {
            self.out.extend_from_slice(all(s).as_bytes());
        }
    }

    pub(crate) fn write_plain(&mut self, s: impl Bytes) {
        self.out.extend_from_slice(s.view());
    }

    pub(crate) fn write_string(&mut self, s: impl Bytes) {
        let quote = if self.flags.has(RestoreFlags::RESTORE_STRING_SINGLE_QUOTES) {
            Some(b'\'')
        } else if self.flags.has(RestoreFlags::RESTORE_STRING_DOUBLE_QUOTES) {
            Some(b'"')
        } else {
            None
        };
        let escape = self
            .flags
            .has(RestoreFlags::RESTORE_STRING_ESCAPE_BACKSLASH);
        self.out.extend(quote);
        for &c in s.view() {
            if Some(c) == quote || c == b'\\' && escape {
                self.out.push(c);
            }
            self.out.push(c);
        }
        self.out.extend(quote);
    }

    pub(crate) fn write_name(&mut self, s: impl Bytes) {
        let s = if self.flags.has(RestoreFlags::RESTORE_NAME_UPPERCASE) {
            to_upper(s)
        } else if self.flags.has(RestoreFlags::RESTORE_NAME_LOWERCASE) {
            to_lower(s)
        } else {
            Str::new_from(s)
        };
        let q = if self.flags.has(RestoreFlags::RESTORE_NAME_DOUBLE_QUOTES) {
            b'"'
        } else if self.flags.has(RestoreFlags::RESTORE_NAME_BACK_QUOTES) {
            b'`'
        } else {
            self.out.extend_from_slice(s.as_bytes());
            return;
        };
        self.out.push(q);
        self.out
            .extend_from_slice(&replace_all(s.as_bytes(), q, &[q, q]));
        self.out.push(q);
    }

    pub(crate) fn write_with_special_comments(
        &mut self,
        feature: impl Bytes,
        f: impl FnOnce(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if !self.flags.has_tidb_special_comment_flag() {
            return f(self);
        }
        self.write_plain("/*T!");
        if !feature.view().is_empty() {
            self.write_plain("[");
            self.write_plain(feature);
            self.write_plain("]");
        }
        self.write_plain(" ");
        f(self)?;
        self.write_plain(" */");
        Ok(())
    }

    pub(crate) fn write_key_word_with_special_comments(
        &mut self,
        feature: impl Bytes,
        s: impl Bytes,
    ) {
        let _ = self.write_with_special_comments(feature, |ctx| {
            ctx.write_key_word(s);
            Ok(())
        });
    }

    pub(crate) fn is_cte_table_name(&self, s: impl Bytes) -> bool {
        self.cte_names.iter().any(|n| n.as_bytes() == s.view())
    }

    pub(crate) fn record_cte_name(&mut self, s: impl Bytes) {
        self.cte_names.push(Str::new_from(s));
    }
}

/// Operators of restoring only: BETWEEN, COLLATE and MEMBER OF.
pub(crate) const BETWEEN: u8 = 255;
pub(crate) const COLLATE: u8 = 254;
pub(crate) const MEMBER_OF: u8 = 253;

impl Op {
    fn entry(self) -> (&'static str, &'static str, bool) {
        mysql::OPS
            .iter()
            .find(|x| x.0 == self as u8)
            .map_or(("", "", false), |x| (x.1, x.2, x.3))
    }

    /// The name of the operator, such as plus.
    pub fn name(self) -> &'static str {
        self.entry().0
    }

    /// How the operator is written.
    pub fn literal(self) -> &'static str {
        self.entry().1
    }

    pub fn is_keyword(self) -> bool {
        self.entry().2
    }

    pub(crate) fn restore(self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.is_keyword() {
            ctx.write_key_word(self.literal());
        } else {
            ctx.write_plain(self.literal());
        }
        Ok(())
    }
}

pub(crate) fn restore_op(ctx: &mut RestoreCtx, op: Op) -> Result<(), Error> {
    let space = ctx
        .flags
        .has(RestoreFlags::RESTORE_SPACES_AROUND_BINARY_OPERATION)
        || op.is_keyword();
    if space {
        ctx.write_plain(" ");
    }
    op.restore(ctx)?;
    if space {
        ctx.write_plain(" ");
    }
    Ok(())
}

pub(crate) fn restore_under(
    ctx: &mut RestoreCtx,
    e: &Expr,
    op: u8,
    side: Side,
) -> Result<(), Error> {
    let old = ctx.parent;
    ctx.parent = (op, side);
    let r = e.restore(ctx);
    ctx.parent = old;
    r
}

pub(crate) fn restore_expr_with_unary_op_parent(
    ctx: &mut RestoreCtx,
    e: &Expr,
) -> Result<(), Error> {
    let old = std::mem::replace(&mut ctx.in_unary, true);
    let r = e.restore(ctx);
    ctx.in_unary = old;
    r
}

pub(crate) fn restore_with_reset_parent_context(
    ctx: &mut RestoreCtx,
    f: impl FnOnce(&mut RestoreCtx) -> Result<(), Error>,
) -> Result<(), Error> {
    let old = (ctx.in_unary, ctx.parent);
    (ctx.in_unary, ctx.parent) = (false, (0, Side::None));
    let r = deep(|| f(ctx));
    (ctx.in_unary, ctx.parent) = old;
    r
}

/// Whether parentheses around an expression change nothing. When in doubt they stay.
pub(crate) fn can_restore_without_parentheses(ctx: &RestoreCtx, e: &Expr) -> bool {
    let (parent, side) = ctx.parent;
    if ctx.in_unary || parent != 0 && matches!(e, Expr::UnaryOperation(_)) {
        return false;
    }
    let child = match e {
        Expr::BinaryOperation(x) => x.op as u8,
        Expr::Between(_) => BETWEEN,
        Expr::CompareSubquery(x) => x.op as u8,
        Expr::IsNull(_) => Op::IsNull as u8,
        Expr::IsTruth(x) => {
            (if x.true_ > 0 {
                Op::IsTruth
            } else {
                Op::IsFalsity
            }) as u8
        }
        Expr::PatternIn(_) => Op::In as u8,
        Expr::PatternLikeOrIlike(_) => Op::Like as u8,
        Expr::PatternRegexp(_) => Op::Regexp as u8,
        Expr::SetCollation(_) => COLLATE,
        Expr::FuncCall(x) if x.fn_name.l() == "json_memberof" => MEMBER_OF,
        _ => return true,
    };
    if parent == 0 {
        return true;
    }
    let (p, c) = (precedence(parent), precedence(child));
    if p == 0 || c == 0 {
        return false;
    }
    let associative = || {
        parent == child
            && [Op::LogicAnd, Op::LogicOr, Op::And, Op::Or, Op::Xor]
                .iter()
                .any(|&o| o as u8 == parent)
    };
    c > p || c == p && (side == Side::Left || associative())
}

/// How strong an operator binds, 0 when it is not known.
fn precedence(op: u8) -> u8 {
    const TABLE: &[(Op, u8)] = &[
        (Op::LogicOr, 1),
        (Op::LogicXor, 2),
        (Op::LogicAnd, 3),
        (Op::EQ, 5),
        (Op::NE, 5),
        (Op::NullEQ, 5),
        (Op::LT, 5),
        (Op::LE, 5),
        (Op::GT, 5),
        (Op::GE, 5),
        (Op::In, 5),
        (Op::Like, 5),
        (Op::Regexp, 5),
        (Op::IsNull, 5),
        (Op::IsTruth, 5),
        (Op::IsFalsity, 5),
        (Op::Or, 6),
        (Op::And, 7),
        (Op::LeftShift, 8),
        (Op::RightShift, 8),
        (Op::Plus, 9),
        (Op::Minus, 9),
        (Op::Mul, 10),
        (Op::Div, 10),
        (Op::IntDiv, 10),
        (Op::Mod, 10),
        (Op::Xor, 11),
    ];
    match op {
        BETWEEN => 4,
        MEMBER_OF => 5,
        COLLATE => 12,
        _ => TABLE.iter().find(|x| x.0 as u8 == op).map_or(0, |x| x.1),
    }
}

pub(crate) fn restore_returning_fields(
    ctx: &mut RestoreCtx,
    fields: &[SelectField],
) -> Result<(), Error> {
    for (i, f) in fields.iter().enumerate() {
        if i != 0 {
            ctx.write_plain(", ");
        }
        f.restore(ctx)?;
    }
    Ok(())
}

pub(crate) fn restore_tables(ctx: &mut RestoreCtx, tables: &[TableName]) -> Result<(), Error> {
    for (i, t) in tables.iter().enumerate() {
        if i != 0 {
            ctx.write_plain(", ");
        }
        t.restore(ctx)?;
    }
    Ok(())
}

pub(crate) fn restore_masking_policy_restrict_on(
    ctx: &mut RestoreCtx,
    ops: MaskingPolicyRestrictOps,
    write_none: bool,
) {
    if ops.0 == 0 {
        if write_none {
            ctx.write_key_word("RESTRICT ON NONE");
        }
        return;
    }
    ctx.write_key_word("RESTRICT ON (");
    let mut first = true;
    for (op, name) in crate::help::MASKING_OPS {
        if ops.0 & op.0 != 0 {
            if !first {
                ctx.write_plain(", ");
            }
            first = false;
            ctx.write_key_word(name);
        }
    }
    ctx.write_plain(")");
}

/// Writes a whole statement in a special comment.
pub(crate) fn restore_stmt_in_special_comment(
    ctx: &mut RestoreCtx,
    feature: impl Bytes,
    f: impl FnOnce(&mut RestoreCtx) -> Result<(), Error>,
) -> Result<(), Error> {
    let old = ctx.flags;
    let with = old | RestoreFlags::RESTORE_TIDB_SPECIAL_COMMENT;
    ctx.flags = with;
    let r = ctx.write_with_special_comments(feature, |ctx| {
        ctx.flags = ctx
            .flags
            .without(RestoreFlags::RESTORE_TIDB_SPECIAL_COMMENT);
        let r = f(ctx);
        ctx.flags = with;
        r
    });
    ctx.flags = old;
    r
}

pub(crate) fn table_options_with_restore_ttl_flag(
    flags: RestoreFlags,
    options: &[TableOption],
) -> Vec<TableOption> {
    if !flags.has_restore_with_ttl_enable_off() {
        return options.to_vec();
    }
    let mut out = Vec::with_capacity(options.len() + 1);
    for o in options {
        if o.tp == TableOptionType::TTLEnable {
            continue;
        }
        out.push(o.clone());
        if o.tp == TableOptionType::TTL {
            out.push(TableOption {
                tp: TableOptionType::TTLEnable,
                ..Default::default()
            });
        }
    }
    out
}

pub(crate) fn is_embedding_api_key_sys_var(name: impl Bytes) -> bool {
    let n = to_lower(name);
    let s = n.as_str();
    let key = s
        .strip_prefix("tidb_exp_embed_")
        .and_then(|s| s.strip_suffix("_api_key"));
    key.is_some_and(|s| {
        [
            "jina_ai",
            "openai",
            "cohere",
            "huggingface",
            "nvidia_nim",
            "gemini",
        ]
        .contains(&s)
    })
}

pub(crate) fn priority_value_to_name(n: u64) -> &'static str {
    match n {
        1 => "LOW",
        16 => "HIGH",
        _ => "MEDIUM",
    }
}

/// Removes names, passwords and options from an address of a storage.
/// TiDB keeps options that it knows to be harmless. Here all go.
pub(crate) fn redact_url(s: impl Bytes) -> Str {
    let s = s.view();
    if !contains(s, "://") && !contains(s, "?") {
        return Str::new_from(s);
    }
    let Ok(t) = std::str::from_utf8(s) else {
        return "(invalid URL)".into();
    };
    let t = t.split(['?', '#']).next().unwrap_or("");
    let Some((scheme, rest)) = t.split_once("://") else {
        return t.into();
    };
    let (host, path) = rest.find('/').map_or((rest, ""), |i| rest.split_at(i));
    format!(
        "{}://{}{path}",
        scheme.to_lowercase(),
        host.rsplit('@').next().unwrap_or("")
    )
    .as_str()
    .into()
}

pub(crate) fn priority_name(p: PriorityEnum) -> &'static str {
    match p {
        PriorityEnum::NoPriority => "NO_PRIORITY",
        PriorityEnum::LowPriority => "LOW_PRIORITY",
        PriorityEnum::HighPriority => "HIGH_PRIORITY",
        PriorityEnum::DelayedPriority => "DELAYED",
    }
}

pub(crate) fn analyze_option_name(t: AnalyzeOptionType) -> &'static str {
    match t {
        AnalyzeOptionType::NumBuckets => "BUCKETS",
        AnalyzeOptionType::NumTopN => "TOPN",
        AnalyzeOptionType::CMSketchWidth => "CMSKETCH WIDTH",
        AnalyzeOptionType::CMSketchDepth => "CMSKETCH DEPTH",
        AnalyzeOptionType::NumSamples => "SAMPLES",
        AnalyzeOptionType::SampleRate => "SAMPLERATE",
        AnalyzeOptionType::NDVRate => "NDVRATE",
    }
}

impl crate::ParamMarkerExpr {
    /// Writes the node as SQL.
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_plain("?");
        Ok(())
    }
}
