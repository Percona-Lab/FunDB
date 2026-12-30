package sql

import (
	"errors"
	"net"
	"net/url"
	"os"
	paths "path"
	"regexp"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/export"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// Storage with the protocol of S3 has a name, by which statements refer to it, so that they
// need no credentials:
//
//	CREATE [OR REPLACE] SERVER [IF NOT EXISTS] name FOREIGN DATA WRAPPER s3 OPTIONS (option value, ...)
//	ALTER SERVER name OPTIONS (option value, ...)
//	DROP SERVER [IF EXISTS] name
//
//	option: HOST | PORT | DATABASE | USER | PASSWORD | OWNER | REGION | PATH_STYLE | SESSION_TOKEN
//
// As the server connects to what is given there, that needs SUPER. Tenants can only name
// the hosts of -tenant-storage-hosts.

const usualRegion = "us-east-1"

// exportPrivilege allows to export to S3, as FILE does too.
const exportPrivilege = "S3_EXPORT"

func (p *spParser) location(t token) *custom {
	replace := t.is("CREATE") && p.accept("OR", "REPLACE")
	if !t.isOne("CREATE", "ALTER", "DROP") || !p.accept("SERVER") {
		return nil
	}
	quiet := t.is("CREATE") && p.accept("IF", "NOT", "EXISTS") || t.is("DROP") && p.accept("IF", "EXISTS")
	name := p.serverName()
	if t.is("DROP") {
		p.end()
		return locationStatement(func(s *Session) error {
			err := s.db.ChangeLocation(name, func(x *store.Location) (*store.Location, error) {
				if x == nil {
					return nil, store.ErrNoLocation
				}
				return nil, nil
			})
			if quiet && errors.Is(err, store.ErrNoLocation) {
				s.noteError("Note", locationError(err, name))
				return nil
			}
			return locationError(err, name)
		})
	}
	if t.is("CREATE") {
		p.expect("FOREIGN", "DATA", "WRAPPER")
		if wrapper := p.serverName(); !strings.EqualFold(wrapper, "s3") {
			p.fail(unsupported("the foreign data wrapper " + wrapper))
		}
	}
	p.expect("OPTIONS", "(")
	defer func() { // the text near an error may have secrets
		if r := recover(); r != nil {
			var my *mysql.MyError
			if e, isError := r.(spError); isError && errors.As(e.error, &my) && my.Code == mysql.ER_PARSE_ERROR {
				r = spError{syntaxError("OPTIONS")}
			}
			panic(r)
		}
	}()
	options := map[string]string{}
	for {
		option := strings.ToUpper(p.name())
		switch option {
		case "HOST", "PORT", "DATABASE", "USER", "PASSWORD", "OWNER", "REGION", "PATH_STYLE", "SESSION_TOKEN":
		default:
			p.syntax()
		}
		if option == "PORT" || option == "PATH_STYLE" {
			options[option] = p.optionValue()
		} else {
			options[option] = p.quoted()
		}
		if p.accept(")") {
			break
		}
		p.expect(",")
	}
	p.end()
	return locationStatement(func(s *Session) error {
		err := s.db.ChangeLocation(name, func(x *store.Location) (*store.Location, error) {
			switch {
			case t.is("ALTER") && x == nil:
				return nil, store.ErrNoLocation
			case t.is("CREATE") && x != nil && !replace:
				return nil, store.ErrLocationExists
			case t.is("CREATE"):
				x = &store.Location{Name: name}
			}
			if err := s.setLocation(x, options); err != nil {
				return nil, err
			}
			_, err := s.bucket(x)
			return x, err
		})
		if quiet && errors.Is(err, store.ErrLocationExists) {
			s.noteError("Note", locationError(err, name))
			return nil
		}
		if err == nil && options["PASSWORD"] != "" && s.global.Secret == nil {
			s.note("Note", mysql.ER_UNKNOWN_ERROR, "The secret key is stored as it is. Start all servers with -secret-file to encrypt it.")
		}
		return locationError(err, name)
	})
}

// serverName reads a name, which can be in quotes.
func (p *spParser) serverName() string {
	if p.peek().kind != 's' {
		return p.shortName()
	}
	name := p.quoted()
	if tooLong(name) {
		p.fail(mysql.NewDefaultError(mysql.ER_TOO_LONG_IDENT, name))
	}
	return name
}

func locationStatement(run func(*Session) error) *custom {
	c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		a, err := s.rights()
		if err != nil {
			return nil, err
		}
		if err := a.needGlobal("SUPER", store.Super); err != nil {
			return nil, err
		}
		if err := run(s); err != nil {
			return nil, toMySQL(err)
		}
		return ok(1, 0), nil
	})
	c.ddl = true
	return c
}

func locationError(err error, name string) error {
	switch {
	case errors.Is(err, store.ErrLocationExists):
		return mysql.NewError(1476, "The foreign server, "+name+", you are trying to create already exists.")
	case errors.Is(err, store.ErrNoLocation):
		return mysql.NewError(1477, "The foreign server name you are trying to reference does not exist. Data source error:  "+name)
	}
	return err
}

