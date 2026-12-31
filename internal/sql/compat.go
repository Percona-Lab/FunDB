package sql

import (
	"cmp"
	"errors"
	"log/slog"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/charset"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// An instance behaves like one of several databases where they differ, see
// store.Compat. A session keeps the mode that it began with. What does not
// change the meaning of anything that is valid elsewhere is in all modes, like
// MariaDB's RETURNING.

// compatMode is the setting for it.
const compatMode = "fundb_compatibility"

const ownVersion = "FunDB-0.1.0"

// versions are what FunDB reports as its version: that of the server with which
// its behaviour was compared, which tells clients what they can rely on.
var versions = [...]string{store.MySQL97: "9.7.4-" + ownVersion, store.MySQL80: "8.0.46-" + ownVersion, store.MariaDB: "13.1.2-MariaDB-" + ownVersion}

// VersionOf returns the version that an instance reports in a mode.
func VersionOf(c store.Compat) string { return versions[c] }

// logVersion is the version in the binary log, whose format is that of MySQL 8.4.
const logVersion = "8.4.0-" + ownVersion

// mariaMode is MariaDB's default sql_mode.
const mariaMode = "STRICT_TRANS_TABLES,ERROR_FOR_DIVISION_BY_ZERO,NO_AUTO_CREATE_USER,NO_ENGINE_SUBSTITUTION"

const mariaCollation = "utf8mb4_uca1400_ai_ci"

// compatDefaults are the defaults of variables where they are not those of MySQL 9.7.
var compatDefaults = [...]map[string]store.Value{
	store.MySQL80: {"explain_format": store.StringValue("TRADITIONAL")},
	store.MariaDB: {"sql_mode": store.StringValue(mariaMode), "group_concat_max_len": store.IntValue(1 << 20), "sort_buffer_size": store.IntValue(2 << 20), "max_error_count": store.IntValue(64),
		"lock_wait_timeout": store.IntValue(86400), "innodb_snapshot_isolation": store.IntValue(1), "local_infile": store.IntValue(1), "max_length_for_sort_data": store.IntValue(1024), "optimizer_prune_level": store.IntValue(2), "table_open_cache": store.IntValue(2000),
		"collation_server": store.StringValue(mariaCollation), "collation_database": store.StringValue(mariaCollation), "collation_connection": store.StringValue(mariaCollation),
		"default_collation_for_utf8mb4": store.StringValue(mariaCollation)},
}

// The parser refuses names of collations that it does not know. Which of these mean
// something here is up to collationFor.
func init() {
	for i, weights := range []string{"ai_ci", "ai_cs", "as_ci", "as_cs", "nopad_ai_ci", "nopad_ai_cs", "nopad_as_ci", "nopad_as_cs"} {
		charset.AddCollation(&charset.Collation{ID: 2048 + i, CharsetName: "utf8", Name: "utf8mb3_uca1400_" + weights, Sortlen: 8})
		for _, prefix := range []string{"", charsetName + "_"} { // the full name has the number
			charset.AddCollation(&charset.Collation{ID: 2304 + i, CharsetName: charsetName, Name: prefix + "uca1400_" + weights, Sortlen: 8})
		}
	}
}

func init() {
	// The parser knows only MySQL's collations. MariaDB also takes these names without the character set.
	for set, first := range map[string]int{"utf8mb3": 2048, "utf8mb4": 2304, "": 4096} {
		for i, name := range []string{"ai_ci", "ai_cs", "as_ci", "as_cs", "nopad_ai_ci", "nopad_ai_cs", "nopad_as_ci", "nopad_as_cs"} {
			c := &charset.Collation{ID: first + i, CharsetName: cmp.Or(set, charsetName), Name: "uca1400_" + name}
			if set != "" {
				c.Name = set + "_" + c.Name
			}
			charset.AddCollation(c)
		}
	}
	for c, defaults := range compatDefaults {
		if defaults != nil {
			defaults["version"] = store.StringValue(versions[c])
			defaults["innodb_version"] = store.StringValue(strings.SplitN(versions[c], "-", 2)[0])
		}
	}
}

// dflt returns the default of a variable.
func (g *Settings) dflt(name string) store.Value {
	if v, own := compatDefaults[g.Compat()][name]; own {
		return v
	}
	return sysVars[name].value
}

// Compat is the mode of new sessions.
func (g *Settings) Compat() store.Compat { return store.Compat(g.compat.Load()) }

// Adopt makes it the one that the catalog says.
func (g *Settings) Adopt(c store.Compat) (changed bool) { return g.compat.Swap(uint32(c)) != uint32(c) }

// PluginFor returns how new accounts of an instance log in unless they say it.
func (g *Settings) PluginFor(c store.Compat) string {
	if c == store.MariaDB {
		return cmp.Or(g.AuthPlugin, mysql.AUTH_NATIVE_PASSWORD)
	}
	return cmp.Or(g.AuthPlugin, mysql.AUTH_CACHING_SHA2_PASSWORD)
}

func compatNamed(name string) (store.Compat, error) {
	c, known := store.CompatNamed(name)
	if !known {
		return c, mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, compatMode, name)
	}
	return c, nil
}

// setCompat changes the mode of the instance, for connections that begin later.
func (s *Session) setCompat(name string) error {
	c, err := compatNamed(name)
	if err != nil {
		return err
	}
	if err := s.db.SetCompat(c); err != nil {
		return toMySQL(err)
	}
	s.global.Adopt(c)
	return nil
}

// followCompat notices a change that another server has made.
func (g *Settings) followCompat(db *store.DB) {
	c, err := db.Compat()
	if err != nil {
		slog.Warn("cannot read the compatibility mode", "error", err)
	} else if g.Adopt(c) {
		slog.Info("the compatibility mode has changed", "mode", c.String())
	}
}

func (s *Session) maria() bool { return s.compat == store.MariaDB }

// Compat is the mode of the session.
func (s *Session) Compat() store.Compat { return s.compat }

// noFloat is the error for text that is no number in a column of type FLOAT or
// DOUBLE.
func (s *Session) noFloat(c *store.Column, v store.Value, row int, err error) error {
	var my *mysql.MyError
	if !errors.As(err, &my) || my.Code != mysql.WARN_DATA_TRUNCATED || s.compat == store.MySQL80 {
		return err
	}
	if s.maria() {
		if startsNumber(v.String()) {
			return err
		}
		return incorrect("double", c, v, row)
	}
	return incorrect(strings.ToUpper(kindOfFloat(c)), c, v, row)
}

func kindOfFloat(c *store.Column) string {
	if c.Type == store.DoubleType {
		return "double"
	}
	return "float"
}
