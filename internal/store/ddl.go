package store

import (
	"bytes"
	"cmp"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Errors returned by DDL operations.
var (
	ErrSchemaExists = errors.New("schema exists")
	ErrNoSchema     = errors.New("no such schema")
	ErrTableExists  = errors.New("table exists")
	ErrNoTable      = errors.New("no such table")
	ErrIndexExists  = errors.New("index exists")
	ErrNoIndex      = errors.New("no such index")
	ErrTableChanged = errors.New("table was changed by another DDL statement")

	errTableTooBig = errors.New("table is too large to rewrite in one transaction")
	errTableBusy   = errors.New("table is being altered")
)

const (
	maxRetries = 30

	// Rows indexed per backfill transaction. Batches shrink when they
	// conflict with concurrent writers and grow again when they do not.
	minBackfill = 50
	maxBackfill = 2000

	// maxRewrite is the most data, in bytes, that ALTER TABLE rewrites in one
	// transaction, whose limit is 10 MB including keys. See rewrite.go for more.
	maxRewrite = 4 << 20

	// ddlWait is how often a DDL statement looks whether another is done.
	ddlWait = 50 * time.Millisecond
)

// update runs fn in a transaction, retrying conflicts and other transient errors.
func (d *DB) update(fn func(*Txn) error) error {
	t, err := d.Begin()
	if err != nil {
		return err
	}
	defer t.Rollback()
	for try := 1; ; try++ {
		if err = fn(t); err == nil {
			err = t.Commit()
		}
		var fe fdb.Error
		if err == nil || !errors.As(err, &fe) || fe.Code == ErrCommitUnknownResult || try == maxRetries {
			return err
		}
		if t.Retry(fe) != nil {
			return err
		}
	}
}

// ddl runs fn in a transaction that also changes the metadata version, so that
// every transaction started afterwards sees the change. Those that have used the
// old definition of a table and write cannot commit any more. DDL statements
// exclude each other.
func (d *DB) ddl(fn func(*Txn, *Catalog) error) error {
	var since, held time.Time // for prepared transactions
	for {
		err := d.ddlNow(fn)
		if !errors.Is(err, errTableBusy) {
			return err
		}
		if d.helpLarge(err) {
			continue
		}
		var prepared preparedBusy
		if errors.As(err, &prepared) {
			now := time.Now()
			if since.IsZero() {
				since = now
			}
			if d.patience != nil && now.Sub(since) >= d.patience() {
				return ErrLockTimeout
			}
			if now.Sub(held) > holdEvery && prepared.table != 0 {
				held = now
				if err := d.holdTable(prepared.table); err != nil {
					return err
				}
			}
		}
		if err := d.pause(ddlWait); err != nil {
			return err
		}
	}
}

// pause waits, unless the statement has to end.
func (d *DB) pause(t time.Duration) error {
	if d.stopped != nil {
		if err := d.stopped(); err != nil {
			return err
		}
	}
	time.Sleep(t)
	return nil
}

// ddlNow is ddl, but fails if another statement is at work on the table.
func (d *DB) ddlNow(fn func(*Txn, *Catalog) error) error {
	return d.update(func(t *Txn) error {
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		if err := t.tr.AddReadConflictKey(d.ks.version()); err != nil {
			return err
		}
		if d.closed != nil {
			if err := d.closed(t); err != nil {
				return err
			}
		}
		if d.guard != nil {
			if err := d.guard(t); err != nil {
				return err
			}
		}
		if err := fn(t, c); err != nil {
			return err
		}
		if !t.steps {
			if err := t.disturbs(c); err != nil {
				return err
			}
			if err := t.disturbsPrepared(c); err != nil {
				return err
			}
		}
		if t.dirty {
			// A versionstamp of 10 bytes at offset 0, then the 4-byte offset.
			t.tr.SetVersionstampedValue(metadataVersionKey, make([]byte, 14))
			t.tr.SetVersionstampedValue(d.ks.version(), make([]byte, 14))
		}
		return nil
	})
}

func (t *Txn) putTable(schema, name string, def *Table) error {
	if now := t.catalog.Table(schema, name); !t.working && (now != nil && now.Rewrite != nil || def.Rewrite != nil) {
		return errTableBusy
	}
	if err := cmp.Or(t.catalog.known(def), t.catalog.systemsOf(def)); err != nil {
		return err
	}
	b, err := encodeTable(def)
	if err != nil {
		return err
	}
	t.set(t.db.ks.table(schema, name), b)
	return nil
}

// CreateSchema creates a MySQL database.
func (d *DB) CreateSchema(name string, coll Collation) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		if c.Schemas[name] != nil {
			return ErrSchemaExists
		}
		t.define(Definition{Kind: SchemaCreated, Schema: name, Collation: coll})
		return t.putSchema(name, Schema{Collation: coll})
	})
}

