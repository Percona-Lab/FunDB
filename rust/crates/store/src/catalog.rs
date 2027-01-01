//! Definitions of tables and everything else that the catalog has, as they are stored: JSON with
//! the names of the Go version. Fields with their default value are left out, and unknown ones
//! are ignored.

use crate::Error;
use crate::compress::{deflate_all, inflate_all};
use crate::shape::Layout;
use crate::value::{OwnedValue, Value};
use fundb_collate::Collation;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned, de::Error as _,
};
use std::collections::BTreeMap;
use std::fmt;

/// Longer definitions are compressed.
const LONG_DEFINITION: usize = 16 << 10;
/// No definition has more bytes than this before it is compressed.
const LONGEST_DEFINITION: usize = 64 << 20;

pub(crate) fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// Reads a field, which the Go version writes as null if it is an empty list.
fn or_default<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(
    from: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(from)?.unwrap_or_default())
}

/// Bytes that are base64 in JSON.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Base64(pub Vec<u8>);

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

impl Serialize for Base64 {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let mut out = String::with_capacity(self.0.len().div_ceil(3) * 4);
        for part in self.0.chunks(3) {
            let n = part.iter().fold(0, |n, &b| n << 8 | b as usize) << (8 * (3 - part.len()));
            for i in 0..4 {
                out.push(if i <= part.len() {
                    DIGITS[n >> (18 - 6 * i) & 63] as char
                } else {
                    '='
                });
            }
        }
        to.serialize_str(&out)
    }
}

impl<'de> Deserialize<'de> for Base64 {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = std::borrow::Cow::<str>::deserialize(from)?;
        let text = text.trim_end_matches('=').as_bytes();
        let mut out = Vec::with_capacity(text.len() * 3 / 4);
        for part in text.chunks(4) {
            let mut n = 0u32;
            for c in part {
                let digit = DIGITS
                    .iter()
                    .position(|d| d == c)
                    .ok_or_else(|| D::Error::custom("no base64"))?;
                n = n << 6 | digit as u32;
            }
            let bytes = (n << (6 * (4 - part.len()))).to_be_bytes();
            out.extend_from_slice(&bytes[1..part.len()]);
        }
        Ok(Base64(out))
    }
}

/// A moment: microseconds since 1970 in UTC, or the one of `Default`, which Go has for none.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Moment(pub i64);

/// The first of January of the year 1.
const NEVER: i64 = -62_135_596_800_000_000;

impl Default for Moment {
    fn default() -> Self {
        Moment(NEVER)
    }
}

impl Serialize for Moment {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let mut out = vec![];
        crate::datetime::from_micros(self.0, 6).write_text(&mut out);
        let text = String::from_utf8_lossy(&out).replace(' ', "T");
        to.serialize_str(&format!(
            "{}Z",
            text.trim_end_matches('0').trim_end_matches('.')
        ))
    }
}

impl<'de> Deserialize<'de> for Moment {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = std::borrow::Cow::<str>::deserialize(from)?;
        let text = text.trim_end_matches('Z');
        // Digits after microseconds are cut, not rounded.
        let (time, rest) = text.split_at(text.find('.').unwrap_or(text.len()));
        let digits = rest.bytes().skip(1).take_while(u8::is_ascii_digit).count();
        let (fraction, zone) = rest.split_at(if rest.is_empty() { 0 } else { digits + 1 });
        let text = format!("{time}{}{zone}", &fraction[..fraction.len().min(7)]);
        let v = crate::datetime::parse_exact_datetime(text.as_bytes(), 6);
        v.map(|v| Moment(crate::datetime::to_micros(&v)))
            .ok_or_else(|| D::Error::custom("no time"))
    }
}

