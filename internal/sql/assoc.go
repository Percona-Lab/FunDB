package sql

import (
	"bytes"
	"errors"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file has the associative arrays of sql_mode=ORACLE: TYPE t IS TABLE OF type
// INDEX BY type. An array is a variable of a program. Its elements are values or rows,
// in the order of their keys. In an expression, element(key) looks like a call and
// array.COUNT like a column; the parser does not know element(key).field, so the field
// becomes an argument, see fieldMark.

// spArrayType is a type of arrays.
type spArrayType struct {
	name   string
	key    *store.Column
	fields []*store.Column // of an element that is a row, or its type
	row    bool
	loose  bool // the fields are those of a table that is not known yet
}

// spArray is the value of an array.
type spArray struct {
	set     bool // it is not NULL
	entries []*spEntry
	bytes   int64
	pending int64 // new since the memory in use was looked at
}

type spEntry struct {
	key  store.Value
	at   []byte // the key's place in the order
	vals []store.Value
}

func (e *spEntry) size() (n int64) {
	n = int64(len(e.at) + len(e.key.S) + 96)
	for _, v := range e.vals {
		n += int64(len(v.S) + 40)
	}
	return n
}

func (a *spArray) find(at []byte) (int, bool) {
	if n := len(a.entries); n > 0 && bytes.Compare(a.entries[n-1].at, at) < 0 {
		return n, false // new keys are often the largest
	}
	return slices.BinarySearchFunc(a.entries, at, func(e *spEntry, at []byte) int { return bytes.Compare(e.at, at) })
}

// array finds an array among the variables.
func (n *spScope) array(name string) (slot int, t *spArrayType) {
	if n == nil {
		return 0, nil
	}
	if slot, found := n.slot(name); found {
		return slot, n.arrayType(slot)
	}
	return 0, nil
}

func (p *spProgram) arrayType(slot int) *spArrayType {
	if slot&ofPackage != 0 {
		return p.pack.prog.arrays[slot&^ofPackage]
	}
	return p.arrays[slot]
}

// hasArrays reports whether a program sees arrays, or types whose name followed by
// parentheses is a value.
func (n *spScope) hasArrays() bool {
	for ; n != nil; n = n.up {
		if len(n.arrays) > 0 || len(n.types) > 0 {
			return true
		}
	}
	return false
}

func (f *spFrame) array(slot int) *spArray {
	if slot&ofPackage != 0 {
		f, slot = f.pack.frame, slot&^ofPackage
	}
	a := f.lists[slot]
	if a == nil {
		if f.lists == nil {
			f.lists = map[int]*spArray{}
		}
		a = &spArray{}
		f.lists[slot] = a
	}
	return a
}

func illegalFor(what, operation string) error {
	return mysql.NewError(4079, "Illegal parameter data type "+what+" for operation '"+operation+"'")
}

func notHere(what string) error {
	return mysql.NewError(4172, "'"+what+"' is not allowed in this context")
}

func shownNode(n ast.Node) string {
	text, err := restored(n)
	if err != nil {
		return "expression"
	}
	return text
}

func arrayArguments(name string, given int) error {
	return mysql.NewError(1318, "Incorrect number of arguments for "+name+" ; expected 1, got "+itoa(given))
}

// arrayType reads what follows TABLE OF.
func (p *spParser) arrayDefinition(name string) spType {
	if p.peek().is("ROW") && p.at(1).text == "(" {
		p.i++
		p.syntax()
	}
	element := p.dataType(false)
	switch {
	case element.array != nil:
		p.fail(illegalFor("associative_array", "<array element data type>"))
	case element.cursor:
		p.fail(illegalFor("sys_refcursor", "<array element data type>"))
	}
	p.expect("INDEX")
	p.expect("BY")
	at := p.i
	key := p.dataType(false)
	if key.record || key.array != nil || key.cursor {
		p.i = at
		p.syntax()
	}
	if c := key.column; !c.Type.IsInteger() && (c.Type != store.Varchar || c.Binary) {
		what, _, _ := strings.Cut(columnTypeName(c), "(")
		p.fail(illegalFor(what, "<array index data type>"))
	}
	t := &spArrayType{name: name, key: key.column, row: element.record, loose: element.loose, fields: element.fields}
	if !t.row {
		t.fields = []*store.Column{element.column}
	}
	return spType{array: t, column: p.scalar("BIGINT").column}
}

// fieldMark begins the argument that names the field in element(key).field.
const fieldMark = "\x01"

// elementFields changes element(key).field to what the parser knows.
func (n *spScope) elementFields(text string, m *modes) string {
	if !strings.Contains(text, ")") || !n.hasArrays() {
		return text
	}
	t := tokensOf(text, m.parser)
	var cuts []cut
	for i, x := range t.list {
		if x.kind != 'w' && x.kind != 'q' || !t.at(i+1, "(") || t.at(i-1, ".") {
			continue
		}
		if _, is := n.array(x.name()); is == nil {
			continue
		}
		end := t.closing(i + 1)
		if t.at(end+1, ".") && end+2 < len(t.list) && (t.list[end+2].kind == 'w' || t.list[end+2].kind == 'q') {
			mark := "'" + fieldMark + strings.ReplaceAll(t.list[end+2].name(), "'", "''") + "'"
			if end > i+2 {
				mark += ","
			}
			cuts = append(cuts, cut{t.after(i + 1), t.after(i + 1), mark}, cut{t.after(end), t.after(end + 2), ""})
		}
	}
	slices.SortStableFunc(cuts, func(a, b cut) int { return a.from - b.from })
	return applied(text, cuts)
}

// writtenElement undoes elementFields for the name of a column.
func writtenElement(text string) string {
	for {
		i := strings.Index(text, "'"+fieldMark)
		if i < 0 {
			return text
		}
		end := i + 1 + strings.IndexByte(text[i+1:], '\'')
		field := text[i+2 : end]
		rest := strings.TrimPrefix(text[end+1:], ",")
		depth, l := 1, &lexer{text: rest}
		for depth > 0 {
			switch t := l.next(); {
			case t.kind == 0:
				return text[:i] + rest
			case t.text == "(":
				depth++
			case t.text == ")":
				depth--
			}
		}
		text = text[:i] + rest[:l.at] + "." + field + rest[l.at:]
	}
}

// splitField splits the arguments of element(...) into the field and the key.
func splitField(args []ast.ExprNode) (field string, key []ast.ExprNode) {
	if len(args) > 0 {
		if v, isValue := args[0].(ast.ValueExpr); isValue {
			if s, isText := v.GetValue().(string); isText && strings.HasPrefix(s, fieldMark) {
				return s[len(fieldMark):], args[1:]
			}
		}
	}
	return "", args
}

// rowValue returns the row that a call stands for: an element that is one, or type(value, ...).
func (n *spScope) rowValue(x *ast.FuncCallExpr) *ast.RowExpr {
	if x.Schema.O != "" {
		return nil
	}
	if _, t := n.array(x.FnName.O); t != nil {
		if field, key := splitField(x.Args); t.row && field == "" {
			row := &ast.RowExpr{}
			for _, f := range t.fields {
				args := append([]ast.ExprNode{ast.NewValueExpr(fieldMark+f.Name, "", "")}, key...)
				row.Values = append(row.Values, &ast.FuncCallExpr{FnName: x.FnName, Args: args})
			}
			return row
		}
		return nil
	}
	if t := n.typeNamed(x.FnName.O); t != nil && t.record && len(x.Args) == len(t.fields) {
		return &ast.RowExpr{Values: x.Args}
	}
	return nil
}

// notInKey finds what cannot be in a key.
type notInKey struct{ found ast.Node }

func (v *notInKey) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.SubqueryExpr, *ast.AggregateFuncExpr, *ast.WindowFuncExpr:
		v.found = n
	case *ast.FuncCallExpr:
		if slices.Contains([]string{"rand", "rownum", "uuid", "uuid_v4", "uuid_v7", "random_bytes"}, x.FnName.L) {
			v.found = n
		}
	}
	return n, v.found != nil
}

