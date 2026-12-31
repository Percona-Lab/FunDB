package sql

import (
	"cmp"
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/binary"
	"errors"
	"fmt"
	"log/slog"
	"net"
	"regexp"
	"runtime/debug"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/client"
	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/replication"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

func stack() string { return string(debug.Stack()) }

// applier turns the events of a source into transactions of FunDB. It puts as
// many transactions of the source into one as arrive at once, and those that are
// too large for FoundationDB into several.
type applier struct {
	*replicaWorker
	session  *Session
	flavor   string
	executed mysql.GTIDSet // as the stored position has it
	file     string
	number   uint32                 // the server_id of FunDB
	copying  *copying               // nil once everything is there
	sent     store.LogPlace         // how far the source is, as it has said
	charsets map[[2]string][]string // of the columns, as the log of MariaDB does not have them

	// Of the transaction that is being read.
	gtid   string         // "" if it has none
	inside bool           // it has begun
	begun  store.LogPlace // after its first event. Others need not have a position of the log
	branch *store.XID     // it is one of XA, and not prepared yet
	skip   int            // changes that were applied already
	drop   bool           // sql_replica_skip_counter covers it, or it comes from here
	missed bool           // something was not applied because of drop
	own    bool           // it is one of FunDB that the source has replicated
	origin *store.Origin
	server uint32    // where it was executed first
	local  time.Time // when the source committed it, by the clock of this server
	seen   int       // changes so far
	tail   int       // the size of those in the group

	// The group are changes that will be applied next, and where they lead.
	group []rowEvent
	size  int
	ends  []groupEnd
	since time.Time     // of the first one
	skew  time.Duration // how much the clock of the source is ahead
}

// groupEnd is the end of a transaction of the source, after so many changes of
// the group.
type groupEnd struct {
	changes  int
	position store.ReplicaPosition // but for the GTIDs
	gtid     string
	at       time.Time     // when the source committed it
	origin   *store.Origin // for replicas of FunDB, nil if it has no GTID of MySQL
	server   uint32        // that has executed it first
	local    time.Time     // like at, more exact and by the clock of this server
}

// rowEvent is a changed row.
type rowEvent struct {
	table         *replication.TableMapEvent
	before, after []any
	// without are the columns that before and after lack.
	withoutBefore, withoutAfter []int
	keys                        bool           // foreign keys have to be followed
	at                          store.LogPlace // where its transaction begins
}

const (
	groupBytes = 1 << 20 // a group is applied when it has as many
	partBytes  = 3 << 20 // and a transaction in parts of that size
	groupTime  = 200 * time.Millisecond
)

func newApplier(w *replicaWorker) *applier {
	a := &applier{replicaWorker: w}
	guarded := w.r.db.Guarded(func(t *store.Txn) error { return t.HoldClaim(&w.channel) })
	a.session = NewSession(guarded, w.r.global)
	a.session.acting = identity{system: true}
	return a
}

// connect opens a connection for queries to the source.
func (a *applier) connect() (*client.Conn, *tls.Config, string, error) {
	src := a.channel.Source
	password, err := openSecret(a.r.key, src.Password)
	if err != nil {
		return nil, nil, "", applyError{err}
	}
	var config *tls.Config
	if src.SSL {
		config = &tls.Config{ServerName: src.Host, InsecureSkipVerify: !src.SSLVerify}
		if src.SSLCA != "" {
			config.RootCAs = x509.NewCertPool()
			if !config.RootCAs.AppendCertsFromPEM([]byte(src.SSLCA)) {
				return nil, nil, "", applyError{errors.New("SOURCE_SSL_CA has no certificate")}
			}
			if !src.SSLVerify { // the certificate counts, but not the host name
				config.VerifyConnection = func(s tls.ConnectionState) error {
					o := x509.VerifyOptions{Roots: config.RootCAs, Intermediates: x509.NewCertPool()}
					for _, c := range s.PeerCertificates[1:] {
						o.Intermediates.AddCert(c)
					}
					_, err := s.PeerCertificates[0].Verify(o)
					return err
				}
			}
		}
		if src.SSLCert != "" {
			key, err := openSecret(a.r.key, src.SSLKey)
			if err != nil {
				return nil, nil, "", applyError{err}
			}
			pair, err := tls.X509KeyPair([]byte(src.SSLCert), []byte(key))
			if err != nil {
				return nil, nil, "", applyError{err}
			}
			config.Certificates = []tls.Certificate{pair}
		}
	}
	ctx, cancel := context.WithTimeout(a.ctx, 15*time.Second)
	defer cancel()
	d := &net.Dialer{}
	c, err := client.ConnectWithDialer(ctx, "tcp", net.JoinHostPort(src.Host, strconv.Itoa(src.Port)), src.User, password, "", d.DialContext, func(c *client.Conn) error {
		if config != nil {
			c.SetTLSConfig(config)
		}
		return nil
	})
	return c, config, password, err
}

// follow connects to the source and applies what it sends until something fails.
func (a *applier) follow() error {
	if err := a.copyFirst(); err != nil {
		return err
	}
	pos, err := a.r.db.PositionOf(&a.channel)
	if err != nil {
		return err
	}
	a.channel.Position = pos
	a.group, a.ends, a.size, a.tail = nil, nil, 0, 0
	a.gtid, a.inside, a.seen, a.skip, a.drop, a.missed = "", false, 0, pos.Rows, false, false
	a.branch, a.sent, a.charsets = nil, store.LogPlace{}, map[[2]string][]string{}
	a.file = pos.File
	a.mu.Lock()
	a.progress = progress{}
	a.mu.Unlock()

	c, config, password, err := a.connect()
	if err != nil {
		return err
	}
	var id, uuid, version string
	r, err := c.Execute("SELECT @@server_id, @@version, @@binlog_format, @@log_bin")
	if err == nil {
		id, _ = r.GetString(0, 0)
		version, _ = r.GetString(0, 1)
		if on, _ := r.GetInt(0, 3); on == 0 {
			err = applyError{errors.New("the source has no binary log (log_bin)")}
		} else if f, _ := r.GetString(0, 2); f != "ROW" {
			err = applyError{errors.New("the source needs binlog_format=ROW")}
		}
	}
	a.flavor = mysql.MySQLFlavor
	if strings.Contains(version, "MariaDB") {
		a.flavor = mysql.MariaDBFlavor
	} else if err == nil {
		if r, e := c.Execute("SELECT @@server_uuid"); e == nil {
			uuid, _ = r.GetString(0, 0)
		}
	}
	src := a.channel.Source
	var end sourceEnd
	if err == nil {
		a.skew = skewOf(c)
		end = endOf(c, a.flavor, src.Auto)
	}
	c.Close()
	if err != nil {
		return err
	}
	start := pos.GTIDs
	if _, other, err := a.r.db.Replication(); err != nil {
		return err
	} else if other != "" && ofMariaDB(other) == (a.flavor == mysql.MariaDBFlavor) {
		if a.flavor == mysql.MySQLFlavor {
			start = joinGTIDs(start, other)
		} else if start == "" {
			start, pos.GTIDs = other, other
		}
	}
	if a.flavor == mysql.MySQLFlavor { // the source may have them from here
		own, err := a.session.binlog().Executed()
		if err != nil {
			return err
		}
		start = joinGTIDs(start, own.String())
	}
	known, err := mysql.ParseGTIDSet(a.flavor, start)
	if err != nil {
		return applyError{err}
	}
	if a.executed, err = mysql.ParseGTIDSet(a.flavor, pos.GTIDs); err != nil {
		return applyError{err}
	}
	heartbeat := time.Duration(src.Heartbeat * float64(time.Second))
	if heartbeat <= 0 {
		heartbeat = 5 * time.Second
	}
	number, _ := strconv.ParseUint(id, 10, 32)
	_, own, err := a.r.db.Identity()
	if err != nil {
		return err
	}
	a.number = own
	s := replication.NewBinlogSyncer(replication.BinlogSyncerConfig{
		ServerID: own, Flavor: a.flavor, Host: src.Host, Port: uint16(src.Port), User: src.User, Password: password,
		TLSConfig: config, DisableRetrySync: true, HeartbeatPeriod: heartbeat, ReadTimeout: 3*heartbeat + 5*time.Second,
		VerifyChecksum: true, TimestampStringLocation: time.UTC, RenderJSONAsMySQLText: true, EventCacheCount: 1024,
		Logger: slog.New(slog.DiscardHandler), DiscardGTIDSet: true,
		RawModeEnabled: a.flavor == mysql.MariaDBFlavor,
	})
	defer s.Close()
	var maria *mariaEvents
	if a.flavor == mysql.MariaDBFlavor {
		maria = newMariaEvents()
	}
	var events *replication.BinlogStreamer
	if src.Auto {
		events, err = s.StartSyncGTID(known)
	} else {
		events, err = s.StartSync(mysql.Position{Name: pos.File, Pos: max(pos.Pos, 4)})
	}
	if err != nil {
		return err
	}
	a.say(func(s *store.ReplicaStatus) {
		s.Connected, s.State, s.SourceID, s.SourceUUD = true, waitsForEvents, uint32(number), uuid
		if a.copying != nil {
			s.State = "Applying what has changed while tables were copied"
		}
		s.Error, s.Code, s.ErrorAt = "", 0, 0
		s.Connects++
		if a.progress.connected = true; end.reached(known, pos) {
			a.nothingLeft(time.Now(), true)
			if a.copying != nil {
				a.sent = a.copying.state.Until
			}
		}
	})
	for {
		// While there is something to apply, or somebody could think so, wait only a moment for more.
		ctx, cancel := a.ctx, context.CancelFunc(func() {})
		if len(a.ends) > 0 || a.unsure() {
			ctx, cancel = context.WithTimeout(a.ctx, time.Millisecond)
		}
		e, err := events.GetEvent(ctx)
		cancel()
		switch {
		case a.ctx.Err() != nil:
			return a.ctx.Err()
		case errors.Is(err, context.DeadlineExceeded):
			if err := a.apply(true); err != nil {
				return err
			}
			if err := a.copied(); err != nil {
				return err
			}
			continue
		case err != nil:
			var my *mysql.MyError
			if errors.As(err, &my) && my.Code == 1236 { // the source no longer has what is needed
				return applyError{err}
			}
			return err
		}
		if maria != nil {
			if e, err = maria.read(e); err != nil {
				return applyError{err}
			}
		}
		if err := a.take(e); err != nil {
			return err
		}
		if a.branch == nil && a.size >= partBytes || len(a.ends) > 0 && !a.inside && (a.size >= groupBytes || time.Since(a.since) > groupTime) {
			if err := a.apply(false); err != nil {
				return err
			}
		}
		if err := a.copied(); err != nil {
			return err
		}
	}
}

// joinGTIDs returns the union of two sets of MySQL's GTIDs.
func joinGTIDs(x, y string) string {
	s, err := mysql.ParseMysqlGTIDSet(x)
	if err != nil {
		return y
	}
	if s.Update(y) != nil {
		return x
	}
	return s.String()
}

// take adds an event to the group, or does at once what it says.
func (a *applier) take(e *replication.BinlogEvent) error {
	h := e.Header
	switch x := e.Event.(type) {
	case *replication.RotateEvent:
		a.file = string(x.NextLogName)
		return nil
	case *replication.GTIDEvent, *replication.GtidTaggedLogEvent, *replication.MariadbGTIDEvent:
		if a.inside {
			return applyError{errors.New("a transaction of the source begins before the last one has ended")}
		}
		if m, ok := x.(*replication.MariadbGTIDEvent); ok && m.Flags&mariaPrepares != 0 {
			if err := a.apply(false); err != nil {
				return err
			}
		}
		a.begin()
		a.begun = store.LogPlace{File: a.file, Pos: h.LogPos}
		a.server = h.ServerID
		a.local = a.localTime(h, x)
		a.arrived(a.local)
		if a.own = h.ServerID == a.number; a.own {
			a.drop = true
		}
		if h.EventType == replication.ANONYMOUS_GTID_EVENT {
			return nil
		}
		if g, ok := x.(*replication.GTIDEvent); ok && !a.own {
			a.origin = &store.Origin{Source: [16]byte(g.SID), Number: g.GNO, Server: h.ServerID, Time: int64(g.OriginalCommitTimestamp)}
			if a.origin.Time == 0 {
				a.origin.Time = int64(h.Timestamp) * 1e6
			}
		}
		next, err := x.(interface {
			GTIDNext() (mysql.GTIDSet, error)
		}).GTIDNext()
		if err != nil {
			return err
		}
		a.gtid = next.String()
		if m, ok := x.(*replication.MariadbGTIDEvent); ok {
			a.inside = !m.IsStandalone()
			if m.Flags&mariaPrepares != 0 {
				a.branch = &store.XID{Format: -1} // the event about the end has it
			}
		}
		a.say(func(s *store.ReplicaStatus) { s.Received = a.gtid })
	case *replication.RowsEvent:
		return a.rows(x)
	case *replication.TransactionPayloadEvent:
		for _, inner := range x.Events {
			inner.Header.LogPos = h.LogPos
			if err := a.take(inner); err != nil {
				return err
			}
			if a.branch == nil && a.size >= partBytes {
				if err := a.apply(false); err != nil {
					return err
				}
			}
		}
	case *replication.XIDEvent:
		a.end(h)
	case *replication.QueryEvent:
		return a.query(h, x)
	case *replication.HeartbeatEvent:
		a.silent(store.LogPlace{File: cmp.Or(x.Filename, a.file), Pos: cmp.Or(uint32(x.Offset), h.LogPos)})
	case *replication.GenericEvent:
		switch h.EventType {
		case replication.HEARTBEAT_EVENT, replication.HEARTBEAT_LOG_EVENT_V2: // of MariaDB
			a.silent(store.LogPlace{File: a.file, Pos: h.LogPos})
		case replication.XA_PREPARE_LOG_EVENT:
			return a.xaPrepared(h, x.Data)
		case replication.INTVAR_EVENT, replication.RAND_EVENT, replication.USER_VAR_EVENT:
			return applyError{errors.New("the source logs statements; it needs binlog_format=ROW")}
		}
	}
	return nil
}

// silent notes that the source has sent everything up to a position, also what the replica
// does not get to see.
func (a *applier) silent(at store.LogPlace) {
	if len(a.group) > 0 || len(a.ends) > 0 || a.inside {
		return
	}
	a.sent = at
	a.mu.Lock()
	defer a.mu.Unlock()
	a.nothingLeft(time.Now(), true)
}

// begin starts another transaction of the source.
func (a *applier) begin() {
	a.gtid, a.seen, a.drop, a.missed, a.own, a.origin = "", 0, false, false, false, nil
	if a.position().Skip > 0 {
		a.drop = true
	}
}

// position is where the group ends.
func (a *applier) position() *store.ReplicaPosition {
	if n := len(a.ends); n > 0 {
		return &a.ends[n-1].position
	}
	return &a.channel.Position
}

// end notes the end of the transaction that is being read.
func (a *applier) end(h *replication.EventHeader) {
	next := *a.position()
	next.Rows, next.Pending = 0, false
	if next.Skip > 0 && a.missed && !a.own { // others, such as those of other schemas, do not count
		next.Skip--
	}
	next.File = a.file
	if h.LogPos > 0 {
		next.Pos = h.LogPos
	}
	if len(a.ends) == 0 && len(a.group) == 0 {
		a.since = time.Now()
	}
	a.ends = append(a.ends, groupEnd{changes: len(a.group), position: next, gtid: a.gtid, at: time.Unix(int64(h.Timestamp), 0), origin: a.origin, server: a.server, local: a.local})
	a.inside, a.skip, a.tail = false, 0, 0
	a.gtid, a.seen, a.drop, a.missed, a.own, a.origin = "", 0, false, false, false, nil
}

func (a *applier) rows(e *replication.RowsEvent) error {
	table := string(e.Table.Table)
	if !a.wants(string(e.Table.Schema), table) {
		return nil
	}
	if a.drop {
		a.missed = true
		return nil
	}
	add := func(r rowEvent) {
		r.at = a.begun
		if a.seen++; a.seen <= a.skip {
			return // applied before
		}
		if len(a.group) == 0 && len(a.ends) == 0 {
			a.since = time.Now()
		}
		a.group = append(a.group, r)
		n := sizeOf(r.before) + sizeOf(r.after)
		a.size += n
		a.tail += n
	}
	keys := e.Flags&2 == 0 // NO_FOREIGN_KEY_CHECKS_F
	switch e.Type() {
	case replication.EnumRowsEventTypeInsert:
		for i, r := range e.Rows {
			add(rowEvent{table: e.Table, after: r, withoutAfter: e.SkippedColumns[i], keys: keys})
		}
	case replication.EnumRowsEventTypeDelete:
		for i, r := range e.Rows {
			add(rowEvent{table: e.Table, before: r, withoutBefore: e.SkippedColumns[i], keys: keys})
		}
	case replication.EnumRowsEventTypeUpdate:
		for i := 0; i+1 < len(e.Rows); i += 2 {
			add(rowEvent{table: e.Table, before: e.Rows[i], after: e.Rows[i+1], withoutBefore: e.SkippedColumns[i], withoutAfter: e.SkippedColumns[i+1], keys: keys})
		}
	default:
		return applyError{errors.New("the source sends partial JSON values; it needs binlog_row_value_options=''")}
	}
	return nil
}

func sizeOf(row []any) (n int) {
	for _, v := range row {
		switch x := v.(type) {
		case string:
			n += len(x)
		case []byte:
			n += len(x)
		}
		n += 8
	}
	return n
}

// notReplicated are statements that concern a server, not its data.
var notReplicated = regexp.MustCompile(`(?is)^\s*(/\*.*?\*/\s*)*((create|alter|drop|rename)\s+(user|role|server|tablespace|undo|logfile|instance|resource|library)\b|grant\b|revoke\b|set\s|flush\b|analyze\b|optimize\b|repair\b|install\b|uninstall\b|import\b|savepoint\b|release\b)`)

var eventStatement = regexp.MustCompile(`(?is)^\s*(create|alter)\b.*?\bevent\b`)

// rowsFollow is what MySQL adds to a CREATE TABLE ... SELECT whose rows follow.
var rowsFollow = regexp.MustCompile(`(?i)\s+START\s+TRANSACTION\s*$`)

func (a *applier) query(h *replication.EventHeader, e *replication.QueryEvent) error {
	text := strings.TrimSpace(string(e.Query))
	if !a.inside && a.gtid == "" {
		a.local = a.localTime(h, nil)
		a.arrived(a.local)
		a.begun = store.LogPlace{File: a.file, Pos: h.LogPos}
	}
	switch strings.ToUpper(text) {
	case "BEGIN":
		if a.gtid == "" && !a.inside {
			gtid := a.gtid
			a.begin()
			a.gtid, a.server = gtid, h.ServerID
			if a.own = h.ServerID == a.number; a.own {
				a.drop = true
			}
		}
		a.inside = true
		return nil
	case "COMMIT", "ROLLBACK":
		a.end(h)
		return nil
	}
	if xaQuery.MatchString(text) {
		return a.xaEvent(h, text)
	}
	schema := string(e.Schema)
	if a.inside && a.flavor != mysql.MariaDBFlavor && !rowsFollow.MatchString(text) {
		if notReplicated.MatchString(text) {
			return nil // SAVEPOINT
		}
		return applyError{fmt.Errorf("the source logs statements inside transactions, which FunDB cannot replicate; it needs binlog_format=ROW: %s", printable(text))}
	}
	if ignored := notReplicated.MatchString(text) || !a.wantsStatement(schema, text); a.drop || ignored {
		if a.missed = !ignored; ignored && !a.own {
			slog.Info("not replicated", "channel", a.channel.Name, "statement", withoutPasswords(text))
		}
		a.end(h)
		return nil
	}
	if err := a.apply(false); err != nil {
		return err
	}
	text, follows := rowsFollow.ReplaceAllString(text, ""), rowsFollow.MatchString(text)
	known := false
	if a.copying != nil {
		var err error
		if known, err = a.redefined(schema, text, a.begun); err != nil {
			return err
		}
	}
	if a.skip == 0 && !known {
		a.session.source = h.ServerID
		if err := a.define(schema, text, h, e); err != nil {
			return err
		}
	}
	if follows {
		a.inside = true
		return nil
	}
	a.end(h)
	return a.apply(false)
}

// doneAlready are the errors of a statement that defines something if it has
// been executed before.
var doneAlready = []uint16{1007, 1008, 1050, 1051, 1054, 1060, 1061, 1068, 1091, 1146, 1176, 1304, 1305, 1359, 1360, 1537, 1539, 1826, 3821, 3822, 3940}

// define executes a DDL statement. It cannot be part of the transaction that
// stores the position, so that notes first that the statement has begun.
func (a *applier) define(schema, text string, h *replication.EventHeader, e *replication.QueryEvent) error {
	again := a.channel.Position.Pending
	if !again {
		next := a.channel.Position
		next.Pending = true
		if err := a.advance(next); err != nil {
			return err
		}
	}
	clear(a.charsets)
	s := a.session
	s.useSchema(schema)
	s.settings = map[string]store.Value{}
	if err := a.settingsOf(e.StatusVars); err != nil {
		return applyError{err}
	}
	if a.flavor == mysql.MariaDBFlavor && !s.maria() {
		text = calledInMySQL(text)
	}
	if eventStatement.MatchString(text) { // its schedule can depend on the time
		s.clock = time.Unix(int64(h.Timestamp), 0).UTC()
		defer func() { s.clock = time.Time{} }()
	}
	for try := 1; ; try++ {
		_, err := s.HandleQuery(text)
		var my *mysql.MyError
		switch {
		case err == nil:
			return nil
		case a.ctx.Err() != nil:
			return a.ctx.Err()
		case strings.Contains(err.Error(), store.ErrNotClaimed.Error()):
			return store.ErrNotClaimed
		case errors.As(err, &my) && again && slices.Contains(doneAlready, my.Code):
			slog.Info("replicated statement had been executed before", "channel", a.channel.Name, "statement", printable(text), "error", err)
			return nil
		case errors.As(err, &my) && try < 10 && slices.Contains([]uint16{mysql.ER_LOCK_DEADLOCK, mysql.ER_LOCK_WAIT_TIMEOUT, mysql.ER_ERROR_DURING_COMMIT}, my.Code):
			again = again || my.Code == mysql.ER_ERROR_DURING_COMMIT
			time.Sleep(100 * time.Millisecond)
			continue
		}
		return applyError{mysql.NewError(errorCode(err, 1105), "Error '"+err.Error()+"' on query. Default database: '"+schema+"'. Query: '"+printable(text)+"'")}
	}
}

// settingsOf sets what the source has logged about the session of a statement.
func (a *applier) settingsOf(b []byte) error {
	s := a.session
	s.settings["foreign_key_checks"] = store.IntValue(1)
	s.settings[alterHistory] = store.StringValue("KEEP") // the source has allowed it
	s.clock, s.invoker = time.Time{}, ""
	for len(b) > 0 {
		code := b[0]
		b = b[1:]
		size := map[byte]int{0: 4, 1: 8, 3: 4, 4: 6, 7: 2, 8: 2, 9: 8, 10: 4}[code]
		if code == 6 || code == 5 {
			if len(b) == 0 {
				return nil
			}
			size = 1 + int(b[0])
		}
		if code == 11 { // who has executed the statement, if that matters
			if user, rest, ok := prefixed(b); ok {
				if host, _, ok := prefixed(rest); ok && user != "" {
					s.invoker = store.AccountName{User: user, Host: host}.String()
				}
			}
			return nil // the rest does not matter
		}
		if size == 0 || len(b) < size {
			return nil // the rest does not matter
		}
		v := b[:size]
		b = b[size:]
		switch code {
		case 0:
			if binary.LittleEndian.Uint32(v)&(1<<26) != 0 {
				s.settings["foreign_key_checks"] = store.IntValue(0)
			}
		case 1:
			var names []string
			bits := binary.LittleEndian.Uint64(v)
			for i, n := range modeBits {
				if bits&(1<<i) != 0 && n != "" {
					names = append(names, n)
				}
			}
			m, err := parseModes(strings.Join(names, ","), false)
			if err != nil {
				return err
			}
			s.modes = m
			s.parser.SetSQLMode(m.parser)
		case 5:
			z := string(v[1:])
			if err := s.setZone(z); err != nil {
				return nil // unknown here
			}
			s.settings["time_zone"] = store.StringValue(z)
		}
	}
	return nil
}

// prefixed cuts a text off that has its length before it.
func prefixed(b []byte) (text string, rest []byte, ok bool) {
	if len(b) == 0 || len(b) <= int(b[0]) {
		return "", nil, false
	}
	return string(b[1 : 1+b[0]]), b[1+b[0]:], true
}

// modeBits are the SQL modes by their bits in the binary log. Combinations and
// modes that MySQL no longer has are missing.
var modeBits = [...]string{0: "REAL_AS_FLOAT", 1: "PIPES_AS_CONCAT", 2: "ANSI_QUOTES", 3: "IGNORE_SPACE", 5: "ONLY_FULL_GROUP_BY",
	6: "NO_UNSIGNED_SUBTRACTION", 7: "NO_DIR_IN_CREATE", 19: "NO_AUTO_VALUE_ON_ZERO", 20: "NO_BACKSLASH_ESCAPES", 21: "STRICT_TRANS_TABLES",
	22: "STRICT_ALL_TABLES", 23: "NO_ZERO_IN_DATE", 24: "NO_ZERO_DATE", 25: "ALLOW_INVALID_DATES", 26: "ERROR_FOR_DIVISION_BY_ZERO",
	9: "ORACLE", 13: "NO_KEY_OPTIONS", 14: "NO_TABLE_OPTIONS", 15: "NO_FIELD_OPTIONS",
	30: "NO_ENGINE_SUBSTITUTION", 31: "PAD_CHAR_TO_FULL_LENGTH"}

// wants tells whether the filters let a table's changes pass.
func (a *applier) wants(schema, table string) bool {
	switch strings.ToLower(schema) {
	case "mysql", "sys", "information_schema", "performance_schema":
		return false
	}
	f := a.channel.Source.Filters
	if len(f) == 0 {
		return true
	}
	if do := f["REPLICATE_DO_DB"]; len(do) > 0 && !slices.Contains(do, schema) {
		return false
	}
	if slices.Contains(f["REPLICATE_IGNORE_DB"], schema) {
		return false
	}
	if table == "" {
		return true
	}
	name := schema + "." + table
	like := func(p string) bool { return store.LikePattern(p, '\\', store.Binary)(name) }
	if slices.Contains(f["REPLICATE_DO_TABLE"], name) {
		return true
	}
	if slices.Contains(f["REPLICATE_IGNORE_TABLE"], name) {
		return false
	}
	if slices.ContainsFunc(f["REPLICATE_WILD_DO_TABLE"], like) {
		return true
	}
	if slices.ContainsFunc(f["REPLICATE_WILD_IGNORE_TABLE"], like) {
		return false
	}
	return len(f["REPLICATE_DO_TABLE"])+len(f["REPLICATE_WILD_DO_TABLE"]) == 0
}

// wantsStatement tells it for a statement: all tables that it names have to pass.
func (a *applier) wantsStatement(schema, text string) bool {
	nodes, _, err := a.session.parser.ParseSQL(text)
	if err != nil || len(nodes) != 1 {
		return a.wants(schema, "") || schema == ""
	}
	switch x := nodes[0].(type) {
	case *ast.CreateDatabaseStmt:
		return a.wants(x.Name.O, "")
	case *ast.DropDatabaseStmt:
		return a.wants(x.Name.O, "")
	case *ast.AlterDatabaseStmt:
		return a.wants(cmp.Or(x.Name.O, schema), "")
	}
	names := &tableNames{}
	nodes[0].Accept(names)
	for _, n := range names.list {
		if !a.wants(cmp.Or(n.Schema.O, schema), n.Name.O) {
			return false
		}
	}
	return len(names.list) > 0 || a.wants(schema, "")
}

type tableNames struct{ list []*ast.TableName }

func (f *tableNames) Enter(n ast.Node) (ast.Node, bool) {
	if t, ok := n.(*ast.TableName); ok {
		f.list = append(f.list, t)
	}
	return n, false
}

func (f *tableNames) Leave(n ast.Node) (ast.Node, bool) { return n, true }

// conflict is the error of FoundationDB for a transaction that has to run again.
var conflict = fdb.Error{Code: 1020}

// advance stores another position without anything else.
func (a *applier) advance(to store.ReplicaPosition) error {
	return a.commit(to, func(*store.Txn) error { return nil })
}

// commit runs fn in a transaction that also moves the channel to another
// position. It takes effect exactly once, even if the connection to FoundationDB
// or this server's claim is lost at any moment.
func (a *applier) commit(to store.ReplicaPosition, fn func(*store.Txn) error) error {
	to.Applied = a.channel.Position.Applied + 1
	t, err := a.r.db.Begin()
	if err != nil {
		return err
	}
	defer t.Rollback()
	for {
		if err = t.HoldClaim(&a.channel); err == nil {
			err = fn(t)
		}
		if err == nil {
			err = t.Advance(&a.channel, to)
		}
		if err == nil {
			err = t.KeepReads()
		}
		if err == nil {
			err = t.Commit()
		}
		if err == nil {
			a.channel.Position = to
			return nil
		}
		if a.ctx.Err() != nil {
			return a.ctx.Err()
		}
		if errors.Is(err, store.ErrStale) {
			err = conflict
		}
		var fe fdb.Error
		if !errors.As(err, &fe) {
			return err
		}
		if fe.Code == store.ErrCommitUnknownResult || fe.Code == store.ErrTransactionTimedOut {
			now, e := a.r.db.PositionOf(&a.channel)
			if e != nil {
				return e
			}
			if now.Applied == to.Applied {
				a.channel.Position = to
				return nil
			}
		}
		if fe.Code == store.ErrTransactionTooOld || fe.Code == store.ErrTransactionTooLarge || fe.Code == store.ErrTransactionTimedOut {
			return err // the caller has to do less at a time
		}
		if e := t.Retry(fe); e != nil {
			return err
		}
	}
}

// apply applies the group. idle tells that the source has sent all it has. What
// has arrived of a transaction that goes on stays in the group, unless it is so
// much that it has to be applied in parts.
func (a *applier) apply(idle bool) error {
	keep := 0
	if a.inside && (a.tail < partBytes || a.branch != nil) {
		keep = len(a.group)
		if n := len(a.ends); n > 0 {
			keep -= a.ends[n-1].changes
		}
	}
	for len(a.group) > keep || len(a.ends) > 0 {
		n := len(a.group) - keep
		if err := a.wait(); err != nil {
			return err
		}
		for {
			to := a.positionAfter(n)
			executed := a.executed
			if len(a.ends) > 0 && a.ends[0].changes <= n {
				executed = executed.Clone()
				for _, e := range a.ends {
					if e.changes <= n && e.gtid != "" {
						if err := executed.Update(e.gtid); err != nil {
							return applyError{err}
						}
					}
				}
			}
			to.GTIDs = executed.String()
			to.Changes = a.channel.Position.Changes + int64(n)
			to.Transactions = a.channel.Position.Transactions
			for _, e := range a.ends {
				if e.changes <= n {
					to.Transactions++
				}
			}
			err := a.commit(to, func(t *store.Txn) error { return a.change(t, a.group[:n], a.ends) })
			var fe fdb.Error
			if errors.As(err, &fe) && n > 1 {
				n /= 2
				for i := len(a.ends) - 1; i >= 0; i-- { // whole transactions if possible
					if e := a.ends[i].changes; e > 0 && e <= n {
						n = e
						break
					}
				}
				continue
			}
			if errors.As(err, &fe) && fe.Code == store.ErrTransactionTooLarge {
				return applyError{err}
			}
			var dup *store.DuplicateKeyError
			var my *mysql.MyError
			switch {
			case errors.As(err, &dup), errors.As(err, &my):
				return applyError{toMySQL(err)}
			case err != nil:
				return err
			}
			a.executed = executed
			break
		}
		a.group = a.group[n:]
		done := 0
		for done < len(a.ends) && a.ends[done].changes <= n {
			done++
		}
		if done > 0 {
			a.applied(a.ends[done-1].local, a.ends[done:])
		}
		if a.ends = a.ends[done:]; len(a.ends) > 0 {
			a.ends = slices.Clone(a.ends)
			for i := range a.ends {
				a.ends[i].changes -= n
			}
		} else if a.inside {
			a.skip = max(a.skip, a.channel.Position.Rows)
		}
		a.say(func(s *store.ReplicaStatus) {
			s.Applied += int64(done)
			s.File, s.Pos = a.channel.Position.File, a.channel.Position.Pos
		})
	}
	if a.group, a.ends = slices.Clone(a.group), nil; keep == 0 {
		a.tail = 0
	}
	a.size, a.since = a.tail, time.Now()
	if idle && !a.inside {
		a.mu.Lock()
		a.nothingLeft(time.Now(), false)
		a.mu.Unlock()
	}
	return nil
}

// positionAfter is the position after n changes of the group.
func (a *applier) positionAfter(n int) (to store.ReplicaPosition) {
	to = a.channel.Position
	last := 0
	for _, e := range a.ends {
		if e.changes > n {
			break
		}
		to, last = e.position, e.changes
		to.Rows = 0
	}
	if n > last { // part of a transaction
		to.Rows += n - last
	}
	return to
}

// wait waits as long as SOURCE_DELAY says.
func (a *applier) wait() error {
	if a.channel.Source.Delay <= 0 || len(a.ends) == 0 {
		return nil
	}
	until := a.ends[len(a.ends)-1].at.Add(time.Duration(a.channel.Source.Delay) * time.Second)
	select {
	case <-a.ctx.Done():
		return a.ctx.Err()
	case <-time.After(time.Until(until)):
		return nil
	}
}

// change applies changed rows in t. ends are where transactions of the source end,
// which matters for the binary log.
func (a *applier) change(t *store.Txn, list []rowEvent, ends []groupEnd) error {
	c, err := t.Catalog()
	if err != nil {
		return err
	}
	if len(list) == 0 && (len(ends) == 0 || !c.Binlog.On) {
		return nil
	}
	if a.copying != nil {
		return a.changeCopied(t, c, list)
	}
	return a.changeUsual(t, c, list, ends)
}

func (a *applier) changeUsual(t *store.Txn, c *store.Catalog, list []rowEvent, ends []groupEnd) (err error) {
	log := c.Binlog.On
	x := a.session.execution(t, nil)
	options := store.ScanOptions{Locking: true}
	t.Several()
	b := t.NewBatch()
	images := map[*replication.TableMapEvent]*rowImage{}
	largest := map[*store.Table]uint64{}
	// The old rows are requested at once. That does not work if changes can
	// lead to others, because of foreign keys.
	one := false
	type step struct {
		*rowImage
		key         []store.Value // of the old row, nil if the table has no key
		before, new store.Row     // values that were sent
		rows        *store.Rows
	}
	steps := make([]step, len(list))
	// point reads the old row of a table with a key.
	point := func(s *step) *store.Rows {
		if s.past(s.before) {
			_, end := s.table.RowTimes()
			return t.Point(s.table.Past(), append(slices.Clone(s.key), s.before[end]), options)
		}
		return t.Point(s.table, s.key, options)
	}
	for i, r := range list {
		m := images[r.table]
		if m == nil {
			if m, err = a.image(c, r.table); err != nil {
				return err
			}
			images[r.table] = m
		}
		one = one || r.keys && len(m.kids) > 0 && r.before != nil
		steps[i].rowImage = m
		if r.before != nil {
			if steps[i].before, err = m.row(r.before, r.withoutBefore); err != nil {
				return err
			}
			steps[i].key = m.key(steps[i].before, r.withoutBefore)
		}
		if r.after != nil {
			if steps[i].new, err = m.row(r.after, r.withoutAfter); err != nil {
				return err
			}
			if id := m.table.AutoIncrement(); id >= 0 && !m.missing(r.withoutAfter)[id] {
				if v := steps[i].new[id]; v.K == store.Uint || v.K == store.Int && v.Int() > 0 {
					largest[m.table] = max(largest[m.table], v.N)
				}
			}
		}
	}
	for t, id := range largest {
		if err := a.r.db.NoteID(t, id); err != nil {
			return err
		}
	}
	if !one {
		for i := range steps {
			if s := &steps[i]; s.key != nil {
				s.rows = point(s)
			}
		}
	}
	part := a.server // of a transaction whose end is not in the list
	for _, e := range ends {
		if e.changes > len(list) {
			part = e.server
			break
		}
	}
	now := map[string]store.Row{} // rows that were changed before in this transaction
	end := func(n int) {
		for ; len(ends) > 0 && ends[0].changes <= n; ends = ends[1:] {
			if log {
				b.End(ends[0].origin, ends[0].server)
			}
			b.NewTime()
		}
	}
	for i := 0; i < len(list); i++ {
		end(i)
		s, r := &steps[i], list[i]
		if r.before == nil {
			// Rows of one table are inserted together, as each needs reads.
			n := i
			var rows []store.Row
			for ; n < len(list) && list[n].before == nil && steps[n].table == s.table && (!one || n == i) && s.past(s.new) == steps[n].past(steps[n].new) && (n == i || !log || len(ends) == 0 || ends[0].changes > n); n++ {
				row, err := s.complete(x, steps[n].new, steps[n].missing(list[n].withoutAfter))
				if err != nil {
					return err
				}
				rows = append(rows, row)
				if s.hasKey && !s.past(row) {
					now[s.at(row)] = row
				}
			}
			if err := numberRows(a.r.db, s.table, rows); err != nil {
				return err
			}
			if s.past(s.new) {
				for _, row := range rows {
					b.PutPast(s.table, row)
				}
			} else if err := b.Insert(s.table, rows); err != nil {
				return err
			}
			i = n - 1
			continue
		}
		var old store.Row
		gone := s.past(s.before)
		if s.key == nil {
			b.Flush()
			table := s.table
			if gone {
				table = table.Past()
			}
			if old, err = s.find(t, table, s.before, s.missing(r.withoutBefore)); err != nil {
				return err
			}
		} else if row, changed := now[s.at(s.before)]; changed && !one && !gone {
			old = row
		} else {
			if s.rows == nil {
				b.Flush()
				s.rows = point(s)
			}
			if old, err = s.rows.Next(); err != nil {
				return err
			}
			if old == nil && gone { // it may have become a past one just now
				b.Flush()
				if old, err = point(s).Next(); err != nil {
					return err
				}
			}
		}
		if old == nil {
			if r.after == nil && r.keys && s.cascades {
				continue // the foreign key has deleted it here, too
			}
			return mysql.NewError(1032, "Can't find record in '"+s.table.Name+"' ("+s.table.Schema+"."+s.table.Name+")")
		}
		var row store.Row
		if r.after != nil {
			row = slices.Clone(old)
			lacks := s.missing(r.withoutAfter)
			for i := range row {
				if !lacks[i] {
					row[i] = s.new[i]
				}
			}
			if err := s.program.finish(x, row, 1, false); err != nil {
				return err
			}
		}
		if gone {
			b.RemovePast(s.table, old)
			if row != nil {
				b.PutPast(s.table, row)
			}
			continue
		}
		if s.past(row) { // the row was deleted
			b.PutPast(s.table, row)
			row = nil
		}
		if r.keys && len(s.kids) > 0 {
			b.Given = false
			w := &changer{x: x, b: b, t: s.table, kids: s.kids, catalog: c}
			if err := w.follow(old, row, 0); err != nil {
				return err
			}
		}
		b.Given = s.times // but what foreign keys do is not sent
		if s.key != nil {
			now[s.at(old)] = nil
		}
		if row == nil {
			b.Delete(s.table, old)
			continue
		}
		if err := b.Update(s.table, old, row); err != nil {
			return err
		}
		if s.key != nil {
			now[s.at(row)] = row
		}
	}
	end(len(list))
	if log {
		b.End(nil, part)
	}
	if err := b.Checked(); err != nil {
		return err
	}
	b.Flush()
	return nil
}
