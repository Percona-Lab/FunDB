package sql

import (
	"cmp"
	"errors"
	"fmt"
	"os"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// The statements that control replication from another server, with MySQL's
// syntax and that of its older versions.

func (p *spParser) replication(t token) *custom {
	replica := func() bool { return p.accept("REPLICA") || p.accept("SLAVE") }
	switch {
	case t.is("CHANGE"):
		if p.accept("REPLICATION", "FILTER") {
			return p.replicationFilter()
		}
		if p.accept("REPLICATION", "SOURCE") || p.accept("MASTER") {
			p.expect("TO")
			return p.changeSource()
		}
	case t.is("START"), t.is("STOP"):
		if !replica() {
			return nil
		}
		for p.peek().isOne("IO_THREAD", "SQL_THREAD", "RELAY_THREAD", ",") || p.peek().text == "," {
			p.i++
		}
		if p.peek().is("UNTIL") {
			p.fail(unsupported("START REPLICA UNTIL"))
		}
		name, named := p.channel()
		p.end()
		return replicationStatement("REPLICATION_SLAVE_ADMIN", func(s *Session) error { return s.runChannels(name, named, t.is("START")) })
	case t.is("PURGE"):
		return p.purgeLogs()
	case t.is("RESET"):
		if p.accept("MASTER") || p.accept("BINARY", "LOGS", "AND", "GTIDS") {
			p.end()
			return replicationStatement("BINLOG_ADMIN", (*Session).resetBinlog)
		}
		if replica() {
			all := p.accept("ALL")
			name, named := p.channel()
			p.end()
			return replicationStatement("REPLICATION_SLAVE_ADMIN", func(s *Session) error { return s.resetChannels(name, named, all) })
		}
	case t.is("SHOW"):
		if c := p.showLog(); c != nil {
			return c
		}
		if replica() && p.accept("STATUS") {
			name, named := p.channel()
			p.end()
			return customStatement(func(s *Session, binary bool) (*mysql.Result, error) { return s.replicaStatus(name, named, binary) })
		}
	}
	return nil
}

func (p *spParser) channel() (name string, named bool) {
	if p.accept("FOR", "CHANNEL") {
		return p.quoted(), true
	}
	return "", false
}

func replicationStatement(privilege string, run func(s *Session) error) *custom {
	return customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		a, err := s.rights()
		if err != nil {
			return nil, err
		}
		if err := a.needGlobal("SUPER or "+privilege, store.Super, privilege); err != nil {
			return nil, err
		}
		if err := run(s); err != nil {
			return nil, toMySQL(err)
		}
		return ok(0, 0), nil
	})
}

// value reads a string, a number or a word.
func (p *spParser) optionValue() string {
	if p.peek().kind == 's' {
		return p.quoted()
	}
	minus := ""
	if p.accept("-") {
		minus = "-"
	}
	return minus + p.next().text
}