func (v *notInKey) Leave(n ast.Node) (ast.Node, bool) { return n, v.found == nil }

// keyExpr compiles the key in element(key).
func (s *scope) keyExpr(name string, args []ast.ExprNode) (*expr, error) {
	if len(args) != 1 {
		return nil, arrayArguments(name, len(args))
	}
	v := &notInKey{}
	args[0].Accept(v)
	if v.found != nil {
		return nil, notHere(shownNode(v.found))
	}
	if _, isRow := args[0].(*ast.RowExpr); isRow {
		return nil, illegalFor("row", "<subscript expression>")
	}
	key, err := s.compile(args[0])
	if err == nil && key.deps != 0 {
		err = notHere(shownNode(args[0]))
	}
	return key, err
}

// element compiles element(key) and element(key).field.
func (s *scope) element(x *ast.FuncCallExpr, slot int, t *spArrayType) (*expr, error) {
	name := x.FnName.O
	field, rest := splitField(x.Args)
	key, err := s.keyExpr(name, rest)
	if err != nil {
		return nil, err
	}
	i, err := t.field(name, field)
	if err != nil {
		return nil, err
	}
	if i < 0 {
		if !t.loose {
			return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1)
		}
		return constant(store.Value{}), nil
	}
	out := variableType(t.fields[i])
	return &expr{typ: out, src: -1, eval: func(e *env) (store.Value, error) {
		k, err := key.eval(e)
		if err != nil {
			return k, err
		}
		if e.frame == nil {
			return store.Value{}, errTrial
		}
		entry, err := e.frame.entry(e.session, slot, name, t, k)
		if err != nil {
			return store.Value{}, err
		}
		return entry.vals[i], nil
	}}, nil
}