// AlterSchema changes the default collation of a database.
func (d *DB) AlterSchema(name string, coll Collation) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		if c.Schemas[name] == nil {
			return ErrNoSchema
		}
		t.define(Definition{Kind: SchemaAltered, Schema: name, Collation: coll})
		return t.putSchema(name, Schema{Collation: coll})
	})
}

func (t *Txn) putSchema(name string, s Schema) error {
	b, err := json.Marshal(s)
	if err == nil {
		t.set(t.db.ks.schema(name), b)
	}
	return err
}

// DropSchema drops a database with its tables and returns how many there were.
func (d *DB) DropSchema(name string) (n int, err error) {
	err = d.ddl(func(t *Txn, c *Catalog) error {
		s := c.Schemas[name]
		if s == nil {
			return ErrNoSchema
		}
		n = len(s.Tables)
		for _, tab := range s.Tables {
			t.dropTable(tab)
		}
		if err := t.clearEach(prefixRange(d.ks.key("m", "p", name))); err != nil {
			return err
		}
		for _, e := range s.Events {
			t.clear(d.ks.event(name, e.Name))
			if err := t.forgetEvent(e); err != nil {
				return err
			}
		}
		if len(s.Events) > 0 {
			if err := t.wakeForEvents(c); err != nil {
				return err
			}
		}
		t.clear(d.ks.schema(name))
		t.define(Definition{Kind: SchemaDropped, Schema: name})
		return t.forgetRoutines(c, name, "")
	})
	return n, err
}

// CreateTable stores def, assigning its id. autoStart > 1 sets the first
// AUTO_INCREMENT value.
func (d *DB) CreateTable(schema, name string, def Table, autoStart uint64) error {
	return d.createTable(schema, name, def, autoStart, false)
}

// CreateOrReplaceTable drops the table that has the name, if any, in the same
// step.
func (d *DB) CreateOrReplaceTable(schema, name string, def Table, autoStart uint64) error {
	return d.createTable(schema, name, def, autoStart, true)
}

func (d *DB) createTable(schema, name string, def Table, autoStart uint64, replace bool) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		s := c.Schemas[schema]
		if s == nil {
			return ErrNoSchema
		}
		if old := s.Tables[name]; old != nil {
			if !replace || old.View != nil {
				return ErrTableExists
			}
			t.dropTable(old)
			if err := freeChecks(c, schema, name, def.Checks, map[[2]string]*Table{{schema, name}: nil}); err != nil {
				return err
			}
		}
		def.anew()
		if err := t.newTableID(&def); err != nil {
			return err
		}
		def.LogCopy = LogComplete
		bound := def.Bound(schema, name)
		t.define(Definition{Kind: TableCreated, Schema: schema, Name: name, New: bound, Start: autoStart, Replace: replace})
		if autoStart > 1 {
			t.set(d.ks.autoIncrement(def.ID), binary.BigEndian.AppendUint64(nil, autoStart))
		}
		if err := t.touch(c, def.ForeignKeys); err != nil {
			return err
		}
		return t.putTable(schema, name, &def)
	})
}

// allocateIDs returns the first of n ids that no object of the keyspace has had.
func (t *Txn) allocateIDs(n int) (int64, error) {
	b, err := t.tr.Get(t.db.ks.nextID()).Get()
	if err != nil {
		return 0, err
	}
	id := uint64(1)
	if len(b) == 8 {
		id = binary.BigEndian.Uint64(b)
	}
	t.set(t.db.ks.nextID(), binary.BigEndian.AppendUint64(nil, id+uint64(n)))
	return int64(id), nil
}

func (t *Txn) newTableID(def *Table) error {
	id, err := t.allocateIDs(1)
	if err != nil {
		return err
	}
	def.indexPast()
	if def.Counting = Counted; def.Sequence != nil {
		def.Counting = NotCounted
	}
	def.ID, def.Created = id, time.Now().UTC().Truncate(time.Second)
	return t.partIDs(def)
}

// TruncateTable replaces a table by an empty one with the same definition.
func (d *DB) TruncateTable(schema, name string) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		cur := c.Table(schema, name)
		if cur == nil {
			return ErrNoTable
		}
		def := *cur
		t.dropTable(cur)
		def.anew()
		if err := t.newTableID(&def); err != nil {
			return err
		}
		if def.LogCopy == LogCopying {
			def.LogCopy = LogComplete
		}
		t.define(Definition{Kind: TableTruncated, Schema: schema, Name: name})
		return t.putTable(schema, name, &def)
	})
}

