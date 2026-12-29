package sql

import (
	"crypto/rand"
	"math"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

const (
	erLockName     = 3057
	erLockDeadlock = 3058
	erLockNameLong = 4163
	nameLockPoll   = 50 * time.Millisecond
)

var (
	numberType  = typ{kind: store.Int, length: 10}
	bigUnsigned = typ{kind: store.Uint}
)

func nameLock(t typ, args []*expr, f func(*env, []store.Value) (store.Value, error)) *expr {
	e := applyIn(t, false, args, f)
	e.deps |= perRow // every call counts
	return e
}

// nameLockFunctions are GET_LOCK() and those that belong to it.
var nameLockFunctions = map[string]function{
	"get_lock": {2, 2, func(args []*expr) *expr {
		return nameLock(numberType, args, func(e *env, a []store.Value) (store.Value, error) {
			name, err := lockName(a[0])
			if err != nil {
				return store.Value{}, err
			}
			got, err := e.session.lockName(name, a[1])
			return boolean(got), err
		})
	}},
	"release_lock": {1, 1, func(args []*expr) *expr {
		return nameLock(numberType, args, func(e *env, a []store.Value) (store.Value, error) {
			name, err := lockName(a[0])
			if err != nil {
				return store.Value{}, err
			}
			s := e.session
			if s.lockedNames[name] > 0 && s.db.HoldsName(name, s.nameOwner()) {
				if s.lockedNames[name]--; s.lockedNames[name] > 0 {
					return store.IntValue(1), nil
				}
				delete(s.lockedNames, name)
				return store.IntValue(1), toMySQL(s.db.UnlockNames(s.nameOwner(), name))
			}
			delete(s.lockedNames, name)
			holder, err := s.db.NameHolder(name)
			if err != nil || holder.Session == "" {
				return store.Value{}, toMySQL(err)
			}
			return store.IntValue(0), nil
		})
	}},
	"release_all_locks": {0, 0, func(args []*expr) *expr {
		t := bigUnsigned
		t.notNull = true
		return nameLock(t, args, func(e *env, _ []store.Value) (store.Value, error) {
			n, err := e.session.unlockNames()
			return store.UintValue(n), toMySQL(err)
		})
	}},
	"is_free_lock": {1, 1, func(args []*expr) *expr {
		return nameLock(numberType, args, func(e *env, a []store.Value) (store.Value, error) {
			holder, err := nameHolder(e, a[0])
			return boolean(holder.Session == ""), err
		})
	}},
	"is_used_lock": {1, 1, func(args []*expr) *expr {
		return nameLock(bigUnsigned, args, func(e *env, a []store.Value) (store.Value, error) {
			holder, err := nameHolder(e, a[0])
			if err != nil || holder.Session == "" {
				return store.Value{}, err
			}
			return store.UintValue(holder.Connection), nil
		})
	}},
}

func lockName(v store.Value) (string, error) {
	name := v.String()
	if v.IsNull() {
		name = "NULL"
	}
	if v.IsNull() || name == "" || !utf8.ValidString(name) {
		return "", mysql.NewError(erLockName, "Incorrect user-level lock name '"+name+"'. The name is empty, NULL, or can not be expressed in the current character-set.")
	}
	if utf8.RuneCountInString(name) > 64 {
		return "", mysql.NewError(erLockNameLong, "User-level lock name '"+name+"' should not exceed 64 characters.")
	}
	return strings.ToLower(name), nil
}

func nameHolder(e *env, v store.Value) (store.NameOwner, error) {
	name, err := lockName(v)
	if err != nil {
		return store.NameOwner{}, err
	}
	holder, err := e.session.db.NameHolder(name)
	return holder, toMySQL(err)
}

func (s *Session) nameOwner() store.NameOwner {
	if s.owner.Session == "" {
		s.owner = store.NameOwner{Session: rand.Text(), Connection: uint64(s.conn.ConnectionID())}
	}
	return s.owner
}

// lockName is GET_LOCK(name, timeout).
func (s *Session) lockName(name string, timeout store.Value) (bool, error) {
	me := s.nameOwner()
	if s.lockedNames[name] > 0 && s.db.HoldsName(name, me) {
		s.lockedNames[name]++
		return true, nil
	}
	delete(s.lockedNames, name)
	wait := time.Duration(math.MaxInt64)
	if t := timeout.Float(); t >= 0 && t < 1e9 {
		wait = time.Duration(math.Round(t)) * time.Second
	}
	stop := time.Now().Add(wait)
	if wait == math.MaxInt64 {
		stop = time.Now().AddDate(100, 0, 0)
	}
	defer s.db.WaitForName("", me)
	i := s.interrupt.Load()
	for {
		holder, err := s.db.LockName(name, me)
		if err != nil {
			return false, toMySQL(err)
		}
		if holder == me {
			if s.lockedNames == nil {
				s.lockedNames = map[string]int{}
			}
			s.lockedNames[name] = 1
			return true, nil
		}
		left := time.Until(stop)
		if left <= 0 {
			return false, nil
		}
		if !s.db.WaitForName(name, me) {
			return false, mysql.NewError(erLockDeadlock, "Deadlock found when trying to get user-level lock; try rolling back transaction/releasing locks and restarting lock acquisition.")
		}
		select {
		case <-time.After(min(left, nameLockPoll)):
		case <-i.done:
			return false, i.reason
		}
	}
}

// unlockNames gives up all locks and returns how often they were taken.
func (s *Session) unlockNames() (n uint64, err error) {
	if len(s.lockedNames) == 0 {
		return 0, nil
	}
	var held []string
	for name, times := range s.lockedNames {
		if held = append(held, name); s.db.HoldsName(name, s.nameOwner()) {
			n += uint64(times)
		}
	}
	s.lockedNames = nil
	return n, s.db.UnlockNames(s.nameOwner(), held...)
}