// field returns the number of a field, or of the only value if there is none. It is -1
// for the whole row, or if it is not known yet.
func (t *spArrayType) field(name, field string) (int, error) {
	if !t.row {
		if field != "" {
			return 0, mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, field, name)
		}
		return 0, nil
	}
	if field == "" || t.loose {
		return -1, nil
	}
	for i, f := range t.fields {
		if strings.EqualFold(f.Name, field) {
			return i, nil
		}
	}
	return 0, mysql.NewError(4082, "Row variable '"+name+"' does not have a field '"+field+"'")
}

// variableType is the type of a variable in an expression.
func variableType(c *store.Column) typ {
	t := columnType(c)
	t.notNull = false
	if t.kind == store.Int || t.kind == store.Uint {
		t.width = store.BigInt // which the variables of MySQL are inside
	}
	return t
}

// arrayMethod compiles array.COUNT and others.
func (s *scope) arrayMethod(name, method string, args []ast.ExprNode, slot int, t *spArrayType) (*expr, error) {
	word := strings.ToUpper(method)
	want := 1
	switch word {
	case "COUNT", "FIRST", "LAST", arrayIsSet:
		want = 0
	case "NEXT", "PRIOR", "EXISTS":
	default:
		return nil, mysql.NewError(mysql.ER_SP_DOES_NOT_EXIST, "FUNCTION "+name+"."+method+" does not exist")
	}
	if len(args) != want {
		return nil, mysql.NewError(1318, "Incorrect number of arguments for "+method+" ; expected "+itoa(want)+", got "+itoa(len(args)))
	}
	var key *expr
	if want == 1 {
		var err error
		if key, err = s.compile(args[0]); err != nil {
			return nil, err
		}
	}
	out := typ{kind: store.Int}
	switch word {
	case "FIRST", "LAST", "NEXT", "PRIOR":
		out = variableType(t.key)
	}
	x := &expr{typ: out, src: -1, eval: func(e *env) (store.Value, error) {
		if e.frame == nil {
			return store.Value{}, errTrial
		}
		a := e.frame.array(slot)
		at, exact := 0, false
		if key != nil {
			k, err := key.eval(e)
			if err != nil {
				return k, err
			}
			if k.IsNull() {
				if word == "EXISTS" {
					return store.IntValue(0), nil
				}
				return store.Value{}, nil
			}
			if k, err = t.keyOf(e.session, name, k); err != nil {
				return k, err
			}
			at, exact = a.find(appendWeight(nil, k, false))
		}
		switch word {
		case "COUNT":
			return store.IntValue(int64(len(a.entries))), nil
		case "EXISTS":
			return truthValue(exact), nil
		case arrayIsSet:
			if !a.set {
				return store.Value{}, nil
			}
			return store.IntValue(1), nil
		case "LAST":
			at = len(a.entries) - 1
		case "NEXT":
			if exact {
				at++
			}
		case "PRIOR":
			at--
		}
		if at < 0 || at >= len(a.entries) {
			return store.Value{}, nil
		}
		return a.entries[at].key, nil
	}}
	if key != nil {
		x.deps = key.deps
	}
	return x, nil
}

