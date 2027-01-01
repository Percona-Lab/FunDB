// Package sizing divides the memory and the cores of one machine between the system,
// FoundationDB and FunDB.
//
// FoundationDB's defaults are for machines with 4 GB or more for each of its processes. On a
// smaller one they let it grow until the system ends it. What the processes need was measured,
// see "Small servers" in docs/operations.md.
package sizing

import (
	"bytes"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
)

const (
	mb = 1 << 20

	// What a storage process of FoundationDB 9.0 has in memory at most, measured with queues of
	// 60 to 300 MB and a cache of 256 MiB: a base, somewhat more than its cache, and
	// somewhat more than what it counts as its queue.
	base      = 200 * mb
	perCache  = 1.15
	perQueue  = 1.3
	expected  = 0.85 // of its limit is what a process should need; above it FoundationDB ends it
	cacheMost = 0.3  // of what is left goes to the cache, until the queue is as long as by default

	// FoundationDB's own defaults.
	defaultLimit = 8 << 30
	defaultCache = 2 << 30
	fullQueue    = 1000e6

	// FoundationDB keeps changes for 5 seconds before they go to the data file, at about 1 kB for each
	// row and index entry. So the queue limits how much can be written: with 100 MB it was 1.5 MB/s, with
	// 300 MB nearly as much as with the default. Below the least the machine is too small.
	goodQueue  = 300e6
	leastQueue = 60e6
)

// System returns what the operating system and small services need of a machine.
func System(total int64) int64 { return 128*mb + total/16 }

// Process is one of FoundationDB, with sizes in bytes.
type Process struct {
	Class string // "" for one that does everything
	Limit int64  // where it ends itself
	Cache int64  // 0 for one without data
	Queue int64  // of changes that are not in the data file yet; it slows down writers before that
}

// Plan is how a machine is divided.
type Plan struct {
	Total, System, FunDB int64
	Cores                int
	Processes            []Process
}

// Make divides a machine. If shared, FunDB runs on it too.
func Make(total int64, cores int, shared bool) (Plan, error) {
	p := Plan{Total: total, System: System(total), Cores: cores}
	rest := total - p.System
	if shared {
		p.FunDB = rest / 100 * 35
		rest -= p.FunDB
	}
	n := max(cores-1, 1)
	if shared {
		n = max(cores/2, 1)
	}
	one, ok := process(rest)
	for ; n > 1; n-- {
		// A second process helps if there are cores for it, but not at the cost of the queue.
		if each, _ := process(rest / int64(n)); each.Queue >= goodQueue {
			one, ok = each, true
			break
		}
	}
	if !ok {
		return p, fmt.Errorf("%d MB of memory are too little: FoundationDB would have %d MB of it, and could hardly write", total/mb, rest/mb)
	}
	// What the others do not need for a queue as long goes to those with the data, for their cache.
	all := classes(n)
	other := min(one.Limit, int64((base+float64(one.Queue)*perQueue)/expected)/mb*mb)
	with := int64(0)
	for _, class := range all {
		if hasData(class) {
			with++
		}
	}
	data := one
	data.Limit = (rest - (int64(n)-with)*other) / with / mb * mb
	data.Cache = int64((float64(data.Limit)*expected-base-float64(one.Queue)*perQueue)/perCache) / mb * mb
	for _, class := range all {
		if q := data; hasData(class) {
			q.Class = class
			p.Processes = append(p.Processes, q)
		} else {
			p.Processes = append(p.Processes, Process{Class: class, Limit: other, Queue: one.Queue})
		}
	}
	return p, nil
}

// classes returns the classes of n processes. Two were faster than one on 4 cores, and not on 2. A third
// one without data was no gain there.
func classes(n int) (all []string) {
	if n == 1 {
		return []string{""} // does everything
	}
	logs := max(n/8, 1)
	stateless := n / 3
	if n == 2 {
		stateless = 0
	}
	for i := range n {
		switch {
		case i < n-logs-stateless:
			all = append(all, "storage")
		case i < n-stateless:
			all = append(all, "transaction")
		default:
			all = append(all, "stateless")
		}
	}
	return all
}

