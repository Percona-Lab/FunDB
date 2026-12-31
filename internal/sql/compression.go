package sql

import (
	"bytes"
	"encoding/hex"
	"errors"
	"strings"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Compressed columns are those of Percona Server and MariaDB, with a choice of algorithms:
//
//	column type COLUMN_FORMAT COMPRESSED [WITH COMPRESSION_DICTIONARY name] [USING method]
//	column type COMPRESSED[=method]      [WITH COMPRESSION_DICTIONARY name] [USING method]
//	CREATE COMPRESSION_DICTIONARY [IF NOT EXISTS] name ('text' ... | @variable)
//	DROP COMPRESSION_DICTIONARY [IF EXISTS] name
//
//	method: ZLIB | LZ4 | ZSTD
//
// Where a definition has to be understood by others, what only FunDB knows is in comments
// /*F! ... */, which FunDB reads as if they were none.

// compressionMark begins the text that stands for the compression of a column: the method
// and, in hexadecimal digits, the name of the dictionary.
const compressionMark = "\x05"

const ownComment = "/*F!"

// Where a column is stored is an option that only FunDB has, with words from PostgreSQL:
//
//	column type STORAGE {EXTERNAL | INLINE | DEFAULT}
//
// storageMark begins the text that stands for it.
const storageMark = "\x06"

// storageCuts puts an option that the parser knows in the place of STORAGE. DISK and MEMORY are
// for it: they are about NDB, and mean nothing here as in InnoDB.
func (t tokens) storageCuts() (cuts []cut) {
	for i := 1; i+1 < len(t.list); i++ {
		if !t.at(i, "STORAGE", "EXTERNAL") && !t.at(i, "STORAGE", "INLINE") && !t.at(i, "STORAGE", "DEFAULT") {
			continue
		}
		how := strings.ToLower(t.list[i+1].text)
		if how == "default" {
			how = ""
		}
		from, to := t.withComment(t.list[i].at, t.after(i+1))
		cuts = append(cuts, cut{from, to, " SECONDARY_ENGINE_ATTRIBUTE '" + storageMark + how + "' "})
	}
	return cuts
}

// withComment extends a piece of the text to the comment of FunDB's own that it is in.
func (t tokens) withComment(from, to int) (int, int) {
	open := strings.Count(t.text[from:to], ownComment) > strings.Count(t.text[from:to], "*/")
	if before := strings.TrimRight(t.text[:from], " \t\r\n"); strings.HasSuffix(before, ownComment) {
		from, open = len(before)-len(ownComment), true
	}
	if n := strings.Index(t.text[to:], "*/"); open && n >= 0 {
		to += n + 2 // the comment goes as a whole
	}
	return from, to
}

// compression finds how a column is compressed from token i on, and the token behind that.
// Method is nothing if none was given.
func (t tokens) compression(i int) (mark string, end int, found bool) {
	switch {
	case t.at(i, "COLUMN_FORMAT", "COMPRESSED"):
		i += 2
	case t.at(i, "COMPRESSED") && i > 0 && (t.at(i-1, ")") || t.list[i-1].isOne("TINYBLOB", "BLOB", "MEDIUMBLOB", "LONGBLOB", "TINYTEXT", "TEXT", "MEDIUMTEXT", "LONGTEXT", "JSON")):
		i++
	default:
		return "", i, false
	}
	method, name := "", ""
	if t.at(i, "=") && i+1 < len(t.list) {
		method, i = t.list[i+1].name(), i+2
	}
	if t.at(i, "WITH", "COMPRESSION_DICTIONARY") && i+2 < len(t.list) && (t.list[i+2].kind == 'w' || t.list[i+2].kind == 'q') {
		name, i = t.list[i+2].name(), i+3
	}
	if t.at(i, "USING") && i+1 < len(t.list) && t.list[i+1].kind == 'w' {
		method, i = t.list[i+1].text, i+2
	}
	return compressionMark + method + " " + hex.EncodeToString([]byte(name)), i, true
}

// compressionCuts puts an option that the parser knows in the place of the compression of
// columns.
func (t tokens) compressionCuts() (cuts []cut) {
	for i := 1; i < len(t.list); i++ {
		mark, end, found := t.compression(i)
		if !found {
			continue
		}
		from, to := t.withComment(t.list[i].at, t.after(end-1))
		option := " SECONDARY_ENGINE_ATTRIBUTE '" + mark + "' "
		place := end // MariaDB has it before the character set, which belongs to the type
		for {
			switch {
			case t.at(place, "CHARACTER", "SET"):
				place += 3
			case t.at(place, "CHARSET"), t.at(place, "COLLATE"):
				place += 2
			case t.at(place, "GENERATED", "ALWAYS", "AS", "("):
				place = t.closing(place+3) + 1
			case t.at(place, "AS", "("):
				place = t.closing(place+1) + 1
			case place > end && place <= len(t.list) && t.at(place-1, ")") && (t.at(place, "STORED") || t.at(place, "PERSISTENT") || t.at(place, "VIRTUAL")):
				place++
			default:
				goto placed
			}
		}
	placed:
		if place == end || place > len(t.list) {
			cuts = append(cuts, cut{from, to, option})
		} else {
			cuts = append(cuts, cut{from, to, " "}, cut{t.after(place - 1), t.after(place - 1), option})
		}
		i = end - 1
	}
	return cuts
}

// compressionOf returns what a mark says.
func (s *Session) compressionOf(mark string) (*store.Compression, error) {
	how, digits, _ := strings.Cut(mark, " ")
	out := &store.Compression{}
	if how != "" {
		var known bool
		if out.Method, known = store.MethodNamed(how); !known {
			return nil, mysql.NewError(4098, "Unknown compression method: "+how)
		}
	}
	if name, _ := hex.DecodeString(digits); len(name) > 0 {
		c, err := s.catalog()
		if err != nil {
			return nil, err
		}
		x := c.Dictionary(string(name))
		if x == nil {
			return nil, dictionaryError(store.ErrNoDictionary, string(name))
		}
		out.Use(x)
	}
	return out, nil
}

// compressible checks the type of a compressed column.
func compressible(c *store.Column) error {
	switch {
	case c.Generated != "" && !c.Stored:
	case c.Type == store.Varchar, c.Type == store.Text, c.Type == store.JSONType:
		return nil
	}
	return mysql.NewError(7002, "Can not define column '"+c.Name+"' in compressed format")
}

func compressedKey(c *store.Column) error {
	return mysql.NewError(7001, "Compressed column '"+c.Name+"' is not allowed in the key list")
}

// compressionText is what follows the type of a column in its definition.
func (s *Session) compressionText(c *store.Column) string {
	k := c.Compression
	if k == nil {
		return ""
	}
	with, using := "", ""
	if x := k.With(); x != nil {
		with = " WITH COMPRESSION_DICTIONARY " + quoteName(x.Name)
	}
	if k.Method != store.Zlib {
		using = " USING " + k.Method.String()
	}
	switch {
	case s.logging: // others may not know it at all, and have no dictionaries
		return " " + ownComment + " COLUMN_FORMAT COMPRESSED" + using + " */"
	case s.maria():
		if using = with + using; using != "" {
			using = " " + ownComment + using + " */"
		}
		return " /*M!100301 COMPRESSED*/" + using
	}
	if using != "" {
		using = " " + ownComment + using + " */"
	}
	return " /*!50633 COLUMN_FORMAT COMPRESSED" + with + " */" + using
}

// shownType is the type of a column as lists of columns have it.
func (s *Session) shownType(c *store.Column) string {
	if c.Compression != nil && s.maria() {
		return s.typeName(c) + " /*M!100301 COMPRESSED*/"
	}
	return s.typeName(c)
}

// dictionary parses the statements about dictionaries.
func (p *spParser) dictionary(t token) *custom {
	if !t.isOne("CREATE", "DROP") || !p.accept("COMPRESSION_DICTIONARY") {
		return nil
	}
	create := t.is("CREATE")
	quiet := create && p.accept("IF", "NOT", "EXISTS") || !create && p.accept("IF", "EXISTS")
	if k := p.peek().kind; k != 'w' && k != 'q' {
		p.syntax()
	}
	name := p.next().name()
	var text func(*Session) []byte
	if create {
		p.expect("(")
		if t := p.peek(); t.kind == 'v' && !strings.HasPrefix(t.text, "@@") {
			p.next()
			variable := t.text[1:]
			if strings.ContainsAny(variable[:min(1, len(variable))], "`'\"") {
				variable = token{kind: 'q', text: variable}.name()
			}
			text = func(s *Session) []byte {
				if v := s.userVar(variable); !v.IsNull() {
					return []byte(v.String())
				}
				return nil
			}
		} else {
			whole := p.quoted()
			for p.peek().kind == 's' {
				whole += p.quoted()
			}
			text = func(*Session) []byte { return []byte(whole) }
		}
		p.expect(")")
	}
	p.end()
	c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		a, err := s.rights()
		if err != nil {
			return nil, err
		}
		var need store.Privilege = store.Drop
		if create {
			need = store.Create
		}
		if !a.anywhere(need) {
			return nil, mysql.NewDefaultError(mysql.ER_SPECIFIC_ACCESS_DENIED_ERROR, strings.ToUpper(t.text))
		}
		if create {
			err = s.createDictionary(name, text(s))
		} else {
			err = s.db.DropDictionary(name)
		}
		if quiet && (errors.Is(err, store.ErrDictionaryExists) || errors.Is(err, store.ErrNoDictionary)) {
			s.noteError("Note", dictionaryError(err, name))
			err = nil
		}
		if err != nil {
			return nil, toMySQL(dictionaryError(err, name))
		}
		return ok(0, 0), nil
	})
	c.ddl = true
	return c
}