// RenameTables renames tables in order, all or none. Each element holds the old
// schema and name and the new ones.
func (d *DB) RenameTables(renames [][4]string) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		now := map[[2]string]*Table{}
		at := func(schema, name string) *Table {
			if tab, moved := now[[2]string{schema, name}]; moved {
				return tab
			}
			return c.Table(schema, name)
		}
		for i, r := range renames {
			tab := at(r[0], r[1])
			switch {
			case tab == nil:
				return ErrNoTable
			case c.Schemas[r[2]] == nil:
				return ErrNoSchema
			case at(r[2], r[3]) != nil:
				return ErrTableExists
			}
			now[[2]string{r[0], r[1]}], now[[2]string{r[2], r[3]}] = nil, tab
			if err := followRenames(c, renames[i:i+1], now); err != nil {
				return err
			}
			if err := freeChecks(c, r[2], r[3], now[[2]string{r[2], r[3]}].Checks, now); err != nil {
				return err
			}
		}
		for n, tab := range now {
			if tab == nil {
				t.clear(d.ks.table(n[0], n[1]))
			} else if err := t.putTable(n[0], n[1], tab); err != nil {
				return err
			}
		}
		t.define(Definition{Kind: TablesRenamed, Renames: renames})
		return nil
	})
}

// A CheckNameError reports a constraint that cannot have its name.
type CheckNameError struct {
	Name string
	Long bool // rather than taken
}

func (e *CheckNameError) Error() string { return "bad name of a constraint: " + e.Name }

// RenamedChecks returns copies of checks with the names that they get when
// their table is renamed.
func RenamedChecks(checks []*Check, from, to string) (out []*Check) {
	for _, k := range checks {
		own := *k
		if n, generated := strings.CutPrefix(k.Name, from+"_chk_"); generated {
			own.Name = to + "_chk_" + n
		}
		out = append(out, &own)
	}
	return out
}

// FreeChecks returns a *CheckNameError if a table cannot have constraints with
// the names of checks: they are unique within a schema.
func (c *Catalog) FreeChecks(schema, name string, checks []*Check) error {
	return freeChecks(c, schema, name, checks, nil)
}

func freeChecks(c *Catalog, schema, name string, checks []*Check, now map[[2]string]*Table) error {
	if len(checks) == 0 || c.Schemas[schema] == nil || c.Compat == MariaDB { // where they only have to be unique in the table
		return nil
	}
	taken := map[string]bool{}
	add := func(at [2]string, t *Table) {
		if t != nil && at[0] == schema && at[1] != name {
			for _, k := range t.Checks {
				taken[strings.ToLower(k.Name)] = !k.Period // whose name is that of the period
			}
		}
	}
	for _, t := range c.Schemas[schema].Tables {
		if at := [2]string{t.Schema, t.Name}; now[at] == nil {
			if _, moved := now[at]; !moved {
				add(at, t)
			}
		}
	}
	for at, t := range now {
		add(at, t)
	}
	for _, k := range checks {
		if long := utf8.RuneCountInString(k.Name) > 64; long || !k.Period && taken[strings.ToLower(k.Name)] {
			return &CheckNameError{k.Name, long}
		}
	}
	return nil
}

// renamedKeys returns copies of keys, with fn applied to those that refer to a
// table.
func renamedKeys(keys []*ForeignKey, to [2]string, fn func(*ForeignKey)) (out []*ForeignKey) {
	for _, k := range keys {
		own := *k
		own.Parent = slices.Clone(k.Parent)
		if own.Schema == to[0] && own.Table == to[1] {
			fn(&own)
		}
		out = append(out, &own)
	}
	return out
}

// followRenames makes foreign keys refer to the new names of tables.
func followRenames(c *Catalog, renames [][4]string, now map[[2]string]*Table) error {
	for _, r := range renames {
		to := [2]string{r[2], r[3]}
		moved := *now[to]
		moved.ForeignKeys = renamedKeys(moved.ForeignKeys, to, func(*ForeignKey) {})
		for _, k := range moved.ForeignKeys {
			if n, generated := strings.CutPrefix(k.Name, r[1]+"_ibfk_"); generated {
				if k.Name = r[3] + "_ibfk_" + n; utf8.RuneCountInString(k.Name) > 64 {
					return &CheckNameError{k.Name, true}
				}
			}
		}
		moved.Checks = RenamedChecks(moved.Checks, r[1], r[3])
		now[to] = &moved
		for _, s := range c.Schemas {
			for _, t := range s.Tables {
				at := [2]string{t.Schema, t.Name}
				if tab, touched := now[at]; touched && tab == nil {
					continue
				} else if touched {
					t = tab
				}
				followRename(t, at, r, now)
			}
		}
		for at, t := range now {
			if t != nil && c.Table(at[0], at[1]) == nil {
				followRename(t, at, r, now)
			}
		}
	}
	return nil
}

func followRename(t *Table, at [2]string, r [4]string, now map[[2]string]*Table) {
	from := [2]string{r[0], r[1]}
	if !slices.ContainsFunc(t.ForeignKeys, func(k *ForeignKey) bool { return k.Schema == from[0] && k.Table == from[1] }) {
		return
	}
	def := *t
	def.ForeignKeys = renamedKeys(t.ForeignKeys, from, func(k *ForeignKey) { k.Schema, k.Table = r[2], r[3] })
	now[at] = &def
}

