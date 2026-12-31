package sql

import (
	"encoding/binary"
	"errors"
	"fmt"
	"regexp"
	"slices"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/replication"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// A source logs an XA transaction in two parts: what it has changed when it is prepared, and
// later a statement that commits it or rolls it back. FunDB prepares it, too, so that it can
// go on without the source.

// mariaPrepares is the flag of a GTID of MariaDB whose transaction ends with XA PREPARE.
const mariaPrepares = 64

var xaQuery = regexp.MustCompile(`(?i)^XA\s+(START|BEGIN|END|COMMIT|ROLLBACK)\s`)

// xaEvent applies a statement about an XA transaction.
func (a *applier) xaEvent(h *replication.EventHeader, text string) error {
	broken := applyError{fmt.Errorf("the source has logged a statement that FunDB cannot replicate: %s", printable(text))}
	p := newSpParser(a.session, text)
	p.i = 2
	var x store.XID
	if err := p.parse(func() { x = p.xid() }); err != nil {
		return broken
	}
	switch what := p.at(0); {
	case p.toks[1].isOne("START", "BEGIN"):
		if err := a.apply(false); err != nil { // the position has to be before it when it is prepared
			return err
		}
		a.inside, a.branch = true, &x
		return nil
	case p.toks[1].is("END"):
		return nil
	case what.is("ONE"):
		return broken
	}
	if a.drop {
		a.missed = true
		a.end(h)
		return nil
	}
	if err := a.apply(false); err != nil {
		return err
	}
	a.server = h.ServerID
	return a.moveWith(h, func(o origin, also func(*store.Txn) error) error {
		err := a.r.db.FinishPrepared(x, p.toks[1].is("COMMIT"), store.FinishOptions{Stop: a.ctx.Done(), Also: also, Origin: o.Origin, Server: o.server})
		if errors.Is(err, store.ErrNoXID) {
			return applyError{mysql.NewError(erXANoXID, "XAER_NOTA: Unknown XID: "+printable(text)+". The transaction may have been prepared before the replica was made")}
		}
		return err
	})
}

type origin struct {
	*store.Origin
	server uint32
}

// moveWith ends the transaction of the source, which is the only one there is. fn applies it
// and moves the position in the same step by means of also.
func (a *applier) moveWith(h *replication.EventHeader, fn func(o origin, also func(*store.Txn) error) error) error {
	a.end(h)
	last := a.ends[0]
	if err := a.wait(); err != nil {
		return err
	}
	executed := a.executed.Clone()
	if last.gtid != "" {
		if err := executed.Update(last.gtid); err != nil {
			return applyError{err}
		}
	}
	to := last.position
	was := a.channel.Position
	to.GTIDs, to.Applied = executed.String(), was.Applied+1
	to.Changes, to.Transactions = was.Changes+int64(len(a.group)), was.Transactions+1
	err := fn(origin{last.origin, last.server}, func(t *store.Txn) error {
		if err := t.HoldClaim(&a.channel); err != nil {
			return err
		}
		return t.Advance(&a.channel, to)
	})
	if err != nil {
		return err
	}
	a.channel.Position, a.executed = to, executed
	a.applied(last.local, nil)
	a.group, a.ends, a.size = nil, nil, 0
	a.say(func(s *store.ReplicaStatus) {
		s.Applied++
		s.File, s.Pos = to.File, to.Pos
	})
	return nil
}

// xaPrepared applies what an XA transaction has done up to its prepare. b is the event.
func (a *applier) xaPrepared(h *replication.EventHeader, b []byte) error {
	x := a.branch
	number := func(at int) int { return int(binary.LittleEndian.Uint32(b[at:])) }
	if x == nil || len(b) < 13 || len(b) < 13+number(5)+number(9) {
		return applyError{errors.New("the source has logged an XA transaction in an unknown way")}
	}
	a.branch = nil
	once := b[0] != 0
	if x.Format < 0 {
		rest := b[13:]
		*x = store.XID{Format: int64(number(1)), Global: slices.Clone(rest[:number(5)]), Branch: slices.Clone(rest[number(5) : number(5)+number(9)])}
	}
	if once || a.drop {
		a.end(h) // an ordinary one
		return nil
	}
	if a.copying != nil {
		return applyError{errors.New("the source has prepared an XA transaction while its tables were copied, so that nobody can tell whether the copy has it. Drop the tables and copy them again")}
	}
	if err := a.r.db.AllowPrepared(); err != nil {
		return err
	}
	rows := a.group
	return a.moveWith(h, func(o origin, also func(*store.Txn) error) error {
		for try := 1; ; try++ {
			err := a.prepare(rows, *x, o, also)
			var fe fdb.Error
			if err == nil || a.ctx.Err() != nil || !errors.As(err, &fe) || try == 10 {
				var dup *store.DuplicateKeyError
				var my *mysql.MyError
				if errors.Is(err, store.ErrXIDExists) {
					err = xaError(erXAExists)
				}
				if errors.As(err, &dup) || errors.As(err, &my) || errors.As(err, &fe) && fe.Code == store.ErrTransactionTooLarge {
					return applyError{toMySQL(err)}
				}
				return err
			}
		}
	})
}

func (a *applier) prepare(rows []rowEvent, x store.XID, o origin, also func(*store.Txn) error) error {
	t, err := a.r.db.Begin()
	if err != nil {
		return err
	}
	defer t.Rollback()
	t.Several()
	t.Stop = a.ctx.Done()
	if err := t.HoldClaim(&a.channel); err != nil {
		return err
	}
	if err := a.change(t, rows, nil); err != nil {
		return err
	}
	if err := t.KeepReads(); err != nil {
		return err
	}
	// The locks are those of the source, not more, as what follows in its log can wait for no
	// others.
	return t.Prepare(x, store.PrepareOptions{User: "replication", Loose: true, Exact: true, Also: also, Origin: o.Origin, Server: o.server})
}
