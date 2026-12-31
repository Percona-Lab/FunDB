package store

import (
	"cmp"
	"encoding/json"
	"strconv"
	"strings"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// A channel can begin with a copy of what the source has, see sql/copier.go. How far that
// is, is in FoundationDB as well, so that another server can go on with it: one record for
// the copy and one for each table.

// ReplicaCopy is the state of such a copy.
type ReplicaCopy struct {
	Phase   CopyPhase `json:"phase"`
	Threads int       `json:"threads,omitempty"` // that read at most, 0 for no limit
	Round   int       `json:"round,omitempty"`
	// Until is where the binary log ended after the last round of copying. What it has up to
	// there may be in the copy already.
	Until LogPlace `json:"until,omitzero"`
	// First is Until of the first round. A table that is new there and that no round has
	// copied yet was missed.
	First LogPlace `json:"first,omitzero"`
	Rows  int64    `json:"rows,omitempty"`
	// Skipped are objects that cannot be created here.
	Skipped []string `json:"skipped,omitempty"`
}

// CopyPhase is what a copy does next.
type CopyPhase string

// The phases follow one another. After CopyReplays, CopyReads may be necessary again.
const (
	CopyNone    CopyPhase = ""
	CopyWanted  CopyPhase = "wanted"
	CopyReads   CopyPhase = "copying"
	CopyReplays CopyPhase = "replaying"
	CopyDone    CopyPhase = "done"
)

// Active tells whether there is something left to do.
func (c *ReplicaCopy) Active() bool { return c.Phase != CopyNone && c.Phase != CopyDone }

// LogPlace is a position in the binary log.
type LogPlace struct {
	File string `json:"file,omitempty"`
	Pos  uint32 `json:"pos,omitempty"`
}

// Compare tells which of two positions comes first.
func (p LogPlace) Compare(q LogPlace) int {
	number := func(file string) int {
		n, _ := strconv.Atoi(file[strings.LastIndexByte(file, '.')+1:])
		return n
	}
	return cmp.Or(cmp.Compare(number(p.File), number(q.File)), cmp.Compare(p.Pos, q.Pos))
}

// CopiedTable is a table of the source. The one without a name stands for everything that is
// not a table.
type CopiedTable struct {
	Schema string `json:"-"`
	Name   string `json:"-"`
	Done   bool   `json:"done,omitempty"`
	// Again tells that its definition has changed since, so that it has to be copied again.
	Again bool `json:"again,omitempty"`
	// At is where the binary log was when it was read, if all of it was read at once.
	At LogPlace `json:"at,omitzero"`
	// Until is that of the round that has copied it.
	Until LogPlace `json:"until,omitzero"`
	Rows  int64    `json:"rows,omitempty"`
	// Objects are the statements that remove what was created, for the one without a name.
	Objects []string `json:"objects,omitempty"`
}

func (k keyspace) copyOf(channel, schema, table string) []byte {
	return k.key("x", "c", channel, copyPart, schema, table)
}

// PutCopy stores the state of a channel's copy.
func (t *Txn) PutCopy(channel string, c *ReplicaCopy) error {
	return t.putPart(&Channel{Name: channel, Copy: *c}, copyPart)
}

// PutCopied stores what is known about a table.
func (t *Txn) PutCopied(channel string, c *CopiedTable) error {
	b, err := json.Marshal(c)
	if err == nil {
		t.set(t.db.ks.copyOf(channel, c.Schema, c.Name), b)
	}
	return err
}

// DropCopied removes that.
func (t *Txn) DropCopied(channel string, c *CopiedTable) {
	t.clear(t.db.ks.copyOf(channel, c.Schema, c.Name))
}

// ForgetCopied removes it for all tables.
func (t *Txn) ForgetCopied(channel string) {
	t.clearRange(prefixRange(t.db.ks.key("x", "c", channel, copyPart)))
}

// CopyOf returns the state of a channel's copy.
func (d *DB) CopyOf(channel string) (c ReplicaCopy, tables []*CopiedTable, err error) {
	prefix := d.ks.key("x", "c", channel, copyPart)
	err = d.update(func(t *Txn) error {
		x := &Channel{Name: channel}
		if _, err := t.readPart(x, copyPart); err != nil {
			return err
		}
		c, tables = x.Copy, nil
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(prefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			k, err := tuple.Unpack(kv.Key[len(prefix):])
			if err != nil {
				return err
			}
			if len(k) < 2 {
				continue
			}
			t := &CopiedTable{Schema: k[0].(string), Name: k[1].(string)}
			if err := json.Unmarshal(kv.Value, t); err != nil {
				return err
			}
			tables = append(tables, t)
		}
		return nil
	})
	return c, tables, err
}
