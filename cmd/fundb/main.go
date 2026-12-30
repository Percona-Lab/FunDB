// Command fundb is a MySQL-compatible server that stores its data in
// FoundationDB. It keeps no state of its own, so any number may run.
package main

import (
	"cmp"
	"crypto/tls"
	"errors"
	"flag"
	"fmt"
	"log/slog"
	"net"
	"net/http"
	_ "net/http/pprof" // served only with -debug-listen
	"os"
	"os/signal"
	"path/filepath"
	"runtime/debug"
	"runtime/metrics"
	"strconv"
	"strings"
	"syscall"
	"time"

	"github.com/Percona-Lab/FunDB/internal/agents"
	fundb "github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/store"
)

func main() {
	if err := run(); err != nil {
		slog.Error("fundb stopped", "error", err.Error())
		os.Exit(1)
	}
}

func run() error {
	listen := flag.String("listen", "127.0.0.1:3306", "address for MySQL clients")
	debugListen := flag.String("debug-listen", "", "address for Go profiling endpoints (default off)")
	metricsListen := flag.String("metrics-listen", "", "address for http://.../metrics and /metrics/foundationdb in the format of Prometheus; it has no password (default off)")
	mcpListen := flag.String("mcp-listen", "", "address for http(s)://.../mcp, where AI agents work with the database by the Model Context Protocol; other addresses than this machine's need -tls-cert (default off)")
	mcpWrites := flag.Bool("mcp-allow-writes", false, "let agents change data, as far as their accounts may")
	cluster := flag.String("cluster-file", "", "FoundationDB cluster file (default: FoundationDB's own search path)")
	keyspace := flag.String("keyspace", "fundb", "name that separates this instance's data in the cluster")
	user := flag.String("user", "root", "administrator that is created when there are no accounts yet")
	reset := flag.Bool("reset-password", false, "give -user the password in FUNDB_PASSWORD and all it takes to log in")
	authPlugin := flag.String("auth-plugin", "", "how new accounts log in: caching_sha2_password (default) or mysql_native_password (default if the instance is compatible with MariaDB)")
	compat := flag.String("compatibility", "", "change the mode of the instance: "+strings.Join(store.CompatNames(), ", ")+"; the same as SET GLOBAL fundb_compatibility")
	cert := flag.String("tls-cert", "", "PEM certificate; enables TLS")
	key := flag.String("tls-key", "", "PEM key of the certificate")
	threads := flag.Int("fdb-client-threads", 1, "FoundationDB client network threads; more than 1 needs -fdb-client-library")
	library := flag.String("fdb-client-library", "", "path of libfdb_c, loaded once per client thread")
	memory := flag.Int64("memory", 0, "bytes of memory that statements may use together (default: 60% of the machine's); those that need more fail")
	loads := flag.String("load-directory", "", "directory with files for LOAD DATA INFILE without LOCAL, and for SELECT ... INTO OUTFILE; tenants cannot use it (default none)")
	spool := flag.String("spool-directory", "", "directory for DuckDB files while INTO OUTFILE ... FORMAT DUCKDB makes them; tenants can only do that if it is given (default: the system's for temporary files)")
	duckdb := flag.String("duckdb-library", "", "path of libduckdb.so, 1.2 or later, for FORMAT DUCKDB (default: where the system finds it)")
	storageHosts := flag.String("tenant-storage-hosts", "", "hosts of S3 storage to which tenants can export, separated by commas; * stands for anything, as in s3.*.amazonaws.com (default none)")
	secret := flag.String("secret-file", "", "file with a secret, the same for all servers of a keyspace; encrypts the stored passwords of replication sources and secret keys of S3 storage")
	peerListen := flag.String("peer-listen", "", "address for other servers of the keyspace, with which this one then shares row locks (default off)")
	peerAddress := flag.String("peer-address", "", "address at which they reach this server, if it is not that of -peer-listen")
	tenants := flag.String("tenants", "", "tenants of the keyspace to serve too: all, or names separated by commas (default none)")
	slow := flag.Duration("slow-log", 0, "log statements that take longer than this, such as 500ms; the same as SET GLOBAL slow_query_log = ON and long_query_time (default off)")
	flag.Usage = func() {
		fmt.Fprintf(os.Stderr, "Usage: fundb [flags]\n\nThe first server of a keyspace creates the account -user@'%%' with the password in the\nenvironment variable FUNDB_PASSWORD. Later it is changed with ALTER USER.\n\n")
		flag.PrintDefaults()
	}
	flag.Parse()

	if os.Getenv("GOGC") == "" {
		debug.SetGCPercent(rareGC)
		go adaptGC()
	}

	if *memory == 0 {
		*memory = machineMemory() / 10 * 6
	}
	// Near the limit Go collects garbage more often.
	if os.Getenv("GOMEMLIMIT") == "" && *memory > 0 {
		debug.SetMemoryLimit(*memory)
	}

	password := os.Getenv("FUNDB_PASSWORD")
	host, _, err := net.SplitHostPort(*listen)
	if err != nil {
		return err
	}
	ip := net.ParseIP(host)
	public := host != "localhost" && (ip == nil || !ip.IsLoopback())
	var tlsConfig *tls.Config
	if *cert != "" {
		c, err := tls.LoadX509KeyPair(*cert, *key)
		if err != nil {
			return err
		}
		tlsConfig = &tls.Config{Certificates: []tls.Certificate{c}, MinVersion: tls.VersionTLS12}
	}
	db, err := store.Open(store.Options{
		ClusterFile: *cluster, Keyspace: *keyspace, ClientThreads: *threads, ClientLibrary: *library,
	})
	if err != nil {
		return err
	}
	var sealing []byte
	if *secret != "" {
		if sealing, err = os.ReadFile(*secret); err != nil {
			return err
		}
		if len(sealing) < 16 {
			return errors.New("-secret-file needs at least 16 bytes")
		}
	}
	serverFor := func(db *store.DB) (*fundb.Server, error) {
		s, err := fundb.New(db, *authPlugin, tlsConfig)
		if err == nil {
			s.Spool, s.DuckDB = *spool, *duckdb
			if *storageHosts != "" {
				s.StorageHosts = strings.Split(*storageHosts, ",")
			}
			if s.Memory, s.Secret = *memory, sealing; *slow > 0 {
				s.LogSlow(*slow)
			}
		}
		return s, err
	}
	if *compat != "" {
		mode, known := store.CompatNamed(*compat)
		if !known {
			return errors.New("-compatibility: unknown mode " + *compat)
		}
		if err := db.SetCompat(mode); err != nil {
			return err
		}
	}
	s, err := serverFor(db)
	if err != nil {
		return err
	}
	if *loads != "" {
		if s.LoadDirectory, err = filepath.Abs(*loads); err != nil {
			return err
		}
	}
	c, err := db.Current()
	if err != nil {
		return err
	}
	if len(c.Accounts) == 0 && public && password == "" {
		return fmt.Errorf("refusing to listen on %s without a password; set FUNDB_PASSWORD", *listen)
	}
	admin, err := fundb.Prepare(db, *user, password, s.AuthPlugin(), *reset)
	if err != nil {
		return err
	}
	if admin != nil && len(admin.Hash) == 0 && public {
		return fmt.Errorf("refusing to listen on %s while %s has no password; set FUNDB_PASSWORD and use -reset-password", *listen, admin.Name)
	}
	if *peerListen != "" {
		if err := join(db, *peerListen, *peerAddress); err != nil {
			return fmt.Errorf("-peer-listen: %w", err)
		}
	}
	if *debugListen != "" {
		go func() { slog.Error("debug listener", "error", http.ListenAndServe(*debugListen, nil).Error()) }()
	}
	l, err := net.Listen("tcp", *listen)
	if err != nil {
		return err
	}
	done, tenantsDone := make(chan struct{}), make(chan struct{})
	if *tenants != "" {
		x := &fundb.Tenants{System: db, Host: host, New: serverFor, Address: l.Addr()}
		s.Tenants = x
		if *tenants != "all" {
			x.Only = strings.Split(*tenants, ",")
		}
		if *peerListen != "" {
			if x.Peers, _, err = net.SplitHostPort(cmp.Or(*peerAddress, *peerListen)); err != nil {
				return err
			}
		}
		go func() { x.Run(done); close(tenantsDone) }()
	} else {
		close(tenantsDone)
	}
	if *metricsListen != "" {
		m, err := net.Listen("tcp", *metricsListen)
		if err != nil {
			return fmt.Errorf("-metrics-listen: %w", err)
		}
		mux := http.NewServeMux()
		mux.Handle("/metrics", &fundb.Metrics{Server: s})
		mux.Handle("/metrics/foundationdb", &fundb.ClusterMetrics{DB: s.DB})
		h := &http.Server{Handler: mux, ReadHeaderTimeout: 5 * time.Second, IdleTimeout: 2 * time.Minute}
		go func() { slog.Error("metrics listener", "error", h.Serve(m).Error()) }()
		defer h.Close()
	}
	if *mcpListen != "" {
		h, at, err := agents.Listen(*mcpListen, &agents.HTTP{Dial: s.Dial, Writes: *mcpWrites, Version: s.Version()}, tlsConfig)
		if err != nil {
			return fmt.Errorf("-mcp-listen: %w", err)
		}
		defer h.Close()
		slog.Info("ready for agents", "listen", at.String(), "writes", *mcpWrites)
	}
	stop := make(chan os.Signal, 1)
	signal.Notify(stop, syscall.SIGINT, syscall.SIGTERM)
	go func() {
		<-stop
		l.Close()
	}()
	slog.Info("ready for connections", "listen", l.Addr().String(), "keyspace", *keyspace, "version", s.Version())
	err = s.Serve(l)
	close(done)
	<-tenantsDone
	return err
}