// arrayIsSet is the method that IS NULL calls.
const arrayIsSet = fieldMark + "SET"

// keyOf converts the key of an element to the type of the keys.
func (t *spArrayType) keyOf(s *Session, name string, v store.Value) (store.Value, error) {
	if v.IsNull() {
		return v, mysql.NewError(4229, "NULL key used for associative array '"+name+"'")
	}
	given := v.String()
	wrong := mysql.NewError(mysql.ER_WRONG_VALUE, "Incorrect ASSOCIATIVE ARRAY KEY value: '"+given+"'")
	if t.key.Type.IsInteger() && v.K == store.String {
		text := strings.TrimSpace(given)
		if n, err := strconv.ParseInt(text, 10, 64); err == nil {
			v = store.IntValue(n)
		} else if n, err := strconv.ParseUint(text, 10, 64); err == nil {
			v = store.UintValue(n)
		} else if n, err := strconv.ParseFloat(text, 64); err == nil {
			v = store.FloatValue(n)
		} else {
			return v, wrong
		}
	}
	notes := len(s.diag)
	k, err := assignIn(s.execution(nil, nil), t.key, v, 1, false)
	if err != nil {
		s.diag = s.diag[:min(notes, len(s.diag))]
		var my *mysql.MyError
		if !errors.As(err, &my) {
			return k, err
		}
		if my.Code == mysql.ER_DATA_TOO_LONG {
			return k, mysql.NewError(1470, "String '"+given+"' is too long for INDEX BY (should be no longer than "+itoa(t.key.Length)+")")
		}
		return k, wrong
	}
	return k, nil
}

// entry finds an element, which has to be there.
func (f *spFrame) entry(s *Session, slot int, name string, t *spArrayType, key store.Value) (*spEntry, error) {
	k, err := t.keyOf(s, name, key)
	if err != nil {
		return nil, err
	}
	a := f.array(slot)
	i, found := a.find(appendWeight(nil, k, false))
	if !found {
		return nil, mysql.NewError(4228, "Element not found with key '"+key.String()+"'")
	}
	return a.entries[i], nil
}

// put changes or adds an element, or changes one field of it.
func (r *spRun) put(slot int, name string, t *spArrayType, key store.Value, field int, vals []store.Value) error {
	k, err := t.keyOf(r.s, name, key)
	if err != nil {
		return err
	}
	whole := field < 0 || !t.row
	columns := t.fields
	if !whole {
		columns = t.fields[field : field+1]
	}
	if len(vals) != len(columns) {
		return mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(columns))
	}
	given := make([]store.Value, len(vals))
	for i, v := range vals {
		if given[i], err = r.convert(columns[i], v); err != nil {
			return err
		}
	}
	a := r.f.array(slot)
	at := appendWeight(nil, k, false)
	i, found := a.find(at)
	if !found && !whole {
		return mysql.NewError(4228, "Element not found with key '"+key.String()+"'")
	}
	entry := &spEntry{key: k, at: at, vals: given}
	if found {
		entry.key = a.entries[i].key
	}
	if !whole {
		entry.vals = slices.Clone(a.entries[i].vals)
		entry.vals[field] = given[0]
	}
	if slot&ofPackage != 0 {
		r.keepArray(a, i, found)
	}
	before := int64(0)
	if found {
		before = a.entries[i].size()
		a.entries[i] = entry
	} else {
		a.entries = slices.Insert(a.entries, i, entry)
	}
	a.set = true
	return r.grown(a, entry.size()-before)
}

