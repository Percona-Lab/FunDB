package sql

import (
	"errors"
	"math"
	"regexp"
	"strconv"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file has sequences and the tables seq_1_to_10, both from MariaDB.

func unknownSequence(schema, name string) error {
	return mysql.NewError(4091, "Unknown SEQUENCE: '"+schema+"."+name+"'")
}

func (s *Session) createSequence(x *ast.CreateSequenceStmt) (*mysql.Result, error) {
	schema, name, err := s.tableName(x.Name)
	if err != nil {
		return nil, err
	}
	q, err := sequenceWith(schema+"."+name, store.Sequence{Increment: 1, Cache: 1000}, x.SeqOptions, nil)
	if err != nil {
		return nil, err
	}
	nodes, err := s.parseSQL("CREATE TABLE " + quoteName(name) + " (next_not_cached_value bigint NOT NULL, minimum_value bigint NOT NULL, " +
		"maximum_value bigint NOT NULL, start_value bigint NOT NULL, increment bigint NOT NULL, cache_size bigint unsigned NOT NULL, " +
		"cycle_option tinyint unsigned NOT NULL, cycle_count bigint NOT NULL)")
	if err != nil {
		return nil, err
	}
	def, err := s.newTable(nodes[0].(*ast.CreateTableStmt), &tableSettings{schema: schema})
	if err != nil {
		return nil, err
	}
	def.Sequence = q
	create := s.db.CreateTable
	if s.replacing {
		create = s.db.CreateOrReplaceTable
	}
	err = create(schema, name, *def, 0)
	if errors.Is(err, store.ErrTableExists) && x.IfNotExists {
		s.note("Note", mysql.ER_TABLE_EXISTS_ERROR, "Table '"+name+"' already exists")
		return ok(0, 0), nil
	}
	if err != nil {
		return nil, ddlError(err, schema, name)
	}
	return ok(0, 0), nil
}

// sequenceWith applies options to a sequence. For ALTER SEQUENCE, next returns
// the first value that the sequence as it was has not handed out.
func sequenceWith(name string, q store.Sequence, options []*ast.SequenceOption, next func() int64) (*store.Sequence, error) {
	low, high, start, restart := next != nil, next != nil, next != nil, false
	for _, o := range options {
		switch o.Tp {
		case ast.SequenceOptionIncrementBy:
			if q.Increment = o.IntValue; o.IntValue == 0 {
				q.Increment = 1
			}
		case ast.SequenceStartWith:
			q.Start, start = o.IntValue, true
		case ast.SequenceMinValue:
			q.Min, low = o.IntValue, true
		case ast.SequenceNoMinValue:
			low = false
		case ast.SequenceMaxValue:
			q.Max, high = o.IntValue, true
		case ast.SequenceNoMaxValue:
			high = false
		case ast.SequenceCache:
			q.Cache = o.IntValue
		case ast.SequenceNoCache:
			q.Cache = 0
		case ast.SequenceCycle, ast.SequenceNoCycle:
			q.Cycle = o.Tp == ast.SequenceCycle
		case ast.SequenceRestart:
			restart = true
		case ast.SequenceRestartWith:
			q.Origin, restart = o.IntValue, true
			next = nil
		}
	}
	up := q.Increment > 0
	if !low {
		if q.Min = 1; !up {
			q.Min = -math.MaxInt64
		}
	}
	if !high {
		if q.Max = math.MaxInt64 - 1; !up {
			q.Max = -1
		}
	}
	if !start {
		if q.Start = q.Min; !up {
			q.Start = q.Max
		}
	}
	over := false
	switch {
	case next == nil && restart: // WITH a value
	case next == nil || restart:
		q.Origin = q.Start
	default:
		q.Origin = next()
		if up {
			q.Origin = max(q.Origin, q.Min)
			over = q.Origin > q.Max
		} else {
			q.Origin = min(q.Origin, q.Max)
			over = q.Origin < q.Min
		}
	}
	if q.Min >= q.Max || q.Start < q.Min || q.Start > q.Max || !over && (q.Origin < q.Min || q.Origin > q.Max) || q.Cache < 0 {
		return nil, mysql.NewError(4085, "Sequence '"+name+"' values are conflicting")
	}
	return &q, nil
}

func (s *Session) alterSequence(x *ast.AlterSequenceStmt) (*mysql.Result, error) {
	schema, name, err := s.tableName(x.Name)
	if err != nil {
		return nil, err
	}
	err = s.db.AlterSequence(schema, name, func(old *store.Sequence, id uint64) (*store.Sequence, error) {
		return sequenceWith(schema+"."+name, *old, x.SeqOptions, func() int64 {
			v, more := old.Value(id)
			if !more { // the one after the last
				begin := old.Min
				if old.Increment < 0 {
					begin = old.Max
				}
				if from := old.Origin; from >= old.Min && from <= old.Max {
					begin = from
				}
				v, _ = old.Value(old.Steps(begin) + 1)
				if next := v + old.Increment; next > v == (old.Increment > 0) {
					return next
				}
			}
			return v
		})
	})
	if errors.Is(err, store.ErrNoTable) {
		if err = unknownSequence(schema, name); x.IfExists {
			s.noteError("Note", err)
			return ok(0, 0), nil
		}
	}
	return ok(0, 0), toMySQL(err)
}

func (s *Session) dropSequences(x *ast.DropSequenceStmt) (*mysql.Result, error) {
	c, err := s.catalog()
	if err != nil {
		return nil, err
	}
	var names [][2]string
	for _, n := range x.Sequences {
		schema, name, err := s.tableName(n)
		if err != nil {
			return nil, err
		}
		if t := c.Table(schema, name); t != nil && t.Sequence != nil {
			names = append(names, [2]string{schema, name})
		} else if err := unknownSequence(schema, name); !x.IfExists {
			return nil, err
		} else {
			s.noteError("Note", err)
		}
	}
	if len(names) > 0 {
		_, err = s.db.DropTables(names, true)
	}
	return ok(0, 0), toMySQL(err)
}

func (s *Session) sequenceText(t *store.Table) string {
	q := t.Sequence
	number := func(n int64) string { return strconv.FormatInt(n, 10) }
	text := "CREATE SEQUENCE " + quoteName(t.Name) + " start with " + number(q.Start) + " minvalue " + number(q.Min) + " maxvalue " + number(q.Max) +
		" increment by " + number(q.Increment)
	if text += " cache " + number(q.Cache); q.Cache == 0 {
		text = text[:len(text)-len(" cache 0")] + " nocache"
	}
	if q.Cycle {
		return text + " cycle ENGINE=" + engineName
	}
	return text + " nocycle ENGINE=" + engineName
}

// sequenceRow is what SELECT * FROM a sequence returns.
func sequenceRow(t *store.Table) func(*execution, []bool) ([]store.Row, error) {
	return func(x *execution, _ []bool) ([]store.Row, error) {
		id, err := x.tx.StoredID(t)
		if err != nil {
			return nil, err
		}
		q := t.Sequence
		next, more := q.Value(id)
		if !more {
			next = q.Max + 1
		}
		cycle := uint64(0)
		if q.Cycle {
			cycle = 1
		}
		row := make(store.Row, len(t.Columns))
		for i, v := range []store.Value{store.IntValue(next), store.IntValue(q.Min), store.IntValue(q.Max), store.IntValue(q.Start), store.IntValue(q.Increment),
			store.UintValue(uint64(q.Cache)), store.UintValue(cycle), store.IntValue(0)} {
			if at := t.Column(t.Columns[i].Name); at >= 0 {
				row[at] = v
			}
		}
		return []store.Row{row}, nil
	}
}

var numbers = regexp.MustCompile(`(?i)^seq_([0-9]+)_to_([0-9]+)(?:_step_([0-9]+))?$`)

// numberTable returns the rows of a table such as seq_1_to_10_step_3, or nil if
// name is not of that kind.
func numberTable(name string) (func(*execution, []bool) ([]store.Row, error), []sourceColumn) {
	m := numbers.FindStringSubmatch(name)
	if m == nil {
		return nil, nil
	}
	from, err1 := strconv.ParseUint(m[1], 10, 63)
	to, err2 := strconv.ParseUint(m[2], 10, 63)
	step, err3 := uint64(1), error(nil)
	if m[3] != "" {
		step, err3 = strconv.ParseUint(m[3], 10, 63)
	}
	if errors.Join(err1, err2, err3) != nil || step == 0 {
		return nil, nil
	}
	return func(x *execution, _ []bool) ([]store.Row, error) {
		distance := max(from, to) - min(from, to)
		n := distance/step + 1
		first := from
		if from > to { // the numbers that would be counted from the smaller one
			first = to + (n-1)*step
		}
		var rows []store.Row
		var block []store.Value
		for i := range n {
			if len(block) == 0 {
				size := min(n-i, 4096)
				if err := x.grow(int(size) * 100); err != nil {
					return nil, err
				}
				if err := x.check(); err != nil {
					return nil, err
				}
				block = make([]store.Value, size)
			}
			if block[0] = store.UintValue(first + i*step); from > to {
				block[0] = store.UintValue(first - i*step)
			}
			rows = append(rows, block[:1:1])
			block = block[1:]
		}
		return rows, nil
	}, []sourceColumn{{typ: typ{kind: store.Uint, notNull: true}, name: "seq"}}
}

// setValue is SETVAL with more arguments than the parser knows.
const setValue = "setval_with"

// inSequences puts the schema before the names of sequences in the default value
// of a column.
type inSequences struct{ schema string }

func (q inSequences) Enter(n ast.Node) (ast.Node, bool) {
	if x, isName := n.(*ast.TableNameExpr); isName && x.Name.Schema.O == "" {
		x.Name.Schema = ast.NewCIStr(q.schema)
	}
	return n, false
}

func (inSequences) Leave(n ast.Node) (ast.Node, bool) { return n, true }

// sequenceCall compiles NEXTVAL, LASTVAL and SETVAL. NEXT VALUE FOR and PREVIOUS
// VALUE FOR are other forms of the first two.
func (s *scope) sequenceCall(name string, x *ast.FuncCallExpr) (*expr, error) {
	wrong := mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, x.FnName.O)
	if len(x.Args) == 0 {
		return nil, wrong
	}
	n, isName := x.Args[0].(*ast.TableNameExpr)
	var ref *ast.TableName
	if isName {
		ref = n.Name
	} else if c, isColumn := x.Args[0].(*ast.ColumnNameExpr); isColumn {
		ref = &ast.TableName{Schema: c.Name.Table, Name: c.Name.Name}
	} else {
		return nil, wrong
	}
	want := store.Insert
	if name == "lastval" {
		want = store.Select
	}
	catalog, schema := s.catalog, ref.Schema.O
	if len(catalog.Schemas) == 0 { // for the definition of a table
		var err error
		if catalog, err = s.session.catalog(); err != nil {
			return nil, err
		}
	}
	if schema == "" {
		schema = s.schema
	}
	t := catalog.Table(schema, ref.Name.O)
	if t == nil {
		return nil, unknownSequence(schema, ref.Name.O)
	}
	s.uses = append(s.uses, t)
	if s.access != nil {
		if err := s.access.guard(t.Schema, t.Name, t).need(want); err != nil {
			return nil, err
		}
	}
	if t.Sequence == nil {
		return nil, mysql.NewError(4089, "'"+t.Schema+"."+t.Name+"' is not a SEQUENCE")
	}
	s.planner.calls = true // rows have to come one after the other
	out := &expr{typ: typ{kind: store.Int}, src: -1, deps: perRow}
	switch {
	case name == "nextval" && len(x.Args) == 1:
		out.eval = func(e *env) (store.Value, error) {
			id, err := e.session.db.AllocateIDs(t, 1)
			if err != nil {
				return store.Value{}, err
			}
			v, more := t.Sequence.Value(id)
			if !more {
				return store.Value{}, mysql.NewError(4084, "Sequence '"+t.Schema+"."+t.Name+"' has run out")
			}
			if e.session.lastValues == nil {
				e.session.lastValues = map[int64]int64{}
			}
			e.session.lastValues[t.ID] = v
			return store.IntValue(v), nil
		}
	case name == "lastval" && len(x.Args) == 1:
		out.eval = func(e *env) (store.Value, error) {
			if v, known := e.session.lastValues[t.ID]; known {
				return store.IntValue(v), nil
			}
			return store.Value{}, nil
		}
	case (name == "setval" || name == setValue) && (len(x.Args) == 2 || len(x.Args) == 3):
		args, err := s.compileAll(x.Args[1:])
		if err != nil {
			return nil, err
		}
		out.eval = func(e *env) (store.Value, error) {
			v, err := args[0].eval(e)
			used := store.IntValue(1)
			if err == nil && len(args) > 1 {
				used, err = args[1].eval(e)
			}
			if err != nil || v.IsNull() {
				return store.Value{}, err
			}
			id, within := t.Sequence.After(v.Int(), !truth(used))
			if !within {
				return store.Value{}, nil
			}
			if moved, err := e.session.db.AdvanceIDs(t, id); err != nil || !moved {
				return store.Value{}, err
			}
			return store.IntValue(v.Int()), nil
		}
	default:
		return nil, wrong
	}
	return out, nil
}
