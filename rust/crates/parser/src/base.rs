//! Small values that the syntax tree is made of: strings, names, boxes, literals, texts of statements and errors.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, OnceLock};

use crate::types::FieldType;

/// Most bytes that a [`Str`] holds without an allocation.
const INLINE: usize = 22;

/// A string as it came in a statement. It is UTF-8 except when the client sent something else in a literal.
/// Short ones are kept in place, long ones are shared.
#[derive(Clone)]
pub struct Str(Repr);

#[derive(Clone)]
enum Repr {
    Inline(u8, [u8; INLINE]),
    Static(&'static [u8]),
    Heap(Arc<[u8]>),
}

impl Str {
    pub const fn new() -> Self {
        Self(Repr::Inline(0, [0; INLINE]))
    }

    pub const fn from_static(s: &'static str) -> Self {
        Self(Repr::Static(s.as_bytes()))
    }

    /// Copies bytes.
    pub fn new_from(s: impl Bytes) -> Self {
        let s = s.view();
        if s.len() <= INLINE {
            let mut b = [0; INLINE];
            b[..s.len()].copy_from_slice(s);
            return Self(Repr::Inline(s.len() as u8, b));
        }
        Self(Repr::Heap(s.into()))
    }

    pub fn as_bytes(&self) -> &[u8] {
        match &self.0 {
            Repr::Inline(n, b) => &b[..*n as usize],
            Repr::Static(s) => s,
            Repr::Heap(s) => s,
        }
    }

    /// The string as text. Bytes that are not UTF-8 are replaced.
    pub fn as_str(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(self.as_bytes())
    }

    pub fn len(&self) -> usize {
        self.as_bytes().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes on the heap that this string holds.
    pub fn heap_size(&self) -> usize {
        match &self.0 {
            Repr::Heap(s) => s.len() + 16,
            _ => 0,
        }
    }
}

impl Default for Str {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for Str {
    fn eq(&self, o: &Self) -> bool {
        self.as_bytes() == o.as_bytes()
    }
}

impl Eq for Str {}

impl PartialEq<str> for Str {
    fn eq(&self, o: &str) -> bool {
        self.as_bytes() == o.as_bytes()
    }
}

impl PartialEq<&str> for Str {
    fn eq(&self, o: &&str) -> bool {
        self.as_bytes() == o.as_bytes()
    }
}

impl PartialOrd for Str {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Str {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.as_bytes().cmp(o.as_bytes())
    }
}

impl Hash for Str {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.as_bytes().hash(h);
    }
}

impl fmt::Debug for Str {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.as_str(), f)
    }
}

impl fmt::Display for Str {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_str())
    }
}

impl From<&str> for Str {
    fn from(s: &str) -> Self {
        Self::new_from(s)
    }
}

impl From<&[u8]> for Str {
    fn from(s: &[u8]) -> Self {
        Self::new_from(s)
    }
}

/// What can be read as bytes.
pub trait Bytes {
    fn view(&self) -> &[u8];
}

