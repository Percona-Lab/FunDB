package sql

import (
	"cmp"
	"context"
	"encoding/binary"
	"slices"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/binlog"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// binlogMode is the setting that turns the binary log on for all servers.
const binlogMode = "fundb_binlog"

// binlog returns the server's view of the binary log.
func (s *Session) binlog() *binlog.Log { return s.global.log }

// OpenLog has to be called before there are sessions.
func (g *Settings) OpenLog(db *store.DB) {
	// It has a session of its own to describe definitions.
	s := NewSession(db, g)
	s.acting = identity{system: true}
	g.log = binlog.New(s.db, logVersion)
}

// MaintainLog looks after the binary log until done is closed.
func (g *Settings) MaintainLog(done <-chan struct{}) {
	go g.log.Maintain(done)
	g.log.Copy(done, orderedViews)
}

func (s *Session) binlogSetting(name string) (store.Value, error) {
	if name == "binlog_expire_logs_seconds" {
		b, err := s.db.Binlog()
		return store.IntValue(b.Expire), toMySQL(err)
	}
	if name == "binlog_row_image" {
		b, err := s.db.Binlog()
		if b.Minimal {
			return store.StringValue("MINIMAL"), toMySQL(err)
		}
		return store.StringValue("FULL"), toMySQL(err)
	}
	mode, err := s.binlog().Mode()
	if name == "log_bin" {
		return boolean(mode != binlog.Off), toMySQL(err)
	}
	return store.StringValue(mode), toMySQL(err)
}

func (s *Session) switchBinlog(mode string) error {
	switch mode {
	case "0":
		mode = binlog.Off
	case "1":
		mode = binlog.On
	}
	if !slices.Contains([]string{binlog.Off, binlog.On, binlog.Copy}, mode) {
		return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, binlogMode, mode)
	}
	executed, err := s.executedGTIDs()
	if err != nil {
		return err
	}
	if now, err := s.binlog().Mode(); err != nil {
		return toMySQL(err)
	} else if now == binlog.Off && mode != binlog.Off {
		if err := s.db.AwaitNonePrepared(); err != nil {
			return toMySQL(err)
		}
	}
	return toMySQL(s.binlog().Switch(mode, executed))
}

func (s *Session) resetBinlog() error {
	if err := s.binlog().Reset(); err != nil {
		return err
	}
	return s.db.AddExecuted(func(string) string { return "" })
}

// purgedGTIDs is the value of gtid_purged: what was executed and is not in the log.
func (s *Session) purgedGTIDs() (string, error) {
	executed, err := s.executedGTIDs()
	if err != nil {
		return "", err
	}
	all, err := gtidSet(executed)
	if err != nil {
		return "", err
	}
	purged, err := s.binlog().Purged()
	if err != nil {
		return "", toMySQL(err)
	}
	logged, err := s.binlog().Executed()
	if err != nil {
		return "", toMySQL(err)
	}
	return subtractGTIDs(all, subtractGTIDs(logged, purged)).String(), nil
}

// showLog parses what follows SHOW if it is about the binary log.
func (p *spParser) showLog() *custom {
	show := func(privilege store.Privilege, name, columns string, rows func(s *Session) ([]store.Row, error)) *custom {
		p.end()
		return customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
			a, err := s.rights()
			if err != nil {
				return nil, err
			}
			if err := a.needGlobal("SUPER, "+name, store.Super|privilege); err != nil {
				return nil, err
			}
			list, err := rows(s)
			if err != nil {
				return nil, toMySQL(err)
			}
			return s.list(fixed(columns, list), &ast.ShowStmt{}, nil, binary)
		})
	}
	switch {
	case p.accept("MASTER", "STATUS"), p.accept("BINARY", "LOG", "STATUS"):
		return show(store.ReplicationClient, "REPLICATION CLIENT", "File Position# Binlog_Do_DB Binlog_Ignore_DB Executed_Gtid_Set", func(s *Session) ([]store.Row, error) {
			mode, err := s.binlog().Mode()
			if err != nil || mode == binlog.Off {
				return nil, err
			}
			st, _, err := s.binlog().Tail()
			if err != nil {
				return nil, err
			}
			executed, err := s.executedGTIDs()
			return []store.Row{listed(binlog.FileName(st.File), int64(st.Pos), "", "", strings.ReplaceAll(executed, ",", ",\n"))}, err
		})
	case p.accept("MASTER", "LOGS"), p.accept("BINARY", "LOGS"):
		return show(store.ReplicationClient, "REPLICATION CLIENT", "Log_name File_size# Encrypted", func(s *Session) (rows []store.Row, err error) {
			files, err := s.binlog().Files()
			for _, f := range files {
				rows = append(rows, listed(f.Name, int64(f.Size), "No"))
			}
			return rows, err
		})
	case p.accept("REPLICAS"), p.accept("SLAVE", "HOSTS"):
		return show(store.ReplicationSlave, "REPLICATION SLAVE", "Server_Id# Host Port# Source_Id# Replica_UUID", func(s *Session) (rows []store.Row, err error) {
			_, own, err := s.db.Identity()
			for _, o := range s.global.Sessions() {
				if h, known := s.global.replicas.Load(o); known {
					h := h.(replicaHost)
					rows = append(rows, listed(int64(h.id), h.host, h.port, int64(own), o.firstVar("replica_uuid", "slave_uuid").String()))
				}
			}
			return rows, err
		})
	}
	return nil
}

