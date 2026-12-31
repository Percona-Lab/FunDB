package store

import (
	"encoding/binary"
	"encoding/json"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// What all servers can tell about replication, for monitoring.

// reportSilence is after how long without a report a server no longer counts as
// working on a channel. Others take over at about the same time.
const reportSilence = 6 * time.Second

// ChannelState is a channel as any server sees it.
type ChannelState struct {
	Channel
	// Attended tells that a server works on the channel and has said so within the
	// last seconds. Otherwise its status is that of a server before.
	Attended bool
}

// LogState is what the binary log of an instance needs.
type LogState struct {
	Binlog
	Size   int64     // bytes, estimated
	Oldest time.Time // when the oldest transaction in it was committed, or the log began
}

// InstanceReplication is what the tenant with that id, or the operator for 0, has
// for replication.
type InstanceReplication struct {
	Tenant   int64
	Channels []ChannelState
	Log      *LogState // nil if the log is off
}

// ReplicationStates returns it for d and its active tenants, but for those without any.
// The reads for all of them are sent at once.
func (d *DB) ReplicationStates(tenants []*Tenant) (out []InstanceReplication, err error) {
	ids := []int64{0}
	for _, x := range tenants {
		if x.State == TenantActive {
			ids = append(ids, x.ID)
		}
	}
	err = d.update(func(t *Txn) error {
		out = nil
		now := t.tr.GetReadVersion()
		view := t.tr.Snapshot()
		all := fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}
		logs, channels := make([]fdb.FutureByteSlice, len(ids)), make([]fdb.RangeResult, len(ids))
		for i, id := range ids {
			ks := d.instance(id)
			logs[i], channels[i] = view.Get(ks.binlog()), view.GetRange(prefixRange(ks.replication()), all)
		}
		version, err := now.Get()
		if err != nil {
			return err
		}
		type size struct {
			of    int // in out
			bytes fdb.FutureInt64
			first fdb.RangeResult
		}
		var sizes []size
		for i, id := range ids {
			x := InstanceReplication{Tenant: id}
			b, err := logs[i].Get()
			if err != nil {
				return err
			}
			s, err := decodeBinlog(b)
			if err != nil {
				return err
			}
			kvs, err := channels[i].GetSliceWithError()
			if err != nil {
				return err
			}
			if x.Channels, err = channelStates(d.instance(id), kvs, version); err != nil {
				return err
			}
			if s.On {
				x.Log = &LogState{Binlog: s}
				ks := d.instance(id)
				sizes = append(sizes, size{len(out), view.GetEstimatedRangeSizeBytes(prefixRange(ks.epoch(s.Epoch))),
					view.GetRange(prefixRange(ks.epoch(s.Epoch, "k")), fdb.RangeOptions{Limit: 1})})
			}
			if x.Log != nil || len(x.Channels) > 0 {
				out = append(out, x)
			}
		}
		for _, z := range sizes {
			l := out[z.of].Log
			if l.Size, err = z.bytes.Get(); err != nil {
				return err
			}
			first, err := z.first.GetSliceWithError()
			if err != nil {
				return err
			}
			if len(first) > 0 {
				m := LogMark{}
				if err := json.Unmarshal(first[0].Value, &m); err != nil {
					return err
				}
				l.Oldest = time.UnixMicro(m.Time)
				if m.Began > 0 {
					l.Oldest = time.UnixMicro(m.Began)
				}
			}
		}
		return nil
	})
	return out, err
}

func channelStates(ks keyspace, kvs []fdb.KeyValue, now int64) (list []ChannelState, err error) {
	prefix := ks.replication()
	var beat int64
	flush := func() {
		if n := len(list); n > 0 {
			c := &list[n-1]
			silent := time.Duration(now-beat) * time.Microsecond
			c.Attended = c.Source.Running && c.Claim.Server != "" && c.Status.Epoch == c.Claim.Epoch && silent < reportSilence
		}
		beat = 0
	}
	for _, kv := range kvs {
		k, err := tuple.Unpack(kv.Key[len(prefix):])
		if err != nil {
			return nil, err
		}
		if k[0] != "c" {
			continue
		}
		name, part := k[1].(string), int(k[2].(int64))
		if len(list) == 0 || list[len(list)-1].Name != name {
			flush()
			list = append(list, ChannelState{Channel: Channel{Name: name}})
		}
		switch {
		case part <= statusPart:
			err = json.Unmarshal(kv.Value, list[len(list)-1].part(part))
		case part == beatPart && len(kv.Value) >= 8:
			beat = int64(binary.BigEndian.Uint64(kv.Value))
		}
		if err != nil {
			return nil, err
		}
	}
	flush()
	return list, nil
}
