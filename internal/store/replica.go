package store

import (
	"cmp"
	"encoding/json"
	"errors"
	"hash/crc32"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"
	"github.com/google/uuid"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Replicating from a MySQL server is the job of one FunDB server at a time, but
// all it knows is in FoundationDB, so that any other one can go on with it:
//
//	config    what CHANGE REPLICATION SOURCE and START REPLICA have set
//	claim     which server does it. Every transaction that applies something
//	          reads it, so a server that was replaced without noticing cannot
//	          change anything any more
//	position  how far it is, written along with what was applied
//	status    what the server reports every second. If that ends, others claim
//	          the work
//	beat      when that was, as a version of FoundationDB, for monitoring
//	copy      how far the copy of the source's data is, if there is one

// ReplicaSource is where a channel replicates from.
type ReplicaSource struct {
	Host      string  `json:"host"`
	Port      int     `json:"port"`
	User      string  `json:"user,omitempty"`
	Password  string  `json:"password,omitempty"` // sealed if there is a key, see sql/replica.go
	Auto      bool    `json:"auto,omitempty"`     // SOURCE_AUTO_POSITION
	SSL       bool    `json:"ssl,omitempty"`
	SSLVerify bool    `json:"ssl_verify,omitempty"`
	SSLCA     string  `json:"ssl_ca,omitempty"`
	SSLCert   string  `json:"ssl_cert,omitempty"`
	SSLKey    string  `json:"ssl_key,omitempty"`
	Retry     int     `json:"retry,omitempty"`     // SOURCE_CONNECT_RETRY, seconds
	Heartbeat float64 `json:"heartbeat,omitempty"` // seconds
	Delay     int     `json:"delay,omitempty"`     // SOURCE_DELAY, seconds
	// Filters are the REPLICATE_... filters by their names.
	Filters map[string][]string `json:"filters,omitempty"`
	Running bool                `json:"running,omitempty"`
	// Version changes whenever anything of this does.
	Version int64 `json:"version"`
}

// ReplicaPosition is how far a channel has come.
type ReplicaPosition struct {
	GTIDs string `json:"gtids,omitempty"` // all that were applied
	File  string `json:"file,omitempty"`
	Pos   uint32 `json:"pos,omitempty"`
	// Rows tells how many row changes of the next transaction have been applied
	// already, because it was too large for one of FoundationDB.
	Rows int `json:"rows,omitempty"`
	// Pending tells that the next one is a DDL statement that was started. It
	// may have been executed.
	Pending bool   `json:"pending,omitempty"`
	Error   string `json:"error,omitempty"` // that stopped the channel
	Code    uint16 `json:"code,omitempty"`
	Failed  int64  `json:"failed,omitempty"` // when, in seconds
	Skip    int    `json:"skip,omitempty"`   // sql_replica_skip_counter
	// Applied counts the changes of this record, so that a server can tell
	// whether a commit took place whose outcome it does not know.
	Applied int64 `json:"applied"`
	// Transactions and Changes count the transactions of the source that are done, also
	// those that filters leave out, and the changed rows that were applied, ever since
	// the channel exists.
	Transactions int64 `json:"transactions,omitempty"`
	Changes      int64 `json:"changes,omitempty"`
}

// ReplicaClaim tells which server works on a channel.
type ReplicaClaim struct {
	Server string `json:"server"` // unique name of a server process, "" if nobody
	Epoch  int64  `json:"epoch"`
}

// ReplicaStatus is what that server says every second.
type ReplicaStatus struct {
	Beat      int64  `json:"beat"`
	Epoch     int64  `json:"epoch"`
	Server    string `json:"server"` // host name and address
	Connected bool   `json:"connected,omitempty"`
	State     string `json:"state,omitempty"`
	Error     string `json:"error,omitempty"` // of the connection
	Code      uint16 `json:"code,omitempty"`
	ErrorAt   int64  `json:"error_at,omitempty"`
	Behind    int64  `json:"behind"` // seconds, or -1
	Received  string `json:"received,omitempty"`
	File      string `json:"file,omitempty"`
	Pos       uint32 `json:"pos,omitempty"`
	SourceID  uint32 `json:"source_id,omitempty"`
	SourceUUD string `json:"source_uuid,omitempty"`
	Applied   int64  `json:"applied,omitempty"` // transactions since it began
	// Lag is Behind in milliseconds. AsOf is the time, in milliseconds since 1970, up to
	// which FunDB has everything of the source, 0 if that has never been known. It stays
	// as it is while nobody replicates. Connects and Failures count connections to the
	// source and errors of them. The next server goes on with these three.
	Lag      int64 `json:"lag,omitempty"`
	AsOf     int64 `json:"as_of,omitempty"`
	Connects int64 `json:"connects,omitempty"`
	Failures int64 `json:"failures,omitempty"`
}

// Channel is everything that is known about one replication channel.
type Channel struct {
	Name     string
	Source   ReplicaSource
	Position ReplicaPosition
	Claim    ReplicaClaim
	Status   ReplicaStatus
	Copy     ReplicaCopy
}

// ErrNotClaimed tells that another server has taken over a channel.
var ErrNotClaimed = errors.New("another server has taken over the replication channel")

func (k keyspace) replication() []byte                  { return k.key("x") }
func (k keyspace) channel(name string, part int) []byte { return k.key("x", "c", name, part) }

// executed are the GTIDs that were set with gtid_purged or skipped with gtid_next.
func (k keyspace) executed() fdb.Key { return k.key("x", "g") }

func (c *Channel) part(i int) any {
	return [...]any{&c.Source, &c.Position, &c.Claim, &c.Status, nil, &c.Copy}[i]
}

// The parts of a channel.
const (
	sourcePart = iota
	positionPart
	claimPart
	statusPart
	beatPart // the versionstamp of the last report, which needs no clocks that agree
	copyPart // and, with the name of a table after it, how far that is
)

// Replication returns all channels and the GTIDs that no channel has.
func (t *Txn) Replication() (list []*Channel, gtids string, err error) {
	prefix := t.db.ks.replication()
	kvs, err := t.tr.Snapshot().GetRange(prefixRange(prefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
	if err != nil {
		return nil, "", err
	}
	for _, kv := range kvs {
		k, err := tuple.Unpack(kv.Key[len(prefix):])
		if err != nil {
			return nil, "", err
		}
		if k[0] == "g" {
			gtids = string(kv.Value)
			continue
		}
		if k[0] != "c" {
			continue
		}
		name, part := k[1].(string), int(k[2].(int64))
		if len(list) == 0 || list[len(list)-1].Name != name {
			list = append(list, &Channel{Name: name})
		}
		if part == beatPart || part > copyPart || len(k) > 3 {
			continue
		}
		if err := json.Unmarshal(kv.Value, list[len(list)-1].part(part)); err != nil {
			return nil, "", err
		}
	}
	return list, gtids, nil
}

// Replication is that of Txn, in a transaction of its own.
func (d *DB) Replication() (list []*Channel, gtids string, err error) {
	err = d.update(func(t *Txn) error {
		list, gtids, err = t.Replication()
		return err
	})
	return list, gtids, err
}

func (t *Txn) putPart(c *Channel, part int) error {
	b, err := json.Marshal(c.part(part))
	if err == nil {
		t.set(t.db.ks.channel(c.Name, part), b)
	}
	return err
}

func (t *Txn) readPart(c *Channel, part int) (found bool, err error) {
	b, err := t.tr.Get(fdb.Key(t.db.ks.channel(c.Name, part))).Get()
	if err != nil || b == nil {
		return false, err
	}
	return true, json.Unmarshal(b, c.part(part))
}

// ChangeChannel changes a channel's source, position and copy. fn gets nil if there is
// no such channel, and returns what is to be there, or nil. gtids are those that
// belong to no channel.
func (d *DB) ChangeChannel(name string, fn func(c *Channel, gtids *string) (*Channel, error)) error {
	return d.update(func(t *Txn) error {
		c := &Channel{Name: name}
		found, err := t.readPart(c, sourcePart)
		if err != nil {
			return err
		}
		if _, err := t.readPart(c, positionPart); err != nil {
			return err
		}
		if _, err := t.readPart(c, claimPart); err != nil {
			return err
		}
		if _, err := t.readPart(c, copyPart); err != nil {
			return err
		}
		stored, err := t.tr.Get(d.ks.executed()).Get()
		if err != nil {
			return err
		}
		version, gtids, copied := c.Source.Version, string(stored), c.Copy.Phase
		if !found {
			c = nil
		}
		if c, err = fn(c, &gtids); err != nil {
			return err
		}
		if gtids != string(stored) {
			t.set(d.ks.executed(), []byte(gtids))
		}
		if c == nil {
			t.clearRange(prefixRange(t.db.ks.key("x", "c", name)))
			return nil
		}
		c.Source.Version = version + 1
		if err := t.putPart(c, sourcePart); err != nil {
			return err
		}
		if c.Copy.Phase != copied { // a new one, or none
			t.ForgetCopied(name)
		}
		if copied != CopyNone || c.Copy.Phase != CopyNone {
			if err := t.putPart(c, copyPart); err != nil {
				return err
			}
		}
		return t.putPart(c, positionPart)
	})
}

// Claim makes server the one that works on a channel, provided that nobody else
// has claimed it since c was read. It also serves to give a channel up.
func (d *DB) Claim(c *Channel, server string) (ReplicaClaim, error) {
	var next ReplicaClaim
	err := d.update(func(t *Txn) error {
		now := &Channel{Name: c.Name}
		if found, err := t.readPart(now, sourcePart); err != nil || !found {
			return errors.Join(err, ErrNotClaimed)
		}
		if _, err := t.readPart(now, claimPart); err != nil {
			return err
		}
		if now.Claim != c.Claim {
			return ErrNotClaimed
		}
		now.Claim = ReplicaClaim{Server: server, Epoch: c.Claim.Epoch + 1}
		next = now.Claim
		return t.putPart(now, claimPart)
	})
	return next, err
}

// HoldClaim fails unless c still belongs to the server that claimed it, and lets
// the transaction fail if that changes before it commits.
func (t *Txn) HoldClaim(c *Channel) error {
	now := &Channel{Name: c.Name}
	if _, err := t.readPart(now, claimPart); err != nil {
		return err
	}
	if now.Claim != c.Claim {
		return ErrNotClaimed
	}
	return nil
}

// Report stores the status of a channel.
func (d *DB) Report(c *Channel) error {
	return d.update(func(t *Txn) error {
		if err := t.HoldClaim(c); err != nil {
			return err
		}
		t.tr.SetVersionstampedValue(fdb.Key(d.ks.channel(c.Name, beatPart)), make([]byte, 14))
		return t.putPart(c, statusPart)
	})
}

// Advance stores a new position of a channel along with what the transaction
// has applied to get there.
func (t *Txn) Advance(c *Channel, to ReplicaPosition) error {
	next := *c
	next.Position = to
	return t.putPart(&next, positionPart)
}

// PositionOf reads the position of a channel.
func (d *DB) PositionOf(c *Channel) (p ReplicaPosition, err error) {
	err = d.update(func(t *Txn) error {
		if err := t.HoldClaim(c); err != nil {
			return err
		}
		now := &Channel{Name: c.Name}
		_, err := t.readPart(now, positionPart)
		p = now.Position
		return err
	})
	return p, err
}

// Update runs fn in a transaction that is retried as needed.
func (d *DB) Update(fn func(*Txn) error) error { return d.update(fn) }

// Identity returns what tells this keyspace from others in replication, as
// server_uuid and server_id. All servers of a keyspace have the same.
func (d *DB) Identity() (id string, number uint32, err error) {
	x := d.identity.Load()
	if x == nil {
		key := d.ks.key("m", "uuid")
		err = d.update(func(t *Txn) error {
			b, err := t.tr.Get(key).Get()
			if err != nil {
				return err
			}
			if id = string(b); b == nil {
				id = uuid.NewString()
				t.set(key, []byte(id))
			}
			return nil
		})
		if err != nil {
			return "", 0, err
		}
		x = &identity{id, crc32.ChecksumIEEE([]byte(id))>>1 | 1<<30} // unlike the small ones that people choose
		d.identity.Store(x)
	}
	s, err := d.Binlog()
	return cmp.Or(s.UUID, x.uuid), x.number, err
}

type identity struct {
	uuid   string
	number uint32
}

// AddExecuted changes the GTIDs that belong to no channel.
func (d *DB) AddExecuted(fn func(string) string) error {
	return d.update(func(t *Txn) error {
		b, err := t.tr.Get(d.ks.executed()).Get()
		if err == nil {
			t.set(d.ks.executed(), []byte(fn(string(b))))
		}
		return err
	})
}