func hasData(class string) bool { return class == "" || class == "storage" }

// process divides what one process may have, and tells whether it is enough.
func process(limit int64) (Process, bool) {
	left := float64(limit)*expected - base
	cache := left * cacheMost / perCache
	queue := (left - cache*perCache) / perQueue
	if queue > fullQueue {
		queue = fullQueue
		cache = (left - queue*perQueue) / perCache
	}
	return Process{Limit: limit / mb * mb, Cache: int64(cache) / mb * mb, Queue: int64(queue) / 1e6 * 1e6}, queue >= leastQueue
}

// Settings returns the lines of foundationdb.conf for one process.
func (p Process) Settings() string {
	var b strings.Builder
	if p.Class != "" {
		fmt.Fprintf(&b, "class = %s\n", p.Class)
	}
	fmt.Fprintf(&b, "memory = %dMiB\n", p.Limit/mb)
	// fdbserver does not start with less memory than cache, even if it has nothing to keep there.
	fmt.Fprintf(&b, "cache-memory = %dMiB\n", max(p.Cache/mb, 16))
	return b.String()
}

// Knobs returns the lines for the queue. They have to be the same for all processes, because one of them,
// whichever it is, slows down the writers for all.
func (p Plan) Knobs() string {
	queue := float64(p.Processes[0].Queue)
	if queue >= fullQueue {
		return "" // the default
	}
	var b strings.Builder
	for _, knob := range knobs {
		fmt.Fprintf(&b, "knob_%s = %d\n", knob.name, int64(queue*(knob.def/fullQueue)))
	}
	return b.String()
}

// The knobs of FoundationDB 9.0 that say how much it keeps in memory of what was written, for a
// queue of 1 GB. The storage process has FoundationDB's proportions. The log has nearly the
// same changes in memory and goes to its files when it has as much, somewhat earlier than by default.
var knobs = []struct {
	name string
	def  float64
}{
	{"target_bytes_per_storage_server", 1000e6},
	{"spring_bytes_storage_server", 100e6},
	{"target_bytes_per_storage_server_batch", 750e6},
	{"spring_bytes_storage_server_batch", 100e6},
	{"storage_hard_limit_bytes", 1500e6},
	{"tlog_spill_threshold", 1000e6},
	{"target_bytes_per_tlog", 1600e6},
	{"spring_bytes_tlog", 260e6},
	{"target_bytes_per_tlog_batch", 930e6},
	{"spring_bytes_tlog_batch", 200e6},
	{"tlog_hard_limit_bytes", 2000e6},
}

// Paths says where FoundationDB's programs and files are.
type Paths struct {
	Programs string // directory of fdbserver
	Backup   string // of backup_agent, "" for none
	Cluster  string // cluster file
	Data     string
	Log      string
	User     string // who runs the processes, "" for whoever starts fdbmonitor
}

