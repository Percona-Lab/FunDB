package store

import (
	"errors"
	"log/slog"
	"sync"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb"
	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"
)

// Locks on names (GET_LOCK) hold for all servers. Each is a key with its owner
// and the read version until which it is valid, as versions are the clock that
// all servers share: about a million pass in a second. The server that took a
// lock keeps extending it, so that the locks of one that is gone end.
const (
	nameLockVersions = 10_000_000
	nameLockRenewal  = 2 * time.Second
)

// NameOwner is who holds a lock on a name.
type NameOwner struct {
	Session    string // unique among all servers
	Connection uint64
}

// nameLocks has the locks that sessions of this server hold.
type nameLocks struct {
	sync.Mutex
	held     map[string]NameOwner
	waiting  map[string]string // the names that sessions wait for
	renewing bool
}

func (d *DB) nameHolder(t *Txn, name string) (NameOwner, error) {
	b, err := t.tr.Get(d.ks.name(name)).Get()
	if err != nil || b == nil {
		return NameOwner{}, err
	}
	now, err := t.tr.GetReadVersion().Get()
	if err != nil {
		return NameOwner{}, err
	}
	e, err := tuple.Unpack(b)
	if err != nil || len(e) != 3 {
		return NameOwner{}, errors.New("bad entry of a lock on a name")
	}
	session, _ := e[0].(string)
	connection, _ := e[1].(int64)
	if until, _ := e[2].(int64); until < now {
		return NameOwner{}, nil
	}
	return NameOwner{session, uint64(connection)}, nil
}

func (d *DB) holdName(t *Txn, name string, owner NameOwner) error {
	now, err := t.tr.GetReadVersion().Get()
	if err == nil {
		t.set(d.ks.name(name), tuple.Tuple{owner.Session, int64(owner.Connection), now + nameLockVersions}.Pack())
	}
	return err
}

// names runs fn, which can run several times, in a transaction of its own.
func (d *DB) names(fn func(*Txn) error) error {
	for {
		var fe fdb.Error
		if err := d.update(fn); !errors.As(err, &fe) || fe.Code != ErrCommitUnknownResult {
			return err
		}
	}
}

// LockName takes the lock on name unless another session has it, and returns
// who holds it now.
func (d *DB) LockName(name string, owner NameOwner) (holder NameOwner, err error) {
	err = d.names(func(t *Txn) error {
		if holder, err = d.nameHolder(t, name); err != nil || holder.Session != "" && holder != owner {
			return err
		}
		holder = owner
		return d.holdName(t, name, owner)
	})
	if err != nil || holder != owner {
		return holder, err
	}
	l := &d.nameLocks
	l.Lock()
	defer l.Unlock()
	if l.held == nil {
		l.held = map[string]NameOwner{}
	}
	l.held[name] = owner
	if !l.renewing {
		l.renewing = true
		go d.renewNames()
	}
	return owner, nil
}

// NameHolder returns who has the lock on name, if anyone.
func (d *DB) NameHolder(name string) (holder NameOwner, err error) {
	err = d.names(func(t *Txn) error {
		holder, err = d.nameHolder(t, name)
		return err
	})
	return holder, err
}

// HoldsName reports whether owner still has the lock on name, which it loses if
// the server cannot reach FoundationDB for long.
func (d *DB) HoldsName(name string, owner NameOwner) bool {
	d.nameLocks.Lock()
	defer d.nameLocks.Unlock()
	return d.nameLocks.held[name] == owner
}

// UnlockNames gives up locks of owner.
func (d *DB) UnlockNames(owner NameOwner, names ...string) error {
	l := &d.nameLocks
	l.Lock()
	for _, n := range names {
		if l.held[n] == owner {
			delete(l.held, n)
		}
	}
	l.Unlock()
	return d.names(func(t *Txn) error {
		for _, n := range names {
			holder, err := d.nameHolder(t, n)
			if err != nil {
				return err
			}
			if holder == owner {
				t.clear(d.ks.name(n))
			}
		}
		return nil
	})
}

// WaitForName notes that owner waits for name; false means that this is a
// deadlock among the sessions of this server. An empty name ends the wait.
func (d *DB) WaitForName(name string, owner NameOwner) bool {
	l := &d.nameLocks
	l.Lock()
	defer l.Unlock()
	if name == "" {
		delete(l.waiting, owner.Session)
		return true
	}
	seen := map[string]bool{}
	for next := name; next != "" && !seen[next]; {
		seen[next] = true
		holder := l.held[next].Session
		if holder == owner.Session {
			return false
		}
		next = l.waiting[holder]
	}
	if l.waiting == nil {
		l.waiting = map[string]string{}
	}
	l.waiting[owner.Session] = name
	return true
}

// renewNames extends the locks of this server until there are none.
func (d *DB) renewNames() {
	for {
		time.Sleep(nameLockRenewal)
		l := &d.nameLocks
		l.Lock()
		if len(l.held) == 0 {
			l.renewing = false
			l.Unlock()
			return
		}
		mine := map[string]NameOwner{}
		for n, o := range l.held {
			mine[n] = o
		}
		l.Unlock()
		var lost []string
		err := d.names(func(t *Txn) error {
			lost = nil
			for n, o := range mine {
				holder, err := d.nameHolder(t, n)
				if err != nil {
					return err
				}
				if holder != o {
					lost = append(lost, n)
				} else if err := d.holdName(t, n, o); err != nil {
					return err
				}
			}
			return nil
		})
		if err != nil {
			slog.Warn("locks on names were not extended", "error", err)
			continue
		}
		l.Lock()
		for _, n := range lost {
			if l.held[n] == mine[n] {
				delete(l.held, n)
				slog.Warn("a lock on a name was lost", "name", n)
			}
		}
		l.Unlock()
	}
}