macro_rules! stored {
    ($($(#[$m:meta])* $name:ident { $($(#[$f:meta])* $field:ident: $t:ty,)* })*) => {$(
        $(#[$m])*
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct $name {
            $($(#[$f])* #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")] pub $field: $t,)*
        }
    )*};
}

/// An enumeration that is stored as a text or as a number. What is unknown is an error.
macro_rules! named {
    ($($(#[$m:meta])* $name:ident { $($(#[$v:meta])* $variant:ident = $text:literal,)* })*) => {$(
        $(#[$m])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name { $($(#[$v])* #[serde(rename = $text)] $variant,)* }

        impl $name {
            pub fn name(self) -> &'static str {
                match self { $($name::$variant => $text,)* }
            }
        }
    )*};
}

macro_rules! numbered {
    ($($t:ty: $from:path;)*) => {$(
        impl Serialize for $t {
            fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
                to.serialize_u8(*self as u8)
            }
        }

        impl<'de> Deserialize<'de> for $t {
            fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
                $from(u8::deserialize(from)?).ok_or_else(|| D::Error::custom(concat!("unknown ", stringify!($t))))
            }
        }
    )*};
}

/// How text is compared, as definitions have it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Collated(pub Collation);

impl Serialize for Collated {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_u8(self.0 as u8)
    }
}

impl<'de> Deserialize<'de> for Collated {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let c = Collation::from_number(u8::deserialize(from)?);
        c.map(Collated)
            .ok_or_else(|| D::Error::custom("unknown collation"))
    }
}

named! {
    /// The storage type of a column.
    ColumnType {
        TinyInt = "tinyint",
        SmallInt = "smallint",
        MediumInt = "mediumint",
        #[default]
        Int = "int",
        BigInt = "bigint",
        Decimal = "decimal",
        /// Like TIMESTAMP, which has another range only, as the time zone is always UTC.
        Datetime = "datetime",
        Char = "char",
        Varchar = "varchar",
        Timestamp = "timestamp",
        /// Of any size, see `Column::length`.
        Text = "text",
        Date = "date",
        /// Stored with 32 bits of precision.
        Float = "float",
        Double = "double",
        Time = "time",
        /// An integer.
        Year = "year",
        /// An unsigned integer of `length` bits.
        Bit = "bit",
        Enum = "enum",
        Set = "set",
        Json = "json",
        /// Of up to `length` numbers.
        Vector = "vector",
        Geometry = "geometry",
        Uuid = "uuid",
        Inet6 = "inet6",
        Inet4 = "inet4",
    }

    /// Where the values of a column are, if that does not depend on their size.
    Storage {
        #[default]
        BySize = "",
        /// Apart, except short ones.
        External = "external",
        /// With the rest of the row, if there is room.
        Inline = "inline",
    }

    /// Which statements may rely on an index.
    IndexState {
        /// Writers maintain it, but not all rows are in it yet.
        #[default]
        Building = "building",
        Public = "public",
    }

    /// What a column for the time of a version has.
    RowTime {
        #[default]
        No = "",
        Start = "start",
        End = "end",
    }

    /// A method of partitioning.
    DivisionMethod {
        #[default]
        Range = "RANGE",
        List = "LIST",
        Hash = "HASH",
        Key = "KEY",
    }
}

impl ColumnType {
    /// Whether it is one of the text types.
    pub fn is_text(self) -> bool {
        matches!(
            self,
            ColumnType::Char | ColumnType::Varchar | ColumnType::Text
        )
    }

    /// Whether a key does not tell the value, or only its beginning.
    pub fn lost_in_keys(self) -> bool {
        self.is_text() || matches!(self, ColumnType::Vector | ColumnType::Geometry)
    }

    /// Whether it is DATE, DATETIME or TIMESTAMP.
    pub fn is_time(self) -> bool {
        matches!(
            self,
            ColumnType::Datetime | ColumnType::Timestamp | ColumnType::Date
        )
    }

    pub fn is_float(self) -> bool {
        matches!(self, ColumnType::Float | ColumnType::Double)
    }

    pub fn is_list(self) -> bool {
        matches!(self, ColumnType::Enum | ColumnType::Set)
    }

    pub fn is_address(self) -> bool {
        matches!(
            self,
            ColumnType::Uuid | ColumnType::Inet6 | ColumnType::Inet4
        )
    }

    /// Whether it is an integer type, to which YEAR and BIT belong here.
    pub fn is_integer(self) -> bool {
        use ColumnType::*;
        matches!(
            self,
            TinyInt | SmallInt | MediumInt | Int | BigInt | Year | Bit
        )
    }
}

/// How a column is compressed. The numbers are stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Method {
    /// What other databases have.
    #[default]
    Zlib = 0,
    Lz4 = 1,
    Zstd = 2,
}

impl Method {
    pub const ALL: [Method; 3] = [Method::Zlib, Method::Lz4, Method::Zstd];

    pub fn from_number(n: u8) -> Option<Method> {
        Self::ALL.get(n as usize).copied()
    }