func (p *spParser) changeSource() *custom {
	set := map[string]string{}
	for {
		at := p.peek()
		name := strings.ToUpper(p.name())
		if rest, old := strings.CutPrefix(name, "MASTER_"); old {
			name = "SOURCE_" + rest
		}
		p.expect("=")
		if p.accept("(") { // IGNORE_SERVER_IDS
			for !p.accept(")") {
				if p.next().kind == 0 {
					p.syntax()
				}
			}
			p.fail(unsupported("the option " + name))
		}
		v := p.optionValue()
		if name == "SOURCE_USE_GTID" { // MariaDB's name of SOURCE_AUTO_POSITION
			name, v = "SOURCE_AUTO_POSITION", map[string]string{"slave_pos": "1", "current_pos": "1", "no": "0"}[strings.ToLower(v)]
			if v == "" {
				p.fail(syntaxError(p.text[at.at:]))
			}
		}
		switch name {
		case "SOURCE_HOST", "SOURCE_USER", "SOURCE_PASSWORD", "SOURCE_LOG_FILE", "SOURCE_SSL_CA", "SOURCE_SSL_CERT", "SOURCE_SSL_KEY",
			"SOURCE_PORT", "SOURCE_LOG_POS", "SOURCE_CONNECT_RETRY", "SOURCE_DELAY", "SOURCE_HEARTBEAT_PERIOD",
			"SOURCE_AUTO_POSITION", "SOURCE_SSL", "SOURCE_SSL_VERIFY_SERVER_CERT", "FUNDB_COPY_DATA", "FUNDB_COPY_THREADS":
			set[name] = v
		case "SOURCE_RETRY_COUNT", "GET_SOURCE_PUBLIC_KEY", "GET_MASTER_PUBLIC_KEY", "SOURCE_PUBLIC_KEY_PATH", "SOURCE_BIND", "SOURCE_COMPRESSION_ALGORITHMS",
			"SOURCE_ZSTD_COMPRESSION_LEVEL", "SOURCE_TLS_VERSION", "SOURCE_TLS_CIPHERSUITES", "SOURCE_SSL_CIPHER", "SOURCE_SSL_CRL", "SOURCE_SSL_CRLPATH", "SOURCE_SSL_CAPATH",
			"REQUIRE_ROW_FORMAT", "PRIVILEGE_CHECKS_USER", "REQUIRE_TABLE_PRIMARY_KEY_CHECK", "SOURCE_CONNECTION_AUTO_FAILOVER", "GTID_ONLY", "NETWORK_NAMESPACE", "ASSIGN_GTIDS_TO_ANONYMOUS_TRANSACTIONS":
			// without a meaning here
		default:
			p.fail(syntaxError(p.text[at.at:]))
		}
		if !p.accept(",") {
			break
		}
	}
	channel, _ := p.channel()
	p.end()
	c := replicationStatement("REPLICATION_SLAVE_ADMIN", func(s *Session) error { return s.changeSource(channel, set) })
	c.kind = "REPLICATION SOURCE"
	return c
}

func (s *Session) changeSource(channel string, set map[string]string) error {
	if len(channel) > 64 {
		return mysql.NewError(3082, "Couldn't create channel: Channel name is either invalid or too long.")
	}
	number := func(name string, most int) (int, error) {
		n, err := strconv.Atoi(set[name])
		if err != nil || n < 0 || n > most {
			return 0, mysql.NewError(1210, "Incorrect arguments to "+name)
		}
		return n, nil
	}
	// The files are read now, as the other servers may not have them.
	files := map[string]string{}
	for _, name := range []string{"SOURCE_SSL_CA", "SOURCE_SSL_CERT", "SOURCE_SSL_KEY"} {
		if path := set[name]; path != "" {
			b, err := os.ReadFile(path)
			if err != nil {
				return mysql.NewError(1210, "Incorrect arguments to "+name+": the file cannot be read")
			}
			files[name] = string(b)
		}
	}
	return s.db.ChangeChannel(channel, func(c *store.Channel, _ *string) (*store.Channel, error) {
		if c == nil {
			c = &store.Channel{Name: channel, Source: store.ReplicaSource{Port: 3306, Retry: 10, Heartbeat: 5}}
		}
		if c.Source.Running {
			return nil, mysql.NewError(3021, "This operation cannot be performed with a running replica io thread; run STOP REPLICA IO_THREAD FOR CHANNEL '"+channel+"' first.")
		}
		x, err := &c.Source, error(nil)
		moved := false
		for name, v := range set {
			switch name {
			case "SOURCE_HOST":
				moved = moved || v != x.Host
				x.Host = v
			case "SOURCE_USER":
				x.User = v
			case "SOURCE_PASSWORD":
				x.Password, err = sealSecret(s.global.Secret, v)
			case "SOURCE_PORT":
				old := x.Port
				x.Port, err = number(name, 65535)
				moved = moved || old != x.Port
			case "SOURCE_CONNECT_RETRY":
				x.Retry, err = number(name, 1<<31-1)
			case "SOURCE_DELAY":
				x.Delay, err = number(name, 1<<31-1)
			case "SOURCE_HEARTBEAT_PERIOD":
				x.Heartbeat, err = strconv.ParseFloat(v, 64)
			case "SOURCE_AUTO_POSITION":
				x.Auto = v != "0"
			case "SOURCE_SSL":
				x.SSL = v != "0"
			case "SOURCE_SSL_VERIFY_SERVER_CERT":
				x.SSLVerify = v != "0"
			case "SOURCE_SSL_CA":
				x.SSLCA = files[name]
			case "SOURCE_SSL_CERT":
				x.SSLCert = files[name]
			case "SOURCE_SSL_KEY":
				x.SSLKey, err = sealSecret(s.global.Secret, files[name])
			}
			if err != nil {
				return nil, err
			}
		}
		file, hasFile := set["SOURCE_LOG_FILE"]
		at, hasPos := set["SOURCE_LOG_POS"]
		if (hasFile || hasPos) && x.Auto {
			return nil, mysql.NewError(1776, "Parameters SOURCE_LOG_FILE, SOURCE_LOG_POS, RELAY_LOG_FILE and RELAY_LOG_POS cannot be set when SOURCE_AUTO_POSITION is active.")
		}
		if _, copies := set["FUNDB_COPY_DATA"]; copies {
			if hasFile || hasPos {
				return nil, mysql.NewError(1210, "Incorrect arguments to FUNDB_COPY_DATA: the copy determines the position itself")
			}
			if c.Copy = (store.ReplicaCopy{}); set["FUNDB_COPY_DATA"] != "0" {
				c.Copy.Phase = store.CopyWanted
			}
		} else if hasFile || hasPos {
			c.Copy = store.ReplicaCopy{}
		}
		if set["FUNDB_COPY_THREADS"] != "" {
			if c.Copy.Threads, err = number("FUNDB_COPY_THREADS", 1000); err != nil {
				return nil, err
			}
		}
		if moved || hasFile || hasPos {
			c.Position.File, c.Position.Pos = file, 4
			c.Position.Rows, c.Position.Pending = 0, false
		}
		if hasPos {
			n, err := strconv.ParseUint(at, 10, 32)
			if err != nil {
				return nil, mysql.NewError(1210, "Incorrect arguments to SOURCE_LOG_POS")
			}
			c.Position.Pos = uint32(n)
		}
		if x.Password != "" && s.global.Secret == nil {
			s.note("Note", 1760, "Storing MySQL user name or password information in the connection metadata repository is not secure. Start all servers with -secret-file to encrypt the password.")
		}
		return c, nil
	})
}

