package store

import (
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/geo"
)

// ColumnType is the storage type of a column.
type ColumnType string

const (
	TinyInt       ColumnType = "tinyint"
	SmallInt      ColumnType = "smallint"
	MediumInt     ColumnType = "mediumint"
	IntType       ColumnType = "int"
	BigInt        ColumnType = "bigint"
	DecimalType   ColumnType = "decimal"
	DatetimeType  ColumnType = "datetime"
	Char          ColumnType = "char"
	Varchar       ColumnType = "varchar"
	TimestampType ColumnType = "timestamp"
	Text          ColumnType = "text" // of any size, see Column.Length
	DateType      ColumnType = "date"
	FloatType     ColumnType = "float" // stored with 32 bits of precision
	DoubleType    ColumnType = "double"
	TimeType      ColumnType = "time"
	YearType      ColumnType = "year" // an integer
	BitType       ColumnType = "bit"  // an unsigned integer of Length bits
	EnumType      ColumnType = "enum"
	SetType       ColumnType = "set"
	JSONType      ColumnType = "json"
	VectorType    ColumnType = "vector"   // of up to Length numbers
	GeometryType  ColumnType = "geometry" // see Column.Shape
	UUIDType      ColumnType = "uuid"
	Inet6Type     ColumnType = "inet6"
	Inet4Type     ColumnType = "inet4"
)

// LostInKeys tells whether a key does not tell the value, or only its beginning.
func (t ColumnType) LostInKeys() bool { return t.IsText() || t == VectorType || t == GeometryType }

// IsText reports whether the type is one of the text types.
func (t ColumnType) IsText() bool { return t == Char || t == Varchar || t == Text }

// IsTime reports whether the type is DATE, DATETIME or TIMESTAMP. The latter two
// differ only in range because the session time zone is always UTC.
func (t ColumnType) IsTime() bool { return t == DatetimeType || t == TimestampType || t == DateType }

// IsFloat reports whether the type is FLOAT or DOUBLE.
func (t ColumnType) IsFloat() bool { return t == FloatType || t == DoubleType }

// IsList reports whether the type is ENUM or SET.
func (t ColumnType) IsList() bool { return t == EnumType || t == SetType }

// IsInteger reports whether the type is one of the integer types, to which YEAR
// and BIT belong here.
func (t ColumnType) IsInteger() bool {
	return !t.IsText() && t != DecimalType && !t.IsTime() && !t.IsFloat() && t != TimeType && !t.IsList() && t != JSONType && t != VectorType && t != GeometryType && !t.IsAddress()
}

// Column describes one table column. ID is stable for the life of the table
// and is what stored rows refer to.
type Column struct {
	ID       int        `json:"id"`
	Name     string     `json:"name"`
	Type     ColumnType `json:"type"`
	Unsigned bool       `json:"unsigned,omitempty"`
	Length   int        `json:"length,omitempty"` // CHAR, VARCHAR: characters; TEXT: bytes; DECIMAL: digits
	Scale    int        `json:"scale,omitempty"`  // DECIMAL, DATETIME: digits after the point
	Binary   bool       `json:"binary,omitempty"` // text types: BINARY, VARBINARY, BLOB; Length is in bytes
	NotNull  bool       `json:"not_null,omitempty"`
	AutoInc  bool       `json:"auto_increment,omitempty"`
	Default  *Value     `json:"default,omitempty"` // nil: no default was declared
	// Hidden marks the generated key of a table declared without PRIMARY KEY.
	Hidden bool `json:"hidden,omitempty"`
	// DefaultNow and UpdateNow stand for DEFAULT and ON UPDATE CURRENT_TIMESTAMP.
	DefaultNow bool `json:"default_now,omitempty"`
	UpdateNow  bool `json:"update_now,omitempty"`
	// DefaultExpr is a DEFAULT (expression), Generated the expression of a
	// generated column, and Stored tells that its values are kept in the rows.
	DefaultExpr string `json:"default_expr,omitempty"`
	Generated   string `json:"generated,omitempty"`
	Stored      bool   `json:"stored,omitempty"`

	Collation Collation `json:"collation,omitempty"`
	Members   []string  `json:"members,omitempty"`  // ENUM, SET
	Display   int       `json:"display,omitempty"`  // width to show, for ZeroFill and TINYINT(1)
	ZeroFill  bool      `json:"zerofill,omitempty"` // show zeros up to that width
	Comment   string    `json:"comment,omitempty"`
	Invisible bool      `json:"invisible,omitempty"` // not part of SELECT *
	// Exact is set for a VECTOR column in which all values have Length numbers, as in
	// MariaDB. In MySQL that is only the limit.
	Exact bool `json:"exact,omitempty"`
	// Shape is what kind of geometries a GEOMETRY column has, 0 for any, and SRID the
	// spatial reference system that they need to be in, nil for any.
	Shape geo.Type `json:"shape,omitempty"`
	SRID  *uint32  `json:"srid,omitempty"`
	// RowTime tells that the column has the time at which a version of the row began or
	// ended, see versions.go. Implicit is set if the statement did not name it.
	RowTime  string `json:"row_time,omitempty"`
	Implicit bool   `json:"implicit,omitempty"`
	// Unversioned columns change without making a new version of the row.
	Unversioned bool `json:"unversioned,omitempty"`
	// Compression is nil for columns that are stored as they are.
	Compression *Compression `json:"compression,omitempty"`
	// Storage tells where the values of a text column are, see apart.go. Usually that depends
	// on how long they and the row are.
	Storage string `json:"storage,omitempty"`

	// Initial is the value of rows stored before the column was added.
	Initial *Value `json:"initial,omitempty"`
}