impl Bytes for Str {
    fn view(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl Bytes for str {
    fn view(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl Bytes for [u8] {
    fn view(&self) -> &[u8] {
        self
    }
}

impl<const N: usize> Bytes for [u8; N] {
    fn view(&self) -> &[u8] {
        self
    }
}

impl Bytes for Vec<u8> {
    fn view(&self) -> &[u8] {
        self
    }
}

impl Bytes for String {
    fn view(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl<T: Bytes + ?Sized> Bytes for &T {
    fn view(&self) -> &[u8] {
        (**self).view()
    }
}

/// A name that is compared without case. It keeps how it was written.
#[derive(Clone)]
pub struct CiStr(Name);

#[derive(Clone)]
enum Name {
    /// It has no upper case letters.
    Lower(Str),
    Mixed(Box<(Str, Str)>),
}

impl CiStr {
    pub fn new(s: Str) -> Self {
        let b = s.as_bytes();
        if b.iter().all(|c| c.is_ascii() && !c.is_ascii_uppercase()) {
            return Self(Name::Lower(s));
        }
        let l = to_lower(&s);
        if l == s {
            return Self(Name::Lower(s));
        }
        Self(Name::Mixed(Box::new((s, l))))
    }

    pub fn from_static(s: &'static str) -> Self {
        Self::new(Str::from_static(s))
    }

    /// The name as it was written.
    pub fn o(&self) -> &Str {
        match &self.0 {
            Name::Lower(s) => s,
            Name::Mixed(p) => &p.0,
        }
    }

    /// The name in lower case.
    pub fn l(&self) -> &Str {
        match &self.0 {
            Name::Lower(s) => s,
            Name::Mixed(p) => &p.1,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.o().is_empty()
    }
}

impl Default for CiStr {
    fn default() -> Self {
        Self(Name::Lower(Str::new()))
    }
}

/// Names are equal when they are written in the same way. Compare `l()` to ignore case.
impl PartialEq for CiStr {
    fn eq(&self, o: &Self) -> bool {
        self.o() == o.o()
    }
}

impl Eq for CiStr {}

impl fmt::Debug for CiStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.o(), f)
    }
}

impl fmt::Display for CiStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.o(), f)
    }
}

/// Runs f with enough stack. Code that follows a syntax tree by calling itself needs this at each level, or a low limit for the depth.
pub fn deep<R>(f: impl FnOnce() -> R) -> R {
    stacker::maybe_grow(96 << 10, 1 << 20, f)
}

/// A box for nodes. Dropping it needs little stack however deep the tree is.
/// The option is inside, so that `Option<P<T>>` is not larger than a pointer; most nodes have room for it.
pub struct P<T: 'static>(Box<Option<T>>);

/// Boxes that are dropped inside each other up to this depth. Deeper ones wait in a list.
const DROP_DEPTH: u32 = 64;

trait Waiting {}
impl<T> Waiting for T {}

thread_local! {
    static DROPPING: Cell<u32> = const { Cell::new(0) };
    static WAITING: RefCell<Vec<Box<dyn Waiting>>> = const { RefCell::new(Vec::new()) };
}

impl<T> P<T> {
    pub fn new(x: T) -> Self {
        Self(Box::new(Some(x)))
    }

    /// Takes the node out of the box.
    pub fn into_inner(mut self) -> T {
        self.0
            .take()
            .expect("only drop and this leave the box empty")
    }
}

impl<T> Drop for P<T> {
    fn drop(&mut self) {
        if !std::mem::needs_drop::<T>() || self.0.is_none() {
            return;
        }
        // At the end of a thread the variables may be gone. Then the tree is dropped in the plain way.
        let Ok(depth) = DROPPING.try_with(|d| {
            let n = d.get();
            d.set(n + 1);
            n
        }) else {
            return;
        };
        if depth < DROP_DEPTH {
            *self.0 = None;
        } else {
            let b = Box::new(self.0.take());
            let _ = WAITING.try_with(|w| w.borrow_mut().push(b));
        }
        let _ = DROPPING.try_with(|d| d.set(depth));
        if depth == 0 {
            while let Ok(Some(b)) = WAITING.try_with(|w| w.borrow_mut().pop()) {
                let _ = DROPPING.try_with(|d| d.set(1));
                drop(b);
                let _ = DROPPING.try_with(|d| d.set(0));
            }
            let _ = WAITING.try_with(|w| {
                let mut w = w.borrow_mut();
                if w.capacity() > 1024 {
                    *w = Vec::new();
                }
            });
        }
    }
}

impl<T> Deref for P<T> {
    type Target = T;
    fn deref(&self) -> &T {
        (*self.0)
            .as_ref()
            .expect("only drop and into_inner leave the box empty")
    }
}

impl<T> DerefMut for P<T> {
    fn deref_mut(&mut self) -> &mut T {
        (*self.0)
            .as_mut()
            .expect("only drop and into_inner leave the box empty")
    }
}

impl<T: Clone> Clone for P<T> {
    fn clone(&self) -> Self {
        deep(|| Self::new((**self).clone()))
    }
}

impl<T: PartialEq> PartialEq for P<T> {
    fn eq(&self, o: &Self) -> bool {
        deep(|| **self == **o)
    }
}

impl<T: Default> Default for P<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: fmt::Debug> fmt::Debug for P<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        deep(|| fmt::Debug::fmt(&**self, f))
    }
}

