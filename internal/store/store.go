// Package store maps SQL tables onto FoundationDB keys and transactions.
package store

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// APIVersion is the FoundationDB API version FunDB is written against.
const APIVersion = 900

// FoundationDB error codes FunDB treats specially.
const (
	ErrTransactionTooOld     = 1007
	ErrFutureVersion         = 1009
	ErrNotCommitted          = 1020
	ErrCommitUnknownResult   = 1021
	ErrTransactionCancelled  = 1025
	ErrTransactionTimedOut   = 1031
	ErrProcessBehind         = 1037
	ErrTransactionTooLarge   = 2101
	ErrKeyTooLarge           = 2102
	ErrValueTooLarge         = 2103
	transactionTimeoutMillis = 30000
)

// metadataVersionKey changes with every DDL statement. FoundationDB sends its
// value along with each read version, so checking it costs no extra round trip.
var metadataVersionKey = fdb.Key("\xff/metadataVersion")

// Options configures Open.
type Options struct {
	ClusterFile string
	Keyspace    string
	// ClientLibrary and ClientThreads run several FoundationDB client network
	// threads, each on its own copy of libfdb_c. Threads <= 1 uses the linked library.
	ClientLibrary string
	ClientThreads int
}

// DB is a FunDB keyspace in a FoundationDB cluster.
type DB struct {
	*engine
	// guard, if not nil, runs in every transaction that changes definitions.
	guard func(*Txn) error
	// describe, if not nil, tells what the binary log says about them.
	describe Describe
	// stopped, if not nil, returns an error once long DDL statements have to end.
	stopped func() error
	// patience, if not nil, tells how long DDL statements wait for prepared transactions.
	patience func() time.Duration
}

// Guarded returns the same database for somebody whose DDL statements are only
// allowed while guard has no objections.
func (d *DB) Guarded(guard func(*Txn) error) *DB {
	return &DB{d.engine, guard, d.describe, d.stopped, d.patience}
}

// Stoppable returns the same database for somebody whose DDL statements end when
// stopped returns an error, and wait for prepared transactions as long as patience says.
func (d *DB) Stoppable(stopped func() error, patience func() time.Duration) *DB {
	return &DB{d.engine, d.guard, d.describe, stopped, patience}
}

type engine struct {
	handles []fdb.Database
	ready   []atomic.Bool // which of them are connected
	next    atomic.Uint64
	ks      keyspace
	catalog atomic.Pointer[Catalog]

	locks    *lockTable
	peers    *Peers // nil: other servers cannot be asked for locks
	identity atomic.Pointer[identity]

	nameLocks nameLocks

	versionAt, versionTook atomic.Int64 // see versionTime

	// Of a tenant, else nil. closed returns an error if it is not to be used.
	usage  *Usage
	layers atomic.Pointer[fdb.Layers] // of a branch, else nil; see Detach
	batch  bool                       // its transactions let others go first
	closed func(*Txn) error
	system keyspace // that has the list of tenants
	tenant int64    // its id there

	uses       uses
	leaseTable leaseTable
	largeStop  atomic.Pointer[func(string) bool] // for tests

	prepared      preparedLocks
	preparesNoted atomic.Int64 // see AllowPrepared

	pack       atomic.Pointer[Packing] // see SetPacking
	statistics sync.Map                // table ID -> *statisticsEntry
	vectors    sync.Map                // indexID -> *clusters
	levels     sync.Map                // indexID -> *cellLevels, of SPATIAL indexes
	stop       atomic.Pointer[stopper] // of the background work for vectors, in tests

	versions versions

	autoMu sync.Mutex
	auto   map[int64]*allocator
}