// Member returns the value of an ENUM or SET column with number n.
func (c *Column) Member(n uint64) Value {
	if c.Type == EnumType {
		v := Value{K: Enum, N: n}
		if n > 0 && n <= uint64(len(c.Members)) {
			v.S = c.Members[n-1]
		}
		return v
	}
	var in []string
	for i, m := range c.Members {
		if n&(1<<i) != 0 {
			in = append(in, m)
		}
	}
	return Value{K: Set, N: n, S: strings.Join(in, ",")}
}

// IndexState tells which statements may rely on an index.
type IndexState string

const (
	// IndexBuilding indexes are maintained by writers while existing rows are
	// still being backfilled.
	IndexBuilding IndexState = "building"
	IndexPublic   IndexState = "public"
)

// Index is a secondary index. Columns holds positions in Table.Columns.
type Index struct {
	ID      int64  `json:"id"`
	Name    string `json:"name"`
	Unique  bool   `json:"unique,omitempty"`
	Columns []int  `json:"columns"`
	// Prefixes tells, per column, how many collation weights the index holds,
	// 0 for all. It is empty if all columns are complete.
	Prefixes []int `json:"prefixes,omitempty"`
	// Desc tells which columns were declared DESC. Entries are ascending in any
	// case, as they can be read backwards.
	Desc      []bool     `json:"desc,omitempty"`
	Comment   string     `json:"comment,omitempty"`
	Invisible bool       `json:"invisible,omitempty"` // not to be used by queries
	State     IndexState `json:"state"`
	// Epoch is the last one when the index was added, see Snapshot.
	Epoch int64 `json:"epoch,omitempty"`
	// Past is the id of the entries for past rows of a versioned table.
	Past int64 `json:"past,omitempty"`
	// Period tells that rows with the same values in all columns but the last two, the end
	// and the start of a period, must not overlap in time.
	Period bool `json:"period,omitempty"`
	// Text is set for FULLTEXT indexes, see text.go.
	Text *TextIndex `json:"text,omitempty"`
	// Vector is set for VECTOR indexes, see vectors.go.
	Vector *VectorIndex `json:"vector,omitempty"`
	// Spatial is set for SPATIAL indexes, see spatial.go.
	Spatial *SpatialIndex `json:"spatial,omitempty"`

	// Include are the columns that INCLUDE names, and Bare tells that the index is not to hold
	// the texts of its key. Holds is what its entries do hold, see holds.go.
	Include []int `json:"include,omitempty"`
	Bare    bool  `json:"bare,omitempty"`
	Holds   []int `json:"holds,omitempty"`

	prefix []byte
	texts  []bool // places in the key from which texts can be taken
	given  []bool // the columns there
	has    []bool // columns of which entries have the values
}

// SortIndexes puts the indexes in the order that MySQL gives them: unique ones
// without NULL, other unique ones, the rest, in each case those on expressions
// last. This is also the order in which it looks for duplicates.
func (t *Table) SortIndexes() {
	rank := func(ix *Index) int {
		partial, nullable, computed := false, false, false
		for i, c := range ix.Columns {
			partial = partial || ix.Prefix(i) > 0
			nullable = nullable || !t.Columns[c].NotNull
			computed = computed || t.Columns[c].Hidden
		}
		rank := 0
		for _, later := range []bool{!ix.Unique, nullable && ix.Unique, partial && ix.Unique, computed} {
			if rank *= 2; later {
				rank++
			}
		}
		return rank
	}
	slices.SortStableFunc(t.Indexes, func(a, b *Index) int { return rank(a) - rank(b) })
}