// Change is a new definition for a table.
type Change struct {
	Def *Table
	// Convert turns a row of the old definition into one of the new; it is
	// nil if the stored rows remain valid.
	// It returns nil for a row that goes.
	Convert func(Row) (Row, error)
	// Renamed has the new names of columns by their old ones.
	Renamed map[string]string
	// Clause is a change of partitions for the binary log, see Definition.
	Clause string
}

// AlterTable replaces a table's definition by what fn makes of it. Rows of small
// tables are rewritten within the same transaction, those of others by copying
// them while the table stays in use. That is also for small ones that others change
// so often that the transaction would never succeed.
func (d *DB) AlterTable(schema, name string, fn func(*Table) (*Change, error)) error {
	attempts, copies := 0, false
	err := d.ddl(func(t *Txn, c *Catalog) error {
		cur := c.Table(schema, name)
		if cur == nil {
			return ErrNoTable
		}
		if err := t.freeOfPrepared(c, cur); err != nil {
			return err
		}
		from := cur
		if d.IsBranch() { // the instance may add something with the same id
			own := *cur
			own.NextIndexID, from = max(cur.NextIndexID, branchIndexes), &own
		}
		ch, err := fn(from)
		if err != nil {
			return err
		}
		if cur.LogCopy == LogCopying && ch.Convert != nil {
			return ErrLogCopying // the keys may change, and with them what has been copied
		}
		if copies = ch.Convert != nil; copies {
			if cur.building() {
				return errTableBusy
			}
			if attempts++; attempts > 3 {
				return errTableTooBig
			}
		}
		if err := t.change(cur, ch); err != nil {
			return err
		}
		return t.settle(c, cur, ch)
	})
	var fe fdb.Error
	if errors.Is(err, errTableTooBig) || copies && errors.As(err, &fe) && fe.Code == ErrTransactionTooLarge {
		return d.rewriteOnline(schema, name, fn)
	}
	return err
}

// building reports whether an index is not complete yet.
func (t *Table) building() bool {
	return slices.ContainsFunc(t.everyIndex(), func(x *Index) bool { return x.State == IndexBuilding })
}

// settle stores the new definition of table cur along with what depends on it.
func (t *Txn) settle(c *Catalog, cur *Table, ch *Change) error {
	schema, name := cur.Schema, cur.Name
	ch.Def.LogCopy = cur.LogCopy
	if len(ch.Def.ForeignKeys) > len(cur.ForeignKeys) {
		if err := t.touch(c, ch.Def.ForeignKeys); err != nil {
			return err
		}
	}
	for _, kid := range c.Children(schema, name) {
		if len(ch.Renamed) == 0 {
			break
		}
		tab := *kid.Table
		if kid.Table == cur {
			tab = *ch.Def
		}
		if tab.ForeignKeys = renamedKeys(tab.ForeignKeys, [2]string{schema, name}, func(k *ForeignKey) {
			for i, p := range k.Parent {
				if n := ch.Renamed[strings.ToLower(p)]; n != "" {
					k.Parent[i] = n
				}
			}
		}); kid.Table == cur {
			ch.Def.ForeignKeys = tab.ForeignKeys
		} else if err := t.putTable(tab.Schema, tab.Name, &tab); err != nil {
			return err
		}
	}
	t.define(Definition{Kind: TableAltered, Schema: schema, Name: name, Old: cur, New: ch.Def.Bound(schema, name), Clause: ch.Clause})
	return t.putTable(schema, name, ch.Def)
}

// change makes what is stored for table cur fit its new definition.
func (t *Txn) change(cur *Table, ch *Change) error {
	if ch.Convert != nil {
		return t.rewrite(cur, ch)
	}
	ch.Def.Counting = cur.Counting
	for _, ix := range cur.everyIndex() {
		if !slices.ContainsFunc(ch.Def.everyIndex(), func(x *Index) bool { return x.ID == ix.ID }) {
			t.clearIndex(cur, ix)
		}
	}
	if cur.divided == nil {
		ch.Def.indexPast()
		t.clearPast(cur, ch.Def)
		return nil
	}
	t.clearParts(idsOf(goneParts(cur, ch.Def)))
	return t.partIDs(ch.Def)
}

