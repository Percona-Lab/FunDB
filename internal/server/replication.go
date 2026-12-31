package server

import (
	"fmt"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/Percona-Lab/FunDB/internal/sql"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// Metrics about replication. What concerns a channel or the log is in the database, so
// every server tells the same about it, whoever does the work. Only
// fundb_replica_working and those about connected replicas are about this server.

// The states of a channel.
const (
	channelStopped     = "stopped"     // by a user, or never started
	channelFailed      = "failed"      // stopped by an error
	channelUnattended  = "unattended"  // it should run, but no server works on it
	channelConnecting  = "connecting"  // a server tries to reach the source
	channelCopying     = "copying"     // the tables of the source, before it replicates
	channelReplicating = "replicating" // all is well
)

var channelStates = []string{channelReplicating, channelCopying, channelConnecting, channelUnattended, channelStopped, channelFailed}

func stateOf(c *store.ChannelState) string {
	switch {
	case !c.Source.Running && (c.Position.Error != "" || c.Position.Code != 0):
		return channelFailed
	case !c.Source.Running:
		return channelStopped
	case !c.Attended:
		return channelUnattended
	case !c.Status.Connected:
		return channelConnecting
	case c.Copy.Active():
		return channelCopying
	}
	return channelReplicating
}

func oneIf(yes bool) float64 {
	if yes {
		return 1
	}
	return 0
}

// fileNumber is the number at the end of the name of a log file.
func fileNumber(name string) (float64, bool) {
	n, err := strconv.ParseUint(name[strings.LastIndexByte(name, '.')+1:], 10, 64)
	return float64(n), err == nil
}

// replicaMetrics tells about channels, on which FunDB is a replica.
func replicaMetrics(p printer, reports []store.TenantReport, list []store.InstanceReplication, here []instance) {
	const prefix = "fundb_replica_"
	type channel struct {
		*store.ChannelState
		tenant, labels, state string
	}
	var all []channel
	for i := range list {
		tenant := label("tenant", nameOf(reports, list[i].Tenant))
		for j := range list[i].Channels {
			c := &list[i].Channels[j]
			all = append(all, channel{c, tenant, tenant + "," + label("channel", c.Name), stateOf(c)})
		}
	}
	print := func(name, kind, help string, value func(channel) (float64, bool)) {
		var out []sample
		for _, c := range all {
			if v, has := value(c); has {
				out = append(out, sample{c.labels, v})
			}
		}
		p.print(prefix+name, kind, help, out...)
	}
	always := func(value func(channel) float64) func(channel) (float64, bool) {
		return func(c channel) (float64, bool) { return value(c), true }
	}
	var info, states, errors []sample
	for _, c := range all {
		server := ""
		if c.Attended {
			server = c.Status.Server
		}
		info = append(info, sample{c.labels + "," + label("source", fmt.Sprintf("%s:%d", c.Source.Host, c.Source.Port)) + "," + label("server", server), 1})
		for _, s := range channelStates {
			states = append(states, sample{c.labels + "," + label("state", s), oneIf(s == c.state)})
		}
		receiving := 0.0
		if c.state == channelConnecting || c.state == channelReplicating || c.state == channelCopying {
			receiving = float64(c.Status.Code)
		}
		errors = append(errors, sample{c.labels + `,part="receiving"`, receiving}, sample{c.labels + `,part="applying"`, float64(c.Position.Code)})
	}
	p.print(prefix+"info", "gauge", "The source of a channel, and the server that replicates now, if there is one.", info...)
	p.print(prefix+"state", "gauge", "1 for the state of the channel, 0 for the others.", states...)
	print("receiving", "gauge", "1 if a server is connected to the source.", always(func(c channel) float64 { return oneIf(c.state == channelReplicating || c.state == channelCopying) }))
	print("applying", "gauge", "1 if a server applies what arrives.", always(func(c channel) float64 {
		return oneIf(c.state == channelReplicating || c.state == channelConnecting || c.state == channelCopying)
	}))
	p.print(prefix+"last_error_number", "gauge", "The error that keeps this part from working, 0 if there is none.", errors...)
	print("lag_seconds", "gauge", "How far the channel is behind the source. Missing if that is not known, as when it does not run.", func(c channel) (float64, bool) {
		return float64(c.Status.Lag) / 1000, c.state == channelReplicating && c.Status.Behind >= 0
	})
	print("current_until_timestamp_seconds", "gauge", "Everything that the source has committed before this time is here. Seconds since 1970.", func(c channel) (float64, bool) {
		return float64(c.Status.AsOf) / 1000, c.Status.AsOf > 0
	})
	print("transactions_total", "counter", "Transactions of the source that are done, also those that filters leave out.", always(func(c channel) float64 { return float64(c.Position.Transactions) }))
	print("rows_total", "counter", "Changed rows that were applied.", always(func(c channel) float64 { return float64(c.Position.Changes) }))
	print("connections_total", "counter", "Successful connections to the source.", always(func(c channel) float64 { return float64(c.Status.Connects) }))
	print("connection_errors_total", "counter", "Connections to the source that failed or broke.", always(func(c channel) float64 { return float64(c.Status.Failures) }))
	print("source_log_file_number", "gauge", "The number of the source's log file up to which everything is applied.", func(c channel) (float64, bool) { return fileNumber(c.Position.File) })
	print("source_log_position_bytes", "gauge", "The position in that file.", func(c channel) (float64, bool) { return float64(c.Position.Pos), c.Position.File != "" })
	print("working", "gauge", "1 if this server is the one that replicates.", always(func(c channel) float64 {
		return oneIf(slices.ContainsFunc(here, func(i instance) bool { return i.labels == c.tenant && i.server.settings.Replicates(c.Name) }))
	}))
}

// logMetrics tells about the binary logs, the same on all servers.
func logMetrics(p printer, reports []store.TenantReport, list []store.InstanceReplication) {
	var size, oldest, expire, copying []sample
	for _, x := range list {
		if x.Log == nil {
			continue
		}
		labels := label("tenant", nameOf(reports, x.Tenant))
		size = append(size, sample{labels, float64(x.Log.Size)})
		if !x.Log.Oldest.IsZero() {
			oldest = append(oldest, sample{labels, float64(x.Log.Oldest.UnixMilli()) / 1000})
		}
		expire = append(expire, sample{labels, float64(x.Log.Expire)})
		copying = append(copying, sample{labels, oneIf(x.Log.Copying)})
	}
	p.print("fundb_binlog_size_bytes", "gauge", "Size of the binary log, one copy, estimated.", size...)
	p.print("fundb_binlog_oldest_timestamp_seconds", "gauge", "From when on the binary log has everything. Seconds since 1970.", oldest...)
	p.print("fundb_binlog_expire_seconds", "gauge", "How long it is kept, 0 for ever.", expire...)
	p.print("fundb_binlog_copying", "gauge", "1 while the data from before the log is still being copied to it.", copying...)
}

// sourceMetrics tells about the replicas that are connected to this server.
func sourceMetrics(p printer, list []instance) {
	var number, lag, sent []sample
	for _, i := range list {
		replicas := i.server.settings.Replicas()
		number = append(number, sample{i.labels, float64(len(replicas))})
		// Two with the same number and address cannot be told apart.
		together := map[string]sql.ReplicaProgress{}
		for _, r := range replicas {
			labels := i.labels + "," + label("server_id", strconv.FormatUint(uint64(r.ID), 10)) + "," + label("host", r.Host)
			x := together[labels]
			together[labels] = sql.ReplicaProgress{Lag: max(x.Lag, r.Lag), Sent: x.Sent + r.Sent}
		}
		for labels, r := range together {
			lag, sent = append(lag, sample{labels, r.Lag.Round(time.Millisecond).Seconds()}), append(sent, sample{labels, float64(r.Sent)})
		}
	}
	for _, x := range [][]sample{lag, sent} {
		slices.SortFunc(x, func(a, b sample) int { return strings.Compare(a.labels, b.labels) })
	}
	p.print("fundb_binlog_replicas", "gauge", "Replicas that get the binary log from this server.", number...)
	p.print("fundb_binlog_replica_lag_seconds", "gauge", "Age of the oldest transaction that has not been sent to the replica. What it has applied, only the replica knows.", lag...)
	p.print("fundb_binlog_replica_sent_bytes_total", "counter", "Bytes sent to the replica since it has connected.", sent...)
}
