package sql

import (
	"slices"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// gtidSet parses a set of MySQL's global transaction identifiers.
func gtidSet(text string) (*mysql.MysqlGTIDSet, error) {
	parts := strings.FieldsFunc(text, func(r rune) bool { return r == ',' || r == '\n' || r == ' ' })
	s, err := mysql.ParseMysqlGTIDSet(strings.Join(parts, ","))
	if err != nil {
		return nil, mysql.NewError(1772, "Malformed GTID set specification '"+printable(text)+"'.")
	}
	return s.(*mysql.MysqlGTIDSet), nil
}

// subtractGTIDs returns what is in a and not in b.
func subtractGTIDs(a, b *mysql.MysqlGTIDSet) *mysql.MysqlGTIDSet {
	left := mysql.NewMysqlGTIDSet()
	for id, tags := range *a {
		for tag, intervals := range tags {
			var rest mysql.IntervalSlice
			for _, i := range intervals {
				for _, o := range (*b)[id][tag] {
					if o.Stop <= i.Start || o.Start >= i.Stop {
						continue
					}
					if o.Start > i.Start {
						rest = append(rest, mysql.Interval{Start: i.Start, Stop: o.Start})
					}
					i.Start = o.Stop
					if i.Start >= i.Stop {
						break
					}
				}
				if i.Start < i.Stop {
					rest = append(rest, i)
				}
			}
			if len(rest) > 0 {
				if left[id] == nil {
					left[id] = map[mysql.Tag]mysql.IntervalSlice{}
				}
				left[id][tag] = rest
			}
		}
	}
	return &left
}

var gtidFunctions = map[string]function{
	"gtid_subset": {2, 2, func(args []*expr) *expr {
		return predicate(args, false, func(a []store.Value) (store.Value, error) {
			sub, err := gtidSet(a[0].String())
			if err != nil {
				return store.Value{}, err
			}
			set, err := gtidSet(a[1].String())
			if err != nil {
				return store.Value{}, err
			}
			return boolean(set.Contain(sub)), nil
		})
	}},
	"gtid_subtract": {2, 2, func(args []*expr) *expr {
		t := textOf(args)
		t.length = args[0].chars()
		return apply(t, true, args, func(a []store.Value) (store.Value, error) {
			from, err := gtidSet(a[0].String())
			if err != nil {
				return store.Value{}, err
			}
			what, err := gtidSet(a[1].String())
			if err != nil {
				return store.Value{}, err
			}
			return store.StringValue(strings.ReplaceAll(subtractGTIDs(from, what).String(), ",", ",\n")), nil
		})
	}},
	// It lets a client that has written to the source read that from FunDB.
	"wait_for_executed_gtid_set": {1, 2, func(args []*expr) *expr {
		return nameLock(intType, args, func(e *env, a []store.Value) (store.Value, error) {
			if slices.ContainsFunc(a, store.Value.IsNull) {
				return store.Value{}, nil
			}
			want, err := gtidSet(a[0].String())
			if err != nil {
				return store.Value{}, err
			}
			var deadline <-chan time.Time
			if len(a) > 1 {
				f := a[1].Float()
				if f < 0 {
					return store.Value{}, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "WAIT_FOR_EXECUTED_GTID_SET.")
				}
				if f > 0 {
					deadline = time.After(time.Duration(min(f, 1e9) * float64(time.Second)))
				}
			}
			i := e.session.interrupt.Load()
			for {
				text, err := e.session.executedGTIDs()
				if err != nil {
					return store.Value{}, err
				}
				if have, err := gtidSet(text); err != nil || have.Contain(want) {
					return store.IntValue(0), err
				}
				select {
				case <-time.After(20 * time.Millisecond):
				case <-deadline:
					return store.IntValue(1), nil
				case <-i.done:
					return store.Value{}, mysql.NewDefaultError(mysql.ER_QUERY_INTERRUPTED)
				}
			}
		})
	}},
}
