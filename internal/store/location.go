package store

import (
	"encoding/json"
	"errors"
	"strings"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Location is a place in storage with the protocol of S3, which CREATE SERVER makes:
//
//	(ks, "s", name in lower case)    Location (JSON)
//
// Snapshots, branches and the binary log do not have locations.
type Location struct {
	Name   string `json:"name"`
	Host   string `json:"host,omitempty"` // a URL, "" for Amazon
	Port   int    `json:"port,omitempty"`
	Region string `json:"region,omitempty"`
	// Database is the bucket and what all names there begin with, "" for a bucket with the
	// name of the location.
	Database string `json:"database,omitempty"`
	User     string `json:"user,omitempty"` // access key, "" for the credentials of the server
	// Password is the secret key and Token what belongs to temporary ones. They are sealed
	// if there is a key, see sql/replicator.go.
	Password  string `json:"password,omitempty"`
	Token     string `json:"token,omitempty"`
	PathStyle *bool  `json:"path_style,omitempty"` // nil for what is usual for the host
	Owner     string `json:"owner,omitempty"`
}

var (
	// ErrLocationExists and ErrNoLocation are errors of ChangeLocation.
	ErrLocationExists = errors.New("location exists")
	ErrNoLocation     = errors.New("no such location")
)

func (k keyspace) locations() fdb.Key           { return k.key("s") }
func (k keyspace) location(name string) fdb.Key { return k.key("s", strings.ToLower(name)) }

// Locations returns all, ordered by name.
func (d *DB) Locations() (list []*Location, err error) {
	err = d.update(func(t *Txn) error {
		list = nil
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(d.ks.locations()), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		for _, kv := range kvs {
			x := &Location{}
			if err := json.Unmarshal(kv.Value, x); err != nil {
				return err
			}
			list = append(list, x)
		}
		return err
	})
	return list, err
}

// Location returns the one with this name.
func (d *DB) Location(name string) (x *Location, err error) {
	err = d.update(func(t *Txn) error {
		b, err := t.tr.Get(d.ks.location(name)).Get()
		if err != nil {
			return err
		}
		if b == nil {
			return ErrNoLocation
		}
		x = &Location{}
		return json.Unmarshal(b, x)
	})
	return x, err
}

// ChangeLocation stores what fn returns, or removes the location if that is nil. fn gets
// nil if there is none.
func (d *DB) ChangeLocation(name string, fn func(*Location) (*Location, error)) error {
	return d.update(func(t *Txn) error {
		key := d.ks.location(name)
		b, err := t.tr.Get(key).Get()
		if err != nil {
			return err
		}
		var x *Location
		if b != nil {
			x = &Location{}
			if err := json.Unmarshal(b, x); err != nil {
				return err
			}
		}
		if x, err = fn(x); err != nil {
			return err
		}
		if x == nil {
			t.clear(key)
			return nil
		}
		if b, err = json.Marshal(x); err == nil {
			t.set(key, b)
		}
		return err
	})
}