// Open connects to FoundationDB. It may be called once per process.
func Open(o Options) (*DB, error) {
	if err := fdb.APIVersion(APIVersion); err != nil {
		return nil, err
	}
	n := fdb.Options()
	// The C library holds each request for a read version back for half as long as an answer takes, in
	// case others follow. See versions for what happens instead.
	if err := n.SetKnob("grv_batch_timeout", "0"); err != nil {
		return nil, fmt.Errorf("configure the FoundationDB client: %w", err)
	}
	threads := max(o.ClientThreads, 1)
	if threads > 1 {
		if o.ClientLibrary == "" {
			return nil, errors.New("several FoundationDB client threads need the path of libfdb_c")
		}
		for _, err := range []error{
			n.SetExternalClientLibrary(o.ClientLibrary),
			n.SetClientThreadsPerVersion(int64(threads)),
			n.SetDisableLocalClient(),
			// Otherwise each answer takes a detour through one more thread.
			n.SetCallbacksOnExternalThreads(),
		} {
			if err != nil {
				return nil, fmt.Errorf("configure FoundationDB client threads: %w", err)
			}
		}
	}
	d := &DB{engine: &engine{ks: keyspace(o.Keyspace), auto: map[int64]*allocator{}, locks: newLockTable()}}
	for i := range threads {
		h, err := openHandle(o.ClusterFile, i)
		if err != nil {
			return nil, fmt.Errorf("open FoundationDB cluster: %w", err)
		}
		if err := h.SetTransactionTimeout(transactionTimeoutMillis); err != nil {
			return nil, err
		}
		d.handles = append(d.handles, h)
	}
	d.ready = make([]atomic.Bool, threads)
	for i, h := range d.handles {
		go d.connect(i, h)
	}
	return d, nil
}

// connect waits until a handle has a connection, which takes a while.
func (d *DB) connect(i int, h fdb.Database) {
	for {
		if tr, err := h.CreateTransaction(); err == nil {
			_, err = tr.GetReadVersion().Get()
			if tr.Cancel(); err == nil {
				d.ready[i].Store(true)
				return
			}
		}
		time.Sleep(100 * time.Millisecond)
	}
}

// openHandle opens the i-th database handle. The client library binds each
// handle to one network thread, but the Go binding returns the same handle for
// the same cluster file, so further handles use the file's connection string.
func openHandle(clusterFile string, i int) (fdb.Database, error) {
	if i == 0 {
		return fdb.OpenDatabase(clusterFile)
	}
	if clusterFile == "" {
		if clusterFile = os.Getenv("FDB_CLUSTER_FILE"); clusterFile == "" {
			clusterFile = "/etc/foundationdb/fdb.cluster"
		}
	}
	b, err := os.ReadFile(clusterFile)
	if err != nil {
		return fdb.Database{}, err
	}
	for line := range strings.Lines(string(b)) {
		if line = strings.TrimSpace(line); line != "" && line[0] != '#' {
			return fdb.OpenWithConnectionString(line)
		}
	}
	return fdb.Database{}, fmt.Errorf("no connection string in %s", clusterFile)
}

// Peer returns another DB for the same keyspace that shares nothing else with
// d, like that of another server. It is meant for tests.
func (d *DB) Peer() *DB {
	p := &DB{engine: &engine{handles: d.handles, ready: d.ready, ks: d.ks, auto: map[int64]*allocator{}, locks: newLockTable()}}
	p.layers.Store(d.layers.Load())
	return p
}

// Within returns a DB for another keyspace of the same cluster, for tests.
func (d *DB) Within(name string) *DB {
	p := d.Peer()
	p.ks = keyspace(name)
	p.layers.Store(nil)
	return p
}

// CachedCatalog returns the last catalog seen, which may be stale or nil.
func (d *DB) CachedCatalog() *Catalog { return d.catalog.Load() }

// transaction returns one that sees the same database as t, at the given version if
// that is not 0.
func (t *Txn) transaction(h fdb.Database, version int64) (fdb.Transaction, error) {
	tr, err := h.CreateTransaction()
	if err != nil {
		return tr, err
	}
	if version > 0 {
		tr.SetReadVersion(version)
	}
	tr.SetLayers(t.layers)
	if t.tr.Exists() {
		tr.SetOver(t.tr.Over())
	}
	return tr, nil
}

