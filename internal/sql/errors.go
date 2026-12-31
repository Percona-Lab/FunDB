package sql

import (
	"errors"
	"fmt"
	"regexp"
	"strings"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

func unsupported(what string) error {
	return mysql.NewError(mysql.ER_NOT_SUPPORTED_YET, "This version of FunDB doesn't yet support "+what)
}

// retryable reports whether an autocommit statement that failed with e may be
// run again. A commit with an unknown result may have taken effect, so running
// the statement again could apply it twice.
func retryable(e fdb.Error) bool {
	switch e.Code {
	case store.ErrNotCommitted, store.ErrTransactionTooOld, store.ErrFutureVersion, store.ErrProcessBehind:
		return true
	case store.ErrCommitUnknownResult, store.ErrTransactionTimedOut, store.ErrTransactionTooLarge,
		store.ErrKeyTooLarge, store.ErrValueTooLarge, store.ErrTransactionCancelled:
		return false
	}
	return true // fdb_transaction_on_error makes the final decision
}

// erLockNowait is ER_LOCK_NOWAIT, which the protocol library does not define.
const erLockNowait = 3572

var duplicateEntry = regexp.MustCompile(`(?s)^Duplicate entry '(.*)' for key '(?:([^']*)\.)?([^'.]*)'$`)

// shortEntry limits how much of a value a message about a duplicate shows to 64 bytes.
// MariaDB shows that there was more, and does not name the table.
func shortEntry(e *mysql.MyError, maria bool) error {
	m := duplicateEntry.FindStringSubmatch(e.Message)
	if m == nil {
		return e
	}
	cutAt := func(text string, n int) string {
		for n > 0 && !utf8.RuneStart(text[n]) {
			n--
		}
		return text[:n]
	}
	const most = 64
	entry, key := m[1], m[2]+"."+m[3]
	if maria {
		if entry, key = strings.ReplaceAll(entry, "\x00", `\0000`), m[3]; len(entry) > most {
			entry = cutAt(entry, most-3) + "..."
		}
	} else {
		if entry, _, _ = strings.Cut(entry, "\x00"); len(entry) > most {
			entry = cutAt(entry, most)
		}
		if m[2] == "" {
			key = m[3]
		}
	}
	return &mysql.MyError{Code: e.Code, State: e.State, Message: "Duplicate entry '" + entry + "' for key '" + key + "'"}
}

// toMySQL maps storage errors to the MySQL errors applications know.
func toMySQL(err error) error {
	var my *mysql.MyError
	if err == nil || errors.As(err, &my) {
		return err
	}
	var changed *store.RecordChanged
	if errors.As(err, &changed) {
		return mysql.NewError(mysql.ER_CHECKREAD, changed.Error())
	}
	var rows *store.DuplicateRowsError
	if errors.As(err, &rows) {
		return duplicateRows(rows)
	}
	if errors.Is(err, store.ErrLoadDisturbed) {
		return mysql.NewError(mysql.ER_TABLE_DEF_CHANGED, "Other sessions have written to the table while it was loaded; nothing has been stored. SET fundb_fast_load=OFF loads it together with them")
	}
	var dup *store.DuplicateKeyError
	if errors.As(err, &dup) {
		return mysql.NewError(mysql.ER_DUP_ENTRY, dup.Error())
	}
	var none *store.NoPartitionError
	if errors.As(err, &none) {
		return mysql.NewError(1526, none.Error())
	}
	switch {
	case errors.Is(err, store.ErrWrongPartition):
		return mysql.NewError(1863, "Found a row in wrong partition. ALTER TABLE ... REPAIR PARTITION ALL puts it in the right one")
	case errors.Is(err, store.ErrLockTimeout):
		return mysql.NewDefaultError(mysql.ER_LOCK_WAIT_TIMEOUT)
	case errors.Is(err, store.ErrSnapshotLost):
		return mysql.NewError(mysql.ER_UNKNOWN_ERROR, "The snapshot of this branch is gone, because its history had become larger than MAX_HISTORY. RESET BRANCH can give it a new one")
	case errors.Is(err, store.ErrDefinitionChanged):
		return mysql.NewDefaultError(mysql.ER_TABLE_DEF_CHANGED)
	case errors.Is(err, store.ErrOfBranch):
		return unsupported("this in a branch")
	case errors.Is(err, store.ErrInterrupted):
		return mysql.NewDefaultError(mysql.ER_QUERY_INTERRUPTED)
	case errors.Is(err, store.ErrLockNoWait):
		return mysql.NewError(erLockNowait, "Statement aborted because lock(s) could not be acquired immediately and NOWAIT is set.")
	}
	var fe fdb.Error
	if !errors.As(err, &fe) {
		return mysql.NewError(mysql.ER_UNKNOWN_ERROR, err.Error())
	}
	detail := fmt.Sprintf(" (FoundationDB error %d: %s)", fe.Code, fe.Error())
	switch fe.Code {
	case store.ErrNotCommitted:
		return mysql.NewDefaultError(mysql.ER_LOCK_DEADLOCK)
	case store.ErrTransactionTooOld:
		return tooOld(errors.Is(err, store.ErrHistoryLost))
	case store.ErrFutureVersion, store.ErrProcessBehind:
		return mysql.NewError(mysql.ER_LOCK_DEADLOCK, "Transaction rolled back; try restarting transaction"+detail)
	case store.ErrTransactionTimedOut:
		return mysql.NewError(mysql.ER_LOCK_WAIT_TIMEOUT, "Transaction timed out and was rolled back"+detail)
	case store.ErrCommitUnknownResult:
		return mysql.NewError(mysql.ER_ERROR_DURING_COMMIT,
			"Lost contact during COMMIT; the transaction may or may not have been applied"+detail)
	case store.ErrTransactionTooLarge:
		return tooManyChanges(err)
	case store.ErrValueTooLarge:
		return mysql.NewError(mysql.ER_TOO_BIG_ROWSIZE, "Row exceeds FoundationDB's 100 kB value limit")
	}
	return mysql.NewError(mysql.ER_UNKNOWN_ERROR, "Storage error"+detail)
}
