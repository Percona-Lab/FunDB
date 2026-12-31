package sql

import (
	"errors"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file has the statements about XA transactions, whose commit somebody else
// coordinates. What a session does between XA START and XA END is an ordinary transaction.
// XA PREPARE stores it, see prepared.go in the package store. After that it has nothing to
// do with the session any more.

// xaPhase is where an XA transaction is. The names are those of MySQL's errors.
type xaPhase string

const (
	xaNone     xaPhase = "NON-EXISTING"
	xaActive   xaPhase = "ACTIVE"
	xaIdle     xaPhase = "IDLE"
	xaPrepared xaPhase = "PREPARED" // only without xa_detach_on_prepare
	xaBroken   xaPhase = "ROLLBACK ONLY"
)

// xaState is the XA transaction of a session.
type xaState struct {
	xid   store.XID
	phase xaPhase
	// fault is why everything up to now has been rolled back, or 0. XA END tells it.
	fault uint16
}

const (
	erXANoXID     = 1397
	erXAArguments = 1398
	erXAState     = 1399
	erXAOutside   = 1400
	erXARM        = 1401
	erXARollback  = 1402
	erXAExists    = 1440
	erXATimeout   = 1613
	erXADeadlock  = 1614
	erXAVariable  = 1766
	erXATemporary = 4091
	detachXA      = "xa_detach_on_prepare"
	// maxPrepared is the variable for how many prepared transactions there can be.
	maxPrepared = "fundb_max_prepared_transactions"
)

func xaError(code uint16) error {
	e := map[uint16][2]string{
		erXANoXID:     {"XAE04", "XAER_NOTA: Unknown XID"},
		erXAArguments: {"XAE05", "XAER_INVAL: Invalid arguments (or unsupported command)"},
		erXAOutside:   {"XAE09", "XAER_OUTSIDE: Some work is done outside global transaction"},
		erXARM:        {"XAE03", "XAER_RMERR: Fatal error occurred in the transaction branch - check your data for consistency"},
		erXARollback:  {"XA100", "XA_RBROLLBACK: Transaction branch was rolled back"},
		erXAExists:    {"XAE08", "XAER_DUPID: The XID already exists"},
		erXATimeout:   {"XA106", "XA_RBTIMEOUT: Transaction branch was rolled back: took too long"},
		erXADeadlock:  {"XA102", "XA_RBDEADLOCK: Transaction branch was rolled back: deadlock was detected"},
		erXATemporary: {"HY000", "XA: Temporary tables cannot be accessed inside XA transactions when xa_detach_on_prepare=ON"},
	}[code]
	return &mysql.MyError{Code: code, State: e[0], Message: e[1]}
}

// xaPhaseNow is the state of the session for XA statements.
func (s *Session) xaPhaseNow() xaPhase {
	if s.xa == nil {
		return xaNone
	}
	return s.xa.phase
}

func (s *Session) xaWrongState() error {
	return &mysql.MyError{Code: erXAState, State: "XAE07",
		Message: "XAER_RMFAIL: The command cannot be executed when global transaction is in the  " + string(s.xaPhaseNow()) + " state"}
}

// xaStatement reads what follows XA.
func (p *spParser) xaStatement() *custom {
	t := p.next()
	verb := strings.ToLower(t.text)
	var run func(*Session, bool) (*mysql.Result, error)
	plain := func(fn func(*Session) error) {
		run = func(s *Session, _ bool) (*mysql.Result, error) { return ok(0, 0), fn(s) }
	}
	switch {
	case t.isOne("START", "BEGIN"):
		verb = "start"
		x := p.xid()
		joins := p.accept("JOIN")
		again := !joins && p.accept("RESUME")
		plain(func(s *Session) error { return s.xaStart(x, joins, again) })
	case t.is("END"):
		x := p.xid()
		suspends := p.accept("SUSPEND")
		if suspends && p.accept("FOR") {
			p.expect("MIGRATE")
		}
		plain(func(s *Session) error { return s.xaEnd(x, suspends) })
	case t.is("PREPARE"):
		x := p.xid()
		plain(func(s *Session) error { return s.xaPrepare(x) })
	case t.is("COMMIT"):
		x := p.xid()
		once := p.accept("ONE")
		if once {
			p.expect("PHASE")
		}
		plain(func(s *Session) error { return s.xaFinish(x, true, once) })
	case t.is("ROLLBACK"):
		x := p.xid()
		plain(func(s *Session) error { return s.xaFinish(x, false, false) })
	case t.is("RECOVER"):
		form := xidRaw
		if p.accept("CONVERT") {
			p.expect("XID")
			form = xidHex
		} else if p.accept("FORMAT") { // MariaDB
			p.expect("=")
			t := p.next()
			if t.kind != 's' {
				p.i--
				p.syntax()
			}
			name, err := p.s.evaluateText(t.text)
			if err != nil {
				p.fail(err)
			}
			if strings.EqualFold(name.S, "SQL") {
				form = xidSQL
			} else if !strings.EqualFold(name.S, "RAW") {
				p.fail(mysql.NewError(1791, "Unknown XA RECOVER format name: '"+name.S+"'"))
			}
		}
		run = func(s *Session, binary bool) (*mysql.Result, error) { return s.xaRecover(form, binary) }
	default:
		p.i--
		p.syntax()
	}
	p.end()
	c := customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
		if s.inner != nil && s.xa != nil {
			return nil, s.xaWrongState()
		} else if s.inner != nil {
			return nil, mysql.NewError(1422, "Explicit or implicit commit is not allowed in stored function or trigger.")
		}
		res, err := run(s, binary)
		if err != nil {
			return nil, err
		}
		return res, nil
	})
	c.kind = verb
	return c
}