// Txn is one FoundationDB transaction plus the catalog it runs against.
type Txn struct {
	db       *DB
	tr       fdb.Transaction
	version  fdb.FutureByteSlice
	catalog  *Catalog
	layers   *fdb.Layers // for as long as the transaction lasts
	dirty    bool
	written  int       // bytes of keys and values
	unpacked int       // how much larger rows with compressed columns are than what is stored
	weight   int       // about what that is for FoundationDB, see weigh
	touched  []fdb.Key // for remember
	started  time.Time
	begun    time.Time // tr
	long     bool      // see Long
	readAt   int64     // read version, 0 if not known yet

	handle  fdb.Database
	working bool   // on a rewrite
	steps   bool   // one of those of a large transaction
	moving  []byte // version of the one whose changes are being moved
	broken  error  // why it must not commit
	// finishing is the prepared transaction whose changes these are, or 0. closing then runs
	// as part of the commit.
	finishing int64
	closing   func(*Txn) error
	harmless  bool // a change of definitions that does not matter to prepared transactions
	held      lockHolder
	locked    int     // how many rows were to be locked, also again
	asked     []*peer // servers that have locks of this transaction

	// Stop ends waiting for a lock early, as does LockWait, if it is not 0.
	Stop     <-chan struct{}
	LockWait time.Duration
	LockMode LockMode
	// Packing, if not nil, counts instead of what SetPacking has set.
	Packing *Packing
	// Work, if not nil, counts what the transaction does.
	Work *Work
	// Account, if not nil, is the usage of the account whose transaction it is.
	Account *Usage
	// Fence, if not nil, is part of every commit of changes and can refuse it.
	Fence func(*Txn) error
	// Pace, if not nil, is called after rows were read, and may take its time.
	Pace func()
	// Now is the time of the statement, for versioned tables. If it is NULL, that is the
	// one of the first change.
	Now Value
	// Session identifies whose transaction it is, for LockWaits.
	Session uint64

	spansMu sync.Mutex
	spans   []*span   // relied on by the current statement
	guards  []fdb.Key // likewise, see keepGuards
	guarded []fdb.Key // by earlier ones
	using   []*Table  // by the current statement
	used    []*Table  // by earlier ones; their definitions must not change

	// For Refresh. log and reads are kept only if the transaction can have
	// several statements.
	keep  bool
	log   []write
	reads []*span
	// changes are the rows in log, for RollbackTo.
	changes []rowChange
	tallies []tally  // for Commit
	placing []*Table // tables with VECTOR indexes in which rows were written
	placed  []func() // to be called after the commit

	// For the binary log, along with changes.
	Unlogged   bool // replicas are not to know what the transaction does
	statements []Statement
	origins    []originMark
	ready      []LogItem

	// readers read at the same version through other client threads.
	readers []fdb.Transaction

	// snap is where reads that are not locking go after Refresh (split).
	snapMu sync.Mutex
	plain  bool // there were such reads
	split  bool
	// Pinned makes the snapshot count for writes too: rows that others have changed
	// since then cannot be locked or changed.
	Pinned bool
	snap   fdb.Transaction
	behind []rowChange // not applied to snap yet
	// snapCatalog is the catalog as of snap, nil if not known yet.
	snapCatalog *Catalog
}

// Begin starts a transaction.
func (d *DB) Begin() (*Txn, error) {
	h := d.handles[0]
	if len(d.handles) > 1 {
		h = d.handles[d.next.Add(1)%uint64(len(d.handles))]
	}
	tr, err := h.CreateTransaction()
	if err != nil {
		return nil, err
	}
	t := &Txn{db: d, tr: tr, handle: h}
	t.start()
	return t, nil
}

// Several tells that the transaction will run more than one statement.
func (t *Txn) Several() { t.keep = true }

// Snapshot makes the version that the transaction has now that of its reads that
// are not locking.
func (t *Txn) Snapshot() error {
	t.plain = true
	_, err := t.readVersion()
	return err
}

// Arrive is called before the first statement. A new transaction has asked for its
// version already, which spares the statement the wait. But if it was idle for longer
// than that takes, it gets a new version, so as to see what others did meanwhile.
//
// A long transaction whose first statements are far back gets one too if the statement
// writes, to see what is there now. That fails if what it relies on has changed.
func (t *Txn) Arrive(writes bool) error {
	if writes && t.aged() && (t.catalog != nil || t.readAt != 0 || t.plain) {
		return t.Refresh()
	}
	if t.catalog != nil || t.readAt != 0 || t.plain || len(t.reads) > 0 || len(t.log) > 0 || time.Since(t.started) < t.db.versionTime() {
		return nil
	}
	tr, err := t.handle.CreateTransaction()
	if err != nil {
		return err
	}
	t.tr.Cancel()
	t.tr = tr
	t.start()
	return nil
}