    pub fn name(self) -> &'static str {
        ["ZLIB", "LZ4", "ZSTD"][self as usize]
    }

    pub fn named(name: &str) -> Option<Method> {
        Self::ALL
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(name))
    }
}

/// Whether the rows of a table are counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Counting {
    #[default]
    No = 0,
    /// There is the count of the rows before some key.
    Building = 1,
    Counted = 2,
}

impl Counting {
    fn from_number(n: u8) -> Option<Counting> {
        [Counting::No, Counting::Building, Counting::Counted]
            .get(n as usize)
            .copied()
    }
}

/// How much of a table is in the binary log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum LogCopy {
    #[default]
    Complete = 0,
    /// Nothing yet, not even that it exists.
    Waiting = 1,
    /// The rows up to a key.
    Copying = 2,
}

impl LogCopy {
    fn from_number(n: u8) -> Option<LogCopy> {
        [LogCopy::Complete, LogCopy::Waiting, LogCopy::Copying]
            .get(n as usize)
            .copied()
    }
}

numbered! {
    Method: Method::from_number;
    Counting: Counting::from_number;
    LogCopy: LogCopy::from_number;
}

/// The name of an account. Hosts have no @, users may.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountName {
    pub user: String,
    pub host: String,
}

impl AccountName {
    pub fn parse(text: &str) -> AccountName {
        let (user, host) = text.rsplit_once('@').unwrap_or((text, "%"));
        AccountName {
            user: user.into(),
            host: host.into(),
        }
    }

    /// The name as error messages have it.
    pub fn quoted(&self) -> String {
        format!("'{}'@'{}'", self.user, self.host)
    }
}

impl fmt::Display for AccountName {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}@{}", self.user, self.host)
    }
}

impl Serialize for AccountName {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for AccountName {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        Ok(Self::parse(&std::borrow::Cow::<str>::deserialize(from)?))
    }
}

/// A limit of a partition: a value, or MAXVALUE if there is none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limit(pub Option<OwnedValue>);

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct StoredLimit {
    #[serde(skip_serializing_if = "is_default")]
    value: Option<OwnedValue>,
    #[serde(skip_serializing_if = "is_default")]
    max: bool,
}

impl Serialize for Limit {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        StoredLimit {
            value: self.0.clone(),
            max: self.0.is_none(),
        }
        .serialize(to)
    }
}

impl<'de> Deserialize<'de> for Limit {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let x = StoredLimit::deserialize(from)?;
        Ok(Limit(if x.max {
            None
        } else {
            Some(x.value.unwrap_or_default())
        }))
    }
}

