package store

import (
	"bytes"
	"crypto/rand"
	"errors"
	"log/slog"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb"
)

// Servers that rewrite a table or build an index give a sign of life with every
// step. Every server has a Caretaker that looks for jobs without one for
// jobSilence, by its own clock. It completes indexes and undoes rewrites, of which
// it does not know how to convert the rows.
const jobSilence = 15 * time.Second

// Caretaker looks after what servers that are gone have left undone.
type Caretaker struct {
	db      *DB
	seen    map[jobID]*jobSign
	working map[jobID]bool
	done    chan jobID
}

// jobID names an index that is being built or, if index is 0, a rewrite.
type jobID struct{ table, index int64 }

type jobSign struct {
	value []byte
	at    time.Time
}

// NewCaretaker returns a Caretaker whose DDL statements are logged by d.
func NewCaretaker(d *DB) *Caretaker {
	return &Caretaker{db: d, seen: map[jobID]*jobSign{}, working: map[jobID]bool{}, done: make(chan jobID, 100)}
}

func (k keyspace) indexBeat(table, index int64) fdb.Key { return k.key("w", table, "i", index) }

const jobToken = 16

// newBeat is the sign of life of building an index, which has got to key next.
func newBeat(next fdb.Key) []byte {
	b := make([]byte, jobToken, jobToken+len(next))
	rand.Read(b)
	return append(b, next...)
}

// Look is to be called every few seconds.
func (k *Caretaker) Look() error {
	for more := true; more; {
		select {
		case id := <-k.done:
			delete(k.working, id)
		default:
			more = false
		}
	}
	type job struct {
		id    jobID
		tab   *Table
		index *Index
		key   fdb.Key
		read  fdb.FutureByteSlice
		value []byte
	}
	var jobs []*job
	err := k.db.update(func(t *Txn) error {
		jobs = nil
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		for _, s := range c.Schemas {
			for _, tab := range s.Tables {
				if tab.Rewrite != nil {
					jobs = append(jobs, &job{id: jobID{tab.ID, 0}, tab: tab, key: k.db.ks.jobPart(tab.Rewrite.ID, "b", nil)})
				}
				for _, ix := range tab.Indexes {
					if ix.State == IndexBuilding {
						jobs = append(jobs, &job{id: jobID{tab.ID, ix.ID}, tab: tab, index: ix, key: k.db.ks.indexBeat(tab.ID, ix.ID)})
					}
				}
			}
		}
		for _, j := range jobs {
			j.read = t.tr.Snapshot().Get(j.key)
		}
		for _, j := range jobs {
			if j.value, err = j.read.Get(); err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		clear(k.seen) // nobody could give a sign either
		return err
	}
	seen := map[jobID]*jobSign{}
	for _, j := range jobs {
		s := k.seen[j.id]
		if s == nil || !bytes.Equal(s.value, j.value) {
			s = &jobSign{j.value, time.Now()}
		}
		seen[j.id] = s
		if time.Since(s.at) < jobSilence || k.working[j.id] {
			continue
		}
		if j.index == nil {
			slog.Warn("undoing the ALTER TABLE of a server that is gone", "schema", j.tab.Schema, "table", j.tab.Name)
			if err := k.db.abandon(j.tab.ID, j.tab.Rewrite.ID); err != nil {
				return err
			}
			continue
		}
		var next fdb.Key
		if len(j.value) > jobToken {
			next = j.value[jobToken:]
		}
		// Only one server gets to go on.
		mine, claimed := newBeat(next), false
		if err := k.db.update(func(t *Txn) error {
			now, err := t.tr.Get(j.key).Get()
			if claimed = bytes.Equal(now, j.value); err == nil && claimed {
				t.set(j.key, mine)
			}
			return err
		}); err != nil {
			return err
		}
		if !claimed {
			continue
		}
		k.working[j.id] = true
		slog.Info("building the index of a server that is gone", "schema", j.tab.Schema, "table", j.tab.Name, "index", j.index.Name)
		go func() {
			err := k.db.buildIndex(j.tab.Schema, j.tab.Name, j.tab.ID, j.index, next)
			if err != nil && !errors.Is(err, ErrTableChanged) {
				slog.Warn("the index could not be built", "schema", j.tab.Schema, "table", j.tab.Name, "index", j.index.Name, "error", err)
			}
			k.done <- j.id
		}()
	}
	k.seen = seen
	return nil
}