func (p *spParser) replicationFilter() *custom {
	set := map[string][]string{}
	for {
		name := strings.ToUpper(p.name())
		p.expect("=", "(")
		list := []string{}
		for !p.accept(")") {
			if len(list) > 0 {
				p.expect(",")
			}
			switch name {
			case "REPLICATE_DO_DB", "REPLICATE_IGNORE_DB":
				list = append(list, p.name())
			case "REPLICATE_DO_TABLE", "REPLICATE_IGNORE_TABLE":
				db := p.name()
				p.expect(".")
				list = append(list, db+"."+p.name())
			case "REPLICATE_WILD_DO_TABLE", "REPLICATE_WILD_IGNORE_TABLE":
				list = append(list, p.quoted())
			default:
				p.fail(unsupported("the filter " + name))
			}
		}
		if set[name] = list; !p.accept(",") {
			break
		}
	}
	channel, named := p.channel()
	p.end()
	return replicationStatement("REPLICATION_SLAVE_ADMIN", func(s *Session) error {
		return s.eachChannel(channel, named, func(c *store.Channel, _ *string) (*store.Channel, error) {
			if c.Source.Running {
				return nil, mysql.NewError(3017, "This operation cannot be performed with a running replica sql thread; run STOP REPLICA SQL_THREAD first.")
			}
			if c.Source.Filters == nil {
				c.Source.Filters = map[string][]string{}
			}
			for name, list := range set {
				if c.Source.Filters[name] = list; len(list) == 0 {
					delete(c.Source.Filters, name)
				}
			}
			return c, nil
		})
	})
}

