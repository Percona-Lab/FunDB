// Command fundb is a MySQL-compatible server that stores its data in
// FoundationDB. It keeps no state of its own, so any number may run.
package main

import (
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
	"runtime/debug"
	"strconv"
	"strings"
	"syscall"

	fundb "github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/sql"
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
	cluster := flag.String("cluster-file", "", "FoundationDB cluster file (default: FoundationDB's own search path)")
	keyspace := flag.String("keyspace", "fundb", "name that separates this instance's data in the cluster")
	user := flag.String("user", "root", "administrator that is created when there are no accounts yet")
	reset := flag.Bool("reset-password", false, "give -user the password in FUNDB_PASSWORD and all it takes to log in")
	authPlugin := flag.String("auth-plugin", "caching_sha2_password", "how new accounts log in: caching_sha2_password or mysql_native_password")
	cert := flag.String("tls-cert", "", "PEM certificate; enables TLS")
	key := flag.String("tls-key", "", "PEM key of the certificate")
	threads := flag.Int("fdb-client-threads", 1, "FoundationDB client network threads; more than 1 needs -fdb-client-library")
	library := flag.String("fdb-client-library", "", "path of libfdb_c, loaded once per client thread")
	memory := flag.Int64("memory", 0, "bytes of memory that statements may use together (default: 60% of the machine's); those that need more fail")
	secret := flag.String("secret-file", "", "file with a secret, the same for all servers of a keyspace; encrypts the stored passwords of replication sources")
	flag.Usage = func() {
		fmt.Fprintf(os.Stderr, "Usage: fundb [flags]\n\nThe first server of a keyspace creates the account -user@'%%' with the password in the\nenvironment variable FUNDB_PASSWORD. Later it is changed with ALTER USER.\n\n")
		flag.PrintDefaults()
	}
	flag.Parse()

	// FunDB's own heap is small, so Go's default would collect it many times
	// a second. Each cycle releases thousands of FoundationDB handles at once,
	// which stalls the client network thread and shows as tail latency.
	if os.Getenv("GOGC") == "" {
		debug.SetGCPercent(400)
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
	s, err := fundb.New(db, *authPlugin, tlsConfig)
	if err != nil {
		return err
	}
	s.Memory = *memory
	if *secret != "" {
		b, err := os.ReadFile(*secret)
		if err != nil {
			return err
		}
		if len(b) < 16 {
			return errors.New("-secret-file needs at least 16 bytes")
		}
		s.Secret = b
	}
	c, err := db.Current()
	if err != nil {
		return err
	}
	if len(c.Accounts) == 0 && public && password == "" {
		return fmt.Errorf("refusing to listen on %s without a password; set FUNDB_PASSWORD", *listen)
	}
	admin, err := fundb.Prepare(db, *user, password, *authPlugin, *reset)
	if err != nil {
		return err
	}
	if admin != nil && len(admin.Hash) == 0 && public {
		return fmt.Errorf("refusing to listen on %s while %s has no password; set FUNDB_PASSWORD and use -reset-password", *listen, admin.Name)
	}
	if *debugListen != "" {
		go func() { slog.Error("debug listener", "error", http.ListenAndServe(*debugListen, nil).Error()) }()
	}
	l, err := net.Listen("tcp", *listen)
	if err != nil {
		return err
	}
	stop := make(chan os.Signal, 1)
	signal.Notify(stop, syscall.SIGINT, syscall.SIGTERM)
	go func() {
		<-stop
		l.Close()
	}()
	slog.Info("ready for connections", "listen", l.Addr().String(), "keyspace", *keyspace, "version", sql.Version)
	return s.Serve(l)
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
