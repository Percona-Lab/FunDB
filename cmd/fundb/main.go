// Command fundb is a MySQL-compatible server that stores its data in
// FoundationDB. It keeps no state of its own, so any number may run.
package main

import (
	"cmp"
	"crypto/tls"
	"errors"
	"flag"
	"fmt"
	"io/fs"
	"log/slog"
	"net"
	"net/http"
	_ "net/http/pprof" // served only with -debug-listen
	"os"
	"os/signal"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"time"

	"github.com/Percona-Lab/FunDB/internal/agents"
	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/memory"
	"github.com/Percona-Lab/FunDB/internal/release"
	fundb "github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/sizing"
	"github.com/Percona-Lab/FunDB/internal/store"
)

func main() {
	if err := run(); err != nil {
		slog.Error("fundb stopped", "error", err.Error())
		os.Exit(1)
	}
}

func run() error {
	others := map[string]bool{} // of libraries, which mean nothing here
	flag.VisitAll(func(f *flag.Flag) { others[f.Name] = true })
	listen := flag.String("listen", "127.0.0.1:3306", "address for MySQL clients; empty for none but -socket")
	socket := flag.String("socket", "", "path of a Unix socket for clients on this machine, such as /run/fundb/fundb.sock; tenants with a port have theirs next to it, with the port at the end of the name (default none)")
	socketMode := flag.String("socket-mode", "0777", "permissions of the socket, in octal; who may write can connect, and then needs an account as anywhere")
	requireSecure := flag.Bool("require-secure-transport", false, "refuse clients that use neither TLS nor the Unix socket; the same as SET GLOBAL require_secure_transport = ON")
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
	limit := flag.Int64("memory", 0, "bytes of memory that the server may use; a statement fails before the server needs more (default: 60% of the machine's or container's memory, or 80% of what is available at the start if that is less, or what FoundationDB leaves if it runs on the same machine)")
	loads := flag.String("load-directory", "", "directory with files for LOAD DATA INFILE without LOCAL, and for SELECT ... INTO OUTFILE; tenants cannot use it (default none)")
	spool := flag.String("spool-directory", "", "directory for DuckDB files while INTO OUTFILE ... FORMAT DUCKDB makes them; tenants can only do that if it is given (default: the system's for temporary files)")
	duckdb := flag.String("duckdb-library", "", "path of libduckdb.so, 1.2 or later, for FORMAT DUCKDB (default: where the system finds it)")
	storageHosts := flag.String("tenant-storage-hosts", "", "hosts of S3 storage to which tenants can export, separated by commas; * stands for anything, as in s3.*.amazonaws.com (default none)")
	secret := flag.String("secret-file", "", "file with a secret, the same for all servers of a keyspace; encrypts the stored passwords of replication sources and secret keys of S3 storage")
	peerListen := flag.String("peer-listen", "", "address for other servers of the keyspace, with which this one then shares row locks (default off)")
	peerAddress := flag.String("peer-address", "", "address at which they reach this server, if it is not that of -peer-listen")
	tenants := flag.String("tenants", "", "tenants of the keyspace to serve too: all, or names separated by commas (default none)")
	slow := flag.Duration("slow-log", 0, "log statements that take longer than this, such as 500ms; the same as SET GLOBAL slow_query_log = ON and long_query_time (default off)")
	events := flag.Bool("events", true, "execute the events of the keyspace along with the other servers that do so, if event_scheduler is ON")
	txnLimit := flag.Int64("transaction-memory", 0, "bytes of memory that the changes of one transaction may need (default: half of -memory)")
	version := flag.Bool("version", false, "print the version of FunDB and end")
	flag.Usage = func() {
		fmt.Fprintf(os.Stderr, "Usage: fundb [flags]\n\nThe first server of a keyspace creates the account -user@'%%' with the password in the\nenvironment variable FUNDB_PASSWORD. Later it is changed with ALTER USER.\nAll about the flags: https://github.com/Percona-Lab/FunDB/blob/main/docs/operations.md\n\n")
		own := flag.NewFlagSet("", flag.ContinueOnError)
		flag.VisitAll(func(f *flag.Flag) {
			if !others[f.Name] {
				own.Var(f.Value, f.Name, f.Usage)
			}
		})
		own.PrintDefaults()
	}
	flag.Parse()
	if *version {
		fmt.Println(release.Describe("FunDB"))
		return nil
	}

	if *limit == 0 {
		total, available := memory.Machine()
		*limit = memory.Automatic(total, available)
		if others, n := sizing.Neighbours(); n > 0 && total > 0 {
			beside, fits := sizing.Beside(total, others)
			*limit = min(*limit, beside)
			slog.Info("FoundationDB is on the same machine", "processes", n, "may need", others)
			if !fits {
				slog.Warn("FoundationDB's processes may need more memory than this machine has for them, and the system then ends one; see fundb-setup and \"Small servers\" in docs/operations.md", "may need", others, "machine", total)
			}
		}
		slog.Info("memory limit", "bytes", *limit, "machine", total, "available", available)
	}

	forTests, err := readTestEnvironment()
	if err != nil {
		return err
	}
	memory.Adapt(*limit)
	if *limit > 0 {
		fdb.MostKept = min(max(*limit/256, 4<<20), fdb.MostKept)
		store.LoadMemory.Store(*limit / 8)
	}

	password := os.Getenv("FUNDB_PASSWORD")
	host, public := "", false // who can reach a socket is on this machine
	if *listen != "" {
		var err error
		if host, _, err = net.SplitHostPort(*listen); err != nil {
			return err
		}
		ip := net.ParseIP(host)
		public = host != "localhost" && (ip == nil || !ip.IsLoopback())
	} else if *socket == "" {
		return errors.New("there is nothing to listen on; -listen is empty and -socket is not given")
	}
	mode, err := strconv.ParseUint(*socketMode, 8, 9)
	if err != nil {
		return errors.New("-socket-mode: not an octal number up to 0777")
	}
	if *requireSecure && *cert == "" && *socket == "" {
		return errors.New("-require-secure-transport needs -tls-cert or -socket, or nobody could connect")
	}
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
			s.Spool, s.DuckDB, s.NoEvents = *spool, *duckdb, !*events
			if *storageHosts != "" {
				s.StorageHosts = strings.Split(*storageHosts, ",")
			}
			if s.Memory, s.TransactionMemory, s.Secret = *limit, *txnLimit, sealing; *slow > 0 {
				s.LogSlow(*slow)
			}
			s.Idle = forTests.idle
			if *requireSecure {
				s.RequireSecureTransport()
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
	var all []net.Listener
	if *listen != "" {
		l, err := net.Listen("tcp", *listen)
		if err != nil {
			return err
		}
		all, *listen = append(all, l), l.Addr().String()
	}
	if *socket != "" {
		l, err := fundb.ListenSocket(*socket, fs.FileMode(mode))
		if err != nil {
			return fmt.Errorf("-socket: %w", err)
		}
		defer l.Close()
		all = append(all, l)
		*socket = l.Addr().String()
	}
	l := all[0]
	done, tenantsDone := make(chan struct{}), make(chan struct{})
	if *tenants != "" {
		x := &fundb.Tenants{System: db, Host: host, NoNetwork: *listen == "", Socket: *socket, SocketMode: fs.FileMode(mode), New: serverFor, Address: l.Addr(), NoEvents: !*events, Keep: forTests.keep}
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
	if err := forTests.listen(db); err != nil {
		return err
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
		// What it hands over is taken by others after this time anyway. Without
		// FoundationDB it would wait forever.
		time.AfterFunc(6*time.Second, func() {
			slog.Warn("stopped without handing over, as FoundationDB does not answer")
			os.Exit(1)
		})
		l.Close()
	}()
	slog.Info("ready for connections", "listen", *listen, "socket", *socket, "keyspace", *keyspace, "version", s.Version())
	tellSystemd()
	err = s.Serve(l, all[1:]...)
	close(done)
	<-tenantsDone
	return err
}

// tellSystemd reports that clients can connect, so that "systemctl start" and the services that
// come after this one wait for that. It does nothing if systemd has not started the server.
func tellSystemd() {
	to := os.Getenv("NOTIFY_SOCKET")
	if to == "" {
		return
	}
	c, err := net.Dial("unixgram", to) // a name that starts with @ has no file
	if err == nil {
		_, err = c.Write([]byte("READY=1"))
		c.Close()
	}
	if err != nil {
		slog.Warn("systemd does not know that the server is ready", "error", err.Error())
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