// FunDB's own heap is small, so Go's default would collect it many times a
// second. Each cycle releases the handles of FoundationDB that were used since the
// last one at once, which stalls the client network threads and shows as tail
// latency. So there should be few cycles, but also not too much for each.
const (
	rareGC      = 400     // percent of the heap in use
	usualGC     = 100     // Go's default
	mostGarbage = 1 << 30 // bytes per cycle, unless that needs less than usualGC
)

// adaptGC adjusts the collection of garbage to the heap in use, which is large with
// many connections.
func adaptGC() {
	live := []metrics.Sample{{Name: "/gc/heap/live:bytes"}}
	for now := rareGC; ; time.Sleep(time.Second) {
		metrics.Read(live)
		if live[0].Value.Kind() != metrics.KindUint64 {
			return
		}
		want := int(min(max(mostGarbage*100/max(live[0].Value.Uint64(), 1), usualGC), rareGC))
		if want < now*9/10 || want > now*11/10 || want == rareGC && now != rareGC {
			debug.SetGCPercent(want)
			now = want
		}
	}
}

// join lets other servers in. They need an address of this machine.
func join(db *store.DB, listen, address string) error {
	l, err := net.Listen("tcp", listen)
	if err != nil {
		return err
	}
	if address == "" {
		if l.Addr().(*net.TCPAddr).IP.IsUnspecified() {
			return errors.New("without -peer-address it needs the address of one interface")
		}
		address = l.Addr().String()
	}
	return db.Join(l, address)
}

// machineMemory returns how much memory there is, or what the control group
// allows, and 0 if that is not known.
func machineMemory() int64 {
	var total int64
	if b, err := os.ReadFile("/proc/meminfo"); err == nil {
		if _, err := fmt.Sscanf(string(b), "MemTotal: %d kB", &total); err != nil {
			return 0
		}
		total *= 1024
	}
	if b, err := os.ReadFile("/sys/fs/cgroup/memory.max"); err == nil {
		if n, err := strconv.ParseInt(strings.TrimSpace(string(b)), 10, 64); err == nil && n > 0 && (total == 0 || n < total) {
			total = n
		}
	}
	return total
}