func (s *Session) setLocation(x *store.Location, options map[string]string) (err error) {
	wrong := func(name string) error { return mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, name) }
	for name, v := range options {
		switch name {
		case "HOST":
			x.Host = v
		case "PORT":
			if x.Port, err = strconv.Atoi(v); err != nil || x.Port < 0 || x.Port > 65535 {
				return wrong(name)
			}
		case "DATABASE":
			x.Database = v
		case "USER":
			x.User = v
		case "PASSWORD":
			if x.Password, err = sealSecret(s.global.Secret, v); err != nil {
				return err
			}
		case "SESSION_TOKEN":
			if x.Token, err = sealSecret(s.global.Secret, v); err != nil {
				return err
			}
		case "OWNER":
			x.Owner = v
		case "REGION":
			x.Region = v
		case "PATH_STYLE":
			var on bool
			switch strings.ToUpper(v) {
			case "ON", "TRUE", "1":
				on = true
			case "OFF", "FALSE", "0":
			default:
				return wrong(name)
			}
			x.PathStyle = &on
		}
	}
	return nil
}

// bucket returns what x stands for, if the session may use that. It still lacks what a
// statement says.
func (s *Session) bucket(x *store.Location) (*export.Bucket, error) {
	b := &export.Bucket{Region: x.Region, Key: x.User}
	if b.Region == "" {
		b.Region = usualRegion
	}
	database := x.Database
	if database == "" {
		database = x.Name
	}
	b.Name, b.Prefix, _ = strings.Cut(database, "/")
	if b.Prefix != "" && !strings.HasSuffix(b.Prefix, "/") {
		b.Prefix += "/"
	}
	if x.Host != "" {
		if b.Endpoint = x.Host; !strings.Contains(x.Host, "://") {
			b.Endpoint = "https://" + x.Host
		}
		if x.Port != 0 {
			u, err := url.Parse(b.Endpoint)
			if err != nil || u.Port() != "" {
				return nil, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "HOST")
			}
			u.Host = net.JoinHostPort(u.Hostname(), strconv.Itoa(x.Port))
			b.Endpoint = u.String()
		}
	}
	host := "s3." + b.Region + ".amazonaws.com"
	if b.Endpoint != "" {
		u, err := url.Parse(b.Endpoint)
		if err != nil {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "HOST")
		}
		host = strings.ToLower(u.Hostname())
		if s.db.IsTenant() && u.Scheme != "https" {
			return nil, notForTenants("addresses without https")
		}
	}
	// The certificates of Amazon do not cover names with several parts.
	b.PathStyle = !strings.HasSuffix(host, ".amazonaws.com") || strings.Contains(b.Name, ".")
	if x.PathStyle != nil {
		b.PathStyle = *x.PathStyle
	}
	if err := b.Check(); err != nil {
		return nil, mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to SERVER: "+err.Error())
	}
	if s.db.IsTenant() && !hostAllowed(s.global.StorageHosts, host) {
		return nil, notForTenants("the host " + host)
	}
	var err error
	if b.Secret, err = openSecret(s.global.Secret, x.Password); err == nil {
		b.Token, err = openSecret(s.global.Secret, x.Token)
	}
	if err != nil {
		return nil, mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "The secret key of server '"+x.Name+"' cannot be decrypted with the -secret-file of this server")
	}
	if b.Key == "" && !s.db.IsTenant() {
		b.Key, b.Secret, b.Token = os.Getenv("AWS_ACCESS_KEY_ID"), os.Getenv("AWS_SECRET_ACCESS_KEY"), os.Getenv("AWS_SESSION_TOKEN")
	}
	return b, nil
}

func notForTenants(what string) error {
	return mysql.NewError(mysql.ER_OPTION_PREVENTS_STATEMENT, "The operator does not let tenants export to "+what+"; see the option -tenant-storage-hosts")
}

// hostAllowed tells whether one of the patterns, in which * stands for anything, fits.
func hostAllowed(patterns []string, host string) bool {
	for _, p := range patterns {
		if fits, err := paths.Match(strings.ToLower(strings.TrimSpace(p)), host); err == nil && fits {
			return true
		}
	}
	return false
}

// locationTable is mysql.servers, without the secrets.
func (s *Session) locationTable() *listing {
	return lazily("Server_name Host Db Username Password Port# Socket Wrapper Owner Region Path_style", func() (rows []store.Row, err error) {
		list, err := s.db.Locations()
		for _, x := range list {
			password, style := "", any(nil)
			if x.Password != "" {
				password = "<secret>"
			}
			if x.PathStyle != nil {
				style = yn(*x.PathStyle)
			}
			rows = append(rows, listed(x.Name, x.Host, x.Database, x.User, password, x.Port, "", "s3", x.Owner, x.Region, style))
		}
		return rows, err
	})
}

var serverText = regexp.MustCompile(`(?is)\b(CREATE|ALTER)\b.*\bSERVER\b.*\bOPTIONS\b`)

// withoutKeys hides the values of options in CREATE SERVER and ALTER SERVER, wherever they
// are in the text, unless they are known to be harmless.
func withoutKeys(text string) string {
	lower := strings.ToLower(text)
	if !strings.Contains(lower, "server") || !strings.Contains(lower, "options") {
		return text
	}
	out, from, inside := "", 0, false
	l := &lexer{text: text}
	var before token
	for t := l.next(); t.kind != 0; t = l.next() {
		switch {
		case t.is("SERVER") && before.isOne("CREATE", "ALTER", "REPLACE"):
			inside = true
		case t.text == ";":
			inside = false
		case inside && t.kind == 's' && !before.isOne("SERVER", "EXISTS", "WRAPPER", "HOST", "DATABASE", "USER", "OWNER", "REGION"):
			out, from = out+text[from:t.at]+"<secret>", l.at
		case !inside && t.kind == 's' && serverText.MatchString(text[t.at:l.at]): // for PREPARE
			out, from = out+text[from:t.at]+"<secret>", l.at
		}
		before = t
	}
	return out + text[from:]
}
