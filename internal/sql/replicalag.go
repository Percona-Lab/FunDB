package sql

import (
	"strconv"
	"time"

	"github.com/go-mysql-org/go-mysql/client"
	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/replication"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// How far a replica is behind. The source does not say where its end is, so this
// follows from the commit times of what arrives, by the clock of this server:
//
//   - While a transaction waits or is being applied, FunDB has everything from before
//     it was committed.
//   - After the last one that arrived, it has everything up to that at least.
//   - If nothing more arrives, it has everything up to now. A slow network makes
//     pauses, too, so if what came last was old, this needs a second of silence.
//   - Before anything arrives, nobody knows, unless the source said at the beginning
//     that there is nothing.

// progress is what a worker knows of that. The mutex of the worker protects it.
type progress struct {
	connected bool
	waiting   time.Time // commit of the first transaction that is not applied, zero if there is none
	last      time.Time // commit of the last one that is, zero if there is none since the connection began
	quiet     time.Time // since when nothing has arrived, zero if something has
	certain   bool      // the source has said that there is nothing
}

const (
	// promptly is how old a transaction may be if it is not a sign of a backlog. The
	// clocks and MariaDB's times, which are whole seconds, are not exact.
	promptly = 2 * time.Second
	// silence is after what time without anything new a backlog is over.
	silence = time.Second
)

// lag returns how far the replica is behind, and false if that is not known.
func (p *progress) lag(now time.Time) (time.Duration, bool) {
	switch {
	case !p.connected:
		return 0, false
	case !p.waiting.IsZero():
		return max(0, now.Sub(p.waiting)), true
	case p.certain,
		!p.last.IsZero() && !p.quiet.IsZero() && (p.quiet.Sub(p.last) < promptly || now.Sub(p.quiet) > silence):
		return 0, true
	case p.last.IsZero():
		return 0, false
	}
	return max(0, now.Sub(p.last)), true
}

// nothingLeft notes that the source has sent all it has. certain tells that it says so
// itself. w.mu is held.
func (p *progress) nothingLeft(now time.Time, certain bool) {
	if p.waiting = (time.Time{}); p.quiet.IsZero() {
		p.quiet = now
	}
	p.certain = p.certain || certain
}

// settle puts the lag into the status. w.mu is held.
func (w *replicaWorker) settle(now time.Time) {
	s := &w.status
	lag, known := w.lag(now)
	if s.Behind, s.Lag = -1, 0; s.Connected && known {
		s.Behind, s.Lag, s.AsOf = int64(lag/time.Second), lag.Milliseconds(), now.Add(-lag).UnixMilli()
	}
}

// arrived notes that a transaction begins to arrive which was committed at a time.
func (a *applier) arrived(at time.Time) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.quiet, a.certain = (time.Time{}), false; a.waiting.IsZero() {
		a.waiting = at
	}
}

// applied notes that everything up to a transaction committed at a time is there. rest
// are those that have arrived completely and are not.
func (a *applier) applied(at time.Time, rest []groupEnd) {
	a.mu.Lock()
	defer a.mu.Unlock()
	switch a.progress.last = at; {
	case len(rest) > 0:
		a.waiting = rest[0].local
	case a.inside:
		a.waiting = a.local
	default:
		a.waiting = time.Time{}
	}
}

// unsure tells that all is applied, but not whether there is more.
func (a *applier) unsure() bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	return !a.inside && a.waiting.IsZero() && !a.progress.last.IsZero() && a.quiet.IsZero()
}

// localTime is when the source has committed the transaction of an event, by the clock
// of this server.
func (a *applier) localTime(h *replication.EventHeader, e any) time.Time {
	at := time.Unix(int64(h.Timestamp), 0)
	if g, is := e.(*replication.GTIDEvent); is && g.ImmediateCommitTimestamp > 0 {
		at = time.UnixMicro(int64(g.ImmediateCommitTimestamp))
	}
	return at.Add(-a.skew)
}

// skewOf asks the source for its time.
func skewOf(c *client.Conn) time.Duration {
	begin := time.Now()
	r, err := c.Execute("SELECT TIMESTAMPDIFF(MICROSECOND, '1970-01-01', UTC_TIMESTAMP(6))")
	if err != nil {
		return 0
	}
	took := time.Since(begin)
	us, err := r.GetInt(0, 0)
	if err != nil {
		return 0
	}
	return time.UnixMicro(us).Sub(begin.Add(took / 2))
}

// sourceEnd is how far the source was when the connection began.
type sourceEnd struct {
	gtids mysql.GTIDSet // nil if not known
	file  string
	pos   uint32
}

// endOf asks for it. It is only for telling the lag, so errors do not matter.
func endOf(c *client.Conn, flavor string, auto bool) (e sourceEnd) {
	if auto {
		q := "SELECT @@global.gtid_executed"
		if flavor == mysql.MariaDBFlavor {
			q = "SELECT @@global.gtid_binlog_pos"
		}
		if r, err := c.Execute(q); err == nil {
			text, _ := r.GetString(0, 0)
			if set, err := mysql.ParseGTIDSet(flavor, text); err == nil {
				e.gtids = set
			}
		}
		return e
	}
	r, err := c.Execute("SHOW BINARY LOG STATUS")
	if err != nil {
		r, err = c.Execute("SHOW MASTER STATUS")
	}
	if err == nil && r.RowNumber() > 0 {
		e.file, _ = r.GetString(0, 0)
		at, _ := r.GetString(0, 1)
		n, _ := strconv.ParseUint(at, 10, 32)
		e.pos = uint32(n)
	}
	return e
}

// reached tells whether a replica with these transactions, or at this position, has all.
func (e *sourceEnd) reached(known mysql.GTIDSet, at store.ReplicaPosition) bool {
	if e.gtids != nil {
		return known.Contain(e.gtids)
	}
	return e.file != "" && e.file == at.File && e.pos <= at.Pos
}