// Prefix returns how many weights of its i-th key column the index holds, or 0
// if it holds the whole value.
func (ix *Index) Prefix(i int) int {
	if ix == nil || i >= len(ix.Prefixes) {
		return 0
	}
	return ix.Prefixes[i]
}

// Check is a CHECK constraint.
type Check struct {
	Name        string `json:"name"`
	Expr        string `json:"expr"`
	NotEnforced bool   `json:"not_enforced,omitempty"`
	Column      string `json:"column,omitempty"` // to whose definition it belongs, in MariaDB
	Period      bool   `json:"period,omitempty"` // it belongs to Table.Period
}

// Period is an application-time period of MariaDB: the columns Start and End, given by
// their positions, tell from when until when a row is true.
type Period struct {
	Name  string `json:"name"`
	Start int    `json:"start"`
	End   int    `json:"end"`
}

// Table is an immutable table definition. DDL replaces it, never edits it.
type Table struct {
	ID          int64     `json:"id"`
	Columns     []*Column `json:"columns"`
	PrimaryKey  []int     `json:"primary_key"` // positions in Columns
	Indexes     []*Index  `json:"indexes,omitempty"`
	NextIndexID int64     `json:"next_index_id"`
	Counting    Counting  `json:"counting,omitempty"`
	LogCopy     LogCopy   `json:"log_copy,omitempty"`
	// FullText are the FULLTEXT, VECTOR and SPATIAL indexes. Those with none of these fields
	// are from before FunDB built them, and are only remembered.
	FullText []*Index `json:"fulltext,omitempty"`
	// NextColumnID is above every column id used so far, 0 if no column was
	// ever dropped or added.
	NextColumnID int           `json:"next_column_id,omitempty"`
	Created      time.Time     `json:"created,omitzero"`
	Collation    Collation     `json:"collation,omitempty"` // for new columns
	Comment      string        `json:"comment,omitempty"`
	Checks       []*Check      `json:"checks,omitempty"`
	View         *View         `json:"view,omitempty"` // nil: a table
	Sequence     *Sequence     `json:"sequence,omitempty"`
	ForeignKeys  []*ForeignKey `json:"foreign_keys,omitempty"`
	// Triggers with the same time and event run in this order.
	Triggers []*Trigger `json:"triggers,omitempty"`
	// Rewrite is set while the rows are being copied to a new table.
	Rewrite *Rewrite `json:"rewrite,omitempty"`
	// Partitioning is nil for tables without partitions, see partition.go.
	Partitioning *Partitioning `json:"partitioning,omitempty"`
	// Versioning is nil for tables that do not keep past rows.
	Versioning *Versioning `json:"versioning,omitempty"`
	Period     *Period     `json:"period,omitempty"`
	KeyPeriod  bool        `json:"key_period,omitempty"` // as Index.Period, for the primary key

	Schema    string `json:"-"`
	Name      string `json:"-"`
	Temporary bool   `json:"-"`

	encoded   []byte // the definition as it is stored
	rowPrefix []byte
	bigPrefix []byte // parts of rows too large for one value
	autoKey   fdb.Key
	byName    map[string]int
	byID      places
	inPK      []bool
	keyOnly   []bool // stored in the row key alone
	stored    int    // columns stored in the row value
	packs     bool   // it has compressed columns
	external  bool   // some column is
	partial   []bool // columns whose stored values lack something, see restore
	initial   Row    // columns' values in rows that lack them, nil if all are NULL
	autoCol   int
	// rowIDs generates the hidden keys of a table that has a visible
	// AUTO_INCREMENT column too, hidden is their column; else nil and -1.
	rowIDs *Table
	hidden int

	divided   *divided // nil without partitions
	whole     *Table   // of which this is a part, else nil
	part      int      // which one
	unchecked bool     // see Partition

	// past is the table of the past rows, main the reverse. start and end are the
	// columns for the times, or -1.
	past, main *Table
	start, end int
}

// Column returns the position of a column by case-insensitive name, or -1.
func (t *Table) Column(name string) int {
	if t.byName == nil { // not stored yet
		return slices.IndexFunc(t.Columns, func(c *Column) bool { return !c.Hidden && strings.EqualFold(c.Name, name) })
	}
	if i, ok := t.byName[strings.ToLower(name)]; ok && !t.Columns[i].Hidden {
		return i
	}
	return -1
}

// Index returns the named index, or nil.
func (t *Table) Index(name string) *Index {
	for _, list := range [][]*Index{t.Indexes, t.FullText} {
		for _, ix := range list {
			if strings.EqualFold(ix.Name, name) {
				return ix
			}
		}
	}
	return nil
}

