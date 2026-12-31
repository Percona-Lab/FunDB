package sql

import (
	"errors"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// The rows of a SELECT go to the client while the statement still runs, so that a result
// can be larger than the memory. What was sent cannot be taken back: from then on the
// statement cannot start over, and an error arrives in the place of the next row, as it
// does with MySQL.
//
// If the transaction can last, rows are sent as they come, and FunDB reads on when the
// client has taken them. If it has only FoundationDB's five seconds, they are for reading:
// rows are kept until memory gets short.

const (
	smallestPart = 1 << 20  // bytes of rows that are collected before they are sent
	sentAtOnce   = 64 << 10 // bytes for which the client has net_write_timeout
)

// share returns a part of the memory that the server may use.
func (g *Settings) share(of int64) int64 {
	if g.Memory == 0 {
		return 64 << 20
	}
	return max(g.Memory/of, smallestPart)
}

// delivery sends the rows of a result.
type delivery struct {
	s      *Session
	x      *execution
	b      *resultBuilder
	lasts  bool
	held   int64 // bytes in b.rows
	shown  int64 // of these, in Settings.held
	rows   int64 // sent
	begun  bool
	packet []byte
}

// deliverable tells whether the result of a statement can go to the client in parts.
func (s *Session) deliverable(st *statement, binary bool) bool {
	if s.conn == nil || st.changes() || s.inner != nil || s.frame != nil || st.into != nil || st.export != nil || binary && s.Cursor {
		return false
	}
	switch q := st.node.(type) {
	case *ast.SelectStmt:
		return q.LockInfo == nil || q.LockInfo.LockType == ast.SelectLockNone
	case *ast.SetOprStmt:
		return true
	}
	return false
}

func (x *execution) delivery(b *resultBuilder) *delivery {
	return &delivery{s: x.session, x: x, b: b, lasts: x.tx == nil || x.tx.Lasts()}
}

// add takes a row.
func (d *delivery) add(vals []store.Value) error {
	d.b.add(vals)
	if d.held += int64(len(d.b.rows[len(d.b.rows)-1])) + 24; d.held < smallestPart {
		return nil
	}
	g := d.s.global
	if !d.lasts {
		all := g.held.Add(d.held - d.shown)
		if d.shown = d.held; g.Memory == 0 || d.held < max((g.Memory/4-all)/2, smallestPart) {
			return nil
		}
	}
	return d.send()
}

// drop forgets the rows that are there.
func (d *delivery) drop() {
	d.s.global.held.Add(-d.shown)
	d.b.rows, d.b.space, d.held, d.shown = d.b.rows[:0], nil, 0, 0
}

// send sends them.
func (d *delivery) send() error {
	s := d.s
	if !d.begun {
		if err := d.x.settled(); err != nil {
			return err
		}
		s.large.Store(true) // it waits rather than works
		s.sent, d.begun = true, true
		s.conn.SetWarnings(0)
		if err := s.conn.WriteValue(mysql.NewResult(&mysql.Resultset{Fields: d.b.fields, Streaming: mysql.StreamingSelect})); err != nil {
			return err
		}
	}
	timeout, err := s.number("net_write_timeout")
	if err != nil {
		return err
	}
	s.sending.Store(true)
	defer s.sending.Store(false)
	left := 0
	for _, row := range d.b.rows {
		if left -= len(row); left <= 0 {
			if err := d.x.check(); err != nil {
				return err
			}
			left = sentAtOnce
			if err := s.conn.SetWriteDeadline(time.Now().Add(time.Duration(timeout) * time.Second)); err != nil {
				return err
			}
		}
		d.packet = append(append(d.packet[:0], 0, 0, 0, 0), row...)
		if err := s.conn.WritePacket(d.packet); err != nil {
			return err
		}
	}
	d.rows += int64(len(d.b.rows))
	d.drop()
	if err := s.conn.Flush(); err != nil {
		return err
	}
	return s.conn.SetWriteDeadline(time.Time{})
}

// result sends the last rows if some have been sent, and returns what is left to do.
func (d *delivery) result() (*mysql.Result, error) {
	if !d.begun {
		return d.b.result(), nil
	}
	if err := d.send(); err != nil {
		return nil, err
	}
	res := mysql.NewResult(&mysql.Resultset{Fields: d.b.fields, Streaming: mysql.StreamingSelect, StreamingDone: true})
	res.AffectedRows = uint64(d.rows)
	return res, nil
}

// rowsOf returns how many rows the client gets.
func rowsOf(res *mysql.Result) int64 {
	if res.StreamingDone {
		return int64(res.AffectedRows)
	}
	return int64(len(res.RowDatas))
}

// settled fails if the statement may have to start over because of what others do.
func (x *execution) settled() error {
	if x.tx == nil {
		return nil
	}
	now, err := x.tx.Catalog()
	if err != nil {
		return err
	}
	if now.Shared() != x.catalog {
		return fdb.Error{Code: store.ErrNotCommitted} // runDML sees why
	}
	return x.tx.CheckSnapshot()
}

// exhausted tells whether an error is that of grow.
func exhausted(err error) bool {
	var my *mysql.MyError
	return errors.As(err, &my) && my.Code == erNoMemory
}

// deliver runs the plan for a client that gets the rows meanwhile.
func (p *selectPlan) deliver(x *execution, binary bool) (*mysql.Result, *store.Batch, error) {
	run := func() (*mysql.Result, error, bool) {
		d := x.delivery(&resultBuilder{fields: p.fields, binary: binary})
		defer func() { x.session.global.held.Add(-d.shown) }()
		if x.stream {
			defer x.streaming()()
		}
		err := p.block.run(x, nil, func(_ *env, vals []store.Value) error { return d.add(vals) })
		if err != nil {
			return nil, err, d.begun
		}
		res, err := d.result()
		return res, err, d.begun
	}
	// Without long transactions there is little time to take the rows, so that the result only
	// goes on its way at once if there is no room for it.
	if p.block.streams() && x.tx != nil {
		most := x.session.global.share(8)
		if x.tx.Lasts() {
			most = x.session.global.share(1024)
		}
		x.stream = p.block.volume() > float64(most)
	}
	res, err, begun := run()
	if exhausted(err) && !begun && !x.stream && p.block.streams() {
		x.stream = true
		x.session.need.statement.Store(0)
		res, err, _ = run()
	}
	return res, nil, err
}

// streaming counts the statement among those that share the memory for this. The function
// that it returns ends that.
func (x *execution) streaming() func() {
	g := x.session.global
	g.streams.Add(1)
	return func() { g.streams.Add(-1) }
}

// volume estimates the size of the result.
func (b *block) volume() float64 {
	size := 0.0
	for _, src := range b.sources {
		if src.table != nil {
			if s := b.planner.statistics(src.table); s != nil {
				size += max(s.RowBytes, s.TextBytes)
			}
		}
	}
	return size * b.expected()
}

// streams tells whether rows can be passed on in the order in which they are found.
func (b *block) streams() bool {
	return !b.grouped && b.windows == nil && !b.distinct && (b.orderBy == nil || b.sorted) && len(b.order) > 0
}