const maxXIDPart = 64

// In these forms XA RECOVER can show an XID.
const (
	xidRaw = iota
	xidHex
	xidSQL
)

// xid reads 'gtrid' [, 'bqual' [, format]].
func (p *spParser) xid() (x store.XID) {
	x.Format = 1
	x.Global = p.xidPart()
	if !p.accept(",") {
		return x
	}
	x.Branch = p.xidPart()
	if !p.accept(",") {
		return x
	}
	t := p.next()
	n, err := strconv.ParseUint(t.text, 0, 64)
	if t.kind != 'w' || err != nil || t.text[0] == '0' && len(t.text) > 1 && !strings.HasPrefix(t.text, "0x") {
		if n, err = strconv.ParseUint(t.text, 10, 64); t.kind != 'w' || err != nil {
			p.i--
			p.syntax()
		}
	}
	x.Format = int64(min(n, math.MaxInt64))
	return x
}

// xidPart reads a string, or a hexadecimal or binary literal.
func (p *spParser) xidPart() []byte {
	start, t := p.i, p.next()
	text := t.text
	switch {
	case t.kind == 's':
	case t.kind == 'w' && t.isOne("X", "B") && p.peek().kind == 's' && p.peek().at == t.at+1:
		text += p.next().text
	case t.kind == 'w' && len(text) > 2 && (strings.HasPrefix(text, "0x") || strings.HasPrefix(text, "0b")):
	default:
		p.i--
		p.syntax()
	}
	v, err := p.s.evaluateText(text)
	if err != nil {
		p.fail(err)
	}
	if len(v.S) > maxXIDPart {
		p.i = start
		p.syntax()
	}
	return []byte(v.S)
}

func (s *Session) detachesXA() bool { return !s.maria() && s.isOn(detachXA) }

func (s *Session) setXA(x *xaState) {
	if s.xa != nil {
		s.global.xids.CompareAndDelete(s.xa.xid.Key(), s)
	}
	s.xa = x
}

// isXA tells whether x is the XID of the session's transaction. MariaDB does not look at
// the format.
func (s *Session) isXA(x store.XID) bool {
	if s.maria() {
		x.Format = s.xa.xid.Format
	}
	return s.xa.xid.Equal(x)
}

func (s *Session) xaStart(x store.XID, joins, again bool) error {
	switch {
	case s.xaPhaseNow() == xaIdle && again:
		if !s.isXA(x) {
			return xaError(erXANoXID)
		}
		s.xa.phase = xaActive
		return nil
	case joins || again || s.maria() && len(x.Global) == 0:
		return xaError(erXAArguments)
	case s.xa != nil:
		return s.xaWrongState()
	case s.txn != nil || s.locked != nil:
		return xaError(erXAOutside)
	}
	if err := s.db.AllowPrepared(); err != nil {
		return toMySQL(err)
	}
	if found, err := s.db.IsPrepared(x); err != nil {
		return toMySQL(err)
	} else if found {
		return xaError(erXAExists)
	}
	if _, found := s.global.xids.LoadOrStore(x.Key(), s); found {
		return xaError(erXAExists)
	}
	s.xa = &xaState{xid: x, phase: xaActive}
	if err := s.begin(); err != nil {
		s.setXA(nil)
		return err
	}
	return nil
}

