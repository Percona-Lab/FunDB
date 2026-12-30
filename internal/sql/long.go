package sql

import (
	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Settings of the instance for transactions that last longer than five seconds.
const (
	longTransactions = "fundb_long_transactions"
	longHistory      = "fundb_long_transactions_max_history"
)

func (s *Session) longSetting(name string) (store.Value, error) {
	l, err := s.db.Long()
	if err != nil {
		return store.Value{}, toMySQL(err)
	}
	if name == longHistory {
		return store.IntValue(l.MaxHistory), nil
	}
	return boolean(l.On), nil
}

func (s *Session) setLong(name string, val store.Value) error {
	return toMySQL(s.db.ChangeLong(func(l *store.Long) {
		if name == longHistory {
			l.MaxHistory = int64(val.N)
		} else {
			l.On = val.N != 0
		}
	}))
}

// longStatus tells how much there is for long transactions, if they are on.
func (s *Session) longStatus(number func(string, int64)) {
	if l, err := s.db.LongState(); err == nil && l.On {
		number("Fundb_long_history_bytes", l.History)
		number("Fundb_long_history_seconds", int64(l.Reach.Seconds()))
		number("Fundb_long_oldest_seconds", int64(l.Oldest.Seconds()))
	}
}

// tooOld is the error for a transaction that FoundationDB, or the history, has nothing
// for any more.
func tooOld(lost bool) error {
	text := "Transaction exceeded FoundationDB's 5 second limit and was rolled back; try restarting transaction, or see " + longTransactions
	if lost {
		text = "Transaction needs older data than there is and was rolled back; " + longHistory + " limits how much is kept. Try restarting transaction"
	}
	return mysql.NewError(mysql.ER_LOCK_DEADLOCK, text)
}
