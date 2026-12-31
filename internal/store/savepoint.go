package store

import "github.com/Percona-Lab/FunDB/internal/fdb"

// Mark is a point in a transaction to which it can go back.
type Mark struct{ log, changes, written, weight int }

// Mark returns the current point of a transaction with several statements.
func (t *Txn) Mark() Mark { return Mark{len(t.log), len(t.changes), t.written, t.weight} }

// RollbackTo undoes what the transaction has written since m, by writing again
// what was there. Reads that are under way stay valid.
func (t *Txn) RollbackTo(m Mark) error {
	if len(t.log) == m.log {
		return nil
	}
	v, err := t.readVersion()
	if err != nil {
		return err
	}
	if _, err := t.Catalog(); err != nil {
		return err
	}
	before := map[string][]byte{}
	for _, w := range t.log[:m.log] {
		before[fdb.Text(w.key)] = w.val
	}
	tr, err := t.transaction(t.handle, v)
	if err != nil {
		return err
	}
	t.extend(tr)
	defer tr.Cancel()
	view := tr.Snapshot().Once()
	done := make(map[string]bool, len(t.log)-m.log)
	const ahead = 1000 // reads under way
	type old struct {
		key    string
		stored fdb.FutureByteSlice // nil if the transaction has written it before
	}
	var list []old
	undo := func() error {
		for _, o := range list {
			val := before[o.key]
			if o.stored != nil {
				if val, err = o.stored.Get(); err != nil {
					return err
				}
			}
			t.tr.Put(o.key, val)
		}
		list = list[:0]
		return nil
	}
	for _, w := range t.log[m.log:] {
		k := fdb.Text(w.key)
		if done[k] {
			continue
		}
		done[k] = true
		o := old{key: k}
		if _, own := before[k]; !own {
			o.stored = view.Get(w.key)
		}
		if list = append(list, o); len(list) == ahead {
			if err := undo(); err != nil {
				return err
			}
		}
	}
	if err := undo(); err != nil {
		return err
	}
	if t.split {
		if err := t.undoSnapshot(m); err != nil {
			return err
		}
	}
	t.tally(t.changes[m.changes:], -1)
	clear(t.log[m.log:]) // for their memory
	clear(t.changes[m.changes:])
	t.log, t.changes = t.log[:m.log], t.changes[:m.changes]
	t.written, t.weight = m.written, m.weight
	t.dirty = len(t.log) > 0
	return nil
}

// undoSnapshot makes reads that are not locking see the rows as they were at m.
func (t *Txn) undoSnapshot(m Mark) error {
	v, err := t.snap.GetReadVersion().Get()
	if err != nil {
		return err
	}
	tr, err := t.transaction(t.handle, v)
	if err != nil {
		return err
	}
	tr.SetOver(t.snap.Over())
	t.extend(tr)
	defer tr.Cancel()
	written := map[string][]byte{}
	for _, w := range t.log[:m.log] {
		written[fdb.Text(w.key)] = w.val
	}
	t.snapMu.Lock()
	defer t.snapMu.Unlock()
	done := map[string]bool{}
	for _, c := range t.changes[m.changes:] {
		if c.key == nil {
			continue // there was no snapshot yet
		}
		k := string(c.key)
		if done[k] {
			continue
		}
		done[k] = true
		b, own := written[k]
		if own {
			b, err = c.table.assembled(c.key, b, written)
		} else if b, err = tr.Snapshot().Get(c.key).Get(); err == nil {
			b, err = c.table.complete(tr.Snapshot(), c.key, b)
		}
		if err != nil {
			return err
		}
		var row Row
		if b != nil {
			if row, err = c.table.DecodeRow(c.key, b); err != nil {
				return err
			}
		}
		t.behind = append(t.behind, rowChange{table: c.table, key: c.key, row: row})
	}
	return nil
}

// Inner runs fn, which executes a statement of a function or trigger, while
// the statement that calls it has reads under way.
func (t *Txn) Inner(fn func() error) error {
	t.keep = true
	spans, using := t.spans, t.using
	t.spans, t.using = nil, nil
	err := fn()
	t.spans, t.using = append(spans, t.spans...), append(using, t.using...)
	return err
}

// Flush applies the batch and empties it, so that later reads of the statement
// see its changes. Whoever uses it has to undo them if the statement fails.
func (b *Batch) Flush() {
	b.tx.keep = true
	b.Apply()
	b.size, b.weight, b.overlay, b.ends, b.periods = 0, 0, map[string][]byte{}, nil, nil
}

// Renew moves the transaction to a newer read version for a new statement, as
// READ COMMITTED demands. It fails if what earlier statements have locked or
// relied on has changed.
func (t *Txn) Renew() error {
	if t.readAt == 0 && !t.plain && len(t.reads) == 0 && len(t.log) == 0 {
		return nil // nothing was read yet
	}
	t.plain = false
	if t.split {
		t.snap.Cancel()
		t.split, t.behind, t.snapCatalog = false, nil, nil
	}
	return t.Refresh()
}