// Conf returns foundationdb.conf.
func (p Plan) Conf(at Paths, address string) string {
	var b strings.Builder
	fmt.Fprintf(&b, "# Written by fundb-setup for %d MB of memory and %d cores", p.Total/mb, p.Cores)
	if p.FunDB > 0 {
		fmt.Fprintf(&b, ", of which FunDB has %d MB", p.FunDB/mb)
	}
	b.WriteString(`.
# You may change it; only "fundb-setup write -force" replaces it, and keeps a copy.
# What would fit after a change of the machine: fundb-setup show

[fdbmonitor]
`)
	if at.User != "" {
		fmt.Fprintf(&b, "user = %[1]s\ngroup = %[1]s\n", at.User)
	}
	fmt.Fprintf(&b, `
[general]
cluster-file = %s
restart-delay = 10

[fdbserver]
command = %s
public-address = %s:$ID
listen-address = public
datadir = %s/$ID
logdir = %s
`, at.Cluster, filepath.Join(at.Programs, "fdbserver"), address, at.Data, at.Log)
	// It has a commit that is alone wait half a millisecond for others. Without it one connection made a
	// third more updates per second, and 16 or 64 of them not less.
	b.WriteString("# Commit at once if nothing else is going on\nknob_commit_transaction_batch_interval_from_idle = 0\n")
	if knobs := p.Knobs(); knobs != "" {
		b.WriteString("# How much of what was written is in memory before it is in the data files\n" + knobs)
	}
	for i, one := range p.Processes {
		fmt.Fprintf(&b, "\n[fdbserver.%d]\n%s", 4500+i, one.Settings())
	}
	if at.Backup != "" {
		fmt.Fprintf(&b, "\n# For fdbbackup. It needs memory only while a backup runs.\n[backup_agent]\ncommand = %s\nlogdir = %s\n# [backup_agent.1]\n", filepath.Join(at.Backup, "backup_agent"), at.Log)
	}
	return b.String()
}

// Neighbours returns what the processes of FoundationDB on this machine may need together, and how
// many there are, as far as this process can see them.
func Neighbours() (bytes int64, count int) { return neighbours("/proc") }

func neighbours(proc string) (total int64, count int) {
	lines, _ := filepath.Glob(filepath.Join(proc, "[0-9]*", "cmdline"))
	for _, file := range lines {
		b, err := os.ReadFile(file)
		if err != nil {
			continue // it has ended
		}
		args := strings.Split(string(bytes.TrimRight(b, "\x00")), "\x00")
		if filepath.Base(args[0]) != "fdbserver" {
			continue
		}
		count++
		total += need(args[1:])
	}
	return total, count
}

// need returns how much memory an fdbserver with these arguments may need: its limit, or less
// if its cache and its queue cannot fill that.
func need(args []string) int64 {
	class, limit, cache, queue := "", int64(defaultLimit), int64(defaultCache), int64(fullQueue)
	for i, arg := range args {
		name, value, is := strings.Cut(arg, "=")
		if !is && i+1 < len(args) {
			value = args[i+1]
		}
		n, ok := size(value)
		switch name {
		case "--class", "-c":
			class = value
		case "--memory", "-m":
			if ok {
				limit = n
			}
		case "--cache-memory":
			if ok {
				cache = n
			}
		case "--knob_target_bytes_per_storage_server":
			if n, err := strconv.ParseInt(value, 10, 64); err == nil {
				queue = n
			}
		}
	}
	switch class {
	case "", "unset", "storage":
	case "transaction", "log":
		cache = 0
	default:
		cache, queue = 0, 0
	}
	return min(limit, int64((base+float64(cache)*perCache+float64(queue)*perQueue)/expected))
}

// size reads a number of bytes as FoundationDB does: without a unit it is in MiB.
func size(s string) (int64, bool) {
	digits := strings.TrimRight(s, "BiKMGTkmgt")
	n, err := strconv.ParseInt(strings.TrimSpace(digits), 10, 64)
	if err != nil {
		return 0, false
	}
	by, ok := map[string]int64{"": 1 << 20, "B": 1, "KB": 1e3, "KiB": 1 << 10, "MB": 1e6, "MiB": 1 << 20,
		"GB": 1e9, "GiB": 1 << 30, "TB": 1e12, "TiB": 1 << 40}[s[len(digits):]]
	return n * by, ok && n > 0
}

// Beside returns the limit of a FunDB that shares the machine with processes of FoundationDB, which
// may need the given number of bytes: what they and the system leave. It is false if that is
// hardly anything. Then the limit is a small part of the machine, and the system may have to end
// processes.
func Beside(total, others int64) (limit int64, fits bool) {
	least := total / 5
	rest := total - System(total) - others
	return max(rest, least), rest >= least
}