// keepArray remembers an element of a package's array in case the statement starts over.
func (r *spRun) keepArray(a *spArray, i int, found bool) {
	set, size := a.set, a.bytes
	if found {
		old := a.entries[i]
		r.s.undo(func() { a.entries[i], a.set = old, set; r.s.need.variables.Add(size - a.bytes); a.bytes = size })
		return
	}
	r.s.undo(func() {
		a.entries, a.set = slices.Delete(a.entries, i, i+1), set
		r.s.need.variables.Add(size - a.bytes)
		a.bytes = size
	})
}

// grown counts the memory of an array.
func (r *spRun) grown(a *spArray, n int64) error {
	a.bytes += n
	r.s.need.variables.Add(n)
	if a.pending += n; a.pending < 1<<20 {
		return nil
	}
	x := r.s.execution(nil, nil)
	x.kept.Store(memoryStep)
	r.s.need.statement.Add(-a.pending) // grow adds it, but it is among the variables
	err := x.grow(int(a.pending))
	a.pending = 0
	return err
}

// replace gives an array other elements.
func (r *spRun) replace(slot int, entries []*spEntry, set bool) error {
	a := r.f.array(slot)
	if slot&ofPackage != 0 {
		old := *a
		r.s.undo(func() {
			r.s.need.variables.Add(old.bytes - a.bytes)
			*a = old
		})
	}
	size := int64(0)
	for _, e := range entries {
		size += e.size()
	}
	a.entries, a.set = entries, set
	return r.grown(a, size-a.bytes)
}

// forgetArrays is called when a program has ended.
func (f *spFrame) forgetArrays(s *Session) {
	if f.kind == packageBody {
		return // whose variables stay
	}
	for _, a := range f.lists {
		s.need.variables.Add(-a.bytes)
	}
	f.lists = nil
}

// The statements.
type (
	// spSetElement assigns an element or a field of one.
	spSetElement struct {
		slot  int
		name  string
		array *spArrayType
		key   *spExpr
		field int
		value *spExpr
		from  []int // or variables with the value
	}
	// spFillArray assigns type(key => value, ...) or, without type, NULL.
	spFillArray struct {
		slot  int
		array *spArrayType
		name  string
		set   bool
		items []spArrayItem
	}
	spArrayItem  struct{ key, value *spExpr }
	spCopyArray  struct{ to, from int }
	spDeleteFrom struct {
		slot  int
		name  string
		array *spArrayType
		key   *spExpr // nil for all
	}
	// spInto is a statement whose INTO names elements.
	spInto struct {
		query spNode
		sets  []*spSetElement
	}
)

// values computes what is assigned to an element.
func (r *spRun) values(e *spExpr) ([]store.Value, error) {
	if e.row {
		return r.evalRow(e)
	}
	v, err := r.eval(e)
	return []store.Value{v}, err
}

func (n *spSetElement) run(r *spRun) (spFlow, error) {
	r.s.forget()
	var vals []store.Value
	var err error
	if n.value != nil {
		if vals, err = r.values(n.value); err != nil {
			return spFlow{}, err
		}
	} else {
		for _, slot := range n.from {
			vals = append(vals, *r.f.value(slot))
		}
	}
	key, err := r.eval(n.key)
	if err == nil {
		err = r.put(n.slot, n.name, n.array, key, n.field, vals)
	}
	return spFlow{}, err
}