// eachChannel changes the named channel or, without a name, all of them.
func (s *Session) eachChannel(name string, named bool, fn func(*store.Channel, *string) (*store.Channel, error)) error {
	list, _, err := s.db.Replication()
	if err != nil {
		return err
	}
	if named {
		list = slices.DeleteFunc(list, func(c *store.Channel) bool { return c.Name != name })
	}
	if len(list) == 0 {
		if named {
			return mysql.NewError(3074, "Replica channel '"+name+"' does not exist.")
		}
		return mysql.NewError(1200, "The server is not configured as replica; fix in config file or with CHANGE REPLICATION SOURCE TO")
	}
	for _, c := range list {
		err := s.db.ChangeChannel(c.Name, func(c *store.Channel, gtids *string) (*store.Channel, error) {
			if c == nil {
				return nil, nil
			}
			return fn(c, gtids)
		})
		if err != nil {
			return err
		}
	}
	return nil
}

func (s *Session) runChannels(name string, named, run bool) error {
	changed := false
	err := s.eachChannel(name, named, func(c *store.Channel, _ *string) (*store.Channel, error) {
		if changed = changed || c.Source.Running != run; c.Source.Running == run {
			return c, nil
		}
		if run && c.Source.Host == "" {
			return nil, mysql.NewError(1200, "The server is not configured as replica; fix in config file or with CHANGE REPLICATION SOURCE TO")
		}
		c.Source.Running = run
		if run {
			c.Position.Error, c.Position.Code, c.Position.Failed = "", 0, 0
		}
		return c, nil
	})
	if err != nil {
		return err
	}
	if !changed {
		if run {
			s.note("Note", 3083, "Replication thread(s) for channel '"+name+"' are already running.")
		} else {
			s.note("Note", 3084, "Replication thread(s) for channel '"+name+"' are already stopped.")
		}
		return nil
	}
	if run {
		return nil
	}
	// Nothing is applied any more once the server that did it has noticed.
	for range 100 {
		list, _, err := s.db.Replication()
		if err != nil {
			return err
		}
		if !slices.ContainsFunc(list, func(c *store.Channel) bool { return (!named || c.Name == name) && c.Claim.Server != "" }) {
			return nil
		}
		time.Sleep(100 * time.Millisecond)
	}
	// The server is gone. Take away its claim so that it cannot go on.
	list, _, err := s.db.Replication()
	if err != nil {
		return err
	}
	for _, c := range list {
		if (!named || c.Name == name) && c.Claim.Server != "" && !c.Source.Running {
			if _, err := s.db.Claim(c, ""); err != nil && !errors.Is(err, store.ErrNotClaimed) {
				return err
			}
		}
	}
	return nil
}

func (s *Session) resetChannels(name string, named, all bool) error {
	return s.eachChannel(name, named, func(c *store.Channel, gtids *string) (*store.Channel, error) {
		if c.Source.Running {
			return nil, mysql.NewError(3081, "This operation cannot be performed with running replication threads; run STOP REPLICA FOR CHANNEL '"+c.Name+"' first")
		}
		// What was applied remains known.
		if strings.Contains(c.Position.GTIDs, ":") {
			*gtids = joinGTIDs(*gtids, c.Position.GTIDs)
		}
		c.Copy = store.ReplicaCopy{}
		if c.Position = (store.ReplicaPosition{Applied: c.Position.Applied}); all {
			return nil, nil
		}
		return c, nil
	})
}

func (s *Session) replicaStatus(name string, named, binary bool) (*mysql.Result, error) {
	l, err := s.channelStatus(name, named)
	if err != nil {
		return nil, err
	}
	return s.list(l, &ast.ShowStmt{}, nil, binary)
}

