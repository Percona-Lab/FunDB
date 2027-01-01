// Command fundb-setup writes a configuration of FoundationDB that fits this machine, and creates
// the database of a single server.
package main

import (
	"bytes"
	"crypto/rand"
	"errors"
	"flag"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"time"

	"github.com/Percona-Lab/FunDB/internal/memory"
	"github.com/Percona-Lab/FunDB/internal/release"
	"github.com/Percona-Lab/FunDB/internal/sizing"
)

const usage = `Usage: fundb-setup COMMAND [flags]

  single   set up FunDB with all its data on this machine, and start it: write, start the service
           foundationdb, create, and start the service fundb
  show     print a foundationdb.conf for the memory and the cores of this machine
  write    write it, and a cluster file, if there are none yet
  create   create the database for a single server, if there is none yet
  memory   print how many bytes FunDB should have beside FoundationDB, for fundb -memory

`

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, "fundb-setup:", err)
		os.Exit(1)
	}
}

func run() error {
	var command string
	if len(os.Args) > 1 && !strings.HasPrefix(os.Args[1], "-") {
		command = os.Args[1]
	}
	f := flag.NewFlagSet("fundb-setup", flag.ExitOnError)
	conf := f.String("conf", "/etc/foundationdb/foundationdb.conf", "FoundationDB's configuration")
	var at sizing.Paths
	f.StringVar(&at.Cluster, "cluster-file", "/etc/foundationdb/fdb.cluster", "cluster file")
	f.StringVar(&at.Programs, "programs", "/usr/sbin", "directory of fdbserver")
	tools := f.String("tools", "/usr/bin", "directory of fdbcli and backup_agent")
	f.StringVar(&at.Data, "data", "/var/lib/foundationdb/data", "directory for the data")
	f.StringVar(&at.Log, "log", "/var/log/foundationdb", "directory for FoundationDB's logs")
	f.StringVar(&at.User, "user", "foundationdb", "user and group of FoundationDB's processes")
	address := f.String("address", "127.0.0.1", "address of this machine for FoundationDB's processes, and for FunDB servers on other machines")
	megabytes := f.Int64("memory", 0, "MiB of memory to divide (default: that of the machine or container)")
	cores := f.Int("cores", runtime.GOMAXPROCS(0), "cores to use")
	alone := f.Bool("without-fundb", false, "FunDB runs on other machines")
	force := f.Bool("force", false, "write: replace the configuration, and keep a copy of the old one")
	engine := f.String("engine", "ssd-redwood-1", "create: storage engine")
	wait := f.Duration("wait", time.Minute, "create: how long to wait for FoundationDB")
	f.Usage = func() {
		fmt.Fprint(os.Stderr, usage)
		f.PrintDefaults()
	}
	if command == "" {
		if len(os.Args) > 1 && (os.Args[1] == "-h" || os.Args[1] == "-help" || os.Args[1] == "--help") {
			f.Usage()
			return nil
		}
		if len(os.Args) > 1 && (os.Args[1] == "-version" || os.Args[1] == "--version") {
			fmt.Println(release.Describe("fundb-setup"))
			return nil
		}
		f.Usage()
		os.Exit(2)
	}
	if err := f.Parse(os.Args[2:]); err != nil {
		return err
	}
	if f.NArg() > 0 {
		return fmt.Errorf("unknown argument %q", f.Arg(0))
	}
	at.Backup = *tools

	total := *megabytes << 20
	if total == 0 {
		if total, _ = memory.Machine(); total == 0 {
			return errors.New("cannot find out how much memory there is; use -memory")
		}
	}
	switch command {
	case "show", "write", "memory", "single":
	case "create":
		if err := processor(); err != nil {
			return err
		}
		return create(filepath.Join(*tools, "fdbcli"), at, *engine, *wait)
	default:
		f.Usage()
		return fmt.Errorf("unknown command %q", command)
	}
	plan, err := sizing.Make(total, *cores, !*alone)
	if err != nil {
		return err
	}
	switch command {
	case "show":
		fmt.Print(plan.Conf(at, *address))
		if err := processor(); err != nil {
			fmt.Fprintln(os.Stderr, "fundb-setup:", err)
		}
	case "memory":
		fmt.Println(plan.FunDB)
	case "write", "single":
		if err := processor(); err != nil {
			return err
		}
		if err := write(plan, at, *conf, *address, *force); err != nil || command == "write" {
			return err
		}
		if err := start("foundationdb"); err != nil {
			return err
		}
		if err := create(filepath.Join(*tools, "fdbcli"), at, *engine, *wait); err != nil {
			return err
		}
		if err := start("fundb"); err != nil {
			return err
		}
		fmt.Println("FunDB runs. Its options are in /etc/fundb/fundb.env, and the first password of root is in /etc/fundb/first-password:")
		fmt.Println("  mysql -h 127.0.0.1 -u root -p --get-server-public-key")
	}
	return nil
}