/// The value of a literal.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    /// A decimal number: digits, perhaps with a minus and a point.
    Decimal(Box<str>),
    Str(Str),
    /// The bytes of `x'..'` and `0x..`.
    Hex(Box<[u8]>),
    /// The bytes of `b'..'` and `0b..`.
    Bit(Box<[u8]>),
}

impl Value {
    /// The bytes of a binary literal.
    pub fn to_bytes(&self) -> &[u8] {
        match self {
            Self::Hex(b) | Self::Bit(b) => b,
            Self::Str(s) => s.as_bytes(),
            _ => &[],
        }
    }
}

/// A literal in an expression.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ValueExpr {
    repr: Literal,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// Most literals have the type that follows from the value, and are not projections.
#[derive(Debug, Clone, PartialEq)]
enum Literal {
    Plain(Value),
    Typed(Box<Typed>),
}

impl Default for Literal {
    fn default() -> Self {
        Self::Plain(Value::Null)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Typed {
    value: Value,
    tp: FieldType,
    projection: i64,
}

impl ValueExpr {
    pub fn new(value: Value) -> Self {
        Self {
            repr: Literal::Plain(value),
            pos: 0,
        }
    }

    /// A literal with a type of its own.
    pub fn typed(value: Value, tp: FieldType) -> Self {
        Self {
            repr: Literal::Typed(Box::new(Typed {
                value,
                tp,
                projection: -1,
            })),
            pos: 0,
        }
    }

    pub fn value(&self) -> &Value {
        match &self.repr {
            Literal::Plain(v) => v,
            Literal::Typed(t) => &t.value,
        }
    }

    /// The type of the literal. Strings have the character set utf8mb4 when nothing else was given.
    pub fn field_type(&self) -> Cow<'_, FieldType> {
        match &self.repr {
            Literal::Plain(v) => Cow::Owned(FieldType::of_value(v, "utf8mb4", "utf8mb4_bin")),
            Literal::Typed(t) => Cow::Borrowed(&t.tp),
        }
    }

    /// Changes the type.
    pub fn field_type_mut(&mut self) -> &mut FieldType {
        &mut self.make_typed().tp
    }

    fn make_typed(&mut self) -> &mut Typed {
        if let Literal::Plain(v) = &mut self.repr {
            let value = std::mem::take(v);
            let tp = FieldType::of_value(&value, "utf8mb4", "utf8mb4_bin");
            self.repr = Literal::Typed(Box::new(Typed {
                value,
                tp,
                projection: -1,
            }));
        }
        match &mut self.repr {
            Literal::Typed(t) => t,
            Literal::Plain(_) => unreachable!("replaced above"),
        }
    }

    /// The bytes of a string or of a binary literal.
    pub fn get_string(&self) -> &[u8] {
        self.value().to_bytes()
    }

    /// Length of the first string when a string is made of several, for the name of the column. Else -1.
    pub fn projection_offset(&self) -> i64 {
        match &self.repr {
            Literal::Plain(_) => -1,
            Literal::Typed(t) => t.projection,
        }
    }

    pub fn set_projection_offset(&mut self, n: i64) {
        self.make_typed().projection = n;
    }
}

/// A `?` in a statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParamMarkerExpr {
    /// Where the marker is in the text.
    pub offset: u32,
    /// Where the expression begins in the text.
    pub pos: u32,
}

impl ParamMarkerExpr {
    pub(crate) fn new(offset: i64) -> Self {
        Self {
            offset: offset as u32,
            pos: 0,
        }
    }
}

/// The bytes that the texts of one statement are parts of. They are there when the statement is complete.
#[derive(Debug)]
pub(crate) struct Source {
    /// Where the bytes begin in what was parsed.
    pub base: u32,
    pub bytes: OnceLock<Held>,
    pub no_backslash: bool,
}