func (n *spFillArray) run(r *spRun) (spFlow, error) {
	a := &spArray{}
	for _, item := range n.items {
		key, err := r.eval(item.key)
		if err != nil {
			return spFlow{}, err
		}
		if key, err = n.array.keyOf(r.s, n.name, key); err != nil {
			return spFlow{}, err
		}
		vals, err := r.values(item.value)
		if err != nil {
			return spFlow{}, err
		}
		for i, v := range vals {
			if vals[i], err = r.convert(n.array.fields[i], v); err != nil {
				return spFlow{}, err
			}
		}
		at := appendWeight(nil, key, false)
		i, found := a.find(at)
		if found {
			return spFlow{}, mysql.NewError(1859, "Duplicate entry for key '"+key.String()+"'")
		}
		a.entries = slices.Insert(a.entries, i, &spEntry{key, at, slices.Clone(vals)})
	}
	return spFlow{}, r.replace(n.slot, a.entries, n.set)
}

func (n *spCopyArray) run(r *spRun) (spFlow, error) {
	from, t := r.f.array(n.from), r.f.arrayType(n.to)
	var out []*spEntry
	for _, e := range from.entries {
		k, err := t.keyOf(r.s, t.name, e.key)
		if err != nil {
			return spFlow{}, err
		}
		if len(e.vals) != len(t.fields) {
			return spFlow{}, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(t.fields))
		}
		vals := make([]store.Value, len(e.vals))
		for i, v := range e.vals {
			if vals[i], err = r.convert(t.fields[i], v); err != nil {
				return spFlow{}, err
			}
		}
		out = append(out, &spEntry{k, appendWeight(nil, k, false), vals})
	}
	slices.SortStableFunc(out, func(a, b *spEntry) int { return bytes.Compare(a.at, b.at) })
	out = slices.CompactFunc(out, func(a, b *spEntry) bool { return bytes.Equal(a.at, b.at) })
	return spFlow{}, r.replace(n.to, out, from.set)
}

func (n *spDeleteFrom) run(r *spRun) (spFlow, error) {
	if n.key == nil {
		return spFlow{}, r.replace(n.slot, nil, false)
	}
	key, err := r.eval(n.key)
	if err != nil || key.IsNull() {
		return spFlow{}, err
	}
	if key, err = n.array.keyOf(r.s, n.name, key); err != nil {
		return spFlow{}, err
	}
	a := r.f.array(n.slot)
	i, found := a.find(appendWeight(nil, key, false))
	if !found {
		return spFlow{}, nil
	}
	old := a.entries[i]
	if n.slot&ofPackage != 0 {
		r.s.undo(func() {
			a.entries = slices.Insert(a.entries, i, old)
			a.bytes += old.size()
			r.s.need.variables.Add(old.size())
		})
	}
	a.entries = slices.Delete(a.entries, i, i+1)
	return spFlow{}, r.grown(a, -old.size())
}

func (n *spInto) run(r *spRun) (spFlow, error) {
	flow, err := r.exec(n.query)
	if err != nil || flow.kind != 0 || r.s.rowCount <= 0 {
		return flow, err
	}
	for _, set := range n.sets {
		if _, err := set.run(r); err != nil {
			return spFlow{}, err
		}
	}
	return flow, nil
}