// versionTime returns how long it takes to get a read version, as measured within
// the last second or before the last call.
func (e *engine) versionTime() time.Duration {
	now := time.Now().UnixNano()
	if last := e.versionAt.Load(); now-last > int64(time.Second) && e.versionAt.CompareAndSwap(last, now) {
		go func() {
			tr, err := e.handles[0].CreateTransaction()
			if err != nil {
				return
			}
			defer tr.Cancel()
			begin := time.Now()
			if _, err := tr.GetReadVersion().Get(); err == nil {
				e.versionTook.Store(int64(time.Since(begin)))
			}
		}()
	}
	return time.Duration(e.versionTook.Load())
}

// start requests the metadata version. It is a snapshot read, so that DDL does
// not disturb transactions on other tables; see Commit.
func (t *Txn) start() {
	t.catalog, t.dirty, t.written, t.unpacked, t.weight, t.started = nil, false, 0, 0, 0, time.Now()
	t.begun = t.started
	t.dropReaders()
	t.readAt, t.spans, t.plain = 0, nil, false
	t.using, t.used, t.tallies = nil, nil, nil
	t.guards, t.guarded = nil, nil
	t.log, t.reads, t.changes = nil, nil, nil
	t.statements, t.origins, t.ready = nil, nil, nil
	t.touched, t.placing, t.placed = nil, nil, nil
	t.steps, t.moving, t.broken = false, nil, nil
	if t.db.batch {
		t.tr.SetBatchPriority()
	}
	var shared *version
	if took := t.db.versionTime(); t.db.versions.crowded(took) && !t.db.batch && t.tr.Starts() {
		if shared = t.db.versions.get(t.handle); shared.err == nil {
			t.tr.StartAt(shared.at) // before anything is read
		} else {
			shared = nil
		}
	}
	t.layers = t.db.layers.Load()
	t.tr.SetLayers(t.layers)
	t.extend(t.tr)
	if shared != nil {
		t.version = fdb.Known(shared.metadata)
		return
	}
	t.version = t.tr.Snapshot().Get(metadataVersionKey)
}

// Catalog returns the catalog as of the transaction's read version.
func (t *Txn) Catalog() (*Catalog, error) {
	if t.catalog != nil {
		return t.catalog, nil
	}
	v, err := t.version.Get()
	if err != nil {
		return nil, err
	}
	c := t.db.catalog.Load()
	if c == nil || !bytes.Equal(*c.version.Load(), v) {
		own, err := t.tr.Snapshot().Get(t.db.ks.version()).Get()
		if err != nil {
			return nil, err
		}
		if c != nil && own != nil && !t.tr.Turned() && bytes.Equal(c.own, own) {
			c.version.Store(&v) // somebody else's definitions have changed
		} else {
			// A long transaction may get here late, and needs the catalog of its time.
			past := t.tr.Turned()
			if c, err = t.db.loadCatalog(t.tr.Snapshot(), v); err != nil {
				return nil, err
			}
			if !past && !t.tr.Turned() {
				c.own = own
				t.db.catalog.Store(c)
			}
		}
	}
	// After Refresh the catalog may be newer than what was used so far.
	for _, tab := range t.used {
		if now := c.Table(tab.Schema, tab.Name); !tab.Temporary && now != tab && (now == nil || !bytes.Equal(now.encoded, tab.encoded)) {
			return nil, fdb.Error{Code: ErrNotCommitted}
		}
	}
	t.setOver(c)
	t.catalog = c
	return c, nil
}

