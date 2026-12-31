package store

import (
	"bytes"
	"cmp"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"maps"
	"math"
	"math/rand/v2"
	"slices"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// The binary log lets MySQL servers replicate from FunDB. Every transaction
// that changes something also writes what a replica has to do, under a key that
// contains its versionstamp: FoundationDB puts the transactions in order when it
// commits them. So no server writes the log or owns it, no transaction waits for
// another because of it, and any server can send it to replicas.
//
//	(ks, "o", "s")                          settings, see Binlog
//	(ks, "o", "c")                          the name of the compatibility mode
//	(ks, "o", "e", epoch, "l") lane stamp part   an entry, in parts
//	(ks, "o", "e", epoch, "b", id) part          events of a large transaction, see LogBody
//	(ks, "o", "e", epoch, "x") stamp             the id of the large transaction with that entry
//	(ks, "o", "e", epoch, "k", file, position)   what has been counted up to there, see LogMark
//	(ks, "o", "e", epoch, "f")              the stamp up to which the log is purged
//
// Consecutive stamps would all be written to the same storage server, so there
// are several lanes, of which a transaction picks one. Readers merge them.

const (
	logLanes    = 16
	logPart     = 90 << 10 // bytes of an entry in one value
	logLaneRead = 1 << 20  // bytes that a reader takes from a lane at once
	logVersion  = 1
	logBodies   = 2 // the version if an item has a LogBody
)

// Binlog are the settings of the binary log. They are part of the catalog, so
// that every transaction knows them.
type Binlog struct {
	On bool `json:"on"`
	// Epoch changes whenever the log starts anew.
	Epoch int64 `json:"epoch"`
	// Expire is after how many seconds entries may be purged, 0 for never.
	Expire int64 `json:"expire"`
	// Minimal is binlog_row_image=MINIMAL.
	Minimal bool `json:"minimal,omitempty"`
	// Copying tells that not all of the existing data is in the log yet, see
	// CopyToLog.
	Copying bool `json:"copying,omitempty"`
	// UUID replaces the server_uuid of the keyspace if the log has begun anew with
	// a copy of the data, so that nobody takes its transactions for older ones.
	UUID string `json:"uuid,omitempty"`
}

// DefaultLogExpire is the default of binlog_expire_logs_seconds.
const DefaultLogExpire = 3 * 24 * 3600

// Stamp is a versionstamp, the place of an entry in the log.
type Stamp [10]byte

func (s Stamp) MarshalText() ([]byte, error) { return hex.AppendEncode(nil, s[:]), nil }
func (s *Stamp) UnmarshalText(b []byte) error {
	n, err := hex.Decode(s[:], b)
	if err == nil && n != len(s) {
		err = errors.New("wrong length of a versionstamp")
	}
	return err
}

// Before reports whether s comes before o.
func (s Stamp) Before(o Stamp) bool { return bytes.Compare(s[:], o[:]) < 0 }

func lastStamp(version int64) (s Stamp) {
	binary.BigEndian.PutUint64(s[:], uint64(version))
	s[8], s[9] = 0xff, 0xff
	return s
}

// LogEvent is an event of the binary log without its header.
type LogEvent struct {
	Type byte
	Body []byte
}

// LogItem is a transaction, or a statement that defines something, as replicas
// see it. A transaction of FunDB can stand for several.
type LogItem struct {
	Statement bool
	// Alone tells that a replica must not apply it along with the ones before it.
	// Otherwise Keys has hashes of the keys that it changes.
	Alone  bool
	Keys   []uint64
	Time   int64 // when it was committed, in microseconds
	Origin *Origin
	// Server is the server_id of the server that has executed the statement first,
	// or 0. It has the identity of a transaction of FunDB nevertheless.
	Server uint32
	Events []LogEvent
	Body   *LogBody // instead of Events
}

// LogBody tells where the events of a large transaction are, which are not read along
// with the entry.
type LogBody struct {
	ID          int64
	Part, Parts uint32 // the first one, and how many
	Count       int64  // of events
	Bytes       int64  // of their bodies
}

// Origin identifies a transaction that came from another server.
type Origin struct {
	Source [16]byte // its server_uuid
	Number int64
	Server uint32 // its server_id
	Time   int64  // when it was committed there, in microseconds
}

// LogEntry is what one transaction of FunDB has logged.
type LogEntry struct {
	Stamp Stamp
	Items []LogItem
}

func (k keyspace) binlog() fdb.Key { return k.key("o", "s") }
func (k keyspace) epoch(n int64, more ...tuple.TupleElement) fdb.Key {
	return k.key(append([]tuple.TupleElement{"o", "e", n}, more...)...)
}
func (k keyspace) lane(epoch int64, n int) fdb.Key {
	return appendKey(k.epoch(epoch, "l"), byte(n))
}

// Statement is what the binary log says about a change of definitions.
type Statement struct {
	Body   []byte // of a QUERY event
	Server uint32 // see LogItem
}

// Definition describes a change of definitions to whoever writes statements
// for the log.
type Definition struct {
	Kind         DefinitionKind
	Schema, Name string
	Old, New     *Table // for tables and views
	Start        uint64 // AUTO_INCREMENT of a new table
	Renames      [][4]string
	Names        [][2]string // to drop
	Collation    Collation
	Routine      *Routine
	Trigger      *Trigger
	System       *SpatialSystem
	Event        *Event
	Replace      bool // there may be an old one
	// Clause is what ALTER TABLE did, if it cannot be told from Old and New.
	Clause string
}

// DefinitionKind tells what is defined.
type DefinitionKind int

// The kinds of definitions.
const (
	SchemaCreated DefinitionKind = iota
	SchemaAltered
	SchemaDropped
	TableCreated
	TableAltered
	TableTruncated
	TablesDropped
	TablesRenamed
	ViewCreated
	ViewsDropped
	RoutineCreated
	RoutineDropped
	TriggerCreated
	TriggerDropped
	SystemChanged // created, replaced or dropped
	EventCreated
	EventDropped
)

// Describe returns the statements for the log that make a replica do the same.
type Describe func(Definition) []Statement

// Logged returns the same database for somebody whose DDL statements are logged
// as fn describes them.
func (d *DB) Logged(fn Describe) *DB { return &DB{d.engine, d.guard, fn, d.stopped, d.patience} }

// quiet is for changes of definitions that replicas need not know about.
func (d *DB) quiet() *DB { return &DB{d.engine, d.guard, nil, d.stopped, d.patience} }

// logs reports whether the transaction's changes go to the log.
func (t *Txn) logs() bool { return t.catalog != nil && t.catalog.Binlog.On && !t.Unlogged }

// define logs a change of definitions, unless the log is off or replicas do not
// have the table yet.
func (t *Txn) define(d Definition) {
	if t.db.describe == nil || !t.logs() {
		return
	}
	waits := func(schema, name string) bool {
		tab := t.catalog.Table(schema, name)
		return tab != nil && tab.LogCopy == LogWaiting
	}
	switch d.Kind {
	case TableAltered:
		if waits(d.Schema, d.Name) {
			return
		}
	case TableTruncated:
		if waits(d.Schema, d.Name) {
			return
		}
	case TablesDropped, ViewsDropped:
		if d.Names = slices.DeleteFunc(slices.Clone(d.Names), func(n [2]string) bool { return waits(n[0], n[1]) }); len(d.Names) == 0 {
			return
		}
	case TablesRenamed:
		at := map[[2]string]bool{}
		waiting := func(schema, name string) bool {
			if w, moved := at[[2]string{schema, name}]; moved {
				return w
			}
			return waits(schema, name)
		}
		var known [][4]string
		for _, r := range d.Renames {
			w := waiting(r[0], r[1])
			at[[2]string{r[2], r[3]}] = w
			if !w {
				known = append(known, r)
			}
		}
		if d.Renames = known; len(known) == 0 {
			return
		}
	case TableCreated, ViewCreated:
		if d.New.LogCopy == LogWaiting {
			return
		}
	case TriggerCreated, TriggerDropped:
		if d.Old.LogCopy != LogComplete {
			return // they follow the rows
		}
	}
	t.statements = append(t.statements, t.db.describe(d)...)
}

// originMark is the end of a transaction of another server after so many changes.
type originMark struct {
	changes int
	origin  *Origin // nil if it is not known
	server  uint32  // that has made the changes, 0 if it is this one
}

// End notes that what the batch has so far belongs to a transaction of another
// server, which replicas are going to see as such. Without o it gets an identity
// of this server, and only the other one does not get it back.
func (b *Batch) End(o *Origin, server uint32) {
	b.ends = append(b.ends, originMark{len(b.changes), o, server})
}

// appendLog writes what the transaction has done to the log, as part of the commit.
func (t *Txn) appendLog() error {
	if t.Unlogged || len(t.changes)+len(t.statements)+len(t.origins)+len(t.ready) == 0 {
		return nil
	}
	c, err := t.Catalog()
	if err != nil {
		return err
	}
	if !c.Binlog.On {
		return nil
	}
	now := time.Now().UnixMicro()
	b := []byte{logVersion}
	for _, s := range t.statements {
		b = appendItem(b, &LogItem{Statement: true, Alone: true, Time: now, Server: s.Server, Events: []LogEvent{{2, s.Body}}})
	}
	for i := range t.ready {
		t.ready[i].Time = now
		b = appendItem(b, &t.ready[i])
		if x := t.ready[i].Body; x != nil && b[0] != logBodies {
			b[0] = logBodies
			prefix := t.db.ks.epoch(c.Binlog.Epoch, "x")
			k := append(append(fdb.Key{}, prefix...), make([]byte, 10)...)
			k = binary.LittleEndian.AppendUint32(k, uint32(len(prefix)))
			t.tr.SetVersionstampedKey(k, binary.AppendVarint(nil, x.ID))
		}
	}
	bounds := map[int64]fdb.Key{}
	from := 0
	for _, o := range append(t.origins, originMark{changes: len(t.changes)}) {
		item := LogItem{Time: now, Origin: o.origin, Server: o.server}
		if err := t.logChanges(c, &item, t.changes[from:o.changes], bounds); err != nil {
			return err
		}
		if from = o.changes; len(item.Events) > 0 || o.origin != nil {
			b = appendItem(b, &item)
		}
	}
	if len(b) == 1 {
		return nil
	}
	lane := t.db.ks.lane(c.Binlog.Epoch, rand.IntN(logLanes))
	n := 0
	for part := range slices.Chunk(b, logPart) {
		k := append(append(fdb.Key{}, lane...), make([]byte, 10)...)
		k = binary.BigEndian.AppendUint16(k, uint16(n))
		k = binary.LittleEndian.AppendUint32(k, uint32(len(lane)))
		t.tr.SetVersionstampedKey(k, part)
		n++
	}
	return nil
}

const maxLoggedKeys = 2000 // of a transaction

func (t *Txn) logChanges(c *Catalog, item *LogItem, changes []rowChange, bounds map[int64]fdb.Key) error {
	r := rowsBuilder{minimal: c.Binlog.Minimal}
	if err := t.logRows(c, item, &r, changes, bounds); err != nil {
		return err
	}
	r.close(true)
	item.Events = r.events
	return nil
}

func (t *Txn) logRows(c *Catalog, item *LogItem, r *rowsBuilder, changes []rowChange, bounds map[int64]fdb.Key) error {
	for i := range changes {
		ch := &changes[i]
		if ch.packed != nil {
			x, err := ch.unpacked()
			if err != nil {
				return err
			}
			ch = &x
		}
		tab := ch.table.Whole()
		if tab.Temporary || tab.LogCopy == LogWaiting {
			continue
		}
		if tab.LogCopy == LogCopying {
			end, known := bounds[tab.ID]
			if !known {
				v, err := t.tr.Snapshot().Get(t.db.ks.epoch(c.Binlog.Epoch, "c", tab.ID)).Get()
				if err != nil {
					return err
				}
				end, bounds[tab.ID] = v, v
			}
			if bytes.Compare(ch.key, end) >= 0 {
				// It will be copied later, unless that has just happened.
				if err := t.tr.AddReadConflictKey(ch.key); err != nil {
					return err
				}
				continue
			}
		}
		if i > 0 && tab == changes[i-1].table.Whole() && item.Alone {
			// nothing more to find out
		} else if tab.Columns[tab.PrimaryKey[0]].Hidden || len(tab.ForeignKeys) > 0 || len(c.Children(tab.Schema, tab.Name)) > 0 || len(item.Keys) > maxLoggedKeys {
			item.Alone, item.Keys = true, nil
		} else if !item.Alone {
			item.Keys = append(item.Keys, hashKey(ch.key))
			for _, ix := range ch.table.Indexes {
				if !ix.Unique {
					continue
				}
				for _, row := range []Row{ch.old, ch.row} {
					if row != nil {
						if k, _, unique := ch.table.indexEntry(ix, row); unique {
							item.Keys = append(item.Keys, hashKey(k))
						}
					}
				}
			}
		}
		r.add(ch)
	}
	return nil
}

func hashKey(k []byte) uint64 { // FNV-1a
	h := uint64(14695981039346656037)
	for _, c := range k {
		h = (h ^ uint64(c)) * 1099511628211
	}
	return h
}

func appendItem(b []byte, x *LogItem) []byte {
	flags := byte(0)
	if x.Statement {
		flags |= 1
	}
	if x.Alone {
		flags |= 2
	}
	if x.Origin != nil {
		flags |= 4
	}
	if x.Server != 0 {
		flags |= 8
	}
	if x.Body != nil {
		flags |= 16
	}
	b = append(b, flags)
	b = binary.AppendVarint(b, x.Time)
	if o := x.Origin; o != nil {
		b = append(b, o.Source[:]...)
		b = binary.AppendVarint(b, o.Number)
		b = binary.AppendUvarint(b, uint64(o.Server))
		b = binary.AppendVarint(b, o.Time)
	}
	if x.Server != 0 {
		b = binary.AppendUvarint(b, uint64(x.Server))
	}
	if y := x.Body; y != nil {
		b = binary.AppendVarint(b, y.ID)
		b = binary.AppendUvarint(b, uint64(y.Part))
		b = binary.AppendUvarint(b, uint64(y.Parts))
		b = binary.AppendUvarint(b, uint64(y.Count))
		b = binary.AppendUvarint(b, uint64(y.Bytes))
	}
	b = binary.AppendUvarint(b, uint64(len(x.Keys)))
	for _, k := range x.Keys {
		b = binary.LittleEndian.AppendUint64(b, k)
	}
	b = binary.AppendUvarint(b, uint64(len(x.Events)))
	for _, e := range x.Events {
		b = appendEvent(b, e)
	}
	return b
}

func appendEvent(b []byte, e LogEvent) []byte {
	b = append(b, e.Type)
	b = binary.AppendUvarint(b, uint64(len(e.Body)))
	return append(b, e.Body...)
}

var errCorruptLog = errors.New("an entry of the binary log cannot be read")

func decodeItems(b []byte) (items []LogItem, err error) {
	defer func() {
		if recover() != nil { // it is too short
			err = errCorruptLog
		}
	}()
	if b[0] != logVersion && b[0] != logBodies {
		return nil, errCorruptLog
	}
	b = b[1:]
	number := func() uint64 {
		u, n := binary.Uvarint(b)
		b = b[n:]
		if n <= 0 {
			panic(errCorruptLog)
		}
		return u
	}
	signed := func() int64 {
		i, n := binary.Varint(b)
		b = b[n:]
		if n <= 0 {
			panic(errCorruptLog)
		}
		return i
	}
	for len(b) > 0 {
		flags := b[0]
		b = b[1:]
		x := LogItem{Statement: flags&1 != 0, Alone: flags&2 != 0, Time: signed()}
		if flags&4 != 0 {
			o := &Origin{Source: [16]byte(b[:16])}
			b = b[16:]
			o.Number, o.Server, o.Time = signed(), uint32(number()), signed()
			x.Origin = o
		}
		if flags&8 != 0 {
			x.Server = uint32(number())
		}
		if flags&16 != 0 {
			x.Body = &LogBody{signed(), uint32(number()), uint32(number()), int64(number()), int64(number())}
		}
		for n := number(); n > 0; n-- {
			x.Keys = append(x.Keys, binary.LittleEndian.Uint64(b))
			b = b[8:]
		}
		for n := number(); n > 0; n-- {
			e := LogEvent{Type: b[0]}
			b = b[1:]
			size := number()
			e.Body, b = b[:size:size], b[size:]
			x.Events = append(x.Events, e)
		}
		items = append(items, x)
	}
	return items, nil
}

// Errors about reading the log.
var (
	ErrLogPurged  = errors.New("that part of the binary log has been purged")
	ErrLogRestart = errors.New("the binary log has started anew")
)

// ReadLog returns the entries after a stamp, as many as is reasonable at once,
// and the stamp up to which these are all there are.
func (d *DB) ReadLog(epoch int64, from Stamp) (list []LogEntry, to Stamp, err error) {
	err = d.update(func(t *Txn) error {
		list = nil
		settings := t.tr.Snapshot().Get(d.ks.binlog())
		purged := t.tr.Snapshot().Get(d.ks.epoch(epoch, "f"))
		version := t.tr.GetReadVersion()
		var its [logLanes]*fdb.RangeIterator
		for i := range its {
			lane := d.ks.lane(epoch, i)
			its[i] = t.tr.Snapshot().GetRange(fdb.KeyRange{Begin: appendKey(appendKey(lane, from[:]...), 0xff, 0xff, 0xff), End: appendKey(lane, bytes.Repeat([]byte{0xff}, 11)...)},
				fdb.RangeOptions{Mode: fdb.StreamingModeIterator}).Iterator()
		}
		if s, err := settings.Get(); err != nil {
			return err
		} else if now, err := decodeBinlog(s); err != nil {
			return err
		} else if now.Epoch != epoch {
			return ErrLogRestart
		}
		if p, err := purged.Get(); err != nil {
			return err
		} else if p != nil && from.Before(Stamp(p)) {
			return ErrLogPurged
		}
		v, err := version.Get()
		if err != nil {
			return err
		}
		to = lastStamp(v)
		for i, it := range its {
			skip := len(d.ks.lane(epoch, i))
			var last Stamp
			var data []byte
			size, open := 0, false
			finish := func() error {
				if !open {
					return nil
				}
				items, err := decodeItems(data)
				list = append(list, LogEntry{last, items})
				return err
			}
			for it.Advance() {
				kv, err := it.Get()
				if err != nil {
					return err
				}
				stamp := Stamp(kv.Key[skip : skip+10])
				if !open || stamp != last {
					if err := finish(); err != nil {
						return err
					}
					if size > logLaneRead {
						if open = false; last.Before(to) {
							to = last
						}
						break
					}
					last, data, open = stamp, kv.Value, true
				} else {
					data = append(data[:len(data):len(data)], kv.Value...)
				}
				size += len(kv.Value)
			}
			if err := finish(); err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		return nil, from, err
	}
	list = slices.DeleteFunc(list, func(e LogEntry) bool { return to.Before(e.Stamp) })
	slices.SortFunc(list, func(a, b LogEntry) int { return bytes.Compare(a.Stamp[:], b.Stamp[:]) })
	return list, to, nil
}

// LogMark is what reading the log from its beginning up to a stamp results in.
// Everybody who does so comes to the same result, so whoever has done it saves
// it for others from time to time.
type LogMark struct {
	Stamp  Stamp  `json:"stamp"`
	File   int    `json:"file"`
	Pos    uint32 `json:"pos"`
	Number int64  `json:"number"` // of the last transaction of FunDB itself
	Others string `json:"others,omitempty"`
	Time   int64  `json:"time"`            // of the last transaction, in microseconds
	Began  int64  `json:"began,omitempty"` // time of the first one in the file
	// Before is the size of the file before, at the beginning of one.
	Before uint32 `json:"before,omitempty"`
}

func (k keyspace) mark(epoch int64, file int, pos uint32) fdb.Key {
	return k.epoch(epoch, "k", file, int64(pos))
}

// SaveMark stores a mark.
func (d *DB) SaveMark(epoch int64, m LogMark) error {
	b, err := json.Marshal(m)
	if err != nil {
		return err
	}
	return d.update(func(t *Txn) error {
		s, err := t.tr.Get(d.ks.binlog()).Get()
		if err != nil {
			return err
		}
		now, err := decodeBinlog(s)
		if err != nil || now.Epoch != epoch {
			return cmp.Or(err, ErrLogRestart)
		}
		purged, err := t.tr.Get(d.ks.epoch(epoch, "f")).Get()
		if err != nil || purged != nil && m.Stamp.Before(Stamp(purged)) {
			return cmp.Or(err, ErrLogPurged)
		}
		t.set(d.ks.mark(epoch, m.File, m.Pos), b)
		return nil
	})
}

// LastMark returns the last mark at or before a position that ok accepts, or
// nil. A nil ok accepts all.
func (d *DB) LastMark(epoch int64, file int, pos uint32, ok func(*LogMark) bool) (found *LogMark, err error) {
	r := prefixRange(d.ks.epoch(epoch, "k"))
	r.End = after(d.ks.mark(epoch, file, pos))
	return found, d.marks(r, true, func(m *LogMark) bool {
		if ok == nil || ok(m) {
			found = m
		}
		return found == nil
	})
}

// FirstMark returns the first mark of a file, or of a later one, or nil.
func (d *DB) FirstMark(epoch int64, file int) (found *LogMark, err error) {
	r := prefixRange(d.ks.epoch(epoch, "k"))
	r.Begin = d.ks.epoch(epoch, "k", file)
	return found, d.marks(r, false, func(m *LogMark) bool {
		found = m
		return false
	})
}

// Marks calls fn for all marks from the first one on until it returns false.
func (d *DB) Marks(epoch int64, fn func(*LogMark) bool) error {
	return d.marks(prefixRange(d.ks.epoch(epoch, "k")), false, fn)
}

func (d *DB) marks(r fdb.KeyRange, reverse bool, fn func(*LogMark) bool) error {
	const batch = 500
	for {
		var kvs []fdb.KeyValue
		err := d.update(func(t *Txn) (err error) {
			kvs, err = t.tr.Snapshot().GetRange(r, fdb.RangeOptions{Limit: batch, Reverse: reverse, Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			return err
		})
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			m := &LogMark{}
			if err := json.Unmarshal(kv.Value, m); err != nil {
				return err
			}
			if !fn(m) {
				return nil
			}
		}
		if len(kvs) < batch {
			return nil
		}
		if last := kvs[len(kvs)-1].Key; reverse {
			r.End = last
		} else {
			r.Begin = after(last)
		}
	}
}

// LastLogMark returns the last mark of the log.
func (d *DB) LastLogMark(epoch int64) (*LogMark, error) {
	return d.LastMark(epoch, math.MaxInt32, math.MaxUint32, nil)
}

func (k keyspace) logBody(epoch, id int64, part uint32) fdb.Key {
	return binary.BigEndian.AppendUint32(k.epoch(epoch, "b", id), part)
}

// ReadLogBody calls fn with the events of a large transaction, which must not keep them.
// They are read in small steps, so that it does not matter how many there are.
func (d *DB) ReadLogBody(epoch int64, x *LogBody, fn func(LogEvent) error) error {
	const step = 32 // parts at once
	var b []byte
	count := int64(0)
	for from, end := x.Part, x.Part+x.Parts; from < end; {
		to := min(from+step, end)
		var kvs []fdb.KeyValue
		if err := d.update(func(t *Txn) (err error) {
			kvs, err = t.tr.Snapshot().GetRange(fdb.KeyRange{Begin: d.ks.logBody(epoch, x.ID, from), End: d.ks.logBody(epoch, x.ID, to)},
				fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			return err
		}); err != nil {
			return err
		}
		if len(kvs) != int(to-from) {
			return ErrLogPurged
		}
		rest := b
		b = make([]byte, 0, len(rest)+len(kvs)*logPart)
		b = append(b, rest...)
		for _, kv := range kvs {
			b = append(b, kv.Value...)
		}
		for len(b) > 1 {
			size, n := binary.Uvarint(b[1:])
			if n < 0 {
				return errCorruptLog
			}
			if n == 0 || uint64(len(b)-1-n) < size {
				break
			}
			e := LogEvent{Type: b[0], Body: b[1+n : 1+n+int(size)]}
			b = b[1+n+int(size):]
			count++
			if err := fn(e); err != nil {
				return err
			}
		}
		from = to
	}
	if len(b) > 0 || count != x.Count {
		return errCorruptLog
	}
	return nil
}

// bodyWriter makes the events of a large transaction for the log, piece by piece. The
// changes are gone afterwards.
type bodyWriter struct {
	t       *Txn
	c       *Catalog
	id      int64
	changes []rowChange
	ends    []originMark
	at      int // in changes
	rows    rowsBuilder
	part    uint32
	rest    []byte
	item    *LogItem
	items   []LogItem // that are complete
	bytes   int64     // of all events in the files of the log
}

// maxLoggedLarge is what a large transaction may take in the log. Positions have 32 bits,
// and it may begin at the end of a file.
const maxLoggedLarge = 4_000_000_000

func (t *Txn) newBodyWriter(c *Catalog, id int64) *bodyWriter {
	return &bodyWriter{t: t, c: c, id: id, changes: t.changes, ends: append(t.origins, originMark{changes: len(t.changes)}), rows: rowsBuilder{minimal: c.Binlog.Minimal}}
}

// next returns more parts, about size bytes, none at the end.
func (w *bodyWriter) next(size int) (list []fdb.KeyValue, err error) {
	flush := func(all bool) {
		for _, e := range w.rows.events {
			w.item.Body.Count++
			w.item.Body.Bytes += int64(len(e.Body))
			w.bytes += int64(len(e.Body)) + 100
			w.rest = appendEvent(w.rest, e)
		}
		w.rows.events = nil
		for len(w.rest) >= logPart || all && len(w.rest) > 0 {
			n := min(len(w.rest), logPart)
			list = append(list, fdb.KeyValue{Key: w.t.db.ks.logBody(w.c.Binlog.Epoch, w.id, w.part), Value: w.rest[:n:n]})
			w.rest = w.rest[n:]
			w.part++
			w.item.Body.Parts++
			size -= n
		}
	}
	for size > 0 && len(w.ends) > 0 {
		end := w.ends[0]
		if w.item == nil {
			w.item = &LogItem{Alone: true, Origin: end.origin, Server: end.server, Body: &LogBody{ID: w.id, Part: w.part}}
		}
		if to := min(w.at+100, end.changes); w.at < to {
			some := w.changes[w.at:to]
			if err := w.t.logRows(w.c, w.item, &w.rows, some, nil); err != nil {
				return nil, err
			}
			clear(some)
			w.at = to
			flush(false)
		} else {
			w.rows.close(true)
			w.rows.table = nil
			flush(true)
			w.rest = nil
			if w.item.Body.Count == 0 {
				w.item.Body = nil
			}
			if w.item.Body != nil || w.item.Origin != nil {
				w.items = append(w.items, *w.item)
			}
			w.item, w.ends = nil, w.ends[1:]
		}
		if w.bytes > maxLoggedLarge {
			return nil, &TooLarge{Bytes: w.bytes, Why: "the binary log takes transactions of up to 4 GB"}
		}
	}
	return list, nil
}

// PurgeLog removes the log before a mark.
func (d *DB) PurgeLog(epoch int64, m *LogMark) error {
	return d.update(func(t *Txn) error {
		key := d.ks.epoch(epoch, "f")
		old, err := t.tr.Get(key).Get()
		if err != nil || old != nil && !Stamp(old).Before(m.Stamp) {
			return err
		}
		t.set(key, m.Stamp[:])
		for i := range logLanes {
			lane := d.ks.lane(epoch, i)
			t.clearRange(fdb.KeyRange{Begin: lane, End: appendKey(appendKey(lane, m.Stamp[:]...), 0xff, 0xff, 0xff)})
		}
		stamps := d.ks.epoch(epoch, "x")
		large := fdb.KeyRange{Begin: stamps, End: appendKey(appendKey(stamps, m.Stamp[:]...), 0xff)}
		kvs, err := t.tr.GetRange(large, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			id, _ := binary.Varint(kv.Value)
			t.clearRange(prefixRange(d.ks.epoch(epoch, "b", id)))
		}
		t.clearRange(large)
		t.clearRange(fdb.KeyRange{Begin: prefixRange(d.ks.epoch(epoch, "k")).Begin, End: d.ks.mark(epoch, m.File, m.Pos)})
		return nil
	})
}

func decodeBinlog(b []byte) (s Binlog, err error) {
	if s.Expire = DefaultLogExpire; b != nil {
		err = json.Unmarshal(b, &s)
	}
	return s, err
}

func (t *Txn) putBinlog(s Binlog) error {
	if c := t.catalog; s.On && !c.Binlog.On && len(c.pending) > 0 {
		return errTableBusy // the log would not have all of them
	} else if s.On && !c.Binlog.On && c.prepares {
		if any, err := t.anyPrepared(t.db.ks); err != nil {
			return err
		} else if any {
			return preparedBusy{}
		}
	}
	b, err := json.Marshal(s)
	if err == nil {
		t.set(t.db.ks.binlog(), b)
	}
	return err
}

// Binlog returns the settings of the binary log.
func (d *DB) Binlog() (s Binlog, err error) {
	err = d.update(func(t *Txn) error {
		c, err := t.Catalog()
		if err == nil {
			s = c.Binlog
		}
		return err
	})
	return s, err
}

// ChangeBinlog changes the settings of the log. If the epoch changes, start is
// where the new log begins; copy tells to begin with the data that is there.
// Every transaction either commits before the change or knows about it.
func (d *DB) ChangeBinlog(fn func(*Binlog) (start *LogMark, copy bool, err error)) error {
	return d.quiet().ddl(func(t *Txn, c *Catalog) error {
		s := c.Binlog
		start, copyAll, err := fn(&s)
		if err != nil || s == c.Binlog {
			return err
		}
		if s.Epoch != c.Binlog.Epoch {
			t.clearRange(prefixRange(d.ks.key("o", "e")))
			b, err := json.Marshal(start)
			if err != nil {
				return err
			}
			t.set(d.ks.mark(s.Epoch, start.File, start.Pos), b)
		}
		s.Copying = copyAll
		if copyAll && s.Epoch != c.Binlog.Epoch {
			// The transaction's own log is the new one, which it begins with
			// everything but the tables.
			t.catalog = &Catalog{Schemas: c.Schemas, Accounts: c.Accounts, Binlog: s, Compat: c.Compat, Systems: c.Systems, Dictionaries: c.Dictionaries, snapshots: c.snapshots, long: c.long, prepares: c.prepares}
			for _, id := range slices.Sorted(maps.Keys(c.Systems)) {
				t.statements = append(t.statements, d.describe(Definition{Kind: SystemChanged, System: c.Systems[id]})...)
			}
			for _, name := range slices.Sorted(maps.Keys(c.Schemas)) {
				schema := c.Schemas[name]
				t.statements = append(t.statements, d.describe(Definition{Kind: SchemaCreated, Schema: name, Collation: schema.Collation})...)
				for _, key := range slices.Sorted(maps.Keys(schema.Routines)) {
					r := schema.Routines[key]
					t.statements = append(t.statements, d.describe(Definition{Kind: RoutineCreated, Schema: name, Name: r.Name, Routine: r})...)
				}
				for _, key := range slices.Sorted(maps.Keys(schema.Events)) {
					e := schema.Events[key]
					t.statements = append(t.statements, d.describe(Definition{Kind: EventCreated, Schema: name, Name: e.Name, Event: e})...)
				}
			}
		}
		for _, schema := range c.Schemas {
			for _, tab := range schema.Tables {
				state := LogComplete
				if copyAll && tab.Sequence == nil {
					state = LogWaiting
				}
				if s.Epoch != c.Binlog.Epoch && tab.LogCopy != state {
					def := *tab
					def.LogCopy = state
					if err := t.putTable(tab.Schema, tab.Name, &def); err != nil {
						return err
					}
				}
			}
		}
		// Commit reads the definitions of all tables that a transaction changes.
		if err := t.tr.AddWriteConflictRange(prefixRange(d.ks.tables())); err != nil {
			return err
		}
		return t.putBinlog(s)
	})
}

// SwapCopier replaces the note about who copies data to the log if it still is
// old. It returns the one that is there.
func (d *DB) SwapCopier(old, note []byte) (now []byte, err error) {
	key := d.ks.key("o", "w")
	err = d.update(func(t *Txn) error {
		b, err := t.tr.Get(key).Get()
		if now = b; err != nil || !bytes.Equal(b, old) {
			return err
		}
		if now = note; note == nil {
			t.clear(key)
		} else {
			t.set(key, note)
		}
		return nil
	})
	return now, err
}

// LogBodies counts the parts of large transactions that the log has, for tests.
func (d *DB) LogBodies() (n int, err error) {
	s, err := d.Binlog()
	if err != nil {
		return 0, err
	}
	err = d.update(func(t *Txn) error {
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(d.ks.epoch(s.Epoch, "b")), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		n = len(kvs)
		return err
	})
	return n, err
}
