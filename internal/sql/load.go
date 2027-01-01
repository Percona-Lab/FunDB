package sql

import (
	"cmp"
	"encoding/hex"
	"errors"
	"io"
	"log/slog"
	"math"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"
	"golang.org/x/text/encoding/charmap"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// LOAD DATA is an INSERT whose rows come from a file, in one transaction as in MySQL. With
// COMMIT EVERY, or the setting for it, it is several transactions, one after another.

// loadCommit is the setting for LOAD DATA statements that have no COMMIT EVERY.
const loadCommit = "fundb_load_commit"

// loadOption begins the names of options that stand for COMMIT EVERY in the text that the
// parser gets.
const loadOption = "fundb_commit_"

// loadParts tells when to commit.
type loadParts struct {
	split   bool
	rows    int           // at the latest; 0 for no limit
	seconds time.Duration // the same
}

// loading is a running LOAD DATA.
type loading struct {
	charset string
	node    *ast.InsertStmt
	stmt    *ast.LoadDataStmt
	base    int // lines before those in lines
	lines   []loadLine
}

// loadPlan says what to do with the fields of a line.
type loadPlan struct {
	*loading
	targets []loadTarget
	set     []loadSet
}

type loadTarget struct {
	at       int // in the columns of the INSERT, or -1
	variable string
}

type loadSet struct {
	at    int
	value *expr // nil: DEFAULT
}

// loadCuts changes the parts of LOAD DATA that the parser does not know.
func loadCuts(t tokens) (cuts []cut, err error) {
	partitions := ""
	for i := range t.list {
		switch {
		case t.at(i, "INTO", "TABLE"):
			if i += 3; t.at(i, ".") {
				i += 2
			}
			if !t.at(i, "PARTITION", "(") {
				continue
			}
			last := t.closing(i + 1)
			if last >= len(t.list) {
				return nil, syntaxError(t.text[t.start(i):])
			}
			var names []string
			for j := i + 2; j <= last; j += 2 {
				if j == last || !t.at(j+1, ",") && j+1 != last {
					return nil, syntaxError(t.text[t.start(j):])
				}
				names = append(names, hex.EncodeToString([]byte(t.list[j].name())))
			}
			partitions = loadOption + "partitions='" + strings.Join(names, ",") + "'"
			cuts = append(cuts, cut{t.start(i), t.after(last), ""})
		case i == 2 && t.at(i, "CONCURRENT"):
			cuts = append(cuts, cut{t.start(i), t.after(i), ""})
		case t.at(i, "IGNORE") && t.isCount(i+1) && t.at(i+2, "ROWS"):
			cuts = append(cuts, cut{t.start(i + 2), t.after(i + 2), "LINES"})
		case t.at(i, "COMMIT", "EVERY"):
			p, err := parseLoadParts(t, i+2)
			if err != nil {
				return nil, err
			}
			text := " WITH " + loadOption + "rows=" + strconv.Itoa(p.rows) + ", " + loadOption + "micros=" + strconv.FormatInt(p.seconds.Microseconds(), 10)
			if partitions != "" {
				text += ", " + partitions
			}
			return append(cuts, cut{t.start(i), len(t.text), text}), nil
		}
	}
	if partitions != "" {
		end := len(t.list)
		for end > 0 && t.at(end-1, ";") {
			end--
		}
		cuts = append(cuts, cut{t.after(end - 1), len(t.text), " WITH " + partitions})
	}
	return cuts, nil
}

// parseLoadParts reads what follows COMMIT EVERY, up to the end.
func parseLoadParts(t tokens, i int) (p loadParts, err error) {
	wrong := func() (loadParts, error) {
		if i < len(t.list) {
			return p, syntaxError(t.text[t.start(i):])
		}
		return p, syntaxError("")
	}
	p.split = true
	if t.at(i, "AUTO") {
		if i++; i < len(t.list) && !t.at(i, ";") {
			return wrong()
		}
		return p, nil
	}
	for {
		if i >= len(t.list) {
			return wrong()
		}
		n, e := strconv.ParseFloat(t.list[i].text, 64)
		if e != nil || n <= 0 || n > math.MaxInt32 {
			return wrong()
		}
		switch i++; {
		case i < len(t.list) && t.list[i].isOne("ROWS", "ROW") && p.rows == 0 && n == math.Trunc(n):
			p.rows = int(n)
		case i < len(t.list) && t.list[i].isOne("SECONDS", "SECOND") && p.seconds == 0:
			p.seconds = max(time.Duration(n*float64(time.Second)), time.Microsecond)
		default:
			return wrong()
		}
		if i++; !t.at(i, "OR") {
			break
		}
		i++
	}
	if i < len(t.list) && !t.at(i, ";") {
		return wrong()
	}
	return p, nil
}

// loadPartsOf reads the setting.
func (s *Session) loadPartsOf(text string) (loadParts, error) {
	l := &lexer{text: text, mode: s.modes.parser}
	t := tokens{text: text}
	for k := l.next(); k.kind != 0; k = l.next() {
		t.list = append(t.list, k)
	}
	if len(t.list) == 0 || len(t.list) == 1 && t.at(0, "OFF") {
		return loadParts{}, nil
	}
	return parseLoadParts(t, 0)
}

// loadOptions returns the options of the statement and the partitions that it names, which
// loadCuts has put there.
func loadOptions(x *ast.LoadDataStmt) (options []*ast.LoadDataOpt, partitions []ast.CIStr) {
	for _, o := range x.Options {
		v, isValue := o.Value.(*driver.ValueExpr)
		if o.Name != loadOption+"partitions" || !isValue {
			options = append(options, o)
			continue
		}
		for _, n := range strings.Split(v.GetString(), ",") {
			if name, err := hex.DecodeString(n); err == nil {
				partitions = append(partitions, ast.NewCIStr(string(name)))
			}
		}
	}
	return options, partitions
}

func (s *Session) partsFor(x *ast.LoadDataStmt) (loadParts, error) {
	options, _ := loadOptions(x)
	if len(options) == 0 {
		v, err := s.systemVar(loadCommit, false)
		if err != nil {
			return loadParts{}, err
		}
		p, err := s.loadPartsOf(v.String())
		if err == nil && !p.split && s.bulkLoad {
			p.split = true
		}
		return p, err
	}
	p := loadParts{split: true}
	for _, o := range options {
		v, isValue := o.Value.(*driver.ValueExpr)
		if !strings.HasPrefix(o.Name, loadOption) || !isValue {
			return p, syntaxError("WITH " + o.Name)
		}
		if n := v.GetInt64(); strings.HasSuffix(o.Name, "rows") {
			p.rows = int(n)
		} else {
			p.seconds = time.Duration(n) * time.Microsecond
		}
	}
	return p, nil
}

func (s *Session) loadFormatOf(x *ast.LoadDataStmt) (loadFormat, error) {
	f := loadFormat{field: "\t", line: "\n", enclosed: -1, escaped: '\\', charset: "utf8mb4"}
	if s.modes.parser.HasNoBackslashEscapesMode() {
		f.escaped = -1
	}
	one := func(text *string, to *int) error {
		switch {
		case text == nil:
		case len(*text) > 1:
			return mysql.NewDefaultError(mysql.ER_WRONG_FIELD_TERMINATORS)
		case *text == "":
			*to = -1
		default:
			*to = int((*text)[0])
		}
		return nil
	}
	if c := x.FieldsInfo; c != nil {
		if c.Terminated != nil {
			f.field = *c.Terminated
		}
		if c.DefinedNullBy != nil {
			return f, syntaxError("DEFINED")
		}
		if err := errors.Join(one(c.Enclosed, &f.enclosed), one(c.Escaped, &f.escaped)); err != nil {
			return f, mysql.NewDefaultError(mysql.ER_WRONG_FIELD_TERMINATORS)
		}
	}
	if c := x.LinesInfo; c != nil {
		if c.Terminated != nil {
			f.line = *c.Terminated
		}
		if c.Starting != nil {
			f.start = *c.Starting
		}
	}
	if x.Format != nil {
		return f, syntaxError("FORMAT")
	}
	if max(len(f.field), len(f.line), len(f.start)) > 1024 {
		return f, mysql.NewDefaultError(mysql.ER_WRONG_FIELD_TERMINATORS)
	}
	if f.field == "" && f.enclosed < 0 {
		return f, unsupported("LOAD DATA of fields with fixed widths")
	}
	if x.Charset != nil {
		if f.charset = strings.ToLower(*x.Charset); !slices.Contains([]string{"utf8mb4", "utf8", "utf8mb3", "ascii", "latin1", "binary"}, f.charset) {
			return f, unsupported("the character set " + f.charset + " in LOAD DATA")
		}
		if f.charset == "utf8" {
			f.charset = "utf8mb3"
		}
	}
	return f, nil
}

// localFile is a file that the client sends.
type localFile struct {
	s    *Session
	rest []byte
	end  bool
}

func (f *localFile) Read(b []byte) (int, error) {
	for len(f.rest) == 0 {
		if f.end {
			return 0, io.EOF
		}
		p, err := f.s.conn.ReadPacket()
		if err != nil {
			f.end = true
			return 0, err
		}
		f.rest, f.end = p, len(p) == 0
	}
	n := copy(b, f.rest)
	f.rest = f.rest[n:]
	return n, nil
}

// Close reads what the client still sends. It does not listen before that.
func (f *localFile) Close() error {
	f.rest = nil
	for !f.end {
		p, err := f.s.conn.ReadPacket()
		f.end = err != nil || len(p) == 0
	}
	f.s.receiving.Store(false)
	return nil
}

var errNoFiles = mysql.NewError(mysql.ER_OPTION_PREVENTS_STATEMENT, "The MySQL server is running with the --secure-file-priv option so it cannot execute this statement")

// serverFile returns the name of a file in the directory of the server for them, if the
// user may work with those.
func (s *Session) serverFile(path string) (string, error) {
	a, err := s.rights()
	if err != nil {
		return "", err
	}
	if err := a.needGlobal("FILE", store.File); err != nil {
		return "", err
	}
	dir, name := s.global.LoadDirectory, path
	if dir == "" || s.db.IsTenant() {
		return "", errNoFiles
	}
	if filepath.IsAbs(name) {
		if name, err = filepath.Rel(dir, name); err != nil {
			return "", errNoFiles
		}
	}
	if !filepath.IsLocal(name) {
		return "", errNoFiles
	}
	return name, nil
}

// openLoad opens the file, on the client or in the directory of the server for that.
func (s *Session) openLoad(x *ast.LoadDataStmt) (io.ReadCloser, error) {
	if x.FileLocRef == ast.FileLocClient {
		if on, err := s.systemVar("local_infile", true); err != nil {
			return nil, err
		} else if on.N == 0 || s.conn == nil || !s.conn.HasCapability(mysql.CLIENT_LOCAL_FILES) {
			return nil, mysql.NewError(3948, "Loading local data is disabled; this must be enabled on both the client and server sides")
		}
		if err := s.conn.WritePacket(append([]byte{0, 0, 0, 0, mysql.LocalInFile_HEADER}, x.Path...)); err != nil {
			return nil, err
		}
		s.receiving.Store(true)
		return &localFile{s: s}, s.conn.Flush()
	}
	name, err := s.serverFile(x.Path)
	if err != nil {
		return nil, err
	}
	root, err := os.OpenRoot(s.global.LoadDirectory) // links cannot lead out of it
	if err != nil {
		return nil, errNoFiles
	}
	defer root.Close()
	f, err := root.Open(name)
	if errors.Is(err, os.ErrNotExist) {
		return nil, mysql.NewError(13, "Can't get stat of '"+x.Path+"' (OS errno 2 - No such file or directory)")
	} else if err != nil {
		slog.Info("cannot open a file for LOAD DATA", "file", x.Path, "error", err)
		return nil, mysql.NewError(29, "File '"+x.Path+"' not found (OS errno 13 - Permission denied)")
	}
	return f, nil
}

// loadData runs LOAD DATA.
func (s *Session) loadData(x *ast.LoadDataStmt) (*mysql.Result, error) {
	parts, err := s.partsFor(x)
	if err != nil {
		return nil, err
	}
	if s.txn != nil && !s.bulkLoad {
		if options, _ := loadOptions(x); len(options) > 0 {
			return nil, mysql.NewError(1179, "You are not allowed to execute LOAD DATA with COMMIT EVERY in a transaction")
		}
		parts.split = false // the transaction belongs to the client
	}
	format, err := s.loadFormatOf(x)
	if err != nil {
		return nil, err
	}
	local := x.FileLocRef == ast.FileLocClient
	insert := &ast.InsertStmt{Table: &ast.TableRefsClause{TableRefs: &ast.Join{Left: &ast.TableSource{Source: x.Table}}},
		IsReplace: x.OnDuplicate == ast.OnDuplicateKeyHandlingReplace, IgnoreErr: x.OnDuplicate == ast.OnDuplicateKeyHandlingIgnore || local && x.OnDuplicate != ast.OnDuplicateKeyHandlingReplace}
	_, insert.PartitionNames = loadOptions(x)
	named := func(n *ast.ColumnName) bool {
		return slices.ContainsFunc(insert.Columns, func(o *ast.ColumnName) bool { return o.Name.L == n.Name.L })
	}
	for _, c := range x.ColumnsAndUserVars {
		if c.UserVar != nil {
			s.setUserVar(c.UserVar.Name, store.StringValue("")) // its type, for the plan
		} else if !named(c.ColumnName) { // the last field for it counts
			insert.Columns = append(insert.Columns, c.ColumnName)
		}
	}
	if len(x.ColumnsAndUserVars) > 0 {
		for _, a := range x.ColumnAssignments {
			if !named(a.Column) {
				insert.Columns = append(insert.Columns, a.Column)
			}
		}
	}
	l := &loading{node: insert, stmt: x, charset: format.charset}
	before := s.loading
	s.loading = l
	defer func() { s.loading = before }()
	st := &statement{node: insert, schema: s.schema, names: s.names, tables: true}
	// Errors in the statement come before the file is opened.
	n, err := s.loadWidth(st)
	if err != nil {
		return nil, err
	}
	f, err := s.openLoad(x)
	if err != nil {
		return nil, err
	}
	fast, err := s.loadsFast(insert, parts)
	if err != nil {
		return nil, err
	}
	defer func() { _ = s.endFast(false) }() // unless all has gone well
	in := &loadInput{chunks: make(chan loadChunk, 4), stop: make(chan struct{})}
	go in.read(f, format, x.IgnoreLines, n)
	defer in.close()
	return s.loadAll(st, l, in, parts, fast)
}

// loadWidth plans the statement and returns how many fields a line should have.
func (s *Session) loadWidth(st *statement) (int, error) {
	c, err := s.catalog()
	if err != nil {
		return 0, err
	}
	p, err := s.planFor(st, s.temps.View(c), nil)
	if err != nil {
		return 0, toMySQL(err)
	}
	pl := p.(*insertPlan)
	return len(pl.load.targets), s.mayChange(pl, false)
}

type loadChunk struct {
	lines []loadLine
	size  int // in memory
	text  int // in the file
	last  bool
	err   error
}

// loadInput reads the file while the lines before are being written.
type loadInput struct {
	chunks chan loadChunk
	stop   chan struct{}
}

func (in *loadInput) close() {
	close(in.stop)
	for range in.chunks { // until read has returned
	}
}

func (in *loadInput) read(f io.ReadCloser, format loadFormat, skip *uint64, width int) {
	defer close(in.chunks)
	defer f.Close()
	var c loadChunk
	stopped := false
	send := func() {
		if len(c.lines) == 0 && !c.last || stopped {
			return
		}
		select {
		case in.chunks <- c:
		case <-in.stop:
			stopped = true
		}
		c = loadChunk{}
	}
	r := newLoadReader(f, format, func() { send() })
	for n := uint64(0); skip != nil && n < *skip; n++ {
		if _, end := r.skip(); end {
			break
		}
	}
	for !stopped {
		at := r.size - int64(r.end-r.at)
		line, ok := r.read(width)
		if !ok {
			break
		}
		c.lines = append(c.lines, line)
		text := int(r.size - int64(r.end-r.at) - at)
		c.text += text
		if c.size += text + 40*len(line.fields); len(c.lines) == 256 || c.size > 256<<10 {
			send()
		}
	}
	c.last, c.err = true, r.err
	send()
}

// fastLines is how many lines go to a fast load at once. That is only about the memory: it
// makes its own transactions.
const fastLines = 4096

// loadPace finds out how many lines to write at once.
type loadPace struct {
	loadParts
	lines int     // to try next
	speed float64 // lines per second of the last transaction
	most  int     // more were too large for a transaction
}

// loadLimit is how long a transaction may take if nobody says it. That leaves room for
// moments in which the database is slower: after five seconds it is lost.
const loadLimit = time.Second

func newLoadPace(p loadParts) *loadPace {
	pace := &loadPace{loadParts: p, lines: 1000, most: math.MaxInt}
	if p.exact() {
		pace.lines = p.rows
	}
	return pace
}

// exact tells that only the number of lines counts.
func (p loadParts) exact() bool { return p.rows > 0 && p.seconds == 0 }

// size returns how many lines the next transaction should have.
func (p *loadPace) size() int {
	n := min(p.lines, p.most)
	if p.rows > 0 {
		n = min(n, p.rows)
	}
	return max(n, 1)
}

func (p *loadPace) limit() time.Duration {
	if p.seconds > 0 {
		return min(p.seconds, 4*time.Second)
	}
	return loadLimit
}

// took notes how long n lines have taken. More lines at once are better as long as that
// makes them faster.
func (p *loadPace) took(n int, d time.Duration) {
	seconds := max(d.Seconds(), 1e-6)
	speed := float64(n) / seconds
	fit := int(min(speed*p.limit().Seconds(), math.MaxInt32))
	switch {
	case p.exact():
		p.lines = min(2*p.lines, p.rows)
	case fit < n:
		p.lines = max(fit, 1)
	case n >= p.size() && (p.seconds > 0 || speed > p.speed*1.05):
		p.lines = min(2*n, fit)
	}
	p.speed = speed
}

// failed tells whether to try again with fewer than n lines.
func (p *loadPace) failed(n int, err error) bool {
	var my *mysql.MyError
	if n <= 1 || !errors.As(toMySQL(err), &my) {
		return false
	}
	switch my.Code {
	case mysql.ER_TRANS_CACHE_FULL:
		p.most = n / 2
	case mysql.ER_LOCK_DEADLOCK: // also for those that took too long
		p.lines = n / 2
	default:
		return false
	}
	return true
}

// loadAll writes the lines, with f if the table is empty and the file is worth it.
func (s *Session) loadAll(st *statement, l *loading, in *loadInput, parts loadParts, f *fastLoad) (*mysql.Result, error) {
	fast := f != nil && !f.ignore
	if fast {
		s.fast = f
	}
	waits := f != nil && f.ignore // for more lines than a transaction can take
	total, own := ok(0, 0), s.txn == nil
	var notes []diagnostic
	var id uint64 // the first that was generated
	pace := newLoadPace(parts)
	x := s.execution(nil, nil) // for the memory
	most, _ := s.number("max_error_count")
	run := func(lines []loadLine) error {
		for len(lines) > 0 {
			n := len(lines)
			if fast {
				n = min(n, fastLines)
			} else if parts.split {
				n = min(n, pace.size())
			}
			l.lines = lines[:n]
			start := time.Now()
			res, err := s.dml(st, nil, false)
			if err == nil && parts.split && own && !fast {
				err = s.endTxn(true)
			}
			if err != nil {
				if parts.split && own && !fast && pace.failed(n, err) {
					if err = s.endTxn(false); err == nil {
						continue
					}
				}
				return err
			}
			if !fast {
				pace.took(n, time.Since(start))
			}
			if total.AffectedRows += res.AffectedRows; total.InsertId == 0 && res.InsertId != 0 {
				total.InsertId, id = res.InsertId, s.lastInsertID
			}
			notes = append(notes, s.diag[:min(len(s.diag), max(int(most)-len(notes), 0))]...)
			l.base += n
			lines = lines[n:]
		}
		return nil
	}
	var wait []loadLine
	size, text := 0, 0
	var due <-chan time.Time // what waits is written then, also if it is little
	for last := false; !last; {
		full := false
		select {
		case <-s.interrupt.Load().done:
			return nil, s.interrupted()
		case c := <-in.chunks:
			if c.err != nil {
				return nil, c.err
			}
			if err := x.grow(c.size); err != nil {
				return nil, err
			}
			wait, last, size, text = append(wait, c.lines...), c.last, size+c.size, text+c.text
			if waits && text >= maxTransaction {
				waits, fast, s.fast = false, true, f
			}
			if fast && last && size < dumpStatement { // not worth it
				fast, s.fast = false, nil
			}
			if fast {
				full = last || size >= dumpStatement && len(wait) >= fastLines
				break
			}
			full = last || parts.split && len(wait) >= pace.size()
			if !full && parts.split && !parts.exact() && due == nil {
				due = time.After(cmp.Or(parts.seconds, loadLimit))
			}
		case <-due:
			full = true
		}
		if !full {
			continue
		}
		n := len(wait)
		if size := pace.size(); n > size && !last && !fast {
			n -= n % size
		}
		due = nil
		err := run(wait[:n])
		if err != nil && fast && s.fast != nil && s.fast.refused {
			if fast, s.fast = false, nil; !last {
				continue
			}
			err = run(wait[:n])
		}
		if err != nil && waits && exceedsTransaction(err) {
			waits, fast, s.fast = false, true, f
			if again := run(wait[:n]); !f.refused {
				err = again
			}
		}
		if err != nil {
			return nil, loadError(err, l, parts, s.fast)
		}
		wait = append([]loadLine(nil), wait[n:]...)
	}
	if fast {
		if err := s.endFast(true); err != nil {
			return nil, loadError(err, l, parts, f)
		}
	}
	s.diag = notes
	if id != 0 {
		s.lastInsertID = id
	}
	rows := int(total.AffectedRows)
	return informed(total, loadedRows, l.base, max(rows-l.base, 0), max(l.base-rows, 0)), nil
}

// loadError says how much of the file is in the table.
func loadError(err error, l *loading, parts loadParts, fast *fastLoad) error {
	var my *mysql.MyError
	if !errors.As(toMySQL(err), &my) {
		return err
	}
	e := *my
	switch {
	case fast != nil && !fast.refused:
		if fast.ignore && e.Code == mysql.ER_DUP_ENTRY {
			e.Message += ". Rows with the same key can be left out with LOAD DATA ... COMMIT EVERY AUTO"
		}
	case parts.split && l.base > 0:
		skip := uint64(l.base)
		if l.stmt.IgnoreLines != nil {
			skip += *l.stmt.IgnoreLines
		}
		e.Message += "; the first " + strconv.Itoa(l.base) + " lines are committed, IGNORE " + strconv.FormatUint(skip, 10) + " LINES goes on after them"
	case !parts.split && exceedsTransaction(err):
		e.Message += "; LOAD DATA ... COMMIT EVERY AUTO loads a file in several transactions"
	}
	return &e
}

// loadPlan finds out where the fields go. pl has the columns already.
func (s *scope) loadPlan(l *loading, pl *insertPlan) error {
	x, t := l.stmt, pl.table
	pl.load = &loadPlan{loading: l}
	at := func(n *ast.ColumnName) (int, error) {
		_, c, err := s.find(n)
		if err != nil {
			return 0, err
		}
		if c < 0 {
			return 0, s.unknown(n.OrigColName())
		}
		if i := slices.Index(pl.cols, c); i >= 0 {
			return i, nil
		}
		pl.cols = append(slices.Clip(pl.cols), c)
		return len(pl.cols) - 1, nil
	}
	if len(x.ColumnsAndUserVars) == 0 {
		pl.cols = slices.DeleteFunc(slices.Clone(pl.cols), func(c int) bool { return t.Columns[c].Generated != "" })
		for i := range pl.cols {
			pl.load.targets = append(pl.load.targets, loadTarget{at: i})
		}
	}
	for _, c := range x.ColumnsAndUserVars {
		target := loadTarget{at: -1}
		if c.UserVar != nil {
			target.variable = c.UserVar.Name
		} else {
			var err error
			if target.at, err = at(c.ColumnName); err != nil {
				return err
			}
		}
		pl.load.targets = append(pl.load.targets, target)
	}
	for _, a := range x.ColumnAssignments {
		i, err := at(a.Column)
		if err != nil {
			return err
		}
		if c := t.Columns[pl.cols[i]]; c.Generated != "" {
			if err := s.session.generatedGiven(c, t); err != nil {
				return err
			}
			continue
		}
		set := loadSet{at: i}
		if d, isDefault := a.Expr.(*ast.DefaultExpr); !isDefault || d.Name != nil {
			if set.value, err = s.compile(a.Expr); err != nil {
				return err
			}
		}
		pl.load.set = append(pl.load.set, set)
	}
	return nil
}

// decoded returns a field in UTF-8.
func (l *loading) decoded(text string) (string, error) {
	valid := 0
	switch l.charset {
	case "binary":
		return text, nil
	case "latin1":
		if isASCII(text) {
			return text, nil
		}
		b := make([]byte, 0, 2*len(text))
		for i := range len(text) {
			r := charmap.Windows1252.DecodeByte(text[i])
			if r == utf8.RuneError { // MySQL has a place for all 256
				r = rune(text[i])
			}
			b = utf8.AppendRune(b, r)
		}
		return string(b), nil
	case "ascii":
		if isASCII(text) {
			return text, nil
		}
		for text[valid] < utf8.RuneSelf {
			valid++
		}
	default:
		if utf8.ValidString(text) {
			return text, nil
		}
		for {
			r, n := utf8.DecodeRuneInString(text[valid:])
			if r == utf8.RuneError && n == 1 {
				break
			}
			valid += n
		}
	}
	return "", mysql.NewError(1300, "Invalid "+l.charset+" character string: '"+text[:valid]+"'")
}

// withoutInvalid has a question mark for each byte that is not UTF-8.
func withoutInvalid(text string) string {
	var b strings.Builder
	for _, r := range text {
		if r == utf8.RuneError {
			r = '?'
		}
		b.WriteRune(r)
	}
	return b.String()
}

func isASCII(text string) bool {
	for i := range len(text) {
		if text[i] >= utf8.RuneSelf {
			return false
		}
	}
	return true
}

// absent returns what a column gets if the line has no field for it: not its default, but
// the zero of its type. ok is false if that is up to the INSERT.
func absent(c *store.Column) (v store.Value, ok bool) {
	switch {
	case !c.NotNull && (c.Default == nil || c.Default.IsNull()):
		return v, true
	case c.Type == store.TimestampType && c.NotNull:
		return v, false
	case c.Type == store.EnumType:
		return c.Member(0), true
	}
	return implicitDefault(c), true
}

// collect turns the lines into rows.
func (p *loadPlan) collect(x *execution, n *insertion) error {
	t := n.table
	e := &env{execution: x}
	n.base = p.base
	vals, given := make([]store.Value, len(n.cols)), make([]bool, len(n.cols))
	bare := make([]bool, len(n.cols)) // columns whose field is not there
	complain := func(code uint16, args ...any) error {
		err := mysql.NewDefaultError(code, args...)
		if !n.adjust {
			return err
		}
		x.warn("Warning", code, err.Message)
		return nil
	}
	for i, line := range p.lines {
		if i%1024 == 0 {
			if err := x.session.interrupted(); err != nil {
				return err
			}
		}
		number := p.base + i + 1
		clear(vals)
		clear(given)
		clear(bare)
		few := 0
		for j, target := range p.targets {
			var c *store.Column
			if target.at >= 0 {
				c = t.Columns[n.cols[target.at]]
			}
			if j >= len(line.fields) {
				if c == nil {
					x.session.setUserVar(target.variable, store.Value{})
				} else if few++; !given[target.at] {
					bare[target.at] = true
				}
				continue
			}
			f, v := line.fields[j], store.Value{}
			if !f.null {
				text, err := p.decoded(f.text)
				if err != nil && x.session.maria() && c != nil { // it is less strict
					text = f.text
					if !c.Binary && c.Type != store.VectorType && c.Type != store.GeometryType && n.adjust {
						text = withoutInvalid(text)
						x.warn("Warning", mysql.ER_TRUNCATED_WRONG_VALUE_FOR_FIELD, "Incorrect string value: '"+printable(f.text)+"' for column '"+c.Name+"' at row "+strconv.Itoa(number))
					}
				} else if err != nil {
					return err
				}
				if v = store.StringValue(text); c != nil && (c.Binary || c.Type == store.VectorType || c.Type == store.GeometryType) {
					v = store.BytesValue(f.text)
				}
			}
			if c == nil {
				x.session.setUserVar(target.variable, v)
				continue
			}
			if v.IsNull() && c.NotNull && n.cols[target.at] != n.auto && !n.defers {
				if !n.adjust || x.session.modes.strict {
					if err := complain(mysql.ER_WARN_NULL_TO_NOTNULL, c.Name, number); err != nil {
						return err
					}
				}
				v = implicitDefault(c)
			}
			vals[target.at], given[target.at] = v, true
		}
		if len(p.set) > 0 {
			if err := p.assign(x, e, n, vals, given, bare, number); err != nil {
				return err
			}
		}
		// What is wrong with the values comes before what is wrong with the line.
		err := n.add(vals, func(i int) bool { return given[i] })
		for range few {
			if err == nil || n.ignore {
				err = errors.Join(err, complain(mysql.ER_WARN_TOO_FEW_RECORDS, number))
			}
		}
		if line.extra && (err == nil || n.ignore) {
			err = errors.Join(err, complain(mysql.ER_WARN_TOO_MANY_RECORDS, number))
		}
		if err != nil {
			if !n.ignore || !x.warnError(err) {
				return err
			}
			continue
		}
		row := n.rows[len(n.rows)-1]
		for at, c := range n.cols {
			if !bare[at] || c == n.auto {
				continue
			}
			if v, ok := absent(t.Columns[c]); ok {
				row[c] = v
				if n.defers {
					n.given[len(n.given)-1][c] = true
				}
			}
		}
		if err := n.ready(); err != nil {
			return err
		}
	}
	return nil
}

// assign computes the columns of SET, one after another.
func (p *loadPlan) assign(x *execution, e *env, n *insertion, vals []store.Value, given, bare []bool, number int) error {
	t := n.table
	row := make(store.Row, len(t.Columns))
	for c, col := range t.Columns {
		if col.Default != nil {
			row[c] = *col.Default
		}
	}
	see := func(at int) { // expressions see the columns as they are stored
		before, c := x.session.diag, n.cols[at]
		var err error
		if row[c], err = assignIn(x, t.Columns[c], vals[at], number, true); err != nil {
			row[c] = store.Value{}
		}
		x.session.diag = before
	}
	for at, c := range n.cols {
		if given[at] {
			see(at)
		} else if bare[at] {
			row[c], _ = absent(t.Columns[c])
		}
	}
	e.rows = []store.Row{row}
	for _, set := range p.set {
		if bare[set.at] = false; set.value == nil {
			given[set.at] = false
			continue
		}
		v, err := set.value.eval(e)
		if err != nil {
			return err
		}
		vals[set.at], given[set.at] = set.value.coerce(v), true
		see(set.at)
	}
	return nil
}
