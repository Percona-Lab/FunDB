package test

import (
	"bytes"
	"io"
	"net"
	osexec "os/exec"
	"strings"
	"testing"
)

// TestDefaultDump writes a dump without any options that help FunDB, and loads it again.
func TestDefaultDump(t *testing.T) {
	if _, err := osexec.LookPath("mysqldump"); err != nil {
		t.Skip("no mysqldump")
	}
	c := both(t)[0]
	exec(t, c, "CREATE TABLE a (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(20), KEY (name))")
	exec(t, c, "INSERT INTO a (name) VALUES ('one'), ('two'), ('three')")
	// The definer is that of nearly every dump of MySQL. There is only root@'%' here.
	exec(t, c, "CREATE DEFINER=`root`@`localhost` SQL SECURITY DEFINER VIEW v AS SELECT name, CURRENT_USER() AS who FROM a")
	exec(t, c, "CREATE DEFINER=`root`@`localhost` TRIGGER g BEFORE INSERT ON a FOR EACH ROW SET NEW.name = UPPER(NEW.name)")
	exec(t, c, "CREATE DEFINER=`nobody`@`localhost` SQL SECURITY DEFINER VIEW lost AS SELECT 1 AS x")
	fails(t, c, 1449, "SELECT * FROM lost")
	exec(t, c, "DROP VIEW lost")
	run := func(in io.Reader, program string, args ...string) string {
		t.Helper()
		host, port, _ := net.SplitHostPort(addr)
		var out, errs bytes.Buffer
		p := osexec.Command(program, append([]string{"-h" + host, "-P" + port, "-uroot", "--password=secret"}, args...)...)
		p.Stdin, p.Stdout, p.Stderr = in, &out, &errs
		if err := p.Run(); err != nil {
			t.Fatalf("%s %q: %v %s", program, args, err, errs.String())
		}
		return out.String()
	}
	for _, extra := range [][]string{nil, {"--column-statistics=1"}, {"--single-transaction"}} {
		if extra != nil && strings.Contains(run(nil, "mysqldump", "--version"), "MariaDB") && extra[0] == "--column-statistics=1" {
			continue
		}
		dump := run(nil, "mysqldump", append(extra, t.Name())...)
		exec(t, c, "DROP VIEW v")
		exec(t, c, "DROP TABLE a")
		run(strings.NewReader(dump), "mysql", t.Name())
		want(t, c, []string{"one|root@%", "three|root@%", "two|root@%"}, "SELECT * FROM v ORDER BY 1")
	}
	exec(t, c, "INSERT INTO a (name) VALUES ('four')")
	want(t, c, []string{"FOUR"}, "SELECT name FROM a WHERE id > 3")
}
