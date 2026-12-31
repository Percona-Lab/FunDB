package server

import (
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha1"
	"crypto/sha256"
	"crypto/subtle"
	"crypto/tls"
	"crypto/x509"
	"encoding/pem"
	"errors"
	"log/slog"
	"net"
	"reflect"
	"slices"
	"strconv"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/server"
	"github.com/pingcap/tidb/pkg/parser/auth"

	"github.com/Percona-Lab/FunDB/internal/sql"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// The protocol library checks logins against raw passwords. FunDB stores only
// hashes, so it does that part itself: login finds the account for a user and
// host, and provider talks to the client.

// login is the authentication of one connection. It is the library's
// AuthenticationHandler.
type login struct {
	front   *Server // that the client has connected to
	server  *Server // that has the account: front or that of a tenant
	leave   func()  // to call when the connection no longer needs server
	session *handler
	host    string   // for messages and USER()
	hosts   []string // all that accounts may name
	user    string
	account *store.Account // nil: there is none
}

func (s *Server) newLogin(c net.Conn, session *handler) *login {
	l := &login{front: s, server: s, leave: func() {}, session: session}
	host, _, err := net.SplitHostPort(c.RemoteAddr().String())
	if err != nil {
		host = "localhost" // a socket
	}
	ip := net.ParseIP(host)
	if ip != nil {
		if v4 := ip.To4(); v4 != nil {
			ip = v4
		}
		host = ip.String()
	}
	l.host, l.hosts = host, []string{host}
	if ip == nil || ip.IsLoopback() {
		l.host, l.hosts = "localhost", append(l.hosts, "localhost")
	}
	return l
}

// route finds the instance that a user belongs to. The operator's accounts come
// first.
func (l *login) route(user string) error {
	to, leave := l.front, func() {}
	if l.front.Tenants != nil {
		c, err := l.front.DB.Current()
		if err != nil {
			return err
		}
		if !c.HasUser(user) {
			t, left, err := l.front.Tenants.enter(user)
			if err != nil {
				slog.Warn("cannot start a tenant", "user", user, "error", err)
				return err
			}
			if t != nil {
				to, leave = t, left
			}
		}
	}
	if to != l.server {
		l.session.Session = l.session.Move(to.DB, &to.settings)
	}
	l.leave()
	l.server, l.leave = to, leave
	return nil
}

// GetCredential looks the account up. For users that do not exist the client
// goes through the same exchange as others.
func (l *login) GetCredential(user string) (server.Credential, bool, error) {
	if err := l.route(user); err != nil {
		return server.Credential{}, false, err
	}
	c, err := l.server.DB.Current()
	if err != nil {
		return server.Credential{}, false, err
	}
	if l.server.settings.Adopt(c.Compat) || l.session.Compat() != c.Compat {
		l.session.Session = l.session.Move(l.server.DB, &l.server.settings)
	}
	l.user, l.account = user, c.Login(user, l.hosts)
	plugin := l.server.AuthPlugin()
	if l.account != nil {
		plugin = l.account.Plugin
	}
	// The library wants a password, but does not get to use it.
	return server.Credential{Passwords: []string{"unused"}, AuthPluginName: plugin}, true, nil
}

func (l *login) OnAuthSuccess(*server.Conn) error  { return nil }
func (l *login) OnAuthFailure(*server.Conn, error) {}

func (l *login) denied(using bool) error {
	word := "NO"
	if using {
		word = "YES"
	}
	return mysql.NewDefaultError(mysql.ER_ACCESS_DENIED_ERROR, l.user, l.host, word)
}

// provider is the library's AuthenticationProvider.
type provider struct {
	server *Server
	key    *rsa.PrivateKey // protects passwords on connections without TLS
	public []byte
}

func newProvider(s *Server, key *rsa.PrivateKey) (*provider, error) {
	der, err := x509.MarshalPKIXPublicKey(&key.PublicKey)
	if err != nil {
		return nil, err
	}
	return &provider{s, key, pem.EncodeToMemory(&pem.Block{Type: "PUBLIC KEY", Bytes: der})}, nil
}

func (p *provider) Validate(plugin string) bool { return slices.Contains(sql.AuthPlugins, plugin) }

// netConn returns the connection below TLS.
func netConn(c *server.Conn) net.Conn {
	if t, isTLS := transport(c).(*tls.Conn); isTLS {
		return t.NetConn()
	}
	return transport(c)
}

// transport returns the connection without its patient.
func transport(c *server.Conn) net.Conn {
	if p, waits := c.Conn.Conn.(*patient); waits {
		return p.Conn
	}
	return c.Conn.Conn
}

// saltOf reads the random bytes that the client was asked to use. The library
// does not hand them out.
func saltOf(c *server.Conn) []byte {
	return reflect.ValueOf(c).Elem().FieldByName("salt").Bytes()
}

func noPassword(data []byte) bool { return len(data) == 0 || len(data) == 1 && data[0] == 0 }

// Authenticate implements server.AuthenticationProvider.
func (p *provider) Authenticate(c *server.Conn, plugin string, data []byte) error {
	v, known := p.server.logins.Load(netConn(c))
	if !known {
		return errors.New("a connection without login")
	}
	l := v.(*login)
	_, isTLS := transport(c).(*tls.Conn)
	if !isTLS && !isInner(transport(c)) && !isSocket(transport(c)) && l.server.settings.SecureTransportRequired() {
		return mysql.NewError(3159, "Connections using insecure transport are prohibited while --require_secure_transport=ON.")
	}
	a := l.account
	using, valid := !noPassword(data), false
	hashes := [][]byte{nil}
	if a != nil {
		if hashes = [][]byte{a.Hash}; len(a.Older) > 0 {
			hashes = append(hashes, a.Older)
		}
	}
	switch {
	case !using:
		valid = a != nil && len(a.Hash) == 0
	case plugin == mysql.AUTH_NATIVE_PASSWORD:
		for _, h := range hashes {
			if len(h) == 0 {
				continue
			}
			if want, err := mysql.DecodePasswordHex(string(h)); err == nil && mysql.CompareNativePassword(data, want, saltOf(c)) {
				valid = true
			}
		}
	case plugin == mysql.AUTH_CACHING_SHA2_PASSWORD:
		var err error
		if valid, err = p.cachingSHA2(c, l, hashes, data); err != nil {
			return err
		}
	}
	switch {
	case !valid, a.TLS && !isTLS && !isInner(transport(c)):
		return l.denied(using)
	case a.Locked:
		return mysql.NewError(accountLocked, "Access denied for user '"+l.user+"'@'"+l.host+"'. Account is locked.")
	}
	expired := a.Expired || a.Lifetime != nil && *a.Lifetime > 0 && time.Since(a.Changed) > time.Duration(*a.Lifetime)*24*time.Hour
	if expired && !c.HasCapability(canHandleExpired) {
		return mysql.NewError(mysql.ER_MUST_CHANGE_PASSWORD_LOGIN, "Your password has expired. To log in you must change it using a client that supports expired passwords.")
	}
	if m := l.server.settings.Meter; m != nil && !m.MayConnect(l.server.settings.Connections()) {
		return mysql.NewDefaultError(mysql.ER_CON_COUNT_ERROR)
	}
	if l.server.settings.Full() {
		return mysql.NewDefaultError(mysql.ER_OUT_OF_RESOURCES)
	}
	m := l.server.settings.Accounts.Of(a)
	if !m.Connect() {
		return mysql.NewError(mysql.ER_USER_LIMIT_REACHED, "User '"+a.Name.User+"' has exceeded the 'max_user_connections' resource (current value: "+strconv.Itoa(a.Limits.Connections)+")")
	}
	l.session.SignIn(sql.Login{User: l.user, Host: l.host, Account: a.Name, Expired: expired, Meter: m})
	return nil
}

const (
	// canHandleExpired is CLIENT_CAN_HANDLE_EXPIRED_PASSWORDS.
	canHandleExpired = 1 << 22
	// accountLocked is ER_ACCOUNT_HAS_BEEN_LOCKED.
	accountLocked = 3118
)

// Parts of the exchange of caching_sha2_password.
const (
	moreData  = 1
	askForKey = 2
	fastDone  = 3
	sendFull  = 4
)

// remembered is SHA256(SHA256(password)) of an account that has logged in, which
// is enough to check later logins without the slow stored hash.
type remembered struct {
	hash   string // the stored one it belongs to
	digest []byte
}

func (p *provider) cachingSHA2(c *server.Conn, l *login, hashes [][]byte, scramble []byte) (bool, error) {
	if l.account != nil {
		if v, known := l.server.passwords.Load(l.account.Name); known {
			if r := v.(remembered); r.hash == string(l.account.Hash) && fits(r.digest, saltOf(c), scramble) {
				return true, say(c, fastDone)
			}
		}
	}
	if err := say(c, sendFull); err != nil {
		return false, err
	}
	password, err := c.ReadPacket()
	if err != nil {
		return false, err
	}
	_, encrypted := transport(c).(*tls.Conn)
	// Over a socket most clients send the password as it is, but some, such as PHP, encrypt it.
	if asks := len(password) == 1 && password[0] == askForKey; !encrypted && (asks || !isSocket(transport(c))) {
		if asks {
			if err := say(c, p.public...); err != nil {
				return false, err
			}
			if password, err = c.ReadPacket(); err != nil {
				return false, err
			}
		}
		if password, err = rsa.DecryptOAEP(sha1.New(), nil, p.key, password, nil); err != nil {
			return false, nil
		}
		salt := saltOf(c)
		for i := range password {
			password[i] ^= salt[i%len(salt)]
		}
	}
	if n := len(password); n > 0 && password[n-1] == 0 {
		password = password[:n-1]
	}
	valid := false
	for i, h := range hashes {
		if len(h) == 0 {
			h = decoy
		}
		same, err := auth.CheckHashingPassword(h, string(password), mysql.AUTH_CACHING_SHA2_PASSWORD)
		if err != nil || !same || l.account == nil || len(hashes[i]) == 0 {
			continue
		}
		if valid = true; i == 0 {
			first := sha256.Sum256(password)
			second := sha256.Sum256(first[:])
			l.server.passwords.Store(l.account.Name, remembered{string(h), second[:]})
		}
	}
	return valid, nil
}

// decoy takes as long to check as the hash of a real password. Nobody knows what
// it is the hash of.
var decoy = []byte(auth.NewHashPassword(rand.Text(), mysql.AUTH_CACHING_SHA2_PASSWORD))

// say sends one packet of the exchange.
func say(c *server.Conn, data ...byte) error {
	if err := c.WritePacket(append([]byte{0, 0, 0, 0, moreData}, data...)); err != nil {
		return err
	}
	return c.Flush()
}

// fits checks the answer SHA256(password) XOR SHA256(digest + salt).
func fits(digest, salt, answer []byte) bool {
	if len(answer) != sha256.Size {
		return false
	}
	mask := sha256.Sum256(append(slices.Clone(digest), salt...))
	for i := range mask {
		mask[i] ^= answer[i]
	}
	again := sha256.Sum256(mask[:])
	return subtle.ConstantTimeCompare(again[:], digest) == 1
}

// Prepare makes sure that there is somebody who can log in: without any accounts
// it creates user@'%' with all privileges. It returns that account, or nil if
// there are only others. With reset it gets the password also if it exists.
func Prepare(db *store.DB, user, password, plugin string, reset bool) (*store.Account, error) {
	name := store.AccountName{User: user, Host: "%"}
	c, err := db.Current()
	if err != nil {
		return nil, err
	}
	if len(c.Accounts) == 0 || reset {
		hash, err := sql.HashPassword(plugin, password)
		if err != nil {
			return nil, err
		}
		err = db.ChangeAccounts(func(_ *store.Catalog, all *store.Accounts) error {
			if a := all.Edit(name); a != nil && reset {
				a.Plugin, a.Hash, a.Older, a.Locked, a.Expired, a.Changed = plugin, hash, nil, false, false, time.Now().UTC().Truncate(time.Second)
			} else if len(all.Names()) == 0 || reset {
				all.Put(sql.Administrator(name, plugin, hash))
			}
			return nil
		})
		if err != nil {
			return nil, err
		}
		if c, err = db.Current(); err != nil {
			return nil, err
		}
		return c.Account(name), nil
	}
	a := c.Account(name)
	if a != nil && password != "" && !matches(a, password) {
		slog.Warn("the password in FUNDB_PASSWORD is not the one of the account; use ALTER USER or -reset-password to change that", "account", name.String())
	}
	return a, nil
}

func matches(a *store.Account, password string) bool {
	if a.Plugin == mysql.AUTH_NATIVE_PASSWORD {
		h, err := sql.HashPassword(a.Plugin, password)
		return err == nil && string(h) == string(a.Hash)
	}
	same, err := auth.CheckHashingPassword(a.Hash, password, a.Plugin)
	return same && err == nil
}