stored! {
    /// A column of a table. `id` stays the same for the life of the table and is what stored
    /// rows refer to.
    Column {
        id: u32,
        name: String,
        #[serde(rename = "type")]
        kind: ColumnType,
        unsigned: bool,
        /// CHAR, VARCHAR: characters; TEXT: bytes; DECIMAL: digits.
        length: u32,
        /// DECIMAL, DATETIME, TIME: digits after the point.
        scale: u8,
        /// Text types: BINARY, VARBINARY, BLOB. The length is in bytes then.
        binary: bool,
        not_null: bool,
        auto_increment: bool,
        /// Nothing if no default was declared.
        default: Option<OwnedValue>,
        /// The generated key of a table without PRIMARY KEY, or what an index computes.
        hidden: bool,
        /// DEFAULT CURRENT_TIMESTAMP.
        default_now: bool,
        /// ON UPDATE CURRENT_TIMESTAMP.
        update_now: bool,
        /// DEFAULT (expression).
        default_expr: String,
        /// The expression of a generated column.
        generated: String,
        /// Whether it is a STORED one.
        stored: bool,
        collation: Collated,
        /// The statement named the collation, which is shown then.
        collated: bool,
        /// Of ENUM and SET.
        members: Vec<String>,
        /// Width to show, for `zerofill` and TINYINT(1).
        display: u32,
        zerofill: bool,
        comment: String,
        /// Not part of SELECT *.
        invisible: bool,
        /// All values of a VECTOR column have `length` numbers, as in MariaDB.
        exact: bool,
        /// What kind of geometries a GEOMETRY column has, 0 for any.
        shape: u8,
        /// The spatial reference system that they need to be in.
        srid: Option<u32>,
        row_time: RowTime,
        /// The statement did not name the column for the time of a version.
        implicit: bool,
        /// It changes without making a new version of the row.
        unversioned: bool,
        /// Nothing for columns that are stored as they are.
        compression: Option<Compression>,
        storage: Storage,
        /// The value of rows stored before the column was added.
        initial: Option<OwnedValue>,
    }

    Compression {
        method: Method,
        /// The id of a dictionary, 0 for none.
        dictionary: i64,
    }

    /// A secondary index. Columns are positions in `Table::columns`.
    Index {
        id: i64,
        name: String,
        unique: bool,
        columns: Vec<usize>,
        /// How many weights of each column the index has, 0 for all. Empty if all are complete.
        prefixes: Vec<usize>,
        /// Which columns were declared DESC. Entries ascend in any case.
        desc: Vec<bool>,
        comment: String,
        /// USING BTREE was written, which changes nothing.
        btree: bool,
        /// Not to be used by queries.
        invisible: bool,
        state: IndexState,
        /// The last epoch of snapshots when the index was added.
        epoch: i64,
        /// The id of the entries for past rows of a versioned table.
        past: i64,
        /// Rows with the same values in all columns but the last two, the end and the start of a
        /// period, must not overlap in time.
        period: bool,
        text: Option<TextIndex>,
        vector: Option<VectorIndex>,
        spatial: Option<SpatialIndex>,
        /// The columns that INCLUDE names.
        include: Vec<usize>,
        /// It is not to hold the texts of its key.
        bare: bool,
        /// What its entries do hold besides their key.
        holds: Vec<usize>,
    }

    TextIndex {
        ngram: bool,
        all_words: bool,
    }

    VectorIndex {
        cosine: bool,
    }

    SpatialIndex {
        axis: f64,
        flattening: f64,
        /// In radians.
        unit: f64,
    }

    /// A CHECK constraint.
    Check {
        name: String,
        expr: String,
        not_enforced: bool,
        /// To whose definition it belongs, in MariaDB.
        column: String,
        /// It belongs to `Table::period`.
        period: bool,
    }

    /// An application-time period of MariaDB. The columns tell from when until when a row is
    /// true.
    Period {
        name: String,
        start: usize,
        end: usize,
    }

    /// The definition of a table. DDL replaces it and never changes it.
    Table {
        id: i64,
        columns: Vec<Column>,
        /// Positions in `columns`.
        primary_key: Vec<usize>,
        indexes: Vec<Index>,
        next_index_id: i64,
        counting: Counting,
        log_copy: LogCopy,
        /// The FULLTEXT, VECTOR and SPATIAL indexes.
        fulltext: Vec<Index>,
        /// Above every id of a column used so far, 0 if none was ever dropped or added.
        next_column_id: u32,
        created: Moment,
        /// For new columns.
        collation: Collated,
        comment: String,
        /// Hints for other storage engines by their names.
        options: Vec<(String, String)>,
        /// What `Index` has for others about the primary key.
        key_comment: String,
        key_btree: bool,
        key_desc: Vec<bool>,
        checks: Vec<Check>,
        view: Option<View>,
        sequence: Option<Sequence>,
        foreign_keys: Vec<ForeignKey>,
        /// Counts how often foreign keys of other tables that refer to this one have changed, so
        /// that whoever has used the definition notices.
        kin: i64,
        /// Those with the same time and event run in this order.
        triggers: Vec<Trigger>,
        /// The rows are being copied to a new table.
        rewrite: Option<Rewrite>,
        /// How many microseconds writers rest after each commit, so that work on the table gets on.
        brake: u64,
        /// Those of LOCK TABLES, see `tablelocks.rs`.
        locks: Vec<TableLock>,
        partitioning: Option<Partitioning>,
        /// Nothing for tables that do not keep past rows.
        versioning: Option<Versioning>,
        period: Option<Period>,
        /// As `Index::period`, for the primary key.
        key_period: bool,
        /// How rows are stored, see `shape.rs`. New ones are as the last of them tells.
        layouts: Vec<Layout>,
    }

    /// A lock of a whole table.
    TableLock {
        server: u64,
        session: u64,
        /// Nobody else may read the table, and the session may write it.
        write: bool,
        /// It is no lock yet: the session waits for the others to change the definition, and
        /// whoever has none has to wait until it has done that.
        waits: bool,
    }

    View {
        query: String,
        /// Of tables that the query names without one.
        schema: String,
        columns: Vec<String>,
        /// The names were given and not taken from the query.
        listed: bool,
        algorithm: String,
        security: String,
        definer: String,
        /// Of the connection that created it.
        collation: String,
        /// LOCAL, CASCADED or nothing.
        check: String,
    }

    Sequence {
        /// First value since the sequence was created or changed.
        origin: i64,
        start: i64,
        min: i64,
        max: i64,
        increment: i64,
        /// How many values a server reserves at a time.
        cache: i64,
        cycle: bool,
    }

    /// Each row needs one with the same values in another table, unless one of them is NULL.
    ForeignKey {
        name: String,
        /// Positions in `Table::columns`.
        columns: Vec<usize>,
        /// Of the table referred to.
        schema: String,
        table: String,
        /// Its columns.
        parent: Vec<String>,
        /// CASCADE, SET NULL, RESTRICT, NO ACTION or nothing.
        on_delete: String,
        on_update: String,
    }

    Trigger {
        name: String,
        /// BEFORE or AFTER.
        timing: String,
        /// INSERT, UPDATE or DELETE.
        event: String,
        /// Of UPDATE OF.
        columns: Vec<String>,
        body: String,
        definer: String,
        sql_mode: String,
        collation: String,
        created: Moment,
    }

    /// A change of a table that converts all its rows while the table stays in use.
    Rewrite {
        /// Of the new table.
        id: i64,
        /// Writers wait for the end of it.
        closing: bool,
        parts: Vec<(i64, i64)>,
        from: Vec<(i64, i64)>,
    }

    /// How a table is divided.
    Partitioning {
        by: Division,
        sub: Option<Division>,
        parts: Vec<Partition>,
        /// That of MariaDB's RANGE INTERVAL, which adds partitions by itself.
        interval: String,
    }

    /// How to find the part for a row.
    Division {
        method: DivisionMethod,
        linear: bool,
        /// That of KEY: 1 is what MySQL 5.1 did, 0 and 2 what later versions do.
        algorithm: u8,
        /// KEY is as in MariaDB, which treats dates differently.
        mariadb: bool,
        /// The expression of RANGE, LIST and HASH.
        expr: String,
        /// The columns of the others.
        columns: Vec<String>,
        /// A unique key for KEY without columns in a table without primary key.
        chosen: Option<Vec<String>>,
        /// The names of the parts were given.
        named: bool,
        /// Their number was given.
        counted: bool,
    }

    /// A part of a table, or several if there are subpartitions.
    Partition {
        name: String,
        /// Of its keys, 0 if it has subpartitions.
        id: i64,
        /// What the rows are less than, one limit for each column.
        below: Vec<Limit>,
        /// The values, or lists of them, that belong to it.
        #[serde(rename = "in")]
        members: Vec<Vec<OwnedValue>>,
        /// DEFAULT of MariaDB: all others.
        rest: bool,
        /// How the definition has the values, if that is another way to write dates.
        shown: String,
        comment: String,
        max_rows: u64,
        min_rows: u64,
        sub: Vec<Partition>,
        /// Its rows were written under another definition.
        layout: Option<PartLayout>,
        /// There may be rows that belong elsewhere.
        unchecked: bool,
    }

    /// What the columns and indexes of a table are called in the keys and values of a part that
    /// has been a table of its own. What it does not mention has the same number.
    PartLayout {
        columns: BTreeMap<u32, u32>,
        /// Of those in `columns`, by the id in the table.
        initial: BTreeMap<u32, OwnedValue>,
        indexes: BTreeMap<i64, IndexLayout>,
        /// How its rows are stored.
        layouts: Vec<Layout>,
    }

    IndexLayout {
        id: i64,
        epoch: i64,
    }

    Versioning {
        /// Index id of the past rows.
        id: i64,
        /// And of parts of large ones.
        parts: i64,
        implicit: bool,
    }

    /// A database of MySQL.
    Schema {
        /// For new tables.
        collation: Collated,
    }

    /// A procedure, a function, or what MariaDB's sql_mode=ORACLE and JavaScript have.
    Routine {
        name: String,
        params: String,
        returns: String,
        characteristics: String,
        body: String,
        deterministic: bool,
        /// Such as READS SQL DATA.
        access: String,
        security: String,
        comment: String,
        definer: String,
        sql_mode: String,
        /// Of the connection that created it.
        collation: String,
        created: Moment,
        altered: Moment,
        /// Empty for SQL.
        language: String,
        libraries: Vec<LibraryUse>,
    }

    LibraryUse {
        schema: String,
        name: String,
        alias: String,
    }

    /// Something to be done at a time, or at intervals.
    Event {
        id: i64,
        name: String,
        body: String,
        definer: String,
        sql_mode: String,
        time_zone: String,
        collation: String,
        comment: String,
        preserve: bool,
        status: String,
        /// The server that it was created on.
        originator: u32,
        /// For those that are due once.
        at: Option<Moment>,
        /// The interval in the smallest unit that `unit` has, such as months for YEAR_MONTH.
        every: i64,
        unit: String,
        starts: Option<Moment>,
        ends: Option<Moment>,
        created: Moment,
        altered: Moment,
    }

    /// A user or role with its privileges, which are bits.
    Account {
        plugin: String,
        /// Empty without a password.
        hash: Base64,
        /// That of RETAIN CURRENT PASSWORD.
        retained: Base64,
        locked: bool,
        expired: bool,
        /// Of the password in days, 0 for ever, nothing for the default.
        lifetime: Option<i64>,
        /// When the password was.
        changed: Moment,
        /// REQUIRE SSL.
        tls: bool,
        #[serde(rename = "attribute")]
        comment: String,
        /// The quotas of the account, which has none for storage.
        limits: TenantLimits,
        global: u64,
        /// Whether WITH GRANT OPTION.
        dynamic: BTreeMap<String, bool>,
        /// Names may be patterns.
        schemas: BTreeMap<String, u64>,
        tables: BTreeMap<String, BTreeMap<String, TableGrant>>,
        /// By "KIND name".
        routines: BTreeMap<String, BTreeMap<String, u64>>,
        /// Whether WITH ADMIN OPTION.
        roles: BTreeMap<AccountName, bool>,
        default_roles: Vec<AccountName>,
    }

    /// What an account may do with a table.
    TableGrant {
        all: u64,
        /// For single columns.
        columns: BTreeMap<String, u64>,
    }

    TenantLimits {
        connections: i64,
        /// Bytes, one copy.
        storage: i64,
        units: i64,
        burst_units: i64,
        burst_seconds: i64,
    }

    Tenant {
        id: i64,
        name: String,
        /// 0 if it has a user.
        port: u16,
        /// Logs in at the operator's port.
        user: String,
        state: String,
        limits: TenantLimits,
        created: Moment,
        /// To `state`.
        changed: Moment,
        branch: Option<Branch>,
        promoted: Option<Moment>,
    }

    /// A tenant that begins with what an instance had at a snapshot.
    Branch {
        /// A tenant, 0 for the operator's instance.
        parent: i64,
        snapshot: String,
        epoch: i64,
        below: i64,
        /// When it gets dropped.
        expires: Option<Moment>,
        /// For how long it lives after RESET in nanoseconds, 0 for ever.
        lifetime: i64,
        /// The statements that prepare it before anybody can connect.
        script: String,
        /// It is about to become independent.
        promoting: bool,
        /// By how many percent others may get slower by that.
        slowdown: i64,
    }

    /// Settings of the binary log.
    Binlog {
        on: bool,
        /// Changes whenever the log starts anew.
        epoch: i64,
        /// After how many seconds entries may be purged, 0 for never.
        expire: i64,
        /// binlog_row_image=MINIMAL.
        minimal: bool,
        /// Not all of the existing data is in the log yet.
        copying: bool,
        /// Replaces the server_uuid of the keyspace if the log has begun anew.
        uuid: String,
    }

    /// Text that is likely to occur in values, so that these can refer to it. It never changes.
    Dictionary {
        id: i64,
        name: String,
        data: Base64,
    }

    /// A spatial reference system.
    SpatialSystem {
        id: u32,
        name: String,
        organization: Option<String>,
        organization_id: u32,
        definition: String,
        description: Option<String>,
        dropped: bool,
    }

    Snapshots {
        /// Epoch of the last one.
        last: i64,
        list: Vec<Snapshot>,
        free: Vec<Freed>,
    }

    Snapshot {
        epoch: i64,
        name: String,
        created: Moment,
        /// Ids of tables from then on are not part of it.
        below: i64,
        max_history: i64,
        expires: Option<Moment>,
        implicit: bool,
        lost: Option<Moment>,
        promoted: Vec<i64>,
        released: Option<Moment>,
    }

    Freed {
        tenant: i64,
        since: Moment,
    }

    /// The global value of a system variable.
    Setting {
        /// `\N` for NULL, or the text that the front end makes of it.
        value: String,
        /// When and by whom it was set.
        time: Moment,
        user: String,
    }

    /// Settings of long and large transactions.
    Long {
        on: bool,
        /// How many bytes of history are kept at most, whoever may need them.
        max_history: i64,
        /// Allows transactions with more than 10 MB of changes.
        large: bool,
        /// Limits them if it is not 0.
        max_large: i64,
    }

    /// A large transaction.
    Pending {
        id: i64,
        /// It is committed.
        open: bool,
        bytes: i64,
        /// Bytes per second when they were stored.
        speed: f64,
        tables: Vec<PendingTable>,
    }

    PendingTable {
        id: i64,
        schema: String,
        name: String,
        written: bool,
    }
}