#[derive(Debug)]
pub(crate) enum Held {
    Own(Box<[u8]>),
    /// The whole text that was parsed, held together with the caller.
    Shared(Arc<[u8]>),
}

/// The text of a node. All texts of a statement share one copy of it.
#[derive(Clone, Default)]
pub struct Text {
    source: Option<Arc<Source>>,
    start: u32,
    end: u32,
}

impl Text {
    pub(crate) fn new(source: Arc<Source>, start: usize, end: usize) -> Self {
        Self {
            source: Some(source),
            start: start as u32,
            end: end.max(start) as u32,
        }
    }

    /// A text that is not a part of a statement.
    pub fn from_bytes(s: &[u8]) -> Self {
        let bytes = OnceLock::new();
        let _ = bytes.set(Held::Own(s.into()));
        Self {
            source: Some(Arc::new(Source {
                base: 0,
                bytes,
                no_backslash: false,
            })),
            start: 0,
            end: s.len() as u32,
        }
    }

    /// The text as it was sent.
    pub fn original(&self) -> &[u8] {
        let Some(s) = &self.source else { return &[] };
        match s.bytes.get() {
            Some(Held::Own(b)) => b
                .get((self.start - s.base) as usize..(self.end - s.base) as usize)
                .unwrap_or(&[]),
            Some(Held::Shared(b)) => b.get(self.start as usize..self.end as usize).unwrap_or(&[]),
            None => &[],
        }
    }

    /// The text for people and logs: strings with bytes that cannot be printed are written as `0x..`.
    pub fn text(&self) -> Cow<'_, str> {
        let s = self.original();
        match std::str::from_utf8(s) {
            Ok(t) if !t.chars().any(char::is_control) => Cow::Borrowed(t),
            _ => convert_binary_literals(s, self.source.as_ref().is_some_and(|x| x.no_backslash)),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// Where the text begins in what was parsed.
    pub fn start(&self) -> usize {
        self.start as usize
    }

    pub fn end(&self) -> usize {
        self.end as usize
    }
}

impl PartialEq for Text {
    fn eq(&self, o: &Self) -> bool {
        self.original() == o.original()
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&String::from_utf8_lossy(self.original()), f)
    }
}

/// Replaces bytes that are not UTF-8 by question marks. Gives the first wrong byte too.
pub(crate) fn valid_utf8(s: &[u8]) -> (Cow<'_, str>, Option<u8>) {
    let e = match std::str::from_utf8(s) {
        Ok(s) => return (Cow::Borrowed(s), None),
        Err(e) => e,
    };
    let first = s[e.valid_up_to()];
    let mut out = String::with_capacity(s.len());
    for c in s.utf8_chunks() {
        out.push_str(c.valid());
        for _ in c.invalid() {
            out.push('?');
        }
    }
    (Cow::Owned(out), Some(first))
}

fn is_ident(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric()
}