func (t *Txn) rewrite(cur *Table, ch *Change) error {
	def := ch.Def
	// Other servers may have reserved automatic values for the old columns.
	if err := t.renew(def); err != nil {
		return err
	}
	def.bind(t.db.ks, cur.Schema, cur.Name)
	var rows []Row
	size := 0
	for _, r := range cur.rangesFor(def) {
		it := cur.wholeRows(t.tr.Snapshot(), t.tr.GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).Iterator(), nil)
		for it.Advance() {
			kv, err := it.Get()
			if err != nil {
				return err
			}
			from := cur.holding(kv.Key)
			row, err := from.DecodeRow(kv.Key, kv.Value)
			if err != nil {
				return err
			}
			if size += len(kv.Key) + max(len(kv.Value), row.textBytes()); size > maxRewrite {
				return errTableTooBig
			}
			if row, err = ch.Convert(row); err != nil {
				return err
			}
			if row != nil {
				rows = append(rows, row)
			}
		}
	}
	if err := def.allApart(rows); err != nil {
		return err
	}
	added := map[int64]int64{}
	used := map[string]bool{}
	largest := uint64(0)
	if slices.ContainsFunc(def.FullText, func(ix *Index) bool { return ix.Vector != nil }) {
		t.places(def)
	}
	for _, row := range rows {
		if t.weight > 2*maxRewrite { // there are many indexes
			return errTableTooBig
		}
		if h := def.hiddenColumn(); h >= 0 {
			largest = numbered(cur, def, row, largest)
		}
		def, err := def.leaf(row)
		if err != nil {
			return err
		}
		added[def.ID]++
		k := def.RowKey(row)
		if used[string(k)] {
			return def.duplicate(nil, row)
		}
		used[string(k)] = true
		val, parts := def.storedRow(def.EncodeRow(row, t.db.packing()))
		t.set(k, val)
		for i, p := range parts {
			t.set(def.partKey(k, i), p)
		}
		for _, ix := range def.Indexes {
			k, v, unique := def.indexEntry(ix, row)
			if unique {
				if used[string(k)] {
					return def.duplicate(ix, row)
				}
				used[string(k)] = true
			}
			t.set(k, v)
		}
		for _, ix := range def.FullText {
			if ix.built() {
				def.entries(ix, row, t.set)
			}
		}
	}
	if cur.past != nil && def.past != nil {
		if err := t.rewritePast(cur.past, def.past, ch, size); err != nil {
			return err
		}
	}
	if err := t.moveCounters(cur, def, largest); err != nil {
		return err
	}
	t.clearOld(cur, def)
	if cur.Temporary {
		return nil
	}
	for id, n := range added {
		if err := t.addCount(id, 0, n); err != nil {
			return err
		}
	}
	return nil
}

// Stats estimates the number of rows of a table and the bytes that its rows and
// its indexes take.
func (t *Txn) Stats(tab *Table) (rows, data, indexes int64, err error) {
	const sample = 1000
	if tab.divided != nil {
		parts, err := t.PartStates(tab)
		for _, p := range parts {
			rows, data, indexes = rows+p.Rows, data+p.Data, indexes+p.Indexes
		}
		return rows, data, indexes, err
	}
	view := t.tr.Snapshot()
	r := prefixRange(tab.rowPrefix)
	first := view.GetRange(r, fdb.RangeOptions{Limit: sample, Mode: fdb.StreamingModeWantAll})
	dataSize := view.GetEstimatedRangeSizeBytes(r)
	bigSize := view.GetEstimatedRangeSizeBytes(prefixRange(tab.bigPrefix))
	indexSize := view.GetEstimatedRangeSizeBytes(prefixRange(t.db.ks.indexes(tab.ID)))
	kvs, err := first.GetSliceWithError()
	if err != nil {
		return 0, 0, 0, err
	}
	var big int64
	for _, x := range []struct {
		to   *int64
		from fdb.FutureInt64
	}{{&data, dataSize}, {&big, bigSize}, {&indexes, indexSize}} {
		if *x.to, err = x.from.Get(); err != nil {
			return 0, 0, 0, err
		}
	}
	read := int64(0)
	for _, kv := range kvs {
		read += int64(len(kv.Key) + len(kv.Value))
	}
	rows = int64(len(kvs))
	if data = max(data, read); rows == sample {
		rows = data * sample / read
		if n, ok, err := t.Count(tab); err == nil && ok {
			rows = n
		}
	}
	return rows, data + big, indexes, nil
}

func (t *Txn) dropTable(tab *Table) {
	t.clear(t.db.ks.table(tab.Schema, tab.Name))
	t.clearTable(tab)
}

func (t *Txn) clearTable(tab *Table) {
	if tab.Temporary { // which snapshots do not have
		t.clearStored(tab.ID)
		return
	}
	t.clearID(tab.ID)
	t.clearParts(tab.Partitioning.ids())
	if tab.Rewrite != nil {
		t.clearID(tab.Rewrite.ID)
		t.clearParts(tab.Rewrite.ids())
	}
}

// clearOld is clearTable for a table whose rewritten rows have got a new definition, which
// may still have some of its parts.
func (t *Txn) clearOld(old, def *Table) {
	if old.Temporary {
		t.clearStored(old.ID)
		return
	}
	t.clearID(old.ID)
	if old.divided != nil {
		t.clearParts(idsOf(goneParts(old, def)))
	}
}

// clearID removes all that is stored for the table with that id, now or once no
// snapshot needs it.
func (t *Txn) clearID(id int64) {
	if s := t.catalog.snapshots; s.has(id) {
		t.set(t.db.ks.grave(s.Last, id), nil)
		t.clearRange(prefixRange(t.db.ks.job(id)))
		return
	}
	t.clearStored(id)
}