impl Long {
    /// How much history there is without the setting.
    pub const USUAL_HISTORY: i64 = 10 << 30;

    /// Reads the setting, which may not be there.
    pub fn read(b: Option<&[u8]>) -> Result<Long, String> {
        let mut l: Long = b.map_or_else(|| Ok(Long::default()), decode)?;
        if l.max_history == 0 {
            l.max_history = Self::USUAL_HISTORY;
        }
        Ok(l)
    }
}

/// Which server FunDB behaves like. It is stored by its name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Compat {
    #[default]
    MySql97,
    MySql80,
    MariaDb,
}

impl Compat {
    pub fn is_maria(self) -> bool {
        self == Compat::MariaDb
    }

    pub const ALL: [Compat; 3] = [Compat::MySql97, Compat::MySql80, Compat::MariaDb];

    pub fn name(self) -> &'static str {
        ["mysql9.7", "mysql8.0", "mariadb"][self as usize]
    }

    pub fn named(name: &str) -> Option<Compat> {
        Self::ALL
            .into_iter()
            .find(|c| c.name().eq_ignore_ascii_case(name))
    }
}

/// Returns a definition as it is stored. FoundationDB limits the size of a value, so long ones
/// are compressed, behind a byte that no JSON begins with.
pub fn encode<T: Serialize>(def: &T) -> Result<Vec<u8>, Error> {
    // Only maps with keys of other types and values that refuse it could fail.
    let b = serde_json::to_vec(def).map_err(|_| Error::Definition)?;
    if b.len() < LONG_DEFINITION {
        return Ok(b);
    }
    let out = deflate_all(&b, vec![1]);
    if b.len() > LONGEST_DEFINITION || out.len() > crate::row::PART_SIZE {
        Err(Error::Definition)
    } else {
        Ok(out)
    }
}