func (s *Session) createDictionary(name string, data []byte) error {
	if utf8.RuneCountInString(name) > 64 {
		return mysql.NewError(7005, "Compression dictionary name '"+name+"' is too long (max length = 64)")
	}
	if len(data) > store.LongestDictionary {
		return mysql.NewError(7006, "Data for compression dictionary '"+name+"' is too long (max length = "+itoa(store.LongestDictionary)+")")
	}
	x := &store.Dictionary{Data: bytes.Clone(data)}
	if err := x.Usable(); err != nil {
		return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Compression dictionary '"+name+"' looks like one of zstd, but cannot be used: "+err.Error())
	}
	return s.db.CreateDictionary(name, data)
}

func dictionaryError(err error, name string) error {
	switch {
	case errors.Is(err, store.ErrDictionaryExists):
		return mysql.NewError(7003, "Compression dictionary '"+name+"' already exists")
	case errors.Is(err, store.ErrNoDictionary):
		return mysql.NewError(7004, "Compression dictionary '"+name+"' does not exist")
	case errors.Is(err, store.ErrDictionaryUsed):
		return mysql.NewError(7007, "Compression dictionary '"+name+"' is in use")
	}
	return err
}

// dictionaryRows is information_schema.COMPRESSION_DICTIONARY.
func dictionaryRows(c *store.Catalog) *listing {
	var rows []store.Row
	for _, x := range c.Dictionaries {
		rows = append(rows, listed(1, x.Name, string(x.Data)))
	}
	return fixed("DICT_VERSION# DICT_NAME DICT_DATA", rows)
}

