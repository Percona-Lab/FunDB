package sizing

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Whatever the machine, the parts fit into it, each process fits into its limit, and a larger machine
// gives nobody less in total.
func TestMake(t *testing.T) {
	for _, cores := range []int{1, 2, 4, 8, 16, 64} {
		var before int64
		for total := int64(900 * mb); total < 300<<30; total = total * 11 / 10 {
			for _, shared := range []bool{false, true} {
				p, err := Make(total, cores, shared)
				if err != nil {
					t.Fatalf("%d MB, %d cores: %v", total/mb, cores, err)
				}
				sum := p.System + p.FunDB
				for _, one := range p.Processes {
					sum += one.Limit
					need := base + float64(one.Cache)*perCache + float64(one.Queue)*perQueue
					if need > float64(one.Limit) || (one.Cache > 0) != hasData(one.Class) || one.Queue < leastQueue || one.Queue > fullQueue {
						t.Fatalf("%d MB, %d cores: %+v", total/mb, cores, one)
					}
				}
				if sum > total {
					t.Fatalf("%d MB, %d cores: %d MB used", total/mb, cores, sum/mb)
				}
				if shared {
					if p.FunDB < before {
						t.Fatalf("%d MB: FunDB has less than on a smaller machine", total/mb)
					}
					before = p.FunDB
				}
				for _, one := range p.Processes {
					// Otherwise fdbserver does not start.
					limit, cache := int64(defaultLimit), int64(defaultCache)
					for line := range strings.Lines(one.Settings()) {
						name, value, _ := strings.Cut(strings.TrimSpace(line), " = ")
						switch n, _ := size(value); name {
						case "memory":
							limit = n
						case "cache-memory":
							cache = n
						}
					}
					if limit <= cache {
						t.Fatalf("%d MB, %d cores: %s", total/mb, cores, one.Settings())
					}
				}
				if conf := p.Conf(Paths{User: "u"}, "127.0.0.1"); strings.Count(conf, "\n[fdbserver.") != len(p.Processes) {
					t.Fatal(conf)
				}
			}
		}
	}
	for cores, want := range map[int]string{1: "", 2: "", 4: "storage,transaction", 8: "storage,storage,transaction,stateless"} {
		p, err := Make(16<<30, cores, true)
		if err != nil {
			t.Fatal(err)
		}
		var got []string
		for _, one := range p.Processes {
			got = append(got, one.Class)
		}
		if strings.Join(got, ",") != want {
			t.Errorf("%d cores: %q", cores, got)
		}
	}
	if p, _ := Make(2<<30, 16, true); len(p.Processes) != 1 {
		t.Errorf("2 GB: %d processes", len(p.Processes))
	}
	if _, err := Make(500*mb, 1, true); err == nil {
		t.Fatal("500 MB are enough")
	}
}

// What a server takes for itself beside a FoundationDB that has been set up here is what the plan gives it.
func TestBeside(t *testing.T) {
	for _, total := range []int64{960 * mb, 1950 * mb, 3900 * mb, 7900 * mb} {
		p, err := Make(total, 2, true)
		if err != nil {
			t.Fatal(err)
		}
		proc := t.TempDir()
		for i, one := range p.Processes {
			args := []string{"/usr/sbin/fdbserver"}
			for line := range strings.Lines(p.Knobs() + one.Settings()) {
				name, value, _ := strings.Cut(strings.TrimSpace(line), " = ")
				args = append(args, "--"+name, value) // as fdbmonitor does
			}
			write(t, proc, string(rune('1'+i)), args)
		}
		write(t, proc, "77", []string{"/usr/bin/vi", "fdbserver"})
		others, n := neighbours(proc)
		got, fits := Beside(total, others)
		if n != len(p.Processes) || !fits || got < p.FunDB*95/100 || got > p.FunDB*110/100 {
			t.Errorf("%d MB: %d processes that need %d MB, FunDB takes %d MB of %d, %v", total/mb, n, others/mb, got/mb, p.FunDB/mb, fits)
		}
	}
	// The defaults of FoundationDB are too much for 2 GB.
	proc := t.TempDir()
	write(t, proc, "5", []string{"fdbserver", "-p", "127.0.0.1:4500"})
	others, _ := neighbours(proc)
	if got, fits := Beside(2<<30, others); fits || got != (2<<30)/5 {
		t.Errorf("%d MB beside %d MB, %v", got/mb, others/mb, fits)
	}
	if _, fits := Beside(16<<30, others); !fits {
		t.Error("16 GB are too little for one process")
	}
}

func write(t *testing.T, proc, pid string, args []string) {
	t.Helper()
	dir := filepath.Join(proc, pid)
	if err := os.Mkdir(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "cmdline"), []byte(strings.Join(args, "\x00")+"\x00"), 0o644); err != nil {
		t.Fatal(err)
	}
}

func TestSize(t *testing.T) {
	for s, want := range map[string]int64{"8GiB": 8 << 30, "500": 500 << 20, "1GB": 1e9, "100MiB": 100 << 20, "7B": 7, "x": 0, "": 0, "5XB": 0} {
		if got, _ := size(s); got != want {
			t.Errorf("%q: %d", s, got)
		}
	}
}
