package sql

import (
	"cmp"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	paths "path"
	"regexp"
	"slices"
	"strings"
	"syscall"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/export"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// SELECT ... INTO OUTFILE and INTO DUMPFILE are those of MySQL, and more:
//
//	INTO DUMPFILE 'file'
//	INTO OUTFILE {'file' | S3 's3[-region]://server/file'} [option] ...
//
//	option:
//	    CHARACTER SET name
//	    FORMAT [=] {TEXT | CSV | PARQUET | DUCKDB} [HEADER]
//	    COMPRESSION [=] {NONE | GZIP | ZSTD | SNAPPY} [LEVEL n]
//	    {FIELDS | COLUMNS} ...
//	    LINES ...
//	    MAX_FILE_SIZE [=] n[K|M|G]
//	    MANIFEST {ON | OFF}
//	    OVERWRITE {ON | OFF}
//	    ENCRYPTION {OFF | SSE_S3 | SSE_KMS ['key']}
//
// Those for S3 are like in Amazon Aurora. The server is one of CREATE SERVER.
//
// The rows go to the file as they are found. It is finished once the statement is certain
// to have succeeded, and removed if it has not. The statement may run several times, as any
// other, and begins the file again then.

// exportClause is what INTO OUTFILE or INTO DUMPFILE says.
type exportClause struct {
	path      string
	storage   bool // S3
	opts      export.Options
	fielded   bool // FIELDS or LINES were given
	manifest  bool
	overwrite bool
	seal, key string // ENCRYPTION
}

const (
	erMisplacedInto  = 3954
	erFileExists     = 1086
	erCantCreateFile = 1
	erWritingFile    = 3
	erAmbiguousField = 1475
	erStorage        = 63985 // that of Aurora
)

var errMisplacedInto = mysql.NewError(erMisplacedInto, "Misplaced INTO clause, INTO is not allowed inside subqueries, and must be placed at end of UNION clauses.")

// mentionsFile is a quick look whether there can be such a clause.
var mentionsFile = regexp.MustCompile(`(?i)\b(OUT|DUMP)FILE\b`)

// parseExport parses a SELECT with INTO OUTFILE or INTO DUMPFILE, which the parser of the
// other clauses does not know well enough. It returns nil if query is none.
func (s *Session) parseExport(query string) (*statement, error) {
	if !mentionsFile.MatchString(query) {
		return nil, nil
	}
	p := newSpParser(s, query)
	for p.accept("(") {
	}
	depth, at := 0, -1
	for ; p.peek().kind != 0; p.i++ {
		switch t := p.peek(); {
		case t.kind == 'c' && t.text == "(":
			depth++
		case t.kind == 'c' && t.text == ")":
			depth--
		case t.is("INTO") && p.at(1).isOne("OUTFILE", "DUMPFILE"):
			at = p.i
		}
		if at >= 0 {
			break
		}
	}
	if at < 0 {
		return nil, nil
	}
	if depth > 0 {
		return nil, errMisplacedInto
	}
	from := p.peek().at
	var x *exportClause
	if err := p.parse(func() { x = p.exportClause() }); err != nil {
		return nil, err
	}
	rest := query[:from] + " " + query[p.peek().at:]
	for ; p.peek().kind != 0; p.i++ {
		if t := p.peek(); t.isOne("UNION", "EXCEPT", "INTERSECT") {
			return nil, errMisplacedInto
		} else if t.is("INTO") {
			return nil, mysql.NewError(3953, "Multiple INTO clauses in one query block.")
		}
	}
	st, err := s.parse(rest)
	if err != nil {
		return nil, err
	}
	node := st.node
	explained, isExplain := node.(*ast.ExplainStmt)
	if isExplain {
		node = explained.Stmt
	}
	switch node.(type) {
	case *ast.SelectStmt, *ast.SetOprStmt:
	case *ast.CreateViewStmt:
		return nil, mysql.NewError(1350, "View's SELECT contains a 'INTO' clause")
	default:
		return nil, syntaxError(query[from:])
	}
	if !isExplain { // which only shows the plan
		st.export = x
	}
	st.node.SetText(nil, query)
	return st, nil
}

func (p *spParser) exportClause() *exportClause {
	x := &exportClause{opts: export.Options{Format: export.Text}}
	x.opts.Fields = export.Fields{Terminator: "\t", End: "\n", Enclosed: -1, Escaped: '\\'}
	if p.s.modes.parser.HasNoBackslashEscapesMode() {
		x.opts.Fields.Escaped = -1
	}
	p.expect("INTO")
	if p.accept("DUMPFILE") {
		x.opts.Format, x.path = export.Dump, p.quoted()
		return x
	}
	p.expect("OUTFILE")
	x.storage = p.accept("S3")
	x.path = p.quoted()
	given := map[string]bool{}
	for {
		t := p.peek()
		once := func(name string) {
			if given[name] {
				p.i = max(p.i-1, 0)
				p.syntax()
			}
			given[name] = true
		}
		value := func(words ...string) string {
			p.accept("=")
			if v := p.peek(); v.isOne(words...) {
				p.i++
				return strings.ToUpper(v.text)
			}
			p.syntax()
			return ""
		}
		switch {
		case p.accept("CHARACTER", "SET"), p.accept("CHARSET"):
			once("CHARSET")
			x.opts.Fields.Charset = p.charsetName()
		case p.accept("FORMAT"):
			once("FORMAT")
			x.opts.Format = export.Format(value("TEXT", "CSV", "PARQUET", "DUCKDB"))
			x.opts.Header = p.accept("HEADER")
		case p.accept("COMPRESSION"):
			once("COMPRESSION")
			x.opts.Compression = export.Compression(value("NONE", "GZIP", "ZSTD", "SNAPPY"))
			if p.accept("LEVEL") {
				x.opts.Level = int(p.count())
			}
		case p.accept("MAX_FILE_SIZE"):
			once("MAX_FILE_SIZE")
			if x.opts.MaxSize = p.amount(); x.opts.MaxSize == 0 {
				p.failWith(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to MAX_FILE_SIZE")
			}
		case t.isOne("FIELDS", "COLUMNS"):
			p.i++
			once("FIELDS")
			x.fielded = true
			p.exportFields(&x.opts.Fields)
		case p.accept("LINES"):
			once("LINES")
			x.fielded = true
			any := false
			for ; ; any = true {
				if p.accept("STARTING", "BY") {
					x.opts.Fields.Start = p.separator()
				} else if p.accept("TERMINATED", "BY") {
					x.opts.Fields.End = p.separator()
					given["END"] = true
				} else if any {
					break
				} else {
					p.syntax()
				}
			}
		case x.storage && p.accept("MANIFEST"):
			once("MANIFEST")
			x.manifest = value("ON", "OFF") == "ON"
		case x.storage && p.accept("OVERWRITE"):
			once("OVERWRITE")
			x.overwrite = value("ON", "OFF") == "ON"
		case x.storage && p.accept("ENCRYPTION"):
			once("ENCRYPTION")
			switch value("OFF", "SSE_S3", "SSE_KMS") {
			case "SSE_S3":
				x.seal = "AES256"
			case "SSE_KMS":
				if x.seal = "aws:kms"; p.peek().kind == 's' {
					x.key = p.quoted()
				}
			}
		default:
			p.checkExport(x)
			return x
		}
	}
}

// count reads a positive number.
func (p *spParser) count() int64 {
	n := int64(0)
	if _, err := fmt.Sscanf(p.peek().text, "%d", &n); err != nil || n < 1 || p.peek().kind != 'w' {
		p.syntax()
	}
	p.i++
	return n
}

func (p *spParser) charsetName() string {
	t := p.next()
	name := strings.ToLower(t.name())
	if t.kind == 's' {
		p.i--
		name = strings.ToLower(p.quoted())
	}
	switch name {
	case "utf8":
		return "utf8mb3"
	case "utf8mb4", "utf8mb3", "ascii", "latin1", "binary":
	default:
		p.failWith(mysql.ER_UNKNOWN_CHARACTER_SET, "Unknown character set: '"+name+"'")
	}
	return name
}

// separator reads a text, which can also be a number like 0x09.
func (p *spParser) separator() string {
	t := p.peek()
	number := t.kind == 'w' && len(t.text) > 2 && t.text[0] == '0' && strings.IndexByte("xb", t.text[1]) >= 0
	if !number && !(t.kind == 'w' && t.isOne("X", "B", "N") && p.at(1).kind == 's' && p.at(1).at == t.at+1) {
		return p.quoted()
	}
	text := t.text
	if p.i++; !number {
		text += p.next().text
	}
	v, err := p.s.evaluateText(text)
	if err != nil {
		p.fail(err)
	}
	return v.String()
}

func (p *spParser) exportFields(f *export.Fields) {
	one := func() int {
		switch s := p.separator(); len(s) {
		case 0:
			return -1
		case 1:
			return int(s[0])
		}
		p.fail(mysql.NewDefaultError(mysql.ER_WRONG_FIELD_TERMINATORS))
		return 0
	}
	for any := false; ; any = true {
		switch {
		case p.accept("TERMINATED", "BY"):
			f.Terminator = p.separator()
		case p.accept("OPTIONALLY", "ENCLOSED", "BY"):
			f.Enclosed, f.Optionally = one(), true
		case p.accept("ENCLOSED", "BY"):
			f.Enclosed, f.Optionally = one(), false
		case p.accept("ESCAPED", "BY"):
			f.Escaped = one()
		case any:
			return
		default:
			p.syntax()
		}
	}
}

// checkExport refuses what does not go together.
func (p *spParser) checkExport(x *exportClause) {
	wrong := func(text string) { p.failWith(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to INTO OUTFILE: "+text) }
	o := &x.opts
	f := string(o.Format)
	level := map[export.Compression]int{export.Gzip: 9, export.Zstd: 22}[o.Compression]
	switch {
	case o.Level > level:
		wrong(fmt.Sprintf("the compression has no level %d", o.Level))
	case o.Compression == export.Snappy && o.Format != export.Parquet:
		wrong("only PARQUET has COMPRESSION SNAPPY")
	case o.Format == export.CSV:
		d := &o.Fields
		if d.Enclosed >= 0 || d.Start != "" || d.Escaped != '\\' && d.Escaped != -1 {
			wrong("CSV has its own quotes")
		}
		if d.Terminator == "\t" && !strings.Contains(strings.ToUpper(p.text), "TERMINATED") {
			d.Terminator = ","
		}
		if d.Terminator == "" || d.End == "" || strings.ContainsAny(d.Terminator, "\"\r\n") {
			wrong("CSV needs separators")
		}
	case o.Format == export.Text:
	case x.fielded || o.Header || o.Fields.Charset != "":
		wrong(f + " has no HEADER, CHARACTER SET, FIELDS or LINES")
	case o.Format == export.DuckDB && (o.MaxSize > 0 || o.Compression != ""):
		wrong("DUCKDB has no COMPRESSION or MAX_FILE_SIZE")
	}
}

// storagePath is s3://server/file, in which Aurora can have a region after s3.
var storagePath = regexp.MustCompile(`^[sS]3(?:-([a-z0-9-]+))?://([^/]+)/(.+)$`)

// exporting is an export that is under way.
type exporting struct {
	s      *Session
	x      *exportClause
	name   string // of the file, in the target
	target export.Target
	opts   export.Options
	w      *export.Writer
	texts  *resultBuilder
	end    func()
}

// startExport finds out where the rows go to, and whether the user may do that.
func (s *Session) startExport(x *exportClause) (*exporting, error) {
	e := &exporting{s: s, x: x, opts: x.opts, end: func() {}}
	if m := s.global.Memory; m > 0 {
		e.opts.Memory = m / 16
	}
	e.opts.Library, e.opts.Spool = s.global.DuckDB, s.global.Spool
	if x.opts.Format == export.DuckDB && s.db.IsTenant() && s.global.Spool == "" {
		return nil, mysql.NewError(mysql.ER_OPTION_PREVENTS_STATEMENT, "The operator does not let tenants use the space for DuckDB files; see the option -spool-directory")
	}
	if !x.storage {
		name, err := s.serverFile(x.path)
		if err != nil {
			return nil, err
		}
		e.name, e.target = name, export.Directory{Path: s.global.LoadDirectory}
		return e, nil
	}
	a, err := s.rights()
	if err != nil {
		return nil, err
	}
	if err := a.needGlobal("FILE or "+exportPrivilege, store.File, exportPrivilege); err != nil {
		return nil, err
	}
	parts := storagePath.FindStringSubmatch(x.path)
	if parts == nil {
		return nil, mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to INTO OUTFILE S3: the path has to be like s3://server/file, with a server of CREATE SERVER")
	}
	l, err := s.db.Location(parts[2])
	if err != nil {
		return nil, toMySQL(locationError(err, parts[2]))
	}
	b, err := s.bucket(l)
	if err != nil {
		return nil, err
	}
	if parts[1] != "" && parts[1] != b.Region {
		return nil, mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to INTO OUTFILE S3: the region of server "+l.Name+" is "+b.Region)
	}
	if b.Key == "" || b.Secret == "" {
		return nil, mysql.NewError(erStorage, "S3 API returned error: Missing Credentials: server "+l.Name+" has no USER and PASSWORD")
	}
	b.Overwrite, b.Encryption, b.KMSKey, b.Memory = x.overwrite, x.seal, x.key, e.opts.Memory
	ctx, cancel := context.WithCancel(context.Background())
	stop := s.interrupt.Load().done
	go func() {
		select {
		case <-stop:
			cancel()
		case <-ctx.Done():
		}
	}()
	e.end, b.Context = cancel, ctx
	e.name, e.target = parts[3], b
	if x.manifest {
		base := strings.TrimSuffix(x.path, parts[3])
		e.opts.Manifest = e.name + ".manifest"
		e.opts.List = func(names []string) []byte {
			type entry struct {
				URL string `json:"url"`
			}
			list := struct {
				Entries []entry `json:"entries"`
			}{}
			for _, n := range names {
				list.Entries = append(list.Entries, entry{base + n})
			}
			text, _ := json.Marshal(list)
			return text
		}
	}
	return e, nil
}

// begin starts the files, if necessary again.
func (e *exporting) begin(x *execution, p *selectPlan) (err error) {
	e.abort()
	columns := make([]export.Column, len(p.fields))
	table := ""
	for i, f := range p.fields {
		columns[i] = exportColumn(f, p.block.out[i].typ)
		if name := string(f.OrgTable); i == 0 {
			table = name
		} else if name != table {
			table = ""
		}
	}
	e.opts.Table = cmp.Or(table, "result")
	e.texts = nil
	if f := &e.opts.Fields; e.opts.Format == export.Text || e.opts.Format == export.CSV || e.opts.Format == export.Dump {
		e.texts = &resultBuilder{fields: p.fields}
		row := int64(0)
		f.Unconvertible = func(column, text string) {
			if row = 0; e.w != nil { // else in the header
				row = e.w.Rows
			}
			x.warn("Warning", mysql.ER_TRUNCATED_WRONG_VALUE_FOR_FIELD, fmt.Sprintf("Incorrect string value: '%s' for column '%s' at row %d", unusual(text), column, row))
		}
		if e.opts.Format == export.Text && f.Ambiguous(columns) {
			x.warn("Warning", erAmbiguousField, "First character of the FIELDS TERMINATED string is ambiguous; please use non-optional and non-empty FIELDS ENCLOSED BY")
		}
	}
	if f := &e.opts.Fields; strings.ContainsFunc(f.Terminator+f.Start+f.End, func(r rune) bool { return r >= 0x80 }) || max(f.Enclosed, f.Escaped) >= 0x80 {
		x.warn("Warning", 1638, "Non-ASCII separator arguments are not fully supported")
	}
	e.w, err = export.NewWriter(e.target, e.name, columns, e.opts)
	return e.failed(err)
}

// unusual shows what a warning needs of a text.
func unusual(s string) string {
	out := ""
	for n, c := range []byte(s) {
		if n == 6 {
			return out + "..."
		}
		if c < 0x80 && c >= ' ' {
			out += string(rune(c))
		} else {
			out += fmt.Sprintf("\\x%02X", c)
		}
	}
	return out
}

// write takes a row.
func (e *exporting) write(vals []store.Value) error {
	if e.texts != nil {
		vals = e.texts.shown(vals)
	}
	return e.failed(e.w.Write(vals))
}

// finish makes the files appear, or removes them if the statement has failed.
func (e *exporting) finish(err error) error {
	defer e.end()
	if err == nil && e.w != nil {
		if err = e.w.Close(); err == nil {
			err = e.s.interrupted()
		}
		if err == nil {
			err = e.w.Commit()
		}
		if err = e.failed(err); err == nil {
			if n := e.w.Lost; n > 0 {
				e.s.note("Warning", mysql.ER_TRUNCATED_WRONG_VALUE, fmt.Sprintf("%d dates or times that %s does not have were written as NULL", n, e.opts.Format))
			}
			return nil
		}
	}
	e.abort()
	return err
}

func (e *exporting) abort() {
	if e.w != nil {
		e.w.Abort()
		e.w = nil
	}
}

// failed returns the error for the client.
func (e *exporting) failed(err error) error {
	if err == nil {
		return nil
	}
	var my *mysql.MyError
	if errors.As(err, &my) {
		return err
	}
	if stopped := e.s.interrupted(); stopped != nil {
		return stopped
	}
	name := e.x.path
	var of *export.Error
	if errors.As(err, &of) && of.Name != e.name { // a part
		name = paths.Join(paths.Dir(name), paths.Base(of.Name))
		if e.x.storage {
			name = strings.TrimSuffix(e.x.path, e.name) + of.Name
		}
	}
	var failed *fs.PathError
	var number syscall.Errno
	system := ""
	if errors.As(err, &number) {
		text := number.Error()
		system = fmt.Sprintf("(OS errno %d - %s)", int(number), strings.ToUpper(text[:1])+text[1:])
	}
	switch {
	case errors.Is(err, export.ErrExists):
		return mysql.NewError(erFileExists, "File '"+name+"' already exists")
	case export.IsTooManyRows(err):
		return mysql.NewDefaultError(mysql.ER_TOO_MANY_ROWS)
	case e.x.storage && of != nil:
		return mysql.NewError(erStorage, "S3 API returned error: "+of.Err.Error())
	case system != "" && errors.As(err, &failed) && failed.Op != "write":
		return mysql.NewError(erCantCreateFile, "Can't create/write to file '"+name+"' "+system)
	case system != "":
		return mysql.NewError(erWritingFile, "Error writing file '"+name+"' "+system)
	case of != nil:
		return mysql.NewError(mysql.ER_UNKNOWN_ERROR, "Cannot export to "+of.Error())
	}
	return mysql.NewError(mysql.ER_UNKNOWN_ERROR, "Cannot export to '"+name+"': "+err.Error())
}

// exportColumn returns what an export needs to know about a column of the result.
func exportColumn(f *mysql.Field, t typ) export.Column {
	// A display width such as that of INT(5) does not limit how long the numbers are.
	digits := map[uint8]int{mysql.MYSQL_TYPE_TINY: 3, mysql.MYSQL_TYPE_SHORT: 5, mysql.MYSQL_TYPE_INT24: 8, mysql.MYSQL_TYPE_LONG: 10, mysql.MYSQL_TYPE_LONGLONG: 20}[f.Type]
	c := export.Column{Name: string(f.Name), Unsigned: f.Flag&mysql.UNSIGNED_FLAG != 0, Number: true, Width: max(int(f.ColumnLength), digits)}
	switch f.Type {
	case mysql.MYSQL_TYPE_TINY:
		c.Type = export.Int8
	case mysql.MYSQL_TYPE_SHORT, mysql.MYSQL_TYPE_YEAR:
		c.Type = export.Int16
	case mysql.MYSQL_TYPE_INT24, mysql.MYSQL_TYPE_LONG:
		c.Type = export.Int32
	case mysql.MYSQL_TYPE_LONGLONG:
		c.Type = export.Int64
	case mysql.MYSQL_TYPE_BIT:
		c.Type, c.Unsigned, c.Number, c.Width = export.Int64, true, false, (int(f.ColumnLength)+7)/8
	case mysql.MYSQL_TYPE_FLOAT:
		c.Type = export.Float
	case mysql.MYSQL_TYPE_DOUBLE:
		c.Type = export.Double
	case mysql.MYSQL_TYPE_NEWDECIMAL:
		c.Type, c.Scale = export.Decimal, int(f.Decimal)
		c.Precision = int(f.ColumnLength) - 1
		if c.Scale > 0 {
			c.Precision--
		}
		c.Precision = min(max(c.Precision, c.Scale, 1), 65)
	default:
		c.Number, c.Unsigned = false, false
		switch f.Type {
		case mysql.MYSQL_TYPE_DATE:
			c.Type = export.Date
		case mysql.MYSQL_TYPE_DATETIME, mysql.MYSQL_TYPE_TIMESTAMP:
			if c.Type = export.Datetime; f.Type == mysql.MYSQL_TYPE_TIMESTAMP || t.width == store.TimestampType {
				c.Type = export.Timestamp
			}
		case mysql.MYSQL_TYPE_TIME:
			c.Type = export.Time
		case mysql.MYSQL_TYPE_JSON:
			c.Type = export.JSON
		case mysql.MYSQL_TYPE_GEOMETRY:
			c.Type, c.Geometry = export.Binary, true
		default:
			if f.Charset == collationBinary && f.Type != mysql.MYSQL_TYPE_NULL {
				c.Type = export.Binary
			}
		}
		if f.ColumnLength >= 1<<24 {
			c.Width = -1
		}
	}
	return c
}

// typed changes points in time for formats that keep them in UTC.
func (e *exporting) typed(p *selectPlan) func([]store.Value) []store.Value {
	if e.s.zone == nil || e.texts != nil {
		return nil
	}
	var at []int
	for i, f := range p.fields {
		if exportColumn(f, p.block.out[i].typ).Type == export.Timestamp {
			at = append(at, i)
		}
	}
	if at == nil {
		return nil
	}
	return func(vals []store.Value) []store.Value {
		vals = slices.Clone(vals)
		for _, i := range at {
			vals[i] = e.s.utc(vals[i])
		}
		return vals
	}
}

// exportRows runs the plan for an export.
func (p *selectPlan) exportRows(x *execution) (*mysql.Result, *store.Batch, error) {
	e := x.export
	if err := e.begin(x, p); err != nil {
		return nil, nil, err
	}
	x.stream = true
	defer x.streaming()()
	change := e.typed(p)
	err := p.block.run(x, nil, func(_ *env, vals []store.Value) error {
		if change != nil {
			vals = change(vals)
		}
		return e.write(vals)
	})
	if err != nil {
		return nil, nil, err
	}
	return ok(uint64(e.w.Rows), 0), nil, nil
}

// exportDML runs a statement with INTO OUTFILE or INTO DUMPFILE.
func (s *Session) exportDML(st *statement, args []store.Value) (*mysql.Result, error) {
	e, err := s.startExport(st.export)
	if err != nil {
		return nil, err
	}
	st.out = e
	defer func() { st.out = nil }()
	done := false
	defer func() { // also after a panic
		if !done {
			e.finish(errors.New("interrupted"))
		}
	}()
	res, err := s.dml(st, args, false)
	done = true
	if err = e.finish(err); err != nil {
		return nil, err
	}
	return res, nil
}
