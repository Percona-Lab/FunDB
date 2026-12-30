package sql

import (
	"errors"
	"log/slog"
	"time"

	"github.com/Percona-Lab/FunDB/internal/store"
)

const (
	tableCare    = 3 * time.Second
	snapshotCare = 10 * time.Second
)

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
	looked, warned := time.Now(), map[string]bool{}
	for {
		select {
		case <-done:
			return
		case <-t.C:
		}
		g.followCompat(db)
		if err := k.Look(); err != nil && !errors.Is(err, store.ErrSnapshotLost) {
			slog.Warn("cannot look after tables", "error", err)
		}
		if time.Since(looked) < snapshotCare {
			continue
		}
		looked = time.Now()
		if err := db.TrimPast(); err != nil {
			slog.Warn("cannot look after the history for long transactions", "error", err)
		}
		_, almost, err := db.CheckSnapshots()
		if err != nil {
			slog.Warn("cannot look after snapshots", "error", err)
		}
		for _, name := range almost {
			if !warned[name] {
				warned[name] = true
				slog.Warn("a snapshot has used up 80 % of its MAX_HISTORY; beyond that it is given up with its branches", "snapshot", name)
			}
		}
	}
}