// channelStatus has a row for the named channel, or for each.
func (s *Session) channelStatus(name string, named bool) (*listing, error) {
	a, err := s.rights()
	if err != nil {
		return nil, err
	}
	if err := a.needGlobal("SUPER, REPLICATION CLIENT", store.Super|store.ReplicationClient); err != nil && !a.dynamic(slaveMonitor) {
		return nil, err
	}
	list, _, err := s.db.Replication()
	if err != nil {
		return nil, toMySQL(err)
	}
	if named {
		if list = slices.DeleteFunc(list, func(c *store.Channel) bool { return c.Name != name }); len(list) == 0 {
			return nil, mysql.NewError(3074, "Replica channel '"+name+"' does not exist.")
		}
	}
	executed, err := s.executedGTIDs()
	if err != nil {
		return nil, err
	}
	yes := func(b bool) string {
		if b {
			return "Yes"
		}
		return "No"
	}
	stamp := func(t int64) string {
		if t == 0 {
			return ""
		}
		return time.Unix(t, 0).UTC().Format("060102 15:04:05")
	}
	var rows []store.Row
	for _, c := range list {
		x, pos, st := c.Source, c.Position, c.Status
		if !x.Running || st.Epoch != c.Claim.Epoch {
			st = store.ReplicaStatus{Behind: -1, Server: st.Server, SourceID: st.SourceID, SourceUUD: st.SourceUUD}
			if x.Running {
				st.State = "Waiting for a server to take over"
			}
		}
		io, behind := yes(st.Connected), any(nil)
		if x.Running && !st.Connected {
			io = "Connecting"
		}
		if st.Behind >= 0 {
			behind = st.Behind
		}
		sqlState := ""
		if x.Running {
			sqlState = "Replica has read all relay log; waiting for more updates"
		}
		f := func(n string) string { return strings.Join(x.Filters[n], ",") }
		executedHere := executed
		if ofMariaDB(pos.GTIDs) {
			executedHere = pos.GTIDs
		}
		rows = append(rows, listed(st.State, x.Host, x.User, x.Port, x.Retry, cmp.Or(st.File, pos.File), int(max(st.Pos, pos.Pos)), "", 0, pos.File, io, yes(x.Running),
			f("REPLICATE_DO_DB"), f("REPLICATE_IGNORE_DB"), f("REPLICATE_DO_TABLE"), f("REPLICATE_IGNORE_TABLE"), f("REPLICATE_WILD_DO_TABLE"), f("REPLICATE_WILD_IGNORE_TABLE"),
			int(cmp.Or(pos.Code, st.Code)), cmp.Or(pos.Error, st.Error), pos.Skip, int(pos.Pos), 0, "None", "", 0, yes(x.SSL), behind, yes(x.SSLVerify),
			int(st.Code), st.Error, int(pos.Code), pos.Error, int(st.SourceID), st.SourceUUD, x.Delay, sqlState, stamp(st.ErrorAt), stamp(pos.Failed),
			st.Received, executedHere, yn01(x.Auto), c.Name, st.Server))
	}
	return fixed(`Replica_IO_State Source_Host Source_User Source_Port# Connect_Retry# Source_Log_File Read_Source_Log_Pos# Relay_Log_File Relay_Log_Pos# Relay_Source_Log_File Replica_IO_Running Replica_SQL_Running
		Replicate_Do_DB Replicate_Ignore_DB Replicate_Do_Table Replicate_Ignore_Table Replicate_Wild_Do_Table Replicate_Wild_Ignore_Table
		Last_Errno# Last_Error Skip_Counter# Exec_Source_Log_Pos# Relay_Log_Space# Until_Condition Until_Log_File Until_Log_Pos# Source_SSL_Allowed Seconds_Behind_Source# Source_SSL_Verify_Server_Cert
		Last_IO_Errno# Last_IO_Error Last_SQL_Errno# Last_SQL_Error Source_Server_Id# Source_UUID SQL_Delay# Replica_SQL_Running_State Last_IO_Error_Timestamp Last_SQL_Error_Timestamp
		Retrieved_Gtid_Set Executed_Gtid_Set Auto_Position# Channel_Name Replicating_Server`, rows), nil
}

func yn01(b bool) int {
	if b {
		return 1
	}
	return 0
}

// executedGTIDs is the value of gtid_executed: the transactions that arrived
// through any channel, and those of the binary log.
func (s *Session) executedGTIDs() (string, error) {
	list, all, err := s.db.Replication()
	if err != nil {
		return "", toMySQL(err)
	}
	if ofMariaDB(all) {
		all = ""
	}
	own, err := s.binlog().Executed()
	if err != nil {
		return "", toMySQL(err)
	}
	all = joinGTIDs(all, own.String())
	for _, c := range list {
		if strings.Contains(c.Position.GTIDs, ":") {
			all = joinGTIDs(all, c.Position.GTIDs)
		}
	}
	return all, nil
}