// dictionaryUses is information_schema.COMPRESSION_DICTIONARY_TABLES.
func (s *Session) dictionaryUses(c *store.Catalog) *listing {
	var rows []store.Row
	for _, t := range s.tablesShown(c) {
		for _, col := range t.Columns {
			if k := col.Compression; k != nil && k.With() != nil {
				rows = append(rows, listed(t.Schema, t.Name, col.Name, k.With().Name))
			}
		}
	}
	return fixed("TABLE_SCHEMA TABLE_NAME COLUMN_NAME DICT_NAME", rows)
}

// Settings for compressed columns. MariaDB's are also those of a session.
const (
	zipLevel       = "innodb_compressed_columns_zip_level"
	zipThreshold   = "innodb_compressed_columns_threshold"
	zstdLevel      = "fundb_compressed_columns_zstd_level"
	mariaZipLevel  = "column_compression_zlib_level"
	mariaThreshold = "column_compression_threshold"
)

// setPacking passes the settings for this server on.
func (s *Session) setPacking() {
	g := s.global
	p := store.Packing{Threshold: int(min(g.value(zipThreshold).N, 1<<40)), Zlib: int(g.value(zipLevel).N), Zstd: int(g.value(zstdLevel).N)}
	s.db.SetPacking(p)
}

// packing returns the settings of a session in the mode of MariaDB, else nil.
func (s *Session) packing() (*store.Packing, error) {
	if !s.maria() {
		return nil, nil
	}
	level, err := s.number(mariaZipLevel)
	if err != nil {
		return nil, err
	}
	threshold, err := s.number(mariaThreshold)
	// there, the threshold itself is long enough
	return &store.Packing{Threshold: int(threshold) - 1, Zlib: int(level), Zstd: int(s.global.value(zstdLevel).N)}, err
}