func (t *Txn) clearStored(id int64) {
	ks := t.db.ks
	t.dirty = true
	t.tr.Clear(ks.autoIncrement(id))
	t.tr.Clear(ks.autoIncrement(-id))
	t.tr.Clear(ks.flipped(id))
	for _, prefix := range [][]byte{ks.rows(id), ks.big(id), ks.indexes(id), ks.counts(id), ks.job(id)} {
		t.clearRange(prefixRange(prefix))
	}
	t.clear(ks.counted(id))
}

// DropTables drops the named tables that exist, all or none, and returns the
// missing ones. Unless ifExists, a missing table fails the whole call.
func (d *DB) DropTables(names [][2]string, ifExists bool) (missing [][2]string, err error) {
	err = d.ddl(func(t *Txn, c *Catalog) error {
		missing = nil
		var found []*Table
		for _, n := range names {
			if tab := c.Table(n[0], n[1]); tab != nil && tab.View == nil {
				found = append(found, tab)
			} else {
				missing = append(missing, n)
			}
		}
		if len(missing) > 0 && !ifExists {
			return ErrNoTable
		}
		var gone [][2]string
		for _, tab := range found {
			t.dropTable(tab)
			if tab.Sequence == nil {
				gone = append(gone, [2]string{tab.Schema, tab.Name})
			}
		}
		if len(gone) > 0 {
			t.define(Definition{Kind: TablesDropped, Names: gone})
		}
		return nil
	})
	return missing, err
}

// alter replaces the definition of the table with the given id. fn receives a
// copy whose Indexes it may modify.
func (d *DB) alter(schema, name string, id int64, fn func(*Txn, *Table) error) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		cur := c.Table(schema, name)
		if cur == nil {
			return ErrNoTable
		}
		if id != 0 && cur.ID != id {
			return ErrTableChanged
		}
		if cur.View != nil || cur.Sequence != nil {
			return ErrNotView
		}
		def := cur.copied()
		if err := fn(t, def); err != nil {
			return err
		}
		return t.putTable(schema, name, def)
	})
}

// CreateIndex adds an index while the table stays readable and writable:
// writers maintain the index from the first step on, then existing rows are
// indexed in small transactions, and finally the index becomes public. build
// returns the index for the table's current definition. Without rows all of that is one
// step: who writes one at the same time does not commit, or makes this begin again.
func (d *DB) CreateIndex(schema, name string, build func(*Table) (Index, error)) error {
	var ix Index
	var tableID int64
	public := false
	err := d.alter(schema, name, 0, func(t *Txn, def *Table) (err error) {
		public = false
		if ix, err = build(def); err != nil {
			return err
		}
		if def.Index(ix.Name) != nil {
			return ErrIndexExists
		}
		tableID = def.ID
		if ix.ID, ix.State, ix.Epoch = def.NextIndexID, IndexBuilding, t.catalog.snapshots.Last; d.IsBranch() {
			ix.ID = max(ix.ID, branchIndexes) // the instance may add one with the same id
		}
		def.NextIndexID = ix.ID + 1
		if def.Versioning != nil && !ix.built() {
			ix.Past = def.NextIndexID
			def.NextIndexID++
		}
		if !ix.built() && def.Versioning == nil && def.Rewrite == nil && !d.IsBranch() {
			if public, err = t.empty(t.catalog.Table(schema, name)); err != nil {
				return err
			}
		}
		if public {
			ix.State = IndexPublic
		}
		old, added := def.Bound(schema, name), ix
		if ix.built() {
			def.FullText = append(def.FullText, &added)
		} else {
			def.Indexes = append(def.Indexes, &added)
		}
		def.SortIndexes()
		if public {
			t.define(Definition{Kind: TableAltered, Schema: schema, Name: name, Old: old, New: def.Bound(schema, name)})
		} else { // replicas hear of it when it is complete
			t.set(d.ks.indexBeat(def.ID, ix.ID), newBeat(nil))
		}
		return nil
	})
	if err != nil || public {
		return err
	}
	return d.buildIndex(schema, name, tableID, &ix, nil)
}

// buildIndex completes an index from the row key next on, or from the first row
// on if that is nil. If it cannot, it removes the index.
func (d *DB) buildIndex(schema, name string, tableID int64, ix *Index, next fdb.Key) error {
	var err error
	if ix.Vector != nil && next == nil {
		err = d.seed(tableID, ix.ID)
	}
	if err == nil {
		err = d.backfill(schema, name, tableID, ix.ID, next)
	}
	if err == nil {
		err = d.alter(schema, name, tableID, func(t *Txn, def *Table) error {
			for _, x := range def.everyIndex() {
				if x.ID == ix.ID && x.State == IndexPublic {
					return nil // another server was faster
				}
				if x.ID == ix.ID {
					x.State = IndexPublic
					t.clear(d.ks.indexBeat(def.ID, ix.ID))
					before := *def
					other := func(o *Index) bool { return o == x }
					before.Indexes = slices.DeleteFunc(slices.Clone(def.Indexes), other)
					before.FullText = slices.DeleteFunc(slices.Clone(def.FullText), other)
					t.define(Definition{Kind: TableAltered, Schema: schema, Name: name, Old: before.Bound(schema, name), New: def.Bound(schema, name)})
					return nil
				}
			}
			return ErrTableChanged
		})
	}
	if err != nil {
		if e := (&DB{engine: d.engine}).dropIndex(schema, name, tableID, ix.Name); e != nil && !errors.Is(e, ErrNoTable) &&
			!errors.Is(e, ErrNoIndex) && !errors.Is(e, ErrTableChanged) {
			err = fmt.Errorf("%w (and index %s could not be removed: %v)", err, ix.Name, e)
		}
	}
	return err
}