// Commit commits the transaction's writes, if it has any. After an error the
// transaction can only be retried or rolled back.
func (t *Txn) Commit() error {
	version := int64(0)
	if t.broken != nil {
		return t.broken
	}
	if t.dirty && t.heavy() {
		return t.commitSteps()
	}
	if t.dirty {
		if t.aged() {
			if err := t.Refresh(); err != nil {
				return err
			}
			if _, err := t.Catalog(); err != nil {
				return err
			}
		}
		// Whoever changes the definition of a table that was used wins.
		for _, tab := range t.used {
			if tab.Temporary {
				continue
			}
			if tab.Rewrite != nil && tab.Rewrite.Closing && !t.working {
				return t.awaitRewrite(tab)
			}
			if p := t.catalog.pendingOn(tab.ID); p != nil && !p.Open {
				return t.awaitLarge(p.ID)
			}
			if err := t.tr.AddReadConflictKey(t.db.ks.table(tab.Schema, tab.Name)); err != nil {
				return err
			}
		}
		if t.Fence != nil {
			if err := t.Fence(t); err != nil {
				return err
			}
		}
		if err := t.addTallies(); err != nil {
			return err
		}
		if err := t.appendLog(); err != nil {
			return err
		}
		if err := t.place(); err != nil {
			return err
		}
		if t.closing != nil {
			if err := t.closing(t); err != nil {
				return err
			}
		} else if t.moving == nil && !t.steps && t.meets() {
			if err := t.apart(t.tr, func(add func(fdb.Key)) {
				for _, k := range t.touched {
					add(k)
				}
			}); err != nil {
				return err
			}
		}
		err := t.remember()
		if err == nil {
			err = t.tr.Commit().Get()
		}
		if err != nil {
			// There can be more old values than was to be expected.
			var fe fdb.Error
			if errors.As(err, &fe) && (fe.Code == ErrTransactionTooLarge || fe.Code == ErrTransactionTooOld && t.written > largest/10) && t.limitLarge() > 0 {
				return t.commitSteps()
			}
			return err
		}
		for _, fn := range t.placed {
			fn()
		}
		t.db.usage.commit(int64(t.written))
		t.Account.commit(int64(t.written))
		if len(t.held.locks) > 0 || len(t.asked) > 0 {
			var err error
			if version, err = t.tr.GetCommittedVersion(); err != nil {
				return err
			}
		}
	}
	t.unlock(version)
	return nil
}

// commitSteps commits a transaction that is too large for FoundationDB.
func (t *Txn) commitSteps() error {
	if t.Fence != nil {
		if err := t.db.update(t.Fence); err != nil {
			return err
		}
	}
	if err := t.commitLarge(); err != nil {
		return err
	}
	tr, err := t.handle.CreateTransaction()
	if err != nil {
		return err
	}
	defer tr.Cancel()
	version, _ := tr.GetReadVersion().Get()
	t.unlock(version)
	return nil
}

// Spent reports whether the transaction is well on its way to FoundationDB's
// limits of 10 MB and 5 seconds.
func (t *Txn) Spent() bool { return t.written > 1<<20 || time.Since(t.started) > time.Second }

// Rollback abandons the transaction.
func (t *Txn) Rollback() { t.Close() }

// Close gives up what an ended transaction still holds.
func (t *Txn) Close() {
	t.dropReaders()
	if t.split {
		t.snap.Cancel()
	}
	t.tr.Cancel()
	t.unlock(0)
}

// Retry waits as FoundationDB advises after err and restarts the transaction.
// It returns an error if err is not retryable.
func (t *Txn) Retry(err fdb.Error) error {
	if t.tr.Detached() { // FoundationDB cannot start it over
		tr, e := t.handle.CreateTransaction()
		if e != nil {
			return e
		}
		t.tr.Cancel()
		t.tr = tr
	}
	if t.held.victim {
		t.unlock(0)
	}
	if e := t.tr.OnError(err).Get(); e != nil {
		return e
	}
	t.start()
	return nil
}

// unchanged returns the table of c if b is its definition and nothing else decides what it
// is, else nil. Nobody changes a table that is in a catalog, so the next one can have it too.
func (c *Catalog) unchanged(schema, name string, b []byte) *Table {
	if c == nil || c.Schemas[schema] == nil {
		return nil
	}
	t := c.Schemas[schema].Tables[name]
	if t == nil || !bytes.Equal(t.encoded, b) ||
		slices.ContainsFunc(t.Columns, func(c *Column) bool { return c.Compression != nil && c.Compression.Dictionary != 0 }) {
		return nil
	}
	return t
}