// firstVar returns the first of the named user variables that is set.
func (s *Session) firstVar(names ...string) (v store.Value) {
	for _, n := range names {
		if v = s.userVar(n); !v.IsNull() {
			break
		}
	}
	return v
}

// purgeLogs parses PURGE BINARY LOGS.
func (p *spParser) purgeLogs() *custom {
	if !p.accept("BINARY", "LOGS") && !p.accept("MASTER", "LOGS") {
		return nil
	}
	if p.accept("TO") {
		name := p.quoted()
		p.end()
		return replicationStatement("BINLOG_ADMIN", func(s *Session) error {
			files, err := s.binlog().Files()
			if err != nil {
				return err
			}
			n, valid := binlog.FileNumber(name)
			if !valid || !slices.ContainsFunc(files, func(f binlog.File) bool { return f.Name == name }) {
				return mysql.NewError(1373, "Target log not found in binlog index")
			}
			return s.binlog().Purge(n, time.Time{})
		})
	}
	p.expect("BEFORE")
	text := p.text[p.peek().at:]
	for p.peek().kind != 0 && p.peek().text != ";" {
		p.i++
	}
	text = text[:len(text)-(len(p.text)-p.peek().at)]
	p.end()
	return replicationStatement("BINLOG_ADMIN", func(s *Session) error {
		n, err := s.parser.ParseOneStmt("SELECT UNIX_TIMESTAMP(" + text + ")")
		if err != nil {
			return syntaxError(text)
		}
		v, err := s.evaluate(n.(*ast.SelectStmt).Fields.Fields[0].Expr)
		if err != nil {
			return err
		}
		if v.IsNull() {
			return mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "PURGE LOGS BEFORE")
		}
		return s.binlog().Purge(0, time.UnixMicro(int64(v.Float()*1e6)))
	})
}

// replicaHost is what a replica has told about itself.
type replicaHost struct {
	id   uint32
	host string
	port int
}

// replicaDump is the binary log on its way to a replica.
type replicaDump struct {
	id uint32 // its server_id
	*binlog.Progress
}

// ReplicaProgress is how far a replica is that gets the binary log from this server.
type ReplicaProgress struct {
	ID   uint32 // its server_id
	Host string // the name that it has told, or else its address
	// Lag is the age of the oldest transaction that has not been sent to it.
	Lag  time.Duration
	Sent int64 // bytes, since it has connected
}

// Replicas returns the replicas that are connected to this server.
func (g *Settings) Replicas() (list []ReplicaProgress) {
	now := time.Now()
	g.dumps.Range(func(k, v any) bool {
		s, d := k.(*Session), v.(*replicaDump)
		r := ReplicaProgress{ID: d.id, Host: s.login.Host, Sent: d.Sent.Load()}
		if h, known := g.replicas.Load(s); known && h.(replicaHost).host != "" {
			r.Host = h.(replicaHost).host
		}
		if at := d.Unsent.Load(); at > 0 {
			r.Lag = max(0, now.Sub(time.UnixMicro(at)))
		}
		list = append(list, r)
		return true
	})
	return list
}

