//! JSON as EXPLAIN writes it.

use std::fmt::Write;

#[derive(Clone, Debug)]
pub enum Json {
    Bool(bool),
    Int(u64),
    Number(f64),
    Text(String),
    List(Vec<Json>),
    /// In this order.
    Object(Vec<(String, Json)>),
}

impl From<bool> for Json {
    fn from(b: bool) -> Json {
        Json::Bool(b)
    }
}

impl From<u64> for Json {
    fn from(n: u64) -> Json {
        Json::Int(n)
    }
}

impl From<f64> for Json {
    fn from(n: f64) -> Json {
        Json::Number(n)
    }
}

impl From<&str> for Json {
    fn from(s: &str) -> Json {
        Json::Text(s.into())
    }
}

impl From<String> for Json {
    fn from(s: String) -> Json {
        Json::Text(s)
    }
}

impl<T: Into<Json>> From<Vec<T>> for Json {
    fn from(l: Vec<T>) -> Json {
        Json::List(l.into_iter().map(T::into).collect())
    }
}

impl Json {
    pub fn object() -> Json {
        Json::Object(vec![])
    }

    /// Adds something to an object.
    pub fn set(&mut self, key: &str, value: impl Into<Json>) {
        if let Json::Object(l) = self {
            l.push((key.into(), value.into()));
        }
    }

    /// The same unless it is empty, false or 0.
    pub fn some(&mut self, key: &str, value: impl Into<Json>) {
        let value = value.into();
        let nothing = match &value {
            Json::Bool(b) => !b,
            Json::Text(s) => s.is_empty(),
            Json::List(l) => l.is_empty(),
            Json::Object(l) => l.is_empty(),
            Json::Int(n) => *n == 0,
            Json::Number(_) => false,
        };
        if !nothing {
            self.set(key, value);
        }
    }

    /// Adds all entries of another object.
    pub fn extend(&mut self, other: Json) {
        if let (Json::Object(l), Json::Object(more)) = (self, other) {
            l.extend(more);
        }
    }

    /// Puts all that an object has below a key of a new one, behind `first`.
    pub fn wrap(&mut self, key: &str, mut first: Json) {
        first.extend(std::mem::replace(self, Json::object()));
        self.set(key, first);
    }

    /// Puts the keys into the order of a JSON column.
    pub fn sorted(mut self) -> Json {
        if let Json::Object(l) = &mut self {
            l.sort_by(|(a, _), (b, _)| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
        }
        self
    }

    /// With each entry in a line of its own.
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out
    }

    fn write(&self, out: &mut String, depth: usize) {
        let each = |out: &mut String, n: usize, f: &dyn Fn(&mut String, usize)| {
            for i in 0..n {
                let comma = if i > 0 { "," } else { "" };
                let _ = write!(out, "{comma}\n{:1$}", "", 2 * depth + 2);
                f(out, i);
            }
            if n > 0 {
                let _ = write!(out, "\n{:1$}", "", 2 * depth);
            }
        };
        match self {
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(n) => out.push_str(&n.to_string()),
            // 2.0, as MySQL writes it.
            Json::Number(n) if n.is_finite() => {
                let _ = write!(out, "{n:?}");
            }
            Json::Number(_) => out.push('0'),
            Json::Text(s) => quoted(out, s),
            Json::List(l) => {
                out.push('[');
                each(out, l.len(), &|out, i| l[i].write(out, depth + 1));
                out.push(']');
            }
            Json::Object(l) => {
                out.push('{');
                each(out, l.len(), &|out, i| {
                    quoted(out, &l[i].0);
                    out.push_str(": ");
                    l[i].1.write(out, depth + 1);
                });
                out.push('}');
            }
        }
    }
}

fn quoted(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