/// Writes strings that cannot be printed as hexadecimal numbers.
/// Each byte that is not UTF-8 becomes one question mark, so places in the text stay the same.
fn convert_binary_literals(src: &[u8], no_backslash: bool) -> Cow<'_, str> {
    let (text, _) = valid_utf8(src);
    let t = text.as_bytes();
    let mut out: Option<String> = None;
    let mut copied = 0;
    let mut i = 0;
    while i < t.len() {
        if let Some(end) = comment_end(t, i) {
            i = end;
            continue;
        }
        let quote = t[i];
        if quote != b'\'' && quote != b'"' {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        let mut closed = false;
        while i < t.len() {
            if t[i] == quote {
                i += 1;
                if t.get(i) != Some(&quote) {
                    closed = true;
                    break;
                }
                i += 1;
            } else if t[i] == b'\\' && !no_backslash && i + 1 < t.len() {
                i += 2;
            } else {
                i += 1;
            }
        }
        if !closed {
            continue;
        }
        let inner = &src[start + 1..i - 1];
        if std::str::from_utf8(inner).is_ok_and(|s| !s.chars().any(char::is_control)) {
            continue;
        }
        let o = out.get_or_insert_with(|| String::with_capacity(t.len()));
        o.push_str(&text[copied..start]);
        if start > 0 && is_ident(t[start - 1]) {
            o.push(' ');
        }
        o.push_str("0x");
        let mut j = 0;
        let mut hex = |b: &[u8]| {
            for x in b {
                o.push(char::from(b"0123456789abcdef"[(x >> 4) as usize]));
                o.push(char::from(b"0123456789abcdef"[(x & 15) as usize]));
            }
        };
        while j < inner.len() {
            let c = inner[j];
            j += 1;
            if c == quote {
                if inner.get(j) == Some(&quote) {
                    hex(&[quote]);
                    j += 1;
                }
            } else if c == b'\\' && !no_backslash && j < inner.len() {
                let (b, n) = unescape(inner[j]);
                hex(&b[..n]);
                j += 1;
            } else {
                hex(&[c]);
            }
        }
        copied = i;
    }
    match out {
        None => text,
        Some(mut o) => {
            o.push_str(&text[copied..]);
            Cow::Owned(o)
        }
    }
}

/// The end of a comment that begins at i.
fn comment_end(t: &[u8], i: usize) -> Option<usize> {
    let line = || {
        t[i..]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(t.len(), |n| i + n + 1)
    };
    match t[i] {
        b'-' if t.get(i + 1) == Some(&b'-') && t.get(i + 2).is_none_or(|&c| is_space(c)) => {
            Some(line())
        }
        b'#' => Some(line()),
        b'/' if t.get(i + 1) == Some(&b'*') && !matches!(t.get(i + 2), Some(b'!' | b'+')) => Some(
            t[i + 2..]
                .windows(2)
                .position(|w| w == b"*/")
                .map_or(t.len(), |n| i + 2 + n + 2),
        ),
        _ => None,
    }
}

/// What a letter after a backslash means: bytes and their number.
pub(crate) fn unescape(b: u8) -> ([u8; 2], usize) {
    match b {
        b'n' => ([b'\n', 0], 1),
        b'0' => ([0, 0], 1),
        b'b' => ([8, 0], 1),
        b'Z' => ([26, 0], 1),
        b'r' => ([b'\r', 0], 1),
        b't' => ([b'\t', 0], 1),
        b'%' | b'_' => ([b'\\', b], 2),
        b => ([b, 0], 1),
    }
}

/// Spaces as the lexer sees them, byte by byte in Latin-1.
pub(crate) fn is_space(b: u8) -> bool {
    matches!(b, b'\t'..=b'\r' | b' ' | 0x85 | 0xa0)
}

/// A kind of error with its number.
#[derive(Debug)]
pub(crate) struct ErrorKind {
    pub class: &'static str,
    pub code: u16,
    pub message: &'static str,
}

/// An error or a warning of the parser.
#[derive(Debug, Clone, PartialEq)]
pub struct Error(Box<Inner>);

#[derive(Debug, Clone, PartialEq)]
struct Inner {
    class: &'static str,
    code: u16,
    message: Vec<u8>,
    /// The nesting is too deep. Nothing makes this error a warning.
    depth: bool,
}

impl ErrorKind {
    pub fn plain(&self) -> Error {
        self.make(self.message.as_bytes().to_vec())
    }