/// Reads what `encode` or the Go version has written.
pub fn decode<T: DeserializeOwned>(b: &[u8]) -> Result<T, String> {
    let long;
    let b = match b {
        [1, rest @ ..] => {
            long = inflate_all(rest, LONGEST_DEFINITION).map_err(|e| e.to_string())?;
            &long
        }
        _ => b,
    };
    serde_json::from_slice(b).map_err(|e| e.to_string())
}

impl Column {
    /// How its texts are compared.
    pub fn collation(&self) -> Collation {
        self.collation.0
    }

    /// Whether keys have the texts of the column as they are.
    pub fn exact_in_keys(&self) -> bool {
        self.kind.is_text() && (self.binary || self.collation() == Collation::Binary)
    }

    /// The largest value of an integer column.
    pub fn largest(&self) -> u64 {
        let bits = match self.kind {
            ColumnType::TinyInt => 8,
            ColumnType::SmallInt => 16,
            ColumnType::MediumInt => 24,
            ColumnType::Int => 32,
            ColumnType::Year => return 2155,
            ColumnType::Bit => return u64::MAX >> (64 - self.length.clamp(1, 64)),
            _ => 64,
        };
        u64::MAX >> (64 - bits + !self.unsigned as u32)
    }

    /// The value of an ENUM column with the number `n`.
    pub fn member(&self, n: u64) -> Value<'_> {
        let text = (n as usize)
            .checked_sub(1)
            .and_then(|i| self.members.get(i));
        Value {
            n,
            ..Value::text_of(crate::Kind::Enum, text.map_or(&[], |m| m.as_bytes()))
        }
    }

    /// The texts of the members of a SET with the bits `n`.
    pub fn members_text(&self, n: u64, out: &mut Vec<u8>) {
        for (_, m) in self
            .members
            .iter()
            .take(64)
            .enumerate()
            .filter(|(i, _)| n >> i & 1 != 0)
        {
            if !out.is_empty() {
                out.push(b',');
            }
            out.extend_from_slice(m.as_bytes());
        }
    }
}