// loadCatalog reads all definitions. It must not make the transaction conflict
// with every change of any of them: Commit adds the tables that matter.
func (d *DB) loadCatalog(tr fdb.Snapshot, version []byte) (*Catalog, error) {
	c, before := &Catalog{Schemas: map[string]*Schema{}, branch: d.IsBranch()}, d.CachedCatalog()
	c.version.Store(&version)
	opts := fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}
	schemas := tr.GetRange(prefixRange(d.ks.schemas()), opts)
	tables := tr.GetRange(prefixRange(d.ks.tables()), opts)
	routines := tr.GetRange(prefixRange(d.ks.routines()), opts)
	accounts := tr.GetRange(prefixRange(d.ks.accounts()), opts)
	events := tr.GetRange(prefixRange(d.ks.events()), opts)
	binlog, compat, list, long := tr.Get(d.ks.binlog()), tr.Get(d.ks.compat()), tr.Get(d.ks.snapshots()), tr.Get(d.ks.long())
	large, prepares := tr.Get(d.ks.pending()), tr.Get(d.ks.prepares())
	dictionaries := tr.GetRange(prefixRange(d.ks.dictionaries()), opts)
	systems := tr.GetRange(prefixRange(d.ks.systems()), opts)
	loggedTables.Clear()
	kvs, err := schemas.GetSliceWithError()
	if err != nil {
		return nil, err
	}
	for _, kv := range kvs {
		t, err := tuple.Unpack(kv.Key[len(d.ks.schemas()):])
		if err != nil {
			return nil, err
		}
		name := t[0].(string)
		s := &Schema{Name: name, Tables: map[string]*Table{}}
		if len(kv.Value) > 0 {
			if err := json.Unmarshal(kv.Value, s); err != nil {
				return nil, fmt.Errorf("definition of schema %s: %w", name, err)
			}
		}
		c.Schemas[name] = s
	}
	if kvs, err = tables.GetSliceWithError(); err != nil {
		return nil, err
	}
	for _, kv := range kvs {
		t, err := tuple.Unpack(kv.Key[len(d.ks.tables()):])
		if err != nil {
			return nil, err
		}
		schema, name := t[0].(string), t[1].(string)
		s := c.Schemas[schema]
		if s == nil {
			return nil, fmt.Errorf("table %s.%s has no schema", schema, name)
		}
		// Most definitions are those of before, and with thousands of them decoding takes longer than
		// all the rest of a change.
		if old := before.unchanged(schema, name, kv.Value); old != nil && before.branch == c.branch {
			s.Tables[name] = old
			continue
		}
		def := &Table{}
		if err := decodeTable(kv.Value, def); err != nil {
			return nil, fmt.Errorf("definition of %s.%s: %w", schema, name, err)
		}
		def.encoded = kv.Value
		if c.branch {
			def.LogCopy = LogComplete // a branch has no log
		}
		def.bind(d.ks, schema, name)
		s.Tables[name] = def
	}
	if b, err := binlog.Get(); err != nil {
		return nil, err
	} else if c.Binlog, err = decodeBinlog(b); err != nil {
		return nil, err
	}
	b, err := compat.Get()
	if err != nil {
		return nil, err
	}
	c.Compat = decodeCompat(b)
	if kvs, err = dictionaries.GetSliceWithError(); err != nil {
		return nil, err
	}
	if err = c.loadDictionaries(kvs, before); err != nil {
		return nil, err
	}
	if kvs, err = systems.GetSliceWithError(); err != nil {
		return nil, err
	}
	if err = c.loadSystems(kvs); err != nil {
		return nil, err
	}
	if b, err = list.Get(); err != nil {
		return nil, err
	}
	if c.snapshots, err = decodeSnapshots(b); err != nil {
		return nil, err
	}
	if b, err = long.Get(); err != nil {
		return nil, err
	}
	if c.long, err = decodeLong(b); err != nil {
		return nil, err
	}
	if b, err = large.Get(); err != nil {
		return nil, err
	}
	if c.pending, c.over, err = d.decodePending(b); err != nil {
		return nil, err
	}
	if b, err = prepares.Get(); err != nil {
		return nil, err
	}
	c.prepares = b != nil
	if kvs, err = routines.GetSliceWithError(); err != nil {
		return nil, err
	}
	if err := d.loadRoutines(c, kvs); err != nil {
		return nil, err
	}
	if kvs, err = events.GetSliceWithError(); err != nil {
		return nil, err
	}
	if err := d.loadEvents(c, kvs); err != nil {
		return nil, err
	}
	if kvs, err = accounts.GetSliceWithError(); err != nil {
		return nil, err
	}
	return c, d.loadAccounts(c, kvs)
}