// arrayValue reads what is assigned to a whole array.
func (p *spParser) arrayValue(slot int, name string, t *spArrayType, stop string) spNode {
	x := p.peek()
	end := 1
	if p.at(1).text == "." {
		end = 3
	}
	switch {
	case x.is("NULL") && p.at(1).text == stop:
		p.i++
		return &spFillArray{slot: slot, array: t, name: name}
	case (x.kind == 'w' || x.kind == 'q') && p.at(1).text == stop:
		if from, other := p.names.array(x.name()); other != nil {
			p.i++
			return &spCopyArray{slot, from}
		}
	case (x.kind == 'w' || x.kind == 'q') && p.at(end).text == "(":
		own := p.names.typeNamed(x.name())
		if end == 3 {
			own = nil
			if q := p.packageNamed(x.name()); q != nil {
				own = q.typeNamed(p.at(2).name())
			}
		}
		if own == nil || own.array == nil {
			break
		}
		p.i += end + 1
		n := &spFillArray{slot: slot, array: t, name: name, set: true}
		for first := true; !p.accept(")"); first = false {
			if !first {
				p.expect(",")
			}
			at := p.i
			key := p.until("=", "AS", ",", ")")
			if !p.accept("AS") {
				if p.peek().text != "=" || p.at(1).text != ">" {
					if first {
						p.failWith(4230, "Initializing "+own.array.name+" requires named association")
					}
					p.i = at
					p.syntax()
				}
				p.i += 2
			}
			item := spArrayItem{key: p.exprOf(key)}
			item.value = p.elementValue(t, ",", ")")
			n.items = append(n.items, item)
		}
		return n
	}
	p.fail(mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1))
	return nil
}

// exprOf compiles the text of an expression.
func (p *spParser) exprOf(text string) *spExpr {
	e := &spExpr{text: text, names: p.names}
	p.cursorsIn(text)
	if _, err := e.statement(p.s); err != nil {
		p.fail(err)
	}
	return e
}

// elementValue reads the value of an element.
func (p *spParser) elementValue(t *spArrayType, stop ...string) *spExpr {
	if !t.row {
		return p.expr(stop...)
	}
	e := &spExpr{text: p.until(stop...), names: p.names, row: true, fields: len(t.fields), loose: t.loose}
	if _, err := e.statement(p.s); err != nil {
		p.fail(err)
	}
	return e
}

// subscript reads (key) and .field after the name of an array.
func (p *spParser) subscript(name string, slot int, t *spArrayType) *spSetElement {
	p.expect("(")
	n := &spSetElement{slot: slot, name: name, array: t, field: -1}
	if p.peek().text == ")" {
		p.fail(arrayArguments(name, 0))
	}
	text := p.until(",", ")")
	if p.peek().text == "," {
		p.fail(arrayArguments(name, 2))
	}
	n.key = p.exprOf(text)
	v := &notInKey{}
	n.key.st.node.Accept(v)
	if v.found != nil && !(v.found == n.key.st.node) {
		p.fail(notHere(shownNode(v.found)))
	}
	p.expect(")")
	if !p.accept(".") {
		if !t.row {
			n.field = 0
		}
		return n
	}
	field := p.name()
	if !t.row {
		p.fail(illegalFor(columnWord(t.fields[0]), "`"+name+"`(..).`"+field+"`"))
	}
	i, err := t.field(name, field)
	if err != nil {
		p.fail(err)
	}
	n.field = i
	return n
}

func columnWord(c *store.Column) string {
	what, _, _ := strings.Cut(columnTypeName(c), "(")
	return what
}

// arrayStatement reads a statement that begins with the name of an array, or returns nil.
func (p *spParser) arrayStatement() spNode {
	name := p.peek().name()
	slot, t := p.names.array(name)
	if t == nil {
		return nil
	}
	switch next := p.at(1).text; {
	case next == "(":
		p.i++
		n := p.subscript(name, slot, t)
		if p.peek().text != ":" || p.at(1).text != "=" {
			p.syntax()
		}
		p.assign()
		if t.row && n.field < 0 {
			n.value = p.elementValue(t, ";")
		} else {
			n.value = p.expr(";")
		}
		return spSets{n}
	case next == ":" && p.at(2).text == "=":
		p.i++
		p.assign()
		return spSets{p.arrayValue(slot, name, t, ";")}
	case next == ".":
		method := p.at(2)
		if !method.is("DELETE") {
			if p.at(3).text == "(" || p.at(3).text == ";" {
				p.fail(mysql.NewError(mysql.ER_SP_DOES_NOT_EXIST, "PROCEDURE "+name+"."+method.name()+" does not exist"))
			}
			return nil
		}
		p.i += 3
		n := &spDeleteFrom{slot: slot, name: name, array: t}
		if p.accept("(") && !p.accept(")") {
			n.key = p.exprOf(p.until(",", ")"))
			if p.peek().text == "," {
				p.fail(mysql.NewError(1318, "Incorrect number of arguments for DELETE ; expected 1, got 2"))
			}
			p.expect(")")
		}
		return spSets{n}
	}
	p.syntax()
	return nil
}

