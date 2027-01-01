package test

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/x509"
	"encoding/pem"
	"math/big"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/go-mysql-org/go-mysql/client"
)

// TestTLS uses an encrypted connection for commands of many sizes and for
// several users.
func TestTLS(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	exec(t, c, "CREATE USER tls1 IDENTIFIED BY 'a', tls2 IDENTIFIED BY 'b'")
	exec(t, c, "ALTER USER tls1 REQUIRE SSL")
	t.Cleanup(func() { exec(t, c, "DROP USER tls1, tls2") })
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	x := &x509.Certificate{SerialNumber: big.NewInt(1), NotAfter: time.Now().Add(time.Hour)}
	cert, err := x509.CreateCertificate(rand.Reader, x, x, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	private, err := x509.MarshalPKCS8PrivateKey(key)
	if err != nil {
		t.Fatal(err)
	}
	h := how{cert: filepath.Join(t.TempDir(), "cert.pem"), key: filepath.Join(t.TempDir(), "key.pem")}
	for name, b := range map[string]*pem.Block{h.cert: {Type: "CERTIFICATE", Bytes: cert}, h.key: {Type: "PRIVATE KEY", Bytes: private}} {
		if err := os.WriteFile(name, pem.EncodeToMemory(b), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	at := started(t, keyspace, "secret", h).addr
	for range 2 { // the second time the password is known already
		p, err := client.Connect(at, "tls1", "a", "", func(c *client.Conn) error {
			c.UseSSL(true)
			return nil
		})
		if err != nil {
			t.Fatal(err)
		}
		one := func(q, want string) {
			t.Helper()
			r, err := p.Execute(q)
			if err != nil {
				t.Fatal(err)
			}
			if got, _ := r.GetString(0, len(r.Fields)-1); got != want {
				t.Errorf("%.80s: got %.80q, want %.80q", q, got, want)
			}
		}
		for _, n := range []int{1, 480, 490, 500, 501, 502, 503, 504, 505, 510, 5000, 16384, 70000, 1 << 20} {
			one("SELECT LENGTH('"+strings.Repeat("x", n)+"')", strconv.Itoa(n))
		}
		one("SHOW STATUS LIKE 'Ssl_version'", "TLSv1.3")
		one("SELECT REPEAT('y', 100000)", strings.Repeat("y", 100000))
		if err := p.ChangeUser("tls2", "b", ""); err != nil {
			t.Fatal(err)
		}
		one("SELECT CURRENT_USER()", "tls2@%")
		if err := p.ChangeUser("tls1", "a", ""); err != nil {
			t.Fatal(err)
		}
		one("SHOW STATUS LIKE 'Ssl_version'", "TLSv1.3")
		p.Close()
	}
	if p, err := client.Connect(at, "tls1", "a", ""); err == nil {
		p.Close()
		t.Error("REQUIRE SSL let a client in without")
	}
}