// HandleOtherCommand implements server.Handler.
func (s *Session) HandleOtherCommand(cmd byte, data []byte) error {
	switch cmd {
	case mysql.COM_REGISTER_SLAVE:
		if err := s.mayReplicate(); err != nil {
			return err
		}
		if h, ok := registration(data); ok {
			s.global.replicas.Store(s, h)
		}
		return nil
	case mysql.COM_BINLOG_DUMP, mysql.COM_BINLOG_DUMP_GTID:
		if err := s.mayReplicate(); err != nil {
			return err
		}
		return s.dump(cmd, data)
	case mysql.COM_SET_OPTION:
		// As with CLIENT_MULTI_STATEMENTS, but later than the handshake.
		if len(data) < 2 {
			return mysql.NewError(1835, "Malformed communication packet.")
		}
		switch binary.LittleEndian.Uint16(data) {
		case 0:
			s.conn.SetCapability(mysql.CLIENT_MULTI_STATEMENTS)
			return nil
		case 1:
			s.conn.UnsetCapability(mysql.CLIENT_MULTI_STATEMENTS)
			return nil
		}
	}
	return mysql.NewDefaultError(mysql.ER_UNKNOWN_COM_ERROR)
}

func (s *Session) mayReplicate() error {
	a, err := s.rights()
	if err != nil {
		return err
	}
	return a.needGlobal("REPLICATION SLAVE", store.ReplicationSlave)
}

func registration(b []byte) (h replicaHost, ok bool) {
	if len(b) < 4 {
		return h, false
	}
	h.id = binary.LittleEndian.Uint32(b)
	b = b[4:]
	var texts [3]string
	for i := range texts {
		if len(b) == 0 || len(b) < 1+int(b[0]) {
			return h, false
		}
		texts[i], b = string(b[1:1+int(b[0])]), b[1+int(b[0]):]
	}
	if len(b) < 2 {
		return h, false
	}
	h.host, h.port = texts[0], int(binary.LittleEndian.Uint16(b))
	return h, true
}

var errDumpRequest = mysql.NewError(mysql.ER_MALFORMED_PACKET, "Malformed communication packet.")

// dump sends the binary log to a replica. The connection serves for nothing else
// afterwards.
func (s *Session) dump(cmd byte, b []byte) error {
	r := binlog.Request{Checksum: strings.EqualFold(s.firstVar("source_binlog_checksum", "master_binlog_checksum").String(), "CRC32")}
	flags := uint16(0)
	if cmd == mysql.COM_BINLOG_DUMP {
		if len(b) < 10 {
			return errDumpRequest
		}
		r.Server = binary.LittleEndian.Uint32(b[6:])
		r.Pos, flags, r.File = binary.LittleEndian.Uint32(b), binary.LittleEndian.Uint16(b[4:]), strings.TrimRight(string(b[10:]), "\x00")
	} else {
		if len(b) < 10 {
			return errDumpRequest
		}
		flags, r.Server = binary.LittleEndian.Uint16(b), binary.LittleEndian.Uint32(b[2:])
		n := uint64(binary.LittleEndian.Uint32(b[6:]))
		if b = b[10:]; uint64(len(b)) < n+12 {
			return errDumpRequest
		}
		b = b[n+8:]
		if b = b[4:]; len(b) < 8 {
			return errDumpRequest
		}
		set, err := mysql.DecodeMysqlGTIDSet(b)
		if err != nil {
			return errDumpRequest
		}
		r.GTIDs = set
	}
	if ns := s.firstVar("source_heartbeat_period", "master_heartbeat_period"); !ns.IsNull() {
		r.Heartbeat = time.Duration(ns.Float())
	}
	r.Wait = flags&1 == 0
	if r.Wait {
		r.Progress = &binlog.Progress{}
		s.global.dumps.Store(s, &replicaDump{r.Server, r.Progress})
		defer s.global.dumps.Delete(s)
	}
	defer s.working("Binlog Dump")()
	ctx, cancel := context.WithCancelCause(context.Background())
	defer cancel(nil)
	i := s.interrupt.Load()
	go func() {
		select {
		case <-i.done:
			cancel(i.reason)
			// A send may be waiting for a replica that does not read.
			s.Kill(true)
			if s.Hangup != nil {
				time.AfterFunc(time.Second, s.Hangup)
			}
		case <-ctx.Done():
		}
	}()
	err := s.binlog().Dump(ctx, r, func(e []byte) error {
		e[4] = 0
		return s.conn.WritePacket(e)
	}, s.conn.Flush)
	if err != nil {
		return cmp.Or(context.Cause(ctx), toMySQL(err))
	}
	if err := s.conn.WritePacket([]byte{0, 0, 0, 0, mysql.EOF_HEADER, 0, 0, 2, 0}); err != nil {
		return err
	}
	if err := s.conn.Flush(); err != nil {
		return err
	}
	s.Kill(true)
	if s.Hangup != nil {
		s.Hangup()
	}
	return nil
}