// AutoIncrement returns the position of the AUTO_INCREMENT column or of the
// hidden key, or -1.
func (t *Table) AutoIncrement() int { return t.autoCol }

// RowIDs returns the position of a hidden key that AutoIncrement does not
// return, or -1, and a table to allocate its values from.
func (t *Table) RowIDs() (int, *Table) { return t.hidden, t.rowIDs }

// InPrimaryKey reports whether column i is part of the primary key.
func (t *Table) InPrimaryKey(i int) bool { return t.inPK[i] }

// bind fills in the derived fields after the definition is decoded.
func (t *Table) bind(ks keyspace, schema, name string) {
	t.Schema, t.Name, t.initial = schema, name, nil
	t.rowPrefix = ks.rows(t.ID)
	t.bigPrefix = ks.big(t.ID)
	t.autoKey = ks.autoIncrement(t.ID)
	t.byName = make(map[string]int, len(t.Columns))
	t.byID = nil
	t.inPK = make([]bool, len(t.Columns))
	t.autoCol, t.hidden, t.rowIDs = -1, -1, nil
	for i, c := range t.Columns {
		t.byName[strings.ToLower(c.Name)] = i
		t.byID.put(c.ID, i)
		if c.AutoInc && c.Hidden {
			t.hidden = i
		} else if c.AutoInc {
			t.autoCol = i
		}
		if c.Initial != nil {
			if t.initial == nil {
				t.initial = make(Row, len(t.Columns))
			}
			t.initial[i] = *c.Initial
		}
	}
	if t.autoCol < 0 {
		t.autoCol, t.hidden = t.hidden, -1
	} else if t.hidden >= 0 {
		t.rowIDs = &Table{ID: -t.ID, autoKey: ks.autoIncrement(-t.ID)}
	}
	for _, i := range t.PrimaryKey {
		t.inPK[i] = true
	}
	// Keys hold collation weights of text, so text is stored in the value too.
	t.keyOnly = make([]bool, len(t.Columns))
	t.stored, t.packs = 0, false
	t.partial, t.external = make([]bool, len(t.Columns)), false
	for i, c := range t.Columns {
		if t.keyOnly[i] = t.inPK[i] && !c.Type.IsText(); !t.keyOnly[i] {
			t.stored++
		}
		t.packs = t.packs || c.Compression != nil
		t.external = t.external || c.Storage == External
		t.partial[i] = c.Collation != 0 || c.Type.IsList()
	}
	for _, list := range [][]*Index{t.Indexes, t.FullText} {
		for _, ix := range list {
			ix.prefix = ks.index(t.ID, ix.ID)
			t.bindHolds(ix)
			if ix.Spatial != nil {
				ix.Spatial = ix.Spatial.bind()
			}
		}
	}
	if t.divided = nil; t.Partitioning != nil {
		t.divided = &divided{ks: ks, base: len(ks.key()), rows: ks.key("r")}
	}
	t.bindPast(ks)
}

// Bound returns a new definition so that its columns can be looked up. It is not for
// looking at rows.
func (t *Table) Bound(schema, name string) *Table {
	def := t.copied()
	def.bind("", schema, name)
	return def
}

// copied returns a copy that can be bound. Definitions in the catalog are used by
// many transactions at a time, so what bind changes must not be shared.
func (t *Table) copied() *Table {
	def := *t
	for _, list := range []*[]*Index{&def.Indexes, &def.FullText} {
		*list = slices.Clone(*list)
		for i, ix := range *list {
			x := *ix
			(*list)[i] = &x
		}
	}
	return &def
}

// Schema is a MySQL database.
type Schema struct {
	Name      string    `json:"-"`
	Collation Collation `json:"collation,omitempty"` // for new tables

	Tables   map[string]*Table   `json:"-"`
	Routines map[string]*Routine `json:"-"` // see Catalog.Routine
	Events   map[string]*Event   `json:"-"` // see Catalog.Event
}

// Catalog is an immutable snapshot of every schema, valid as long as own is the
// keyspace's version.
type Catalog struct {
	// version is a metadata version of the cluster at which the catalog was
	// valid. It comes with every transaction, but changes with the definitions
	// of other keyspaces too.
	version atomic.Pointer[[]byte]
	own     []byte
	branch  bool // it is that of a branch
	Schemas map[string]*Schema
	// Accounts are in the order in which they apply to clients.
	Accounts []*Account
	Binlog   Binlog
	Compat   Compat
	// Dictionaries are those for compressed columns, ordered by name.
	Dictionaries []*Dictionary
	// Systems are the spatial reference systems that differ from those built in.
	Systems   map[uint32]*SpatialSystem
	snapshots *snapshots
	long      Long
	pending   []*pending
	over      []*fdb.Over // for those of them that are open
	prepares  bool        // there can be prepared transactions, see prepared.go
	shared    *Catalog    // see Shared

	partsOnce sync.Once
	parts     map[[2]int64]bool // see has

	childOnce sync.Once
	children  map[[2]string][]Child
}

