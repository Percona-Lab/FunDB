package sql

import (
	"cmp"
	"context"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/client"
	"github.com/go-mysql-org/go-mysql/mysql"
	"golang.org/x/text/encoding"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// A channel with FUNDB_COPY_DATA = 1 copies the tables of the source before it replicates.
//
// It notes where the binary log is and then reads the tables in pieces, several at the same
// time. Each piece is a short query of its own, so nothing is locked and the source keeps no
// old versions, but each shows the table at another time. Everything that has changed
// meanwhile is in the binary log, though, from the noted position on. So that is applied
// afterwards, in a way in which it does not matter whether a piece has a change already, see
// catchup.go. After the position at which the last piece had been read, all is as on the
// source, and replication goes on as usual.
//
// A table without a primary key whose order can be used is read at once, in a snapshot whose
// position in the log is known.
//
// Tables whose definition has changed meanwhile are copied again, in another round.

// copying is the copy of a channel that is not complete yet.
type copying struct {
	state  store.ReplicaCopy
	tables map[[2]string]*store.CopiedTable
}

// others stands for everything that is not a table.
var others = [2]string{}

// errCopyAgain has the worker start over, as tables have to be copied again.
var errCopyAgain = errors.New("tables have changed while they were copied")

// copyFirst copies what is still to be copied.
func (a *applier) copyFirst() error {
	state, tables, err := a.r.db.CopyOf(a.channel.Name)
	if a.copying = nil; err != nil || !state.Active() {
		return err
	}
	k := &copying{state: state, tables: map[[2]string]*store.CopiedTable{}}
	for _, t := range tables {
		k.tables[[2]string{t.Schema, t.Name}] = t
	}
	if a.copying = k; state.Phase == store.CopyReplays {
		return nil
	}
	c := &copier{applier: a, k: k}
	c.ctx, c.cancel = context.WithCancel(a.ctx)
	defer c.cancel()
	return c.run()
}

type copier struct {
	*applier
	k      *copying
	ctx    context.Context
	cancel context.CancelFunc
	source uint32 // server_id
	jobs   chan copyJob

	total, done atomic.Int64 // tables
	rows        atomic.Int64
}

// tableCopy is a table that is being copied.
type tableCopy struct {
	*store.CopiedTable
	table   *store.Table
	size    int64       // of a row on the source, about
	bytes   int64       // of the table
	load    *store.Load // nil if it is filled in the ordinary way
	left    atomic.Int32
	rows    atomic.Int64
	largest atomic.Uint64 // AUTO_INCREMENT
	changed atomic.Bool   // it is no longer as it was
}

// copyJob is a part of a table: the rows whose key is above low and not above high. Without
// a table it ends one.
type copyJob struct {
	t         *tableCopy
	low, high []string // literals, nil for no bound
	whole     bool     // all at once, in a snapshot with a known position
	end       bool     // the rows are stored
}

func (c *copier) run() error {
	conn, err := c.open()
	if err != nil {
		return err
	}
	defer func() { conn.Close() }()
	if err := c.check(conn); err != nil {
		return refusedBySource(err)
	}
	if c.channel.Position, err = c.r.db.PositionOf(&c.channel); err != nil {
		return err
	}
	c.say(func(s *store.ReplicaStatus) {
		s.Connected, s.State, s.SourceID = true, "Reading the definitions of tables", c.source
		s.Error, s.Code, s.ErrorAt = "", 0, 0
	})
	// The position comes first, so that the log has whatever changes the list.
	at, gtids, err := c.place(conn)
	if err != nil {
		return err
	}
	found, err := c.list(conn)
	if err != nil {
		return err
	}
	if c.k.state.Phase == store.CopyWanted {
		if err := c.begin(conn, found, at, gtids); err != nil {
			return err
		}
	}
	list, err := c.define(conn, found)
	if err != nil {
		return err
	}
	if err := c.objects(conn); err != nil {
		return err
	}
	if err := c.read(list); err != nil {
		return err
	}
	// The connection may have been silent for long.
	conn.Close()
	if conn, err = c.open(); err != nil {
		return err
	}
	if at, _, err = c.place(conn); err != nil {
		return err
	}
	k := c.k
	if k.state.Phase, k.state.Until = store.CopyReplays, at; k.state.Round == 1 {
		k.state.First = at
	}
	k.state.Rows += c.rows.Load()
	slog.Info("copied tables; applying what has changed meanwhile", "channel", c.channel.Name, "round", k.state.Round, "tables", len(list), "rows", c.rows.Load())
	return c.commit(c.channel.Position, func(t *store.Txn) error {
		for _, x := range k.tables {
			if x.Until == (store.LogPlace{}) {
				x.Until = at
				if err := t.PutCopied(c.channel.Name, x); err != nil {
					return err
				}
			}
		}
		return t.PutCopy(c.channel.Name, &k.state)
	})
}

// open connects to the source for reading tables.
func (c *copier) open() (*client.Conn, error) {
	conn, _, _, err := c.connect()
	if err != nil {
		return nil, err
	}
	for _, q := range []string{"SET NAMES utf8mb4", "SET SESSION sql_mode = '', time_zone = '+00:00', net_write_timeout = 3600, wait_timeout = 28800, sql_quote_show_create = 1",
		"SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED"} {
		if _, err := conn.Execute(q); err != nil {
			conn.Close()
			return nil, err
		}
	}
	for _, q := range []string{"SET SESSION max_execution_time = 0", "SET SESSION max_statement_time = 0", "SET SESSION information_schema_stats_expiry = 0"} {
		_, _ = conn.Execute(q) // each server knows some of them
	}
	return conn, nil
}

// check looks whether the source and this server can do it.
func (c *copier) check(conn *client.Conn) error {
	r, err := conn.Execute("SELECT @@version, @@binlog_format, @@log_bin, @@binlog_row_image, @@server_id")
	if err != nil {
		return err
	}
	version, _ := r.GetString(0, 0)
	if c.flavor = mysql.MySQLFlavor; strings.Contains(version, "MariaDB") {
		c.flavor = mysql.MariaDBFlavor
	}
	id, _ := r.GetUint(0, 4)
	c.source = uint32(id)
	if on, _ := r.GetInt(0, 2); on == 0 {
		return applyError{errors.New("the source has no binary log (log_bin)")}
	}
	if f, _ := r.GetString(0, 1); f != "ROW" {
		return applyError{errors.New("the source needs binlog_format=ROW")}
	}
	if f, _ := r.GetString(0, 3); f != "FULL" && f != "FULL_NODUP" {
		return applyError{errors.New("the source needs binlog_row_image=FULL while its tables are copied")}
	}
	s, err := c.r.db.Binlog()
	if err == nil && s.On {
		err = applyError{errors.New("tables cannot be copied while FunDB writes a binary log. Turn it on afterwards")}
	}
	return err
}

// place returns where the binary log is, and the GTIDs of what it has until there.
func (c *copier) place(conn *client.Conn) (at store.LogPlace, gtids string, err error) {
	r, err := conn.Execute("SHOW BINARY LOG STATUS")
	if err != nil {
		r, err = conn.Execute("SHOW MASTER STATUS")
	}
	if err != nil {
		return at, "", refusedBySource(err)
	}
	if r.RowNumber() == 0 {
		return at, "", applyError{errors.New("the source has no binary log (log_bin)")}
	}
	at.File, _ = r.GetString(0, 0)
	n, _ := r.GetUint(0, 1)
	at.Pos = uint32(n)
	if c.flavor == mysql.MariaDBFlavor {
		if r, err = conn.Execute(fmt.Sprintf("SELECT BINLOG_GTID_POS('%s', %d)", at.File, at.Pos)); err == nil {
			gtids, _ = r.GetString(0, 0)
		}
		return at, gtids, err
	}
	gtids, _ = r.GetStringByName(0, "Executed_Gtid_Set")
	return at, strings.ReplaceAll(gtids, "\n", ""), nil
}

// refusedBySource makes an error of the source one that stops the channel, unless trying
// again can help.
func refusedBySource(err error) error {
	var my *mysql.MyError
	if errors.As(err, &my) && !slices.Contains([]uint16{mysql.ER_LOCK_DEADLOCK, mysql.ER_LOCK_WAIT_TIMEOUT, mysql.ER_SERVER_SHUTDOWN, 1040, 3024, 1969, 1317}, my.Code) {
		return applyError{err}
	}
	return err
}

// list returns the tables of the source that the filters let pass, the largest first.
func (c *copier) list(conn *client.Conn) (out []*tableCopy, err error) {
	r, err := conn.Execute("SELECT TABLE_SCHEMA, TABLE_NAME, COALESCE(AVG_ROW_LENGTH, 0), COALESCE(DATA_LENGTH, 0) FROM information_schema.TABLES WHERE TABLE_TYPE IN ('BASE TABLE', 'SYSTEM VERSIONED') ORDER BY 4 DESC, 1, 2")
	if err != nil {
		return nil, refusedBySource(err)
	}
	for i := range r.RowNumber() {
		t := &tableCopy{CopiedTable: &store.CopiedTable{}}
		t.Schema, _ = r.GetString(i, 0)
		t.Name, _ = r.GetString(i, 1)
		t.size, _ = r.GetInt(i, 2)
		t.bytes, _ = r.GetInt(i, 3)
		if c.wants(t.Schema, t.Name) {
			out = append(out, t)
		}
	}
	return out, nil
}

// begin notes where the log was and which tables are to be copied.
func (c *copier) begin(conn *client.Conn, list []*tableCopy, at store.LogPlace, gtids string) error {
	if err := c.r.db.Update(func(t *store.Txn) error {
		known, err := t.Catalog()
		if err != nil {
			return err
		}
		for _, x := range list {
			if known.Table(x.Schema, x.Name) != nil {
				return applyError{fmt.Errorf("the table %s.%s exists here already. Drop it, or leave it out with CHANGE REPLICATION FILTER", quoteName(x.Schema), quoteName(x.Name))}
			}
		}
		return nil
	}); err != nil {
		return err
	}
	if r, err := conn.Execute("XA RECOVER"); err == nil && r.RowNumber() > 0 {
		return applyError{errors.New("the source has prepared XA transactions, whose changes would be missing in the copy. Commit them or roll them back first, see XA RECOVER")}
	}
	if c.channel.Source.Auto && gtids == "" {
		return applyError{errors.New("SOURCE_AUTO_POSITION = 1 needs a source with GTIDs")}
	}
	to := c.channel.Position
	to.File, to.Pos, to.GTIDs, to.Rows, to.Pending = at.File, at.Pos, gtids, 0, false
	c.k.state.Phase, c.k.state.Round = store.CopyReads, 1
	c.k.tables[others] = &store.CopiedTable{}
	for _, x := range list {
		c.k.tables[[2]string{x.Schema, x.Name}] = x.CopiedTable
	}
	slog.Info("copying tables", "channel", c.channel.Name, "tables", len(list), "file", at.File, "position", at.Pos)
	return c.commit(to, func(t *store.Txn) error {
		t.ForgetCopied(c.channel.Name)
		for _, x := range c.k.tables {
			if err := t.PutCopied(c.channel.Name, x); err != nil {
				return err
			}
		}
		return t.PutCopy(c.channel.Name, &c.k.state)
	})
}

// note stores what is known about tables.
func (c *copier) note(list ...*store.CopiedTable) error {
	return c.r.db.Update(func(t *store.Txn) error {
		if err := t.HoldClaim(&c.channel); err != nil {
			return err
		}
		for _, x := range list {
			if err := t.PutCopied(c.channel.Name, x); err != nil {
				return err
			}
		}
		return nil
	})
}

// execute runs a statement here that defines something.
func (c *copier) execute(schema, mode, zone, text string) error {
	s := c.session
	s.useSchema(schema)
	m, err := parseModes(mode, false)
	if err != nil {
		return err
	}
	s.modes = m
	s.parser.SetSQLMode(m.parser)
	s.settings = map[string]store.Value{"foreign_key_checks": store.IntValue(0), alterHistory: store.StringValue("KEEP")}
	if s.setZone(cmp.Or(zone, "+00:00")) == nil {
		s.settings["time_zone"] = store.StringValue(cmp.Or(zone, "+00:00"))
	}
	s.source = c.source
	defer func() { s.settings = map[string]store.Value{} }()
	if c.flavor == mysql.MariaDBFlavor && !s.maria() {
		text = calledInMySQL(text)
	}
	for try := 1; ; try++ {
		_, err := s.HandleQuery(text)
		var my *mysql.MyError
		if c.ctx.Err() != nil {
			return c.ctx.Err()
		}
		if try < 10 && errors.As(err, &my) && slices.Contains([]uint16{mysql.ER_LOCK_DEADLOCK, mysql.ER_LOCK_WAIT_TIMEOUT, mysql.ER_ERROR_DURING_COMMIT}, my.Code) {
			time.Sleep(100 * time.Millisecond)
			continue
		}
		if err != nil && strings.Contains(err.Error(), store.ErrNotClaimed.Error()) {
			return store.ErrNotClaimed
		}
		return err
	}
}

// define creates the tables that are to be copied and returns them.
func (c *copier) define(conn *client.Conn, found []*tableCopy) (list []*tableCopy, err error) {
	k := c.k
	there := map[[2]string]*tableCopy{}
	schemas := map[string]bool{}
	for _, x := range found {
		there[[2]string{x.Schema, x.Name}] = x
	}
	r, err := conn.Execute("SELECT SCHEMA_NAME FROM information_schema.SCHEMATA ORDER BY 1")
	if err != nil {
		return nil, refusedBySource(err)
	}
	for i := range r.RowNumber() {
		name, _ := r.GetString(i, 0)
		if !c.wants(name, "") {
			continue
		}
		schemas[name] = true
		d, err := conn.Execute("SHOW CREATE DATABASE IF NOT EXISTS " + quoteName(name))
		if err != nil {
			return nil, refusedBySource(err)
		}
		text, _ := d.GetString(0, 1)
		if err := c.execute("", "", "", text); err != nil {
			return nil, c.failed("database "+quoteName(name), err)
		}
	}
	for name, x := range k.tables {
		if name == others || x.Done && !x.Again {
			continue
		}
		if there[name] != nil {
			continue
		}
		if schemas[x.Schema] { // it exists no more
			if err := c.execute("", "", "", "DROP TABLE IF EXISTS "+quoteName(x.Schema)+"."+quoteName(x.Name)); err != nil {
				return nil, c.failed("table "+quoteName(x.Schema)+"."+quoteName(x.Name), err)
			}
		} else if err := c.execute("", "", "", "DROP DATABASE IF EXISTS "+quoteName(x.Schema)); err != nil {
			return nil, c.failed("database "+quoteName(x.Schema), err)
		}
		if err := c.r.db.Update(func(t *store.Txn) error {
			t.DropCopied(c.channel.Name, x)
			return t.HoldClaim(&c.channel)
		}); err != nil {
			return nil, err
		}
		delete(k.tables, name)
	}
	for _, x := range found {
		name := [2]string{x.Schema, x.Name}
		known := k.tables[name]
		if known == nil || known.Done && !known.Again {
			continue
		}
		full := quoteName(x.Schema) + "." + quoteName(x.Name)
		// It is noted first, so that it is dropped and not copied twice if this server stops.
		*known = store.CopiedTable{Schema: x.Schema, Name: x.Name}
		x.CopiedTable = known
		if err := c.note(known); err != nil {
			return nil, err
		}
		if err := c.execute("", "", "", "DROP TABLE IF EXISTS "+full); err != nil {
			return nil, c.failed("table "+full, err)
		}
		d, err := conn.Execute("SHOW CREATE TABLE " + full)
		var my *mysql.MyError
		if errors.As(err, &my) && my.Code == mysql.ER_NO_SUCH_TABLE {
			x.changed.Store(true) // the log has the statement that has dropped it
		} else if err != nil {
			return nil, refusedBySource(err)
		} else {
			text, _ := d.GetString(0, 1)
			if err := c.execute(x.Schema, "", "", text); err != nil {
				return nil, c.failed("table "+full, err)
			}
		}
		if err := c.r.db.Update(func(t *store.Txn) error {
			all, err := t.Catalog()
			if err == nil {
				x.table = all.Table(x.Schema, x.Name)
			}
			return err
		}); err != nil {
			return nil, err
		}
		if x.table == nil {
			known.Again = true
			if err := c.note(known); err != nil {
				return nil, err
			}
			continue
		}
		list = append(list, x)
	}
	if rec := k.tables[others]; rec != nil && len(list) > 0 {
		rec.Done = false // the triggers have gone with their tables
	}
	return list, nil
}

func (c *copier) failed(what string, err error) error {
	if c.ctx.Err() != nil || errors.Is(err, store.ErrNotClaimed) {
		return err
	}
	return applyError{mysql.NewError(errorCode(err, 1105), "Cannot create the "+what+" of the source: "+err.Error())}
}

// objectKinds are what else a schema has. Each query returns the schema, the name and, for
// views, 1.
var objectKinds = []struct {
	kind, list string
	text       int // the column of SHOW CREATE that has the statement
}{
	{"SEQUENCE", "SELECT TABLE_SCHEMA, TABLE_NAME FROM information_schema.TABLES WHERE TABLE_TYPE = 'SEQUENCE'", 1},
	{"LIBRARY", "SELECT LIBRARY_SCHEMA, LIBRARY_NAME FROM information_schema.LIBRARIES", 2},
	{"FUNCTION", "SELECT ROUTINE_SCHEMA, ROUTINE_NAME FROM information_schema.ROUTINES WHERE ROUTINE_TYPE = 'FUNCTION'", 2},
	{"PROCEDURE", "SELECT ROUTINE_SCHEMA, ROUTINE_NAME FROM information_schema.ROUTINES WHERE ROUTINE_TYPE = 'PROCEDURE'", 2},
	{"PACKAGE", "SELECT ROUTINE_SCHEMA, ROUTINE_NAME FROM information_schema.ROUTINES WHERE ROUTINE_TYPE = 'PACKAGE'", 2},
	{"PACKAGE BODY", "SELECT ROUTINE_SCHEMA, ROUTINE_NAME FROM information_schema.ROUTINES WHERE ROUTINE_TYPE = 'PACKAGE BODY'", 2},
	{"VIEW", "SELECT TABLE_SCHEMA, TABLE_NAME FROM information_schema.VIEWS", 1},
	{"TRIGGER", "SELECT TRIGGER_SCHEMA, TRIGGER_NAME, EVENT_OBJECT_TABLE FROM information_schema.TRIGGERS ORDER BY EVENT_OBJECT_SCHEMA, EVENT_OBJECT_TABLE, ACTION_ORDER", 2},
	{"EVENT", "SELECT EVENT_SCHEMA, EVENT_NAME FROM information_schema.EVENTS", 3},
}

// copiedObject is something else than a table.
type copiedObject struct {
	kind, schema, name string
	mode, zone, text   string
	next               string // of a sequence
	err                error
}

func (o *copiedObject) String() string {
	return o.kind + " " + quoteName(o.schema) + "." + quoteName(o.name)
}

// objects creates everything that is not a table. What cannot be created here is left out:
// the data matters more.
func (c *copier) objects(conn *client.Conn) error {
	rec := c.k.tables[others]
	if rec == nil || rec.Done && !rec.Again {
		return nil
	}
	for _, x := range rec.Objects {
		if err := c.execute("", "", "", "DROP "+strings.Replace(x, " ", " IF EXISTS ", 1)); err != nil && c.ctx.Err() != nil {
			return err
		}
	}
	var list []*copiedObject
	for _, k := range objectKinds {
		r, err := conn.Execute(k.list)
		if err != nil {
			continue // the server has none
		}
		for i := range r.RowNumber() {
			o := &copiedObject{kind: k.kind}
			o.schema, _ = r.GetString(i, 0)
			o.name, _ = r.GetString(i, 1)
			table := ""
			if k.kind == "VIEW" || k.kind == "SEQUENCE" {
				table = o.name
			} else if k.kind == "TRIGGER" {
				table, _ = r.GetString(i, 2)
			}
			if !c.wants(o.schema, table) {
				continue
			}
			list = append(list, o)
			d, err := conn.Execute("SHOW CREATE " + o.String())
			if err != nil {
				if o.err = err; refusedBySource(err) == err {
					return err
				}
				continue
			}
			if o.text, _ = d.GetString(0, k.text); o.text == "" {
				o.err = errors.New("the user of the channel is not allowed to see its text")
			}
			o.mode, _ = d.GetStringByName(0, "sql_mode")
			o.zone, _ = d.GetStringByName(0, "time_zone")
			if k.kind == "SEQUENCE" {
				if d, err := conn.Execute("SELECT next_not_cached_value FROM " + quoteName(o.schema) + "." + quoteName(o.name)); err == nil {
					o.next, _ = d.GetString(0, 0)
				}
			}
		}
	}
	// They are noted first, so that others can remove them.
	*rec = store.CopiedTable{}
	for _, o := range list {
		rec.Objects = append(rec.Objects, o.String())
	}
	if err := c.note(rec); err != nil {
		return err
	}
	// Some need others, so go on as long as that helps.
	for left := len(list) + 1; left > 0; {
		n := 0
		for _, o := range list {
			if o.text == "" {
				continue
			}
			if o.err = c.execute(o.schema, o.mode, o.zone, o.text); c.ctx.Err() != nil || errors.Is(o.err, store.ErrNotClaimed) {
				return o.err
			}
			if o.err != nil {
				n++
				continue
			}
			if o.text = ""; o.next != "" {
				o.err = c.execute(o.schema, "", "", "SELECT SETVAL("+quoteName(o.name)+", "+o.next+", 0)")
			}
		}
		if n == left {
			break
		}
		left = n
	}
	c.k.state.Skipped = nil
	for _, o := range list {
		if o.err != nil {
			slog.Warn("not copied", "channel", c.channel.Name, "object", o.String(), "error", o.err.Error())
			c.k.state.Skipped = append(c.k.state.Skipped, o.String())
		}
	}
	rec.Done = true
	return c.note(rec)
}

// read copies the rows of the tables.
func (c *copier) read(list []*tableCopy) error {
	c.total.Store(int64(len(list)))
	if len(list) == 0 {
		return nil
	}
	most := c.k.state.Threads
	if most == 0 {
		most = 4 * runtime.GOMAXPROCS(0)
	}
	readers := make([]*tableReader, most)
	defer func() {
		for _, r := range readers {
			if r != nil {
				r.close()
			}
		}
	}()
	crowd := store.NewCrowd(most)
	crowd.Strained = c.strained()
	c.jobs = make(chan copyJob, 2*most)
	ended := make(chan struct{})
	defer func() { <-ended }()
	defer c.cancel()
	go func() {
		defer close(ended)
		c.show()
	}()
	var walked error
	stopped := make(chan struct{})
	go func() {
		defer close(stopped)
		defer close(c.jobs)
		walked = c.walk(list)
	}()
	err := crowd.Run(func(worker int) (bool, error) {
		select {
		case <-c.ctx.Done():
			return false, c.ctx.Err()
		case j, more := <-c.jobs:
			if !more {
				return false, nil
			}
			if readers[worker] == nil {
				readers[worker] = c.reader(&crowd.Did)
			}
			err := readers[worker].do(j)
			if err != nil {
				c.cancel()
			}
			return true, err
		}
	})
	if err != nil {
		c.cancel()
	}
	<-stopped
	if err == nil || errors.Is(err, context.Canceled) && walked != nil {
		err = walked
	}
	if err != nil {
		for _, t := range list {
			if t.load != nil {
				t.load.Abandon()
			}
		}
	}
	if c.applier.ctx.Err() != nil {
		return c.applier.ctx.Err()
	}
	return err
}

// show tells how far it is.
func (c *copier) show() {
	t := time.NewTicker(time.Second)
	defer t.Stop()
	for {
		c.say(func(s *store.ReplicaStatus) {
			s.State = fmt.Sprintf("Copying tables: %d of %d done, %d rows", c.done.Load(), c.total.Load(), c.k.state.Rows+c.rows.Load())
		})
		select {
		case <-c.ctx.Done():
			return
		case <-t.C:
		}
	}
}

// strained returns what tells whether the source answers others slowly by now. It asks for
// next to nothing all the time, and compares that with the best it has seen. Less than a
// millisecond more does not matter to anybody.
func (c *copier) strained() func() bool {
	const tries, much = 5, 4
	var recent, calm atomic.Int64
	go func() {
		conn, err := c.open()
		if err != nil {
			return
		}
		defer conn.Close()
		var last []time.Duration
		for c.ctx.Err() == nil {
			begin := time.Now()
			if _, err := conn.Execute("SELECT 1"); err != nil {
				return
			}
			if last = append(last, time.Since(begin)); len(last) == tries {
				slices.Sort(last)
				now := int64(last[tries/2])
				if best := calm.Load(); best == 0 || now < best {
					calm.Store(now)
				}
				recent.Store(now)
				last = last[:0]
			}
			select {
			case <-c.ctx.Done():
			case <-time.After(50 * time.Millisecond):
			}
		}
	}()
	return func() bool { return recent.Load() > much*calm.Load()+int64(time.Millisecond) }
}

// copyPiece is about how many bytes one query reads.
const copyPiece = 4 << 20

// walk divides the tables into jobs.
func (c *copier) walk(list []*tableCopy) error {
	conn, err := c.open()
	if err != nil {
		return err
	}
	defer func() { conn.Close() }()
	send := func(j copyJob) error {
		j.t.left.Add(1)
		select {
		case c.jobs <- j:
			return nil
		case <-c.ctx.Done():
			return c.ctx.Err()
		}
	}
	db := c.session.db // which looks whether the channel still belongs to this server
	for _, t := range list {
		t.left.Store(1) // for this loop
		key := orderedKey(t.table)
		if key == nil {
			if t.load, err = db.BeginLoad(t.table, 0, false); err != nil {
				return err
			}
			if err := send(copyJob{t: t, whole: true}); err != nil {
				return err
			}
		}
		n := copyPiece / max(t.size, 40)
		n = max(n, 1)
		for low, begun := []string(nil), false; key != nil; {
			var high []string
			for try := 1; ; try++ {
				if high, err = c.boundary(conn, t, key, low, n); err == nil || c.ctx.Err() != nil || !isLost(err) || try == copyTries {
					break
				}
				time.Sleep(time.Second)
				if again, err := c.open(); err == nil {
					conn.Close()
					conn = again
				}
			}
			if isChanged(err) {
				t.changed.Store(true)
				break
			}
			if err != nil {
				return refusedBySource(err)
			}
			if high != nil && !begun {
				if t.load, err = db.BeginLoad(t.table, 0, false); err != nil {
					return err
				}
				if t.load != nil {
					t.load.Loose = true
				}
			}
			begun = true
			if err := send(copyJob{t: t, low: low, high: high}); err != nil {
				return err
			}
			if low = high; high == nil {
				break
			}
		}
		if t.left.Add(-1) == 0 {
			if err := send(copyJob{t: t, end: true}); err != nil {
				return err
			}
		}
	}
	return nil
}

// copyTries is how often a query of the source is repeated if the connection was lost.
const copyTries = 30

// isLost tells whether an error is one of the connection.
func isLost(err error) bool {
	var my *mysql.MyError
	if errors.As(err, &my) {
		return slices.Contains([]uint16{mysql.ER_SERVER_SHUTDOWN, 1040, 1317, 1927}, my.Code)
	}
	var netErr net.Error
	return err != nil && (errors.As(err, &netErr) || errors.Is(err, io.EOF) || errors.Is(err, mysql.ErrBadConn) || errors.Is(err, io.ErrUnexpectedEOF))
}

// isChanged tells whether an error says that the table is not as it was.
func isChanged(err error) bool {
	var my *mysql.MyError
	return errors.As(err, &my) && slices.Contains([]uint16{mysql.ER_BAD_DB_ERROR, mysql.ER_NO_SUCH_TABLE, mysql.ER_BAD_FIELD_ERROR, mysql.ER_TABLE_DEF_CHANGED, mysql.ER_KEY_DOES_NOT_EXITS}, my.Code)
}

// orderedKey returns the columns of a primary key by which the source can read a table in
// pieces, or nil.
func orderedKey(t *store.Table) (out []*store.Column) {
	if t.Versioning != nil || t.KeyPeriod {
		return nil
	}
	for _, i := range t.PrimaryKey {
		c := t.Columns[i]
		if c.Hidden || c.Generated != "" || c.Type.IsFloat() || c.Type.IsList() || c.Type == store.BitType || c.Type == store.JSONType || c.Type == store.GeometryType || c.Type == store.VectorType || c.Type == store.Text {
			return nil
		}
		out = append(out, c)
	}
	return out
}

// keyLiteral writes a value of a key column as the source needs it.
func keyLiteral(c *store.Column, v *mysql.FieldValue) string {
	switch v.Type {
	case mysql.FieldValueTypeUnsigned:
		return strconv.FormatUint(v.AsUint64(), 10)
	case mysql.FieldValueTypeSigned:
		return strconv.FormatInt(v.AsInt64(), 10)
	}
	b := v.AsString()
	switch {
	case c.Type == store.DecimalType:
		return string(b)
	case c.Type.IsText() && c.Binary:
		return "x'" + hex.EncodeToString(b) + "'"
	case c.Type.IsText():
		return "_utf8mb4 x'" + hex.EncodeToString(b) + "'"
	}
	return "'" + string(b) + "'"
}

// beyond is the condition for keys above low, or not above it.
func beyond(key []*store.Column, bound []string, above bool) string {
	var parts []string
	equal := ""
	for i, c := range key {
		sign := " < "
		if above {
			sign = " > "
		} else if i == len(key)-1 {
			sign = " <= "
		}
		parts = append(parts, "("+equal+quoteName(c.Name)+sign+bound[i]+")")
		equal += quoteName(c.Name) + " = " + bound[i] + " AND "
	}
	if len(key) == 1 {
		return parts[0]
	}
	sign := " <= " // helps the optimizer
	if above {
		sign = " >= "
	}
	return quoteName(key[0].Name) + sign + bound[0] + " AND (" + strings.Join(parts, " OR ") + ")"
}

func keysBetween(key []*store.Column, low, high []string) string {
	var parts []string
	if low != nil {
		parts = append(parts, beyond(key, low, true))
	}
	if high != nil {
		parts = append(parts, beyond(key, high, false))
	}
	if len(parts) == 0 {
		return ""
	}
	return " WHERE " + strings.Join(parts, " AND ")
}

func keyNames(key []*store.Column) string {
	names := make([]string, len(key))
	for i, c := range key {
		names[i] = quoteName(c.Name)
	}
	return strings.Join(names, ", ")
}

// boundary returns the key of the nth row after low, or nil if there are not so many.
func (c *copier) boundary(conn *client.Conn, t *tableCopy, key []*store.Column, low []string, n int64) ([]string, error) {
	st, err := conn.Prepare(fmt.Sprintf("SELECT %s FROM %s.%s FORCE INDEX (PRIMARY)%s ORDER BY %s LIMIT 1 OFFSET %d", keyNames(key), quoteName(t.Schema), quoteName(t.Name), keysBetween(key, low, nil), keyNames(key), n-1))
	if err != nil {
		return nil, err
	}
	defer st.Close()
	r, err := st.Execute()
	if err != nil || r.RowNumber() == 0 {
		return nil, err
	}
	out := make([]string, len(key))
	for i, k := range key {
		out[i] = keyLiteral(k, &r.Values[0][i])
	}
	return out, nil
}

// tableReader is one of those that read parts of tables. It has a session of its own for
// computing generated columns.
type tableReader struct {
	*copier
	conn    *client.Conn
	session *Session
	images  map[*tableCopy]*rowImage
	did     *atomic.Int64
}

func (c *copier) reader(did *atomic.Int64) *tableReader {
	s := NewSession(c.r.db, c.r.global)
	s.acting = identity{system: true}
	return &tableReader{copier: c, session: s, images: map[*tableCopy]*rowImage{}, did: did}
}

func (r *tableReader) close() {
	if r.conn != nil {
		r.conn.Close()
	}
	r.session.Close()
}

func (r *tableReader) do(j copyJob) error {
	t := j.t
	if j.end {
		delete(r.images, t)
		return r.finish(t)
	}
	if !t.changed.Load() {
		err := r.copyPart(j)
		if isChanged(err) {
			t.changed.Store(true)
		} else if err != nil {
			return err
		}
	}
	if t.left.Add(-1) == 0 {
		return r.finish(t)
	}
	return nil
}

// finish puts the rows in their place.
func (r *tableReader) finish(t *tableCopy) error {
	if t.changed.Load() {
		if t.load != nil {
			t.load.Abandon()
			t.load = nil
		}
		t.Again = true
		return r.note(t.CopiedTable)
	}
	if id := t.largest.Load(); id > 0 {
		if err := r.r.db.NoteID(t.table, id); err != nil {
			return err
		}
	}
	if t.load != nil {
		load := t.load
		t.load = nil
		if _, err := load.Finish(); err != nil {
			var my *mysql.MyError
			if err = toMySQL(err); errors.As(err, &my) && my.Code == mysql.ER_DUP_ENTRY {
				return applyError{err}
			}
			return err
		}
	}
	t.Done, t.CopiedTable.Rows = true, t.rows.Load()
	r.done.Add(1)
	return r.note(t.CopiedTable)
}

// image returns how the rows that columns select become those of FunDB.
func (r *tableReader) image(t *tableCopy) (*rowImage, error) {
	if m := r.images[t]; m != nil {
		return m, nil
	}
	n := len(t.table.Columns)
	m := &rowImage{table: t.table, lacks: make([]bool, n)}
	for i, c := range t.table.Columns {
		if m.lacks[i] = c.Hidden || c.Generated != ""; !m.lacks[i] {
			m.columns = append(m.columns, i)
		}
	}
	m.texts, m.raw = make([]*encoding.Decoder, len(m.columns)), make([]bool, len(m.columns))
	m.times = t.table.Versioning != nil
	var err error
	m.program, err = r.session.programFor(t.table)
	r.images[t] = m
	return m, err
}

// selected are the expressions for the columns of an image.
func (m *rowImage) selected() string {
	out := make([]string, len(m.columns))
	for i, at := range m.columns {
		c := m.table.Columns[at]
		if out[i] = quoteName(c.Name); c.Type.IsList() || c.Type == store.BitType {
			out[i] = "CAST(" + out[i] + " AS UNSIGNED)"
		}
	}
	return strings.Join(out, ", ")
}

// logged returns a value as the binary log would have it.
func logged(c *store.Column, v *mysql.FieldValue) any {
	switch v.Type {
	case mysql.FieldValueTypeNull:
		return nil
	case mysql.FieldValueTypeUnsigned:
		if c.Type.IsList() {
			return int64(v.AsUint64())
		}
		return v.AsUint64()
	case mysql.FieldValueTypeSigned:
		return v.AsInt64()
	case mysql.FieldValueTypeFloat:
		if c.Type == store.FloatType {
			return float32(v.AsFloat64())
		}
		return v.AsFloat64()
	}
	if c.Type == store.GeometryType || c.Type == store.VectorType {
		return slices.Clone(v.AsString())
	}
	return string(v.AsString())
}

// copyPart reads a part of a table and stores it. If the connection is lost, it goes on
// after the last row that it has.
func (r *tableReader) copyPart(j copyJob) error {
	t := j.t
	m, err := r.image(t)
	if err != nil {
		return err
	}
	key := orderedKey(t.table)
	at := make([]int, len(key)) // of the key columns among the selected ones
	for i, c := range key {
		at[i] = slices.IndexFunc(m.columns, func(n int) bool { return t.table.Columns[n] == c })
	}
	auto := t.table.AutoIncrement()
	x := r.session.execution(nil, nil)
	var rows []store.Row
	size := 0
	low := j.low
	next := make([]string, len(key))
	hand := func() error {
		if len(rows) == 0 {
			return nil
		}
		if err := r.put(t, rows); err != nil {
			return err
		}
		r.did.Add(int64(size))
		r.rows.Add(int64(len(rows)))
		t.rows.Add(int64(len(rows)))
		rows, size = nil, 0
		if key != nil {
			low = slices.Clone(next)
		}
		return nil
	}
	vals := make([]any, len(m.columns))
	take := func(in []mysql.FieldValue) error {
		if err := r.ctx.Err(); err != nil {
			return err
		}
		for i := range in {
			vals[i] = logged(t.table.Columns[m.columns[i]], &in[i])
			size += len(in[i].AsString()) + 16
		}
		row, err := m.row(vals, nil)
		if err == nil {
			row, err = m.complete(x, row, m.lacks)
		}
		if err != nil {
			return applyError{toMySQL(err)}
		}
		if auto >= 0 && !row[auto].IsNull() && (row[auto].K == store.Uint || row[auto].Int() > 0) {
			for id := t.largest.Load(); row[auto].N > id && !t.largest.CompareAndSwap(id, row[auto].N); id = t.largest.Load() {
			}
		}
		if rows = append(rows, row); size < 1<<20 {
			return nil
		}
		for i, c := range key {
			next[i] = keyLiteral(c, &in[at[i]])
		}
		return hand()
	}
	for try := 1; ; try++ {
		if r.conn == nil {
			if r.conn, err = r.open(); err != nil && !isLost(err) {
				return refusedBySource(err)
			}
		}
		if err == nil {
			if j.whole {
				err = r.whole(t, m, take)
			} else {
				err = r.query("SELECT "+m.selected()+" FROM "+quoteName(t.Schema)+"."+quoteName(t.Name)+" FORCE INDEX (PRIMARY)"+keysBetween(key, low, j.high)+" ORDER BY "+keyNames(key), take)
			}
		}
		if err == nil {
			return hand()
		}
		if r.conn != nil {
			r.conn.Close()
			r.conn = nil
		}
		var stop applyError
		if r.ctx.Err() != nil {
			return r.ctx.Err()
		}
		if isChanged(err) || errors.As(err, &stop) || !isLost(err) || try == copyTries || j.whole && t.rows.Load() > 0 {
			return refusedUnlessChanged(err)
		}
		slog.Warn("connection to the source lost while a table was copied; trying again", "channel", r.channel.Name, "table", t.Schema+"."+t.Name, "error", err.Error())
		rows, size, err = nil, 0, nil
		select {
		case <-r.ctx.Done():
			return r.ctx.Err()
		case <-time.After(time.Second):
		}
	}
}

func refusedUnlessChanged(err error) error {
	if isChanged(err) {
		return err
	}
	return refusedBySource(err)
}

// query calls take for each row. It uses the protocol of prepared statements, as numbers
// need not become text then.
func (r *tableReader) query(q string, take func([]mysql.FieldValue) error) error {
	st, err := r.conn.Prepare(q)
	if err != nil {
		return err
	}
	var res mysql.Result
	var failed error
	err = st.ExecuteSelectStreaming(&res, func(row []mysql.FieldValue) error {
		failed = take(row)
		return failed
	}, nil)
	if failed != nil {
		return failed // the connection still has rows and is of no use any more
	}
	if err == nil {
		err = st.Close()
	}
	return err
}

// whole reads a table at one point in time whose position in the binary log it notes. Others
// can write to it again as soon as the snapshot exists.
func (r *tableReader) whole(t *tableCopy, m *rowImage, take func([]mysql.FieldValue) error) error {
	name := quoteName(t.Schema) + "." + quoteName(t.Name)
	other, err := r.open()
	if err != nil {
		return err
	}
	defer other.Close()
	for _, q := range []string{"SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ", "SELECT 1 FROM " + name + " LIMIT 0"} {
		if _, err := r.conn.Execute(q); err != nil {
			return err
		}
	}
	// Whoever wants to write waits for the lock, too, so it is not awaited for long.
	if _, err := other.Execute("SET SESSION lock_wait_timeout = 2"); err != nil {
		return err
	}
	for {
		_, err := other.Execute("LOCK TABLES " + name + " READ")
		if err == nil {
			break
		}
		var my *mysql.MyError
		if !errors.As(err, &my) || my.Code != mysql.ER_LOCK_WAIT_TIMEOUT {
			if my != nil && !isChanged(err) {
				return applyError{fmt.Errorf("the table %s has no primary key by which it can be read in parts, so it has to be locked for a moment: %w", name, err)}
			}
			return err
		}
		select {
		case <-r.ctx.Done():
			return r.ctx.Err()
		case <-time.After(5 * time.Second):
		}
	}
	at, _, err := r.place(other)
	if err != nil {
		return err
	}
	if _, err := r.conn.Execute("START TRANSACTION WITH CONSISTENT SNAPSHOT"); err != nil {
		return err
	}
	if _, err := other.Execute("UNLOCK TABLES"); err != nil {
		return err
	}
	t.At = at
	q := "SELECT " + m.selected() + " FROM " + name
	if m.times {
		q += " FOR SYSTEM_TIME ALL"
	}
	if err := r.query(q, take); err != nil {
		return err
	}
	for _, q := range []string{"COMMIT", "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED"} {
		if _, err := r.conn.Execute(q); err != nil {
			return err
		}
	}
	return nil
}

// put stores rows of a table.
func (r *tableReader) put(t *tableCopy, rows []store.Row) error {
	if err := numberRows(r.r.db, t.table, rows); err != nil {
		return err
	}
	if t.load != nil {
		return t.load.Put(rows)
	}
	for limit := len(rows); len(rows) > 0; {
		n := min(limit, len(rows))
		err := r.ordinary(t.table, rows[:n])
		var fe fdb.Error
		if errors.As(err, &fe) && n > 1 && (fe.Code == store.ErrTransactionTooLarge || fe.Code == store.ErrTransactionTooOld || fe.Code == store.ErrTransactionTimedOut) {
			limit = n / 2
			continue
		}
		if err != nil {
			return err
		}
		rows = rows[n:]
	}
	return nil
}

func (r *tableReader) ordinary(tab *store.Table, rows []store.Row) error {
	return r.r.db.Update(func(t *store.Txn) (err error) {
		defer func() {
			if errors.Is(err, store.ErrStale) {
				err = conflict
			}
		}()
		if err := t.HoldClaim(&r.channel); err != nil {
			return err
		}
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		now := c.Table(tab.Schema, tab.Name)
		if now == nil || now.ID != tab.ID {
			return store.ErrTableChanged
		}
		b := t.NewBatch()
		if tab.Versioning != nil {
			b.Given = true
			_, end := tab.RowTimes()
			var current []store.Row
			for _, row := range rows {
				if row[end].IsNull() || row[end] == store.EndOfTime {
					current = append(current, row)
				} else {
					b.PutPast(now, row)
				}
			}
			err = b.Insert(now, current)
		} else {
			err = putRows(b, now, rows)
		}
		if err != nil {
			return err
		}
		b.Flush()
		return t.KeepReads()
	})
}

// putRows stores rows whatever is there. Those with the same primary key or another key that
// has to be unique go.
func putRows(b *store.Batch, tab *store.Table, rows []store.Row) error {
	if err := b.Expect(tab, rows); err != nil {
		return err
	}
	for _, row := range rows {
		gone, err := b.Conflicts(tab, row)
		if err != nil {
			return err
		}
		for _, old := range gone {
			b.Delete(tab, old)
		}
		if err := b.InsertNew(tab, row); err != nil {
			return err
		}
	}
	return nil
}