// backfill indexes the rows from next on, or all if that is nil, several parts of the table
// at once.
func (d *DB) backfill(schema, name string, tableID, indexID int64, next fdb.Key) error {
	covered := map[string]bool{}
	for {
		var pieces []*buildPiece
		most := 0
		err := d.persist(func() error {
			return d.update(func(t *Txn) (err error) {
				tab, ix, err := t.building(schema, name, tableID, indexID)
				if err != nil {
					return err
				}
				if most = 0; ix.Vector != nil { // its groups split while it grows
					most = 1
				}
				pieces, err = t.buildPieces(tab, ix, covered)
				return err
			})
		})
		if err != nil {
			return err
		}
		if next != nil { // another server has got that far
			if i := slices.IndexFunc(pieces, func(p *buildPiece) bool {
				return bytes.Compare(next, p.next) >= 0 && bytes.Compare(next, p.end) < 0
			}); i >= 0 {
				pieces = pieces[i:]
				pieces[0].next = next
			}
			next = nil
		}
		if len(pieces) == 0 {
			return nil
		}
		for _, p := range pieces {
			covered[p.part] = true
		}
		// Again, for partitions that were added in the meantime.
		if err := d.backfillPieces(schema, name, tableID, indexID, pieces, most); err != nil {
			return err
		}
	}
}

// buildPiece is a part of the rows for an index that is being built.
type buildPiece struct {
	part        string // the prefix of its rows
	next, end   fdb.Key
	limit       int
	taken, done bool
}

// pieceSize is about how many bytes of rows a piece has. It only has to be small enough to
// keep all workers busy to the end.
const pieceSize = 8 << 20

// building returns a table and its index that is not complete.
func (t *Txn) building(schema, name string, tableID, indexID int64) (*Table, *Index, error) {
	c, err := t.Catalog()
	if err != nil {
		return nil, nil, err
	}
	tab := c.Table(schema, name)
	if tab == nil || tab.ID != tableID {
		return nil, nil, ErrTableChanged
	}
	all := tab.everyIndex()
	i := slices.IndexFunc(all, func(x *Index) bool { return x.ID == indexID })
	if i < 0 {
		return nil, nil, ErrTableChanged
	}
	return tab, all[i], nil
}

// buildPieces divides the rows of the parts of a table that are not in covered. Past rows
// come after the current ones.
func (t *Txn) buildPieces(tab *Table, ix *Index, covered map[string]bool) (out []*buildPiece, err error) {
	parts := tab.inOrder()
	if tab.past != nil && ix.Past != 0 {
		parts = append(slices.Clone(parts), tab.past)
	}
	for _, l := range parts {
		if covered[string(l.rowPrefix)] {
			continue
		}
		r := prefixRange(l.rowPrefix)
		points, err := t.tr.Snapshot().GetRangeSplitPoints(r, pieceSize).Get()
		if err != nil {
			return nil, err
		}
		from, end := r.Begin.FDBKey(), r.End.FDBKey()
		for _, p := range append(points, end) {
			if bytes.Compare(p, from) > 0 && bytes.Compare(p, end) <= 0 {
				out = append(out, &buildPiece{part: string(l.rowPrefix), next: from, end: p, limit: maxBackfill})
				from = p
			}
		}
	}
	return out, nil
}

func (d *DB) backfillPieces(schema, name string, tableID, indexID int64, pieces []*buildPiece, most int) error {
	var mu sync.Mutex
	c := NewCrowd(most)
	return c.Run(func(int) (bool, error) {
		mu.Lock()
		for len(pieces) > 0 && pieces[0].done {
			pieces = pieces[1:]
		}
		var p *buildPiece
		var beat fdb.Key // all rows before it are done
		for _, x := range pieces {
			if beat == nil && !x.done {
				beat = x.next
			}
			if !x.done && !x.taken {
				p = x
				break
			}
		}
		if p == nil {
			mu.Unlock()
			return false, nil // others finish the rest
		}
		p.taken = true
		mu.Unlock()
		last, n, err := d.backfillStep(schema, name, tableID, indexID, p, beat)
		c.Did.Add(int64(n))
		mu.Lock()
		defer mu.Unlock()
		p.taken = false
		if p.next = last; last == nil {
			p.done = true
		}
		return true, err
	})
}

