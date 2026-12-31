package sql

import (
	"errors"
	"strconv"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Settings of the instance for transactions that last longer than five seconds.
const (
	longTransactions = "fundb_long_transactions"
	longHistory      = "fundb_long_transactions_max_history"
	// These need the first one.
	largeTransactions = "fundb_large_transactions"
	largeSize         = "fundb_large_transactions_max_size"
)

func (s *Session) longSetting(name string) (store.Value, error) {
	l, err := s.db.Long()
	if err != nil {
		return store.Value{}, toMySQL(err)
	}
	switch name {
	case longHistory:
		return store.IntValue(l.MaxHistory), nil
	case largeTransactions:
		return boolean(l.Large), nil
	case largeSize:
		return store.IntValue(l.MaxLarge), nil
	}
	return boolean(l.On), nil
}

func (s *Session) setLong(name string, val store.Value) error {
	needed := false
	err := s.db.ChangeLong(func(l *store.Long) {
		switch name {
		case longHistory:
			l.MaxHistory = int64(val.N)
		case largeTransactions:
			if needed = val.N != 0 && !l.On; !needed {
				l.Large = val.N != 0
			}
		case largeSize:
			l.MaxLarge = int64(val.N)
		default:
			if l.On = val.N != 0; !l.On {
				l.Large = false
			}
		}
	})
	if err == nil && needed {
		return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, largeTransactions+" needs "+longTransactions)
	}
	return toMySQL(err)
}

// longStatus tells how much there is for long transactions, if they are on.
func (s *Session) longStatus(number func(string, int64)) {
	if l, err := s.db.LongState(); err == nil && l.On {
		number("Fundb_long_history_bytes", l.History)
		number("Fundb_long_history_seconds", int64(l.Reach.Seconds()))
		number("Fundb_long_oldest_seconds", int64(l.Oldest.Seconds()))
	}
}

// largeStatus tells what this server has done, and what there is to do for all.
func (s *Session) largeStatus(number func(string, int64)) {
	number("Fundb_large_commits", store.LargeCommits.Load())
	number("Fundb_large_failed", store.LargeFailed.Load())
	number("Fundb_large_bytes", store.LargeBytes.Load())
	l := s.db.LargeState()
	number("Fundb_large_moving", int64(l.Transactions))
	number("Fundb_large_moving_bytes", l.Bytes)
}

// tooManyChanges is the error for a transaction with too many changes.
func tooManyChanges(err error) error {
	text := "Transaction exceeds FoundationDB's 10 MB limit and was rolled back; see " + largeTransactions
	var e *store.TooLarge
	if errors.As(err, &e) {
		if text = "Transaction exceeds " + largeSize + " and was rolled back"; e.Memory {
			text = "Transaction needs more than the " + strconv.FormatInt(e.Limit, 10) + " bytes of memory that one may use on this server, and was rolled back"
		} else if e.Why != "" {
			text = "Transaction exceeds FoundationDB's 10 MB limit and was rolled back; it cannot be larger because " + e.Why
		}
	}
	return mysql.NewError(mysql.ER_TRANS_CACHE_FULL, text)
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
