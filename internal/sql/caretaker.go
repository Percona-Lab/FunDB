package sql

import (
	"log/slog"
	"time"

	"github.com/Percona-Lab/FunDB/internal/store"
)

const tableCare = 3 * time.Second

// LookAfterTables completes or undoes what servers that are gone have been
// doing with tables, until done is closed.
func (g *Settings) LookAfterTables(db *store.DB, done <-chan struct{}) {
	s := NewSession(db, g) // describes for the binary log what is done
	defer s.Close()
	go func() {
		<-done
		s.Kill(true)
	}()
	k := store.NewCaretaker(s.db)
	t := time.NewTicker(tableCare)
	defer t.Stop()
	for {
		select {
		case <-done:
			return
		case <-t.C:
		}
		g.followCompat(db)
		if err := k.Look(); err != nil {
			slog.Warn("cannot look after tables", "error", err)
		}
	}
}