// purge is SET GLOBAL gtid_purged: the transactions are part of what has been
// loaded from a backup.
func (s *Session) purge(text string) error {
	text, add := strings.CutPrefix(strings.TrimSpace(text), "+")
	set, err := mysql.ParseMysqlGTIDSet(strings.ReplaceAll(text, "\n", ""))
	if err != nil {
		return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, "gtid_purged", text)
	}
	executed, err := s.executedGTIDs()
	if err != nil {
		return err
	}
	if !add && executed != "" {
		if old, err := mysql.ParseMysqlGTIDSet(executed); err == nil && !set.Contain(old) {
			return mysql.NewError(3546, "@@GLOBAL.GTID_PURGED cannot be changed: the new value must be a superset of the old value")
		}
	}
	return toMySQL(s.db.AddExecuted(func(old string) string { return joinGTIDs(old, set.String()) }))
}

// mariaPosition is the value of gtid_slave_pos: how far replication from MariaDB is.
func (s *Session) mariaPosition() (string, error) {
	list, set, err := s.db.Replication()
	if err != nil {
		return "", toMySQL(err)
	}
	all := []string{}
	for _, c := range list {
		if ofMariaDB(c.Position.GTIDs) {
			all = append(all, c.Position.GTIDs)
		}
	}
	if len(all) == 0 && ofMariaDB(set) {
		return set, nil
	}
	return strings.Join(all, ","), nil
}

// setMariaPosition is SET GLOBAL gtid_slave_pos.
func (s *Session) setMariaPosition(text string) error {
	set, err := mysql.ParseMariadbGTIDSet(strings.Join(strings.Fields(text), ""))
	if err != nil {
		return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, "gtid_slave_pos", text)
	}
	list, _, err := s.db.Replication()
	if err != nil {
		return toMySQL(err)
	}
	if len(list) > 0 {
		err := s.eachChannel("", false, func(c *store.Channel, _ *string) (*store.Channel, error) {
			if c.Source.Running {
				return nil, mysql.NewError(1198, "This operation cannot be performed as you have a running replica; run STOP REPLICA first")
			}
			if ofMariaDB(c.Position.GTIDs) {
				c.Position.GTIDs, c.Position.Rows, c.Position.Pending = "", 0, false
			}
			return c, nil
		})
		if err != nil {
			return toMySQL(err)
		}
	}
	return toMySQL(s.db.AddExecuted(func(string) string {
		return set.String()
	}))
}

// ofMariaDB reports whether these are GTIDs of MariaDB, like 0-1-100.
func ofMariaDB(gtids string) bool {
	return gtids != "" && !strings.Contains(gtids, ":")
}

// skipNext is SET GLOBAL sql_replica_skip_counter.
func (s *Session) skipNext(n int) error {
	return toMySQL(s.eachChannel("", false, func(c *store.Channel, _ *string) (*store.Channel, error) {
		if c.Source.Running {
			return nil, mysql.NewError(3017, "This operation cannot be performed with a running replica sql thread; run STOP REPLICA SQL_THREAD first.")
		}
		c.Position.Skip = n
		return c, nil
	}))
}

// setGTIDNext is SET gtid_next. A transaction that gets the number of one of the
// source's and is empty makes replication skip that.
func (s *Session) setGTIDNext(text string) error {
	if s.txn != nil {
		return mysql.NewError(1766, "The system variable @@SESSION.GTID_NEXT cannot be set when there is an ongoing transaction.")
	}
	if strings.EqualFold(text, "AUTOMATIC") {
		s.gtidNext = ""
		return nil
	}
	if set, err := mysql.ParseMysqlGTIDSet(text); err != nil || set.IsEmpty() {
		return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, "gtid_next", text)
	}
	s.gtidNext = text
	return nil
}

// useGTIDNext notes the transaction that ends as executed.
func (s *Session) useGTIDNext() error {
	if s.gtidNext == "" {
		return nil
	}
	gtid := s.gtidNext
	s.gtidNext = ""
	if err := s.db.AddExecuted(func(old string) string { return joinGTIDs(old, gtid) }); err != nil {
		return fmt.Errorf("the transaction was committed, but its GTID was not stored: %w", err)
	}
	return nil
}