    pub fn with(&self, args: &[Arg<'_>]) -> Error {
        self.make(format_go(self.message, args).as_bytes().to_vec())
    }

    pub fn format(&self, f: impl Bytes, args: &[Arg<'_>]) -> Error {
        self.make(format_go(f, args).as_bytes().to_vec())
    }

    fn make(&self, message: Vec<u8>) -> Error {
        Error(Box::new(Inner {
            class: self.class,
            code: self.code,
            message,
            depth: false,
        }))
    }
}

impl Error {
    /// An error without a number. Syntax errors are such.
    pub fn plain(m: impl Bytes) -> Self {
        Self(Box::new(Inner {
            class: "",
            code: 0,
            message: m.view().to_vec(),
            depth: false,
        }))
    }

    pub(crate) fn too_deep(mut self) -> Self {
        self.0.depth = true;
        self
    }

    pub(crate) fn is_too_deep(&self) -> bool {
        self.0.depth
    }

    /// The number of the error, 0 for a syntax error.
    pub fn code(&self) -> u16 {
        self.0.code
    }

    /// The part of the parser that the number belongs to: parser, ddl or types.
    pub fn class(&self) -> &'static str {
        self.0.class
    }

    /// The text without the number. It can have bytes of the statement that are not UTF-8.
    pub fn message(&self) -> &[u8] {
        &self.0.message
    }

    /// The text with class and number, as Go's `Error()` gives it.
    pub fn full(&self) -> Vec<u8> {
        if self.0.code == 0 {
            return self.0.message.clone();
        }
        let mut s = format!("[{}:{}]", self.0.class, self.0.code).into_bytes();
        s.extend_from_slice(&self.0.message);
        s
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.full()))
    }
}

impl std::error::Error for Error {}