impl Index {
    /// How many weights of its i-th column the index has, or 0 for the whole value.
    pub fn prefix(&self, i: usize) -> usize {
        self.prefixes.get(i).copied().unwrap_or(0)
    }

    /// Whether it is neither a FULLTEXT nor a VECTOR nor a SPATIAL one.
    pub fn is_ordinary(&self) -> bool {
        self.text.is_none() && self.vector.is_none() && self.spatial.is_none()
    }
}

impl Partitioning {
    /// The parts that have rows.
    pub fn leaves(&self) -> Box<dyn Iterator<Item = &Partition> + '_> {
        if self.sub.is_none() {
            Box::new(self.parts.iter())
        } else {
            Box::new(self.parts.iter().flat_map(|p| &p.sub))
        }
    }

    pub fn leaves_mut(&mut self) -> Box<dyn Iterator<Item = &mut Partition> + '_> {
        if self.sub.is_none() {
            Box::new(self.parts.iter_mut())
        } else {
            Box::new(self.parts.iter_mut().flat_map(|p| &mut p.sub))
        }
    }

    /// Has all parts begin with new keys, once the definition is stored.
    pub fn anew(&mut self) {
        for x in self.leaves_mut() {
            (x.id, x.layout, x.unchecked) = (0, None, false);
        }
    }
}