func (s *Session) xaEnd(x store.XID, suspends bool) error {
	switch {
	case suspends:
		return xaError(erXAArguments)
	case s.xaPhaseNow() != xaActive:
		return s.xaWrongState()
	case !s.isXA(x):
		return xaError(erXANoXID)
	}
	if s.xa.fault != 0 {
		s.xa.phase = xaBroken
		err := s.endTxn(false)
		if err == nil {
			err = xaError(s.xa.fault)
		}
		return err
	}
	s.xa.phase = xaIdle
	return nil
}

// xaFault is the error of the transaction branch for one that has ended the transaction.
func xaFault(err error) uint16 {
	var my *mysql.MyError
	if errors.As(toMySQL(err), &my) {
		switch my.Code {
		case mysql.ER_LOCK_DEADLOCK, mysql.ER_CHECKREAD:
			return erXADeadlock
		case mysql.ER_LOCK_WAIT_TIMEOUT:
			return erXATimeout
		}
	}
	return erXARollback
}

// xaLost takes note that a statement has failed in a way that has ended the transaction.
func (s *Session) xaLost(err error) {
	if x := s.xa; x != nil && s.txn == nil && err != nil && x.phase == xaActive && x.fault == 0 {
		x.fault = xaFault(err)
	}
}

func (s *Session) xaPrepare(x store.XID) error {
	if s.xaPhaseNow() != xaIdle {
		return s.xaWrongState()
	}
	if !s.isXA(x) {
		return xaError(erXANoXID)
	}
	seconds, err := s.number("innodb_lock_wait_timeout")
	if err != nil {
		return err
	}
	most, err := s.number(maxPrepared)
	if err != nil {
		return err
	}
	tx := s.txn
	tx.Stop, tx.LockWait = s.interrupt.Load().done, time.Duration(seconds)*time.Second
	err = tx.Prepare(s.xa.xid, store.PrepareOptions{User: s.login.Account.String(), Loose: strings.HasPrefix(s.level, "READ"), Most: most, MostMemory: s.global.Memory / 8})
	if e := s.endTxn(false); e != nil && err == nil { // it has nothing left to do
		err = e
	}
	if err != nil {
		s.setXA(nil)
		return s.xaFailed(err)
	}
	if s.detachesXA() {
		s.setXA(nil)
	} else {
		s.xa.phase = xaPrepared
	}
	return toMySQL(s.useGTIDNext())
}

// xaFailed is the error of a transaction that could not be prepared or committed.
func (s *Session) xaFailed(err error) error {
	switch {
	case errors.Is(err, store.ErrXIDExists):
		return xaError(erXAExists)
	case errors.Is(err, store.ErrNoXID):
		return xaError(erXANoXID)
	case errors.Is(err, store.ErrPreparedTemporary) && s.maria():
		return unsupported("temporary tables in XA transactions that are prepared")
	case errors.Is(err, store.ErrPreparedTemporary):
		return xaError(erXATemporary)
	case errors.Is(err, store.ErrPreparedTooMany):
		return mysql.NewError(erXARM, "XAER_RMERR: There are as many prepared transactions as "+maxPrepared+" allows. XA RECOVER lists them")
	}
	if fault := xaFault(err); fault != erXARollback {
		return xaError(fault)
	}
	return toMySQL(err)
}