// intoElements makes variables for the elements that a statement has after INTO.
func (p *spParser) intoElements(text string) spNode {
	if !p.names.hasArrays() || !strings.Contains(text, "(") {
		return nil
	}
	own := newSpParser(p.s, text)
	own.prog, own.names, own.creating = p.prog, p.names, p.creating
	if !own.peek().isOne("SELECT", "WITH", "INSERT", "REPLACE", "DELETE", "UPDATE", "TABLE", "VALUES") && own.peek().text != "(" {
		return nil
	}
	depth := 0
	for ; ; own.i++ {
		t := own.peek()
		if t.kind == 0 {
			return nil
		}
		if t.kind == 'c' && t.text == "(" {
			depth++
		} else if t.kind == 'c' && t.text == ")" {
			depth--
		} else if t.is("INTO") && depth == 0 && own.i > 0 && !own.at(-1).isOne("INSERT", "REPLACE", "IGNORE") {
			break
		}
	}
	own.i++
	n := &spInto{}
	var cuts []cut
	for {
		from := own.peek()
		if from.kind != 'w' && from.kind != 'q' {
			return nil
		}
		slot, t := own.names.array(from.name())
		if t == nil {
			if own.at(1).text == "(" {
				if slot, found := own.names.slot(from.name()); found {
					p.fail(illegalFor(columnWord(own.names.column(slot)), "`"+from.name()+"`(..)"))
				}
				p.failWith(1327, "Undeclared variable: "+from.name())
			}
			for own.i++; own.accept("."); own.i++ {
			}
		} else {
			own.i++
			if own.peek().text != "(" {
				p.fail(mysql.NewDefaultError(mysql.ER_WRONG_NUMBER_OF_COLUMNS_IN_SELECT))
			}
			set := own.subscript(from.name(), slot, t)
			kind := spType{record: true, fields: t.fields, loose: t.loose}
			if !t.row {
				kind = spType{column: t.fields[0]}
			} else if set.field >= 0 {
				kind = spType{column: t.fields[set.field]}
			}
			p.hidden++
			hidden := "\u00b7into" + itoa(p.hidden)
			set.from = p.define(hidden, kind)
			n.sets = append(n.sets, set)
			cuts = append(cuts, cut{from.at, own.at(-1).at + len(own.at(-1).text), hidden})
		}
		if !own.accept(",") {
			break
		}
	}
	if len(cuts) == 0 {
		return nil
	}
	n.query = p.sqlText(applied(text, cuts), false)
	return n
}

// elementTarget is where an OUT parameter goes that is an element.
type elementTarget struct {
	slot  int
	name  string
	array *spArrayType
	field int
	key   ast.ExprNode
}

// elementOf returns the element for an OUT parameter, which has to be there.
func (s *Session) elementOf(x *ast.FuncCallExpr) (*elementTarget, error) {
	slot, t := s.names.array(x.FnName.O)
	if t == nil || x.Schema.O != "" {
		return nil, nil
	}
	field, rest := splitField(x.Args)
	i, err := t.field(x.FnName.O, field)
	if err != nil {
		return nil, err
	}
	if len(rest) != 1 {
		return nil, arrayArguments(x.FnName.O, len(rest))
	}
	e := &elementTarget{slot, x.FnName.O, t, i, rest[0]}
	key, err := s.keyNow(e.key)
	if err == nil {
		_, err = s.frame.entry(s, slot, e.name, t, key)
	}
	return e, err
}

func (s *Session) keyNow(key ast.ExprNode) (v store.Value, err error) {
	err = s.compute([]ast.ExprNode{key}, func(vals []store.Value) { v = vals[0] })
	return v, err
}