// start starts a service of systemd, now and with the machine.
func start(service string) error {
	if out, err := exec.Command("systemctl", "enable", "--now", service).CombinedOutput(); err != nil {
		return fmt.Errorf("systemctl enable --now %s: %w\n%s", service, err, out)
	}
	return nil
}

// processor returns an error if FoundationDB's programs would only end with "Illegal instruction".
func processor() error {
	b, err := os.ReadFile("/proc/cpuinfo")
	if err != nil || runtime.GOARCH != "amd64" {
		return nil
	}
	for line := range bytes.Lines(b) {
		if name, value, _ := bytes.Cut(line, []byte(":")); string(bytes.TrimSpace(name)) == "flags" {
			for _, flag := range bytes.Fields(value) {
				if string(flag) == "avx" {
					return nil
				}
			}
			return errors.New("the processor has no AVX, which the programs of FunDB and FoundationDB need. Processors since 2011 have it; a virtual machine may hide it, then give it another CPU model, such as \"host\"")
		}
	}
	return nil
}

func write(plan sizing.Plan, at sizing.Paths, conf, address string, force bool) error {
	if err := os.MkdirAll(filepath.Dir(conf), 0o755); err != nil {
		return err
	}
	text := []byte(plan.Conf(at, address))
	old, err := os.ReadFile(conf)
	switch {
	case errors.Is(err, fs.ErrNotExist):
	case err != nil:
		return err
	case bytes.Equal(old, text):
		fmt.Println(conf, "fits this machine already")
		return cluster(at, address)
	case !force:
		fmt.Println(conf, "is there already and stays as it is; -force replaces it")
		return cluster(at, address)
	default:
		was, is := count(old), len(plan.Processes)
		if was > is && busy(at.Data) {
			return fmt.Errorf("%s has %d processes and the new one would have %d. Their data has to move first: exclude them with fdbcli, see \"Shrinking FoundationDB\" in docs/operations.md", conf, was, is)
		}
		kept := conf + "." + time.Now().UTC().Format("20060102-150405")
		if err := os.WriteFile(kept, old, 0o644); err != nil {
			return err
		}
		fmt.Println("the old configuration is in", kept)
	}
	// All at once, because fdbmonitor reads it when it changes.
	if err := os.WriteFile(conf+".new", text, 0o644); err != nil {
		return err
	}
	if err := os.Rename(conf+".new", conf); err != nil {
		return err
	}
	fmt.Printf("%s is written for %d MiB of memory and %d cores; processes of FoundationDB: %d\n", conf, plan.Total>>20, plan.Cores, len(plan.Processes))
	return cluster(at, address)
}

// count returns how many processes a configuration has.
func count(conf []byte) (n int) {
	for line := range bytes.Lines(conf) {
		if bytes.HasPrefix(bytes.TrimSpace(line), []byte("[fdbserver.")) {
			n++
		}
	}
	return n
}

// cluster makes a cluster file, which FoundationDB changes itself when coordinators change.
func cluster(at sizing.Paths, address string) error {
	if _, err := os.Stat(at.Cluster); !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	if busy(at.Data) {
		return fmt.Errorf("there is data in %s, but no cluster file %s; restore it from a copy, such as that of a FunDB server", at.Data, at.Cluster)
	}
	if err := os.WriteFile(at.Cluster, []byte("fundb:"+rand.Text()+"@"+address+":4500\n"), 0o664); err != nil {
		return err
	}
	if u, err := user.Lookup(at.User); err == nil {
		uid, _ := strconv.Atoi(u.Uid)
		gid, _ := strconv.Atoi(u.Gid)
		if err := os.Chown(at.Cluster, uid, gid); err != nil {
			return err
		}
	}
	return nil
}

// busy tells whether FoundationDB has data in the directory. The files of its coordinators do not count,
// because they are there from the first start on.
func busy(data string) bool {
	for _, pattern := range []string{"storage-*", "log-*", "logqueue-*", "log2-*"} {
		if files, _ := filepath.Glob(filepath.Join(data, "*", pattern)); len(files) > 0 {
			return true
		}
	}
	return false
}

// create makes the database. FoundationDB refuses if it knows of one; if it has forgotten it although
// there is data, nothing must be done either.
func create(cli string, at sizing.Paths, engine string, wait time.Duration) error {
	ask := func(command string) (string, error) {
		out, err := exec.Command(cli, "-C", at.Cluster, "--timeout", "10", "--exec", command).CombinedOutput()
		return strings.TrimSpace(string(out)), err
	}
	if busy(at.Data) {
		fmt.Println("there is a database already")
		return nil
	}
	for end := time.Now().Add(wait); ; time.Sleep(time.Second) {
		out, err := ask("configure new single " + engine)
		switch {
		case strings.Contains(out, "Database created"):
			fmt.Println("database created, with one copy of the data on this machine")
			return nil
		case strings.Contains(out, "already exists"):
			fmt.Println("there is a database already")
			return nil
		case time.Now().After(end):
			return fmt.Errorf("FoundationDB does not answer: %s %v", out, err)
		}
	}
}