func (s *Session) xaFinish(x store.XID, commit, once bool) error {
	own := s.xa != nil && s.isXA(x)
	switch phase := s.xaPhaseNow(); {
	case phase == xaNone && s.txn != nil:
	case phase == xaNone && !once:
		return s.xaEndPrepared(x, commit)
	case phase == xaNone && !s.maria():
		return xaError(erXANoXID)
	case once && s.maria() && (phase == xaNone || phase == xaPrepared && own):
		return xaError(erXAArguments)
	case phase == xaPrepared && own && !once:
		if err := s.xaEndPrepared(x, commit); err != nil {
			var my *mysql.MyError
			if errors.As(err, &my) && my.Code == erXANoXID { // somebody else has done it
				s.setXA(nil)
			}
			return err
		}
		s.setXA(nil)
		return nil
	case phase == xaIdle && own && commit && once:
		err := s.endTxn(true)
		s.setXA(nil)
		if err != nil {
			return s.xaFailed(err)
		}
		return nil
	case (phase == xaIdle || phase == xaBroken) && own && !commit:
		s.setXA(nil)
		return s.endTxn(false)
	}
	if s.maria() && !own {
		return xaError(erXAOutside)
	}
	return s.xaWrongState()
}

// xaEndPrepared commits or removes a prepared transaction, whoever has made it.
func (s *Session) xaEndPrepared(x store.XID, commit bool) error {
	o := store.FinishOptions{Stop: s.interrupt.Load().done, Work: &s.work, AnyFormat: s.maria()}
	if m := s.login.Meter; m != nil {
		o.Account = &m.Usage
	}
	if err := s.db.FinishPrepared(x, commit, o); err != nil {
		if errors.Is(err, store.ErrNoXID) {
			return xaError(erXANoXID)
		}
		return toMySQL(err)
	}
	return toMySQL(s.useGTIDNext())
}

func (s *Session) xaRecover(form int, binary bool) (*mysql.Result, error) {
	c, err := s.current()
	if err != nil {
		return nil, err
	}
	if a := s.accessIn(c); !s.maria() && a.needGlobal("", store.Super, "XA_RECOVER_ADMIN") != nil {
		return nil, xaError(erXARM)
	}
	list, err := s.db.PreparedList()
	if err != nil {
		return nil, toMySQL(err)
	}
	var rows []store.Row
	for _, p := range list {
		data := string(p.XID.Global) + string(p.XID.Branch)
		switch form {
		case xidHex:
			data = "0x" + strings.ToUpper(hexOf(data))
		case xidSQL:
			data = xidSource(p.XID)
		}
		rows = append(rows, listed(p.XID.Format, len(p.XID.Global), len(p.XID.Branch), data))
	}
	return s.list(fixed("formatID# gtrid_length# bqual_length# data", rows), &ast.ShowStmt{}, nil, binary)
}

// preparedList is information_schema.FUNDB_PREPARED_TRANSACTIONS.
func (s *Session) preparedList() (*listing, error) {
	if err := s.needProcess(); err != nil {
		return nil, err
	}
	return lazily("XID USER PREPARED@ AGE_SECONDS# TABLES ROWS# BYTES#", func() (rows []store.Row, err error) {
		list, err := s.db.PreparedList()
		if err != nil {
			return nil, toMySQL(err)
		}
		for _, p := range list {
			rows = append(rows, listed(xidText(p.XID), p.User, p.Created.UTC(), int64(max(0, time.Since(p.Created).Seconds())), strings.Join(p.TableNames(), ", "), p.Rows, p.Bytes))
		}
		return rows, nil
	}), nil
}

// xidText writes an XID as XA COMMIT and the others take it.
func xidText(x store.XID) string {
	return "X'" + hexOf(string(x.Global)) + "',X'" + hexOf(string(x.Branch)) + "'," + strconv.FormatInt(x.Format, 10)
}

// xidSource writes an XID in MariaDB's way: as text if it has only letters, digits,
// spaces, hyphens and underscores.
func xidSource(x store.XID) string {
	quote := func(b []byte) string { return "'" + string(b) + "'" }
	for _, b := range append(slices.Clone(x.Global), x.Branch...) {
		if !(b >= '0' && b <= '9' || b >= 'A' && b <= 'Z' || b >= 'a' && b <= 'z' || strings.IndexByte(" -_", b) >= 0) {
			quote = func(b []byte) string { return "X'" + hexOf(string(b)) + "'" }
		}
	}
	text := quote(x.Global)
	if len(x.Branch) > 0 || x.Format != 1 {
		text += "," + quote(x.Branch)
	}
	if x.Format != 1 {
		text += "," + strconv.FormatInt(x.Format, 10)
	}
	return text
}

