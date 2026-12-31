package test

import (
	"database/sql"
	"fmt"
	"net"
	"os"
	command "os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// over connects by a Unix socket.
func over(t *testing.T, path, login string) *sql.DB {
	t.Helper()
	c, err := sql.Open("mysql", login+"@unix("+path+")/")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	return c
}

func TestUnixSocket(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "fundb.sock")
	port, other := freePort(t), freePort(t)
	p := startFunDB(t, "-socket", path, "-tenants", "all")
	root := over(t, path, "root")
	host, tcp, _ := net.SplitHostPort(one(t, p.DB, "SELECT CONCAT(@@bind_address, ':', @@port)"))
	want(t, root, []string{"root@localhost|" + path + "|" + tcp + "|0"}, "SELECT USER(), @@socket, @@port, @@skip_networking")
	want(t, root, []string{"localhost"}, "SELECT host FROM information_schema.processlist WHERE id = CONNECTION_ID()")

	// Who may connect: an account for localhost, not one for an address.
	exec(t, root, "CREATE USER near@localhost IDENTIFIED BY 'secret'")
	exec(t, root, "CREATE USER address@'127.0.0.1' IDENTIFIED BY 'secret'")
	exec(t, root, "CREATE USER encrypted IDENTIFIED BY 'secret' REQUIRE SSL")
	exec(t, root, "CREATE USER native@localhost IDENTIFIED WITH mysql_native_password BY 'secret'")
	exec(t, root, "CREATE USER single IDENTIFIED BY 'secret' WITH MAX_USER_CONNECTIONS 1")
	for range 2 { // the second time the password is known already
		want(t, over(t, path, "near:secret"), []string{"near@localhost|near@localhost"}, "SELECT USER(), CURRENT_USER()")
		want(t, over(t, path, "native:secret"), []string{"native@localhost"}, "SELECT USER()")
	}
	for login, code := range map[string]string{"near:wrong": "1045", "near": "1045", "address:secret": "1045", "encrypted:secret": "1045", "nobody:x": "1045"} {
		if err := over(t, path, login).Ping(); err == nil || !strings.Contains(err.Error(), code) {
			t.Errorf("%s: %v", login, err)
		}
	}
	single := session(t, over(t, path, "single:secret"))
	if err := over(t, path, "single:secret").Ping(); err == nil || !strings.Contains(err.Error(), "1226") {
		t.Error("a second connection:", err)
	}
	single.Close()

	// A socket is as good as TLS.
	exec(t, root, "SET GLOBAL require_secure_transport = ON")
	far, err := sql.Open("mysql", "root@tcp("+net.JoinHostPort(host, tcp)+")/")
	if err != nil {
		t.Fatal(err)
	}
	defer far.Close()
	if err := far.Ping(); err == nil || !strings.Contains(err.Error(), "3159") {
		t.Error("without TLS:", err)
	}
	want(t, over(t, path, "near:secret"), []string{"1"}, "SELECT 1")
	exec(t, root, "SET GLOBAL require_secure_transport = OFF")

	// Tenants with a port have a socket next to it, those with a user the same one.
	exec(t, root, fmt.Sprintf("CREATE TENANT shop ADMIN 'ann' IDENTIFIED BY 'a' PORT %d", port))
	exec(t, root, "CREATE TENANT blog USER 'bob' IDENTIFIED BY 'b'")
	at := fmt.Sprintf("%s.%d", path, port)
	shop := over(t, at, "ann:a")
	for begin := time.Now(); shop.Ping() != nil; time.Sleep(50 * time.Millisecond) {
		if time.Since(begin) > 10*time.Second {
			t.Fatal(shop.Ping())
		}
	}
	want(t, shop, []string{fmt.Sprintf("ann@localhost|%s|%d", at, port)}, "SELECT USER(), @@socket, @@port")
	want(t, over(t, path, "bob:b"), []string{"bob@localhost|" + path}, "SELECT USER(), @@socket")
	if err := over(t, path, "ann:a").Ping(); err == nil {
		t.Error("a user of a tenant with a port got in at the socket of the instance")
	}
	exec(t, root, fmt.Sprintf("ALTER TENANT shop PORT %d", other))
	for begin := time.Now(); ; time.Sleep(50 * time.Millisecond) {
		_, gone := os.Stat(at)
		if over(t, fmt.Sprintf("%s.%d", path, other), "ann:a").Ping() == nil && gone != nil {
			break
		}
		if time.Since(begin) > 10*time.Second {
			t.Fatal("the socket did not move")
		}
	}

	// A second server cannot have it, and a killed one leaves it to the next.
	binary := p.cmd.Path
	args := []string{"-listen", "", "-socket", path, "-cluster-file", os.Getenv("FDB_CLUSTER_FILE"), "-keyspace", fmt.Sprintf("socket-%d", time.Now().UnixNano())}
	if out, err := command.Command(binary, args...).CombinedOutput(); err == nil || !strings.Contains(string(out), "another server") {
		t.Errorf("%v: %s", err, out)
	}
	want(t, root, []string{"1"}, "SELECT 1")
	p.cmd.Process.Kill()
	p.cmd.Wait()
	if _, err := os.Stat(path); err != nil {
		t.Fatal(err)
	}
	next := command.Command(binary, args...)
	next.Stderr = os.Stderr
	if err := next.Start(); err != nil {
		t.Fatal(err)
	}
	defer next.Process.Kill()
	alone := over(t, path, "root")
	for begin := time.Now(); alone.Ping() != nil; time.Sleep(50 * time.Millisecond) {
		if time.Since(begin) > 10*time.Second {
			t.Fatal(alone.Ping())
		}
	}
	want(t, alone, []string{"1|0||" + path}, "SELECT @@skip_networking, @@port, @@bind_address, @@socket")
	alone.Close()
	next.Process.Signal(os.Interrupt)
	if err := next.Wait(); err != nil {
		t.Error(err)
	}
	for _, name := range []string{path, path + ".lock"} {
		if _, err := os.Lstat(name); err == nil {
			t.Error(name, "stays")
		}
	}
}