/// An argument of [`format_go`].
pub(crate) enum Arg<'a> {
    S(&'a [u8]),
    I(i64),
    U(u64),
    V(&'a Value),
}

/// The part of Go's Sprintf that messages and Restore use: %s, %d, %v, %X and a greatest length as in %-.64s.
pub(crate) fn format_go(f: impl Bytes, args: &[Arg<'_>]) -> Str {
    let f = f.view();
    let mut out = Vec::with_capacity(f.len() + 32);
    let mut args = args.iter();
    let mut i = 0;
    while i < f.len() {
        if f[i] != b'%' {
            out.push(f[i]);
            i += 1;
            continue;
        }
        i += 1;
        let mut most = None;
        while i < f.len() && matches!(f[i], b'-' | b'.' | b'0'..=b'9') {
            match f[i] {
                b'.' => most = Some(0),
                c @ b'0'..=b'9' => most = most.map(|n: usize| n * 10 + (c - b'0') as usize),
                _ => {}
            }
            i += 1;
        }
        let verb = f.get(i).copied().unwrap_or(b'%');
        i += 1;
        if verb == b'%' {
            out.push(b'%');
            continue;
        }
        match args.next() {
            None => {
                out.extend_from_slice(b"%!");
                out.push(verb);
                out.extend_from_slice(b"(MISSING)");
            }
            Some(Arg::S(s)) => match most {
                // The length counts characters, not bytes.
                Some(n) => {
                    let mut at = 0;
                    for _ in 0..n {
                        if at < s.len() {
                            at += char_len(&s[at..]);
                        }
                    }
                    out.extend_from_slice(&s[..at]);
                }
                None => out.extend_from_slice(s),
            },
            Some(Arg::I(n)) => out.extend_from_slice(n.to_string().as_bytes()),
            Some(Arg::U(n)) => out.extend_from_slice(n.to_string().as_bytes()),
            Some(Arg::V(v)) => match v {
                Value::Null => out.extend_from_slice(b"<nil>"),
                Value::Bool(b) => out.extend_from_slice(b.to_string().as_bytes()),
                Value::Int(n) => out.extend_from_slice(n.to_string().as_bytes()),
                Value::Uint(n) => out.extend_from_slice(n.to_string().as_bytes()),
                Value::Float(x) => out.extend_from_slice(float_g(*x).as_bytes()),
                Value::Decimal(s) => out.extend_from_slice(s.as_bytes()),
                Value::Str(s) => out.extend_from_slice(s.as_bytes()),
                Value::Hex(b) | Value::Bit(b) => {
                    out.extend_from_slice(b"0x");
                    for x in b {
                        out.extend_from_slice(format!("{x:02x}").as_bytes());
                    }
                }
            },
        }
    }
    Str::new_from(&out[..])
}

/// Length of the character at the beginning of s. A wrong byte is one character.
fn char_len(s: &[u8]) -> usize {
    let n = match s[0] {
        0..0x80 => return 1,
        0xc0..0xe0 => 2,
        0xe0..0xf0 => 3,
        0xf0.. => 4,
        _ => return 1,
    };
    if s.len() >= n && std::str::from_utf8(&s[..n]).is_ok() {
        n
    } else {
        1
    }
}

/// A float as Go writes it with %e and the fewest digits.
pub(crate) fn float_e(x: f64) -> String {
    let s = format!("{x:e}");
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    match e.strip_prefix('-') {
        Some(e) => format!("{m}e-{e:0>2}"),
        None => format!("{m}e+{e:0>2}"),
    }
}

/// A float as Go writes it with %v.
pub(crate) fn float_g(x: f64) -> String {
    let e: i32 = format!("{x:e}")
        .split_once('e')
        .and_then(|(_, e)| e.parse().ok())
        .unwrap_or(0);
    if (-4..21).contains(&e) {
        format!("{x}")
    } else {
        float_e(x)
    }
}

pub(crate) fn bytes<T: Bytes + ?Sized>(s: &T) -> &[u8] {
    s.view()
}

pub(crate) fn same(a: impl Bytes, b: impl Bytes) -> bool {
    a.view() == b.view()
}

pub(crate) fn concat(parts: &[&[u8]]) -> Str {
    let n: usize = parts.iter().map(|p| p.len()).sum();
    if n <= INLINE {
        let mut b = [0; INLINE];
        let mut at = 0;
        for p in parts {
            b[at..at + p.len()].copy_from_slice(p);
            at += p.len();
        }
        return Str(Repr::Inline(n as u8, b));
    }
    Str(Repr::Heap(parts.concat().into()))
}

/// Lower case as Go's strings.ToLower gives it: one character for each character.
pub(crate) fn to_lower(s: impl Bytes) -> Str {
    let s = s.view();
    if s.is_ascii() {
        return ascii(s, |c| c.to_ascii_lowercase());
    }
    map_chars(s, |c| {
        if c == '\u{130}' {
            'i'
        } else {
            one(c, c.to_lowercase())
        }
    })
}

pub(crate) fn to_upper(s: impl Bytes) -> Str {
    let s = s.view();
    if s.is_ascii() {
        return ascii(s, |c| c.to_ascii_uppercase());
    }
    map_chars(s, upper)
}

fn upper(c: char) -> char {
    let n = c as u32;
    match n {
        // These have one title letter, but upper case is two characters.
        0x1f80..=0x1faf if n & 8 == 0 => char::from_u32(n + 8).unwrap_or(c),
        0x1fb3 | 0x1fc3 | 0x1ff3 => char::from_u32(n + 9).unwrap_or(c),
        _ => one(c, c.to_uppercase()),
    }
}

fn one(c: char, mut it: impl Iterator<Item = char>) -> char {
    match (it.next(), it.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

fn ascii(s: &[u8], f: impl Fn(&u8) -> u8) -> Str {
    if s.len() <= INLINE {
        let mut b = [0; INLINE];
        for (x, c) in b.iter_mut().zip(s) {
            *x = f(c);
        }
        return Str(Repr::Inline(s.len() as u8, b));
    }
    Str(Repr::Heap(s.iter().map(f).collect()))
}

fn map_chars(s: &[u8], f: impl Fn(char) -> char) -> Str {
    let mut out = String::with_capacity(s.len());
    for c in s.utf8_chunks() {
        out.extend(c.valid().chars().map(&f));
        for _ in c.invalid() {
            out.push('\u{fffd}');
        }
    }
    Str::new_from(out.as_str())
}

pub(crate) fn equal_fold(a: impl Bytes, b: impl Bytes) -> bool {
    let (a, b) = (a.view(), b.view());
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    let fold = |s: &[u8]| map_chars(map_chars(s, upper).as_bytes(), |c| one(c, c.to_lowercase()));
    fold(a) == fold(b)
}

pub(crate) fn has_prefix(s: impl Bytes, p: impl Bytes) -> bool {
    s.view().starts_with(p.view())
}

pub(crate) fn contains(s: impl Bytes, p: impl Bytes) -> bool {
    let p = p.view();
    p.is_empty() || s.view().windows(p.len()).any(|w| w == p)
}

pub(crate) fn trim_prefix(s: impl Bytes, p: impl Bytes) -> Str {
    let s = s.view();
    Str::new_from(s.strip_prefix(p.view()).unwrap_or(s))
}

pub(crate) fn replace_all(s: &[u8], a: u8, b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() + 8);
    for &c in s {
        if c == a {
            out.extend_from_slice(b);
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) fn join(s: &[Str], sep: impl Bytes) -> Str {
    let v: Vec<&[u8]> = s.iter().map(Str::as_bytes).collect();
    Str::new_from(v.join(sep.view()))
}

/// A byte as the character with its number.
pub(crate) fn char_str(b: u8) -> Str {
    Str::new_from(char::from(b).encode_utf8(&mut [0; 4]) as &str)
}

pub(crate) fn itoa(n: impl fmt::Display) -> Str {
    Str::new_from(n.to_string().as_str())
}

pub(crate) fn item<T>(v: &[T], i: i64) -> Option<&T> {
    v.get(usize::try_from(i).ok()?)
}

pub(crate) fn item_mut<T>(v: &mut [T], i: i64) -> Option<&mut T> {
    v.get_mut(usize::try_from(i).ok()?)
}

/// A byte of a string, 0 behind its end.
pub(crate) fn byte_at(s: impl Bytes, i: i64) -> u8 {
    item(s.view(), i).copied().unwrap_or(0)
}

pub(crate) fn pushed<T>(mut v: Vec<T>, x: T) -> Vec<T> {
    v.push(x);
    v
}

pub(crate) fn extended<T>(mut v: Vec<T>, x: Vec<T>) -> Vec<T> {
    v.extend(x);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size_of::<Str>(), 24);
        assert_eq!(size_of::<CiStr>(), 24);
        assert_eq!(size_of::<Value>(), 24);
        assert_eq!(size_of::<ValueExpr>(), 32);
        assert_eq!(size_of::<P<u64>>(), 8);
        assert_eq!(size_of::<Option<P<u64>>>(), 8);
        assert_eq!(size_of::<crate::Expr>(), 32);
    }

    #[test]
    fn floats() {
        for (x, e, g) in [
            (1.0, "1e+00", "1"),
            (1.5e300, "1.5e+300", "1.5e+300"),
            (1e20, "1e+20", "100000000000000000000"),
            (1e21, "1e+21", "1e+21"),
            (0.00001, "1e-05", "1e-05"),
            (-0.25, "-2.5e-01", "-0.25"),
        ] {
            assert_eq!(float_e(x), e);
            assert_eq!(float_g(x), g);
        }
    }

    #[test]
    fn letters() {
        assert_eq!(to_lower("ÄÖ\u{130}"), "äöi");
        assert_eq!(to_upper("straße"), "STRAßE");
        assert!(equal_fold("\u{212a}ey", "KEY"));
        assert_eq!(to_lower(&b"\xffA"[..]), "\u{fffd}a");
    }

    #[test]
    fn formats() {
        let f = |s: &str, a: &[Arg<'_>]| format_go(s, a).as_str().into_owned();
        assert_eq!(
            f("a %-.3s %d%%", &[Arg::S("äöüx".as_bytes()), Arg::I(-5)]),
            "a äöü -5%"
        );
        assert_eq!(f("%s %s", &[Arg::S(b"x")]), "x %!s(MISSING)");
    }

    #[test]
    fn texts() {
        let t = |s: &[u8]| Text::from_bytes(s).text().into_owned();
        assert_eq!(t(b"select 'a\x01b'"), "select 0x610162");
        assert_eq!(t(b"select _binary'\xff''\\n'"), "select _binary 0xff270a");
        assert_eq!(
            t(b"select 'a\nb' -- '\x01'\n"),
            "select 0x610a62 -- '\x01'\n"
        );
        assert_eq!(t(b"select \xff"), "select ?");
    }
}
