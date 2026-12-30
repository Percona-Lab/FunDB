package store

import (
	"github.com/Percona-Lab/FunDB/internal/fdb"
	"slices"
	"strings"
)

// Compat is the database whose behaviour an instance has where they differ. It
// is a setting of the whole keyspace and part of the catalog. The names are
// stored.
type Compat uint8

const (
	MySQL97 Compat = iota // the default
	MySQL80
	MariaDB
)

var compatNames = []string{"mysql9.7", "mysql8.0", "mariadb"}

func (c Compat) String() string { return compatNames[c] }

// CompatNamed finds a mode by its name.
func CompatNamed(name string) (Compat, bool) {
	i := slices.Index(compatNames, strings.ToLower(name))
	return Compat(max(i, 0)), i >= 0
}

// CompatNames lists the modes.
func CompatNames() []string { return compatNames }

func (k keyspace) compat() fdb.Key { return k.key("o", "c") }

func decodeCompat(b []byte) Compat {
	c, _ := CompatNamed(string(b)) // without a value it is the default
	return c
}

// Compat returns the mode of the instance.
func (d *DB) Compat() (Compat, error) {
	c, err := d.Current()
	if err != nil {
		return 0, err
	}
	return c.Compat, nil
}

// SetCompat changes the mode. Data stays as it is.
func (d *DB) SetCompat(m Compat) error {
	return d.quiet().ddl(func(t *Txn, c *Catalog) error {
		if c.Compat != m {
			t.set(d.ks.compat(), []byte(m.String()))
		}
		return nil
	})
}

// TenantCompats returns the modes of tenants by their id.
func (d *DB) TenantCompats(list []*Tenant) (out map[int64]Compat, err error) {
	var branches []*Tenant
	list = slices.Clone(list)
	list = slices.DeleteFunc(list, func(x *Tenant) bool {
		if x.Branch != nil && x.State != TenantDropping {
			branches = append(branches, x)
		}
		return x.Branch != nil
	})
	defer func() {
		for _, x := range branches {
			if c, e := d.Tenant(x).Compat(); e == nil {
				out[x.ID] = c
			}
		}
	}()
	err = d.update(func(t *Txn) error {
		out = map[int64]Compat{}
		get := make([]func() ([]byte, error), len(list))
		for i, x := range list {
			get[i] = t.tr.Snapshot().Get(d.ks.ofTenant(x.ID).key("o", "c")).Get
		}
		for i, x := range list {
			b, err := get[i]()
			if err != nil {
				return err
			}
			out[x.ID] = decodeCompat(b)
		}
		return nil
	})
	return out, err
}