// backfillStep indexes some rows of p. It returns where to go on, or nil at the end of p.
func (d *DB) backfillStep(schema, name string, tableID, indexID int64, p *buildPiece, beat fdb.Key) (last fdb.Key, n int, err error) {
	attempts := 0
	err = d.persist(func() error {
		return d.update(func(t *Txn) error {
			if attempts++; attempts > 1 {
				p.limit = max(p.limit/2, minBackfill)
			}
			last, n = nil, 0
			tab, ix, err := t.building(schema, name, tableID, indexID)
			if err != nil {
				return err
			}
			past := tab.past != nil && bytes.HasPrefix(p.next, tab.past.rowPrefix)
			if past {
				tab = tab.past
				ix = tab.Indexes[slices.IndexFunc(tab.Indexes, func(x *Index) bool { return x.ID == ix.Past })]
			} else {
				i := slices.IndexFunc(tab.inOrder(), func(l *Table) bool { return bytes.HasPrefix(p.next, l.rowPrefix) })
				if i < 0 {
					return nil // the partition is gone
				}
				tab = tab.inOrder()[i]
				ix = tab.indexOf(ix)
			}
			// Not a snapshot read: a concurrent write to these rows must
			// make one of the two transactions retry.
			r := fdb.KeyRange{Begin: p.next, End: p.end}
			it := tab.wholeRows(t.tr.Snapshot(), t.tr.GetRange(r, fdb.RangeOptions{Limit: p.limit, Mode: fdb.StreamingModeWantAll}).Iterator(), nil)
			b := t.NewBatch()
			var checks []uniqueCheck
			var rows []Row
			size := 0
			for it.Advance() {
				kv, err := it.Get()
				if err != nil {
					return err
				}
				row, err := tab.DecodeRow(kv.Key, kv.Value)
				if err != nil {
					return err
				}
				if ix.Text != nil {
					for k, v := range tab.textEntries(ix, row) {
						b.put(fdb.Key(k), v)
						size += len(k) + len(v)
					}
				} else if ix.Vector != nil {
					b.putVector(tab, ix, nil, row)
					size += len(row[ix.Columns[0]].S)
				} else if ix.Spatial != nil {
					b.putSpatial(tab, ix, nil, row)
					size += 100
				} else if k, v, unique := tab.indexEntry(ix, row); unique {
					checks = append(checks, b.checkRow(tab, ix, k, row))
					rows = append(rows, row)
				} else {
					b.putIndex(k, v)
				}
				if n++; n == p.limit || size > maxCopy {
					last = after(kv.Key)
					break
				}
			}
			for i, c := range checks {
				_, v, _ := tab.indexEntry(ix, rows[i])
				if c.over != nil {
					if err := b.apart(c.over, tab.RowKey(rows[i])); err != nil {
						return err
					}
					b.putIndex(c.key, v)
					continue
				}
				stored, seen := b.overlay[string(c.key)]
				if !seen {
					if stored, err = c.val.Get(); err != nil {
						return err
					}
				}
				// A writer may have indexed this very row already.
				if stored != nil {
					if owner, err := tab.ownerKey(stored); err != nil {
						return err
					} else if string(owner) != string(tab.RowKey(rows[i])) {
						return tab.duplicate(ix, rows[i])
					}
				}
				b.putIndex(c.key, v)
			}
			t.use(tab)
			if err := t.KeepReads(); err != nil {
				return err
			}
			b.Apply()
			t.set(d.ks.indexBeat(tableID, indexID), newBeat(beat))
			return nil
		})
	})
	if attempts == 1 {
		p.limit = min(p.limit*2, maxBackfill)
	}
	return last, n, err
}

// DropIndex removes a secondary index.
func (d *DB) DropIndex(schema, name, index string) error {
	return d.dropIndex(schema, name, 0, index)
}

func (d *DB) dropIndex(schema, name string, tableID int64, index string) error {
	return d.alter(schema, name, tableID, func(t *Txn, def *Table) error {
		ix := def.Index(index)
		if ix == nil {
			return ErrNoIndex
		}
		t.harmless = ix.State == IndexBuilding // see finishing.replay
		before := def.Bound(schema, name)
		same := func(x *Index) bool { return x == ix }
		def.Indexes = slices.DeleteFunc(slices.Clone(def.Indexes), same)
		def.FullText = slices.DeleteFunc(slices.Clone(def.FullText), same)
		t.clearIndex(def, ix)
		if ix.Past != 0 {
			t.clearIndex(def, &Index{ID: ix.Past, Epoch: ix.Epoch})
		}
		t.clear(d.ks.indexBeat(def.ID, ix.ID))
		t.define(Definition{Kind: TableAltered, Schema: schema, Name: name, Old: before, New: def.Bound(schema, name)})
		return nil
	})
}