impl Table {
    /// The position of a visible column by its name.
    pub fn column(&self, name: &str) -> Option<usize> {
        self.columns
            .iter()
            .position(|c| !c.hidden && equal_names(&c.name, name))
    }

    /// Whether somebody is at work on the table, so that nobody else can change it.
    pub fn is_busy(&self) -> bool {
        let building = |ix: &Index| ix.state == IndexState::Building;
        self.rewrite.is_some() || self.indexes.iter().chain(&self.fulltext).any(building)
    }

    /// Finds an index by its name.
    pub fn index(&self, name: &str) -> Option<&Index> {
        self.indexes
            .iter()
            .chain(&self.fulltext)
            .find(|ix| equal_names(&ix.name, name))
    }

    /// A key that begins with these columns, in this order: nothing in it is the primary key, else
    /// it is the position of an index.
    pub fn leading(&self, columns: &[usize]) -> Option<Option<usize>> {
        let n = columns.len();
        let none = |desc: &[bool]| !desc.iter().take(n).any(|&d| d);
        if self.primary_key.starts_with(columns) && none(&self.key_desc) {
            return Some(None);
        }
        let begins = |ix: &Index| {
            ix.state == IndexState::Public
                && ix.prefixes.iter().take(n).all(|&p| p == 0)
                && none(&ix.desc)
                && ix.columns.starts_with(columns)
        };
        self.indexes.iter().position(begins).map(Some)
    }

    /// The columns that order the entries of an index.
    pub fn key_columns(&self, ix: &Index) -> Vec<usize> {
        ix.columns
            .iter()
            .chain(&self.primary_key)
            .copied()
            .collect()
    }

    /// Puts the indexes in the order that MySQL gives them: unique ones without NULL, other
    /// unique ones, the rest, in each case those on expressions last. This is also the order in
    /// which it looks for duplicates.
    pub fn sort_indexes(&mut self) {
        let columns = &self.columns;
        self.indexes.sort_by_key(|ix| {
            let any = |f: &dyn Fn(usize, &Column) -> bool| {
                ix.columns
                    .iter()
                    .enumerate()
                    .any(|(i, &c)| f(i, &columns[c]))
            };
            let nullable = any(&|_, c| !c.not_null);
            let partial = any(&|i, _| ix.prefix(i) > 0);
            (
                !ix.unique,
                nullable && ix.unique,
                partial && ix.unique,
                any(&|_, c| c.hidden),
            )
        });
    }
}

/// Compares names without case.
pub(crate) fn equal_names(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
        || a.chars()
            .flat_map(char::to_lowercase)
            .eq(b.chars().flat_map(char::to_lowercase))
}