// Shared returns the catalog without the session's temporary tables.
func (c *Catalog) Shared() *Catalog {
	if c.shared != nil {
		return c.shared
	}
	return c
}

// Table looks up a table; both results are nil-safe.
func (c *Catalog) Table(schema, name string) *Table {
	if s := c.Schemas[schema]; s != nil {
		return s.Tables[name]
	}
	return nil
}

// keyspace builds FunDB keys. Everything lives under one tuple-encoded prefix
// so that several FunDB instances, or other layers, can share a cluster.
//
//	(ks, "m", "id")                         next object id
//	(ks, "m", "v")                          changes with every definition
//	(ks, "m", "s", schema)                  schema marker
//	(ks, "m", "t", schema, table)           table definition (JSON)
//	(ks, "m", "p", schema, kind and name)   stored procedure or function (JSON)
//	(ks, "m", "n", schema, name)            event (JSON)
//	(ks, "j", ...)                          when events are due, see event.go
//	(ks, "t", ...)                          prepared transactions, see prepared.go
//	(ks, "m", "u", user, host)              account with its privileges (JSON)
//	(ks, "m", "d", name)                    compression dictionary (JSON)
//	(ks, "m", "g", SRID)                    spatial reference system (JSON)
//	(ks, "l", name)                         lock of GET_LOCK (owner, connection, version until which it is valid)
//	(ks, "o", ...)                          binary log, see binlog.go
//	(ks, "a", tableID)                      next AUTO_INCREMENT value
//	(ks, "w", tableID, ...)                 work on a table, see rewrite.go and backfill
//	(ks, "r", tableID, pk...)               row
//	(ks, "b", tableID, pk..., n)            n-th part of a large row
//	(ks, "i", tableID, indexID, cols..., pk...)  non-unique index entry
//	(ks, "i", tableID, indexID, cols...)         unique index entry -> pk
type keyspace string

func (k keyspace) key(e ...tuple.TupleElement) fdb.Key {
	return append(tuple.Tuple{string(k)}.Pack(), tuple.Tuple(e).Pack()...)
}

func (k keyspace) nextID() fdb.Key                { return k.key("m", "id") }
func (k keyspace) version() fdb.Key               { return k.key("m", "v") }
func (k keyspace) schemas() fdb.Key               { return k.key("m", "s") }
func (k keyspace) schema(s string) fdb.Key        { return k.key("m", "s", s) }
func (k keyspace) tables() fdb.Key                { return k.key("m", "t") }
func (k keyspace) table(s, t string) fdb.Key      { return k.key("m", "t", s, t) }
func (k keyspace) autoIncrement(id int64) fdb.Key { return k.key("a", id) }
func (k keyspace) name(n string) fdb.Key          { return k.key("l", n) }
func (k keyspace) peers() fdb.Key                 { return k.key("v") }
func (k keyspace) job(id int64) []byte            { return k.key("w", id) } // see rewrite.go
func (k keyspace) nothing() fdb.Key               { return k.key("n") }     // never read or set
func (k keyspace) rows(id int64) []byte           { return k.key("r", id) }
func (k keyspace) big(id int64) []byte            { return k.key("b", id) }
func (k keyspace) index(id, ix int64) []byte      { return k.key("i", id, ix) }
func (k keyspace) indexes(id int64) []byte        { return k.key("i", id) }

// prefixRange covers every key that extends prefix with tuple elements.
func prefixRange(prefix []byte) fdb.KeyRange {
	return fdb.KeyRange{Begin: appendKey(prefix, 0x00), End: appendKey(prefix, 0xff)}
}

func appendKey(prefix []byte, suffix ...byte) fdb.Key {
	k := make([]byte, 0, len(prefix)+len(suffix))
	return append(append(k, prefix...), suffix...)
}

// places has the positions of columns by their ids, which are small numbers: one more than the
// position for those that there are. It is looked at for every value of every row.
type places []int32

func (p *places) put(id, at int) {
	for len(*p) <= id {
		*p = append(*p, 0)
	}
	(*p)[id] = int32(at) + 1
}

func (p places) at(id uint64) (int, bool) {
	if id >= uint64(len(p)) || p[id] == 0 {
		return 0, false
	}
	return int(p[id]) - 1, true
}