// preparedStatus tells what there is on all servers together.
func (s *Session) preparedStatus(number func(string, int64)) {
	if p, err := s.db.PreparedState(); err == nil {
		number("Fundb_prepared_transactions", int64(p.Count))
		number("Fundb_prepared_bytes", p.Bytes)
		age := int64(0)
		if p.Count > 0 {
			age = max(0, int64(time.Since(p.Oldest).Seconds()))
		}
		number("Fundb_prepared_oldest_seconds", age)
	}
}

func hexOf(s string) string {
	const digits = "0123456789abcdef"
	var b strings.Builder
	for i := range len(s) {
		b.WriteByte(digits[s[i]>>4])
		b.WriteByte(digits[s[i]&15])
	}
	return b.String()
}

// inXA checks that a statement may run in the XA transaction of the session, if any.
func (s *Session) inXA(st *statement) error {
	if s.xa == nil || s.inner != nil {
		return nil
	}
	n := st.node
	c, isCustom := n.(*custom)
	if isCustom && strings.HasPrefix(c.name, "xa_") {
		return nil
	}
	ends := false
	switch x := n.(type) {
	case *custom:
		ends = c.ddl || c.name == "lock_tables" || c.name == "unlock_tables" && s.locked != nil
	case *ast.BeginStmt, *ast.CommitStmt, *ast.FlushStmt:
		ends = true
	case *ast.RollbackStmt:
		ends = x.SavepointName == ""
	case ast.DDLNode:
		if ends = !temporary(n); !ends && s.detachesXA() {
			return xaError(erXATemporary)
		}
	}
	if ends {
		return s.xaWrongState()
	}
	if s.xa.phase == xaActive {
		if s.txn == nil { // the first one has failed; what follows is rolled back, too
			return s.begin()
		}
		return nil
	}
	uses := false
	switch x := n.(type) {
	case *custom:
		uses = !slices.Contains([]string{"signal", "resignal", "get_diagnostics", "unlock_tables", "kill"}, c.name)
	case *ast.ShowStmt:
		uses = !s.maria() && !slices.Contains([]ast.ShowStmtType{ast.ShowWarnings, ast.ShowErrors, ast.ShowGrants, ast.ShowProcessList}, x.Tp)
	case *ast.SavepointStmt, *ast.ReleaseSavepointStmt, *ast.RollbackStmt, *ast.LoadDataStmt:
		uses = true
	case *ast.CallStmt, *ast.PrepareStmt, *ast.ExecuteStmt, *ast.UseStmt:
	default:
		if uses = st.tables; !uses && !isDML(n) {
			_, uses = inspect(n)
		}
	}
	if uses {
		return s.xaWrongState()
	}
	return nil
}

// temporaryInXA fails if a statement in an XA transaction uses temporary tables.
func (s *Session) temporaryInXA(st *statement) error {
	if s.xa != nil && s.detachesXA() && slices.ContainsFunc(st.uses, func(t *store.Table) bool { return t.Temporary }) {
		return xaError(erXATemporary)
	}
	return nil
}

// meetsPrepared waits for prepared transactions that have locked what a statement in tx has
// changed or locked. After store.ErrStale it has to run again.
func (s *Session) meetsPrepared(tx *store.Txn, st *statement, m store.Mark, res *mysql.Result, writes *store.Batch, err error) error {
	doubt, wait := false, true
	if err != nil {
		if doubt = failedOnData(err); !doubt {
			return nil
		}
	} else if res != nil {
		doubt = res.Resultset == nil && res.AffectedRows == 0 || res.Resultset != nil && rowsOf(res) == 0
	}
	if q, isSelect := st.node.(*ast.SelectStmt); isSelect && !locksRows(st) {
		doubt = false
	} else if isSelect {
		switch q.LockInfo.LockType {
		case ast.SelectLockForShare:
			doubt = true
		case ast.SelectLockForShareNoWait:
			doubt, wait = true, false
		case ast.SelectLockForUpdateNoWait:
			wait = false
		case ast.SelectLockForShareSkipLocked, ast.SelectLockForUpdateSkipLocked:
			doubt = false
		}
	}
	return tx.AwaitPrepared(m, writes, doubt, wait)
}

// writesRows tells whether a statement can change or lock rows.
func writesRows(st *statement) bool {
	switch st.node.(type) {
	case *ast.InsertStmt, *ast.UpdateStmt, *ast.DeleteStmt:
		return true
	}
	return locksRows(st) || st.serial // it calls functions, which may do anything
}
