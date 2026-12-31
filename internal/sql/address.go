package sql

import (
	"errors"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file has MariaDB's types UUID, INET6 and INET4. Their values are converted
// from text where they are compared or combined with it, but not from numbers or
// times, which are errors.

const (
	erIllegalTypes  = 4078 // two types that do not go together
	erIllegalType   = 4079
	erUnsuitedToUse = 4255 // an attribute that a type does not have
)

func (t typ) isAddress() bool { return t.kind >= store.UUID && t.kind <= store.Inet4 }

// addressType is the type of values of a kind.
func addressType(kind store.Kind, notNull bool) typ {
	_, _, chars := kind.AddressType().AddressKind()
	return typ{kind: kind, length: chars, notNull: notNull}
}

func illegalTypes(op string, a, b typ) error {
	return mysql.NewError(erIllegalTypes, "Illegal parameter data types "+typeWord(a)+" and "+typeWord(b)+" for operation '"+op+"'")
}

func noInterval(t typ) error {
	return mysql.NewError(erIllegalTypes, "Illegal parameter data types "+typeWord(t)+" and interval for operation 'date_add_interval'")
}

func illegalType(op string, t typ) error {
	return mysql.NewError(erIllegalType, "Illegal parameter data type "+typeWord(t)+" for operation '"+op+"'")
}

// convertible reports whether values of type t can become those of a kind.
func (t typ) convertible(kind store.Kind) bool {
	return t.kind == kind || t.kind == store.Null || t.kind == store.Inet4 && kind == store.Inet6 || (t.isText() || t.isList() || t.kind == store.JSON) && !t.isVector()
}

// mergeable checks that types which an expression combines, like COALESCE, go
// together if one of them is UUID, INET6 or INET4.
func mergeable(op string, types ...typ) error {
	if len(types) == 0 {
		return nil
	}
	all := types[0]
	for _, t := range types[1:] {
		if (all.isAddress() || t.isAddress()) && !t.convertible(all.kind) && !all.convertible(t.kind) {
			return illegalTypes(op, all, t)
		}
		all = merge(all, t)
	}
	return nil
}

func typesOf(args []*expr) []typ {
	out := make([]typ, len(args))
	for i, a := range args {
		out[i] = a.typ
	}
	return out
}

// mergedAddress is merge if one type is UUID, INET6 or INET4.
func mergedAddress(a, b typ) typ {
	kind := a.kind
	if !a.isAddress() || a.kind == store.Inet4 && b.kind == store.Inet6 {
		kind = b.kind
	}
	good := func(t typ) bool { return t.notNull && t.isAddress() } // a text may have to become NULL
	return addressType(kind, good(a) && good(b))
}

// toAddress converts v, or tells that it does not have the right form.
func toAddress(kind store.Kind, v store.Value) (store.Value, bool) {
	switch {
	case v.IsNull() || v.K == kind:
		return v, true
	case v.K == store.Bytes:
		v, ok := store.AddressFromBytes(kind, v.S)
		return v, ok
	}
	return store.ParseAddress(kind, v.String())
}

func shownBytes(v store.Value) string {
	if v.K == store.Bytes {
		return escapedBytes(v.S)
	}
	return printable(v.String())
}

func wrongAddress(kind store.Kind, v store.Value) string {
	return "Incorrect " + string(kind.AddressType()) + " value: '" + shownBytes(v) + "'"
}

// address converts v. If it is invalid, the result is NULL with a warning, or an
// error if it is about to be stored.
func (x *execution) address(kind store.Kind, v store.Value) (store.Value, error) {
	if out, ok := toAddress(kind, v); ok {
		return out, nil
	}
	err := x.conversion(wrongAddress(kind, v))
	var my *mysql.MyError
	if errors.As(err, &my) {
		my.State = "22007"
	}
	return store.Value{}, err
}

// asAddress returns e as a value of a kind.
func asAddress(kind store.Kind, e *expr) *expr {
	if e.kind == kind {
		return e
	}
	if e.known != nil {
		if v, ok := toAddress(kind, *e.known); ok {
			return constant(v)
		}
	}
	return &expr{typ: addressType(kind, false), src: -1, deps: e.deps, param: e.param, eval: func(x *env) (store.Value, error) {
		v, err := e.eval(x)
		if err != nil || v.IsNull() || v.K == kind {
			return v, err
		}
		if out, ok := toAddress(kind, v); ok || x == nil || e.deps == 0 && !x.first(e) {
			return out, nil
		}
		return x.address(kind, v)
	}}
}

// addressed prepares two operands of a comparison of which one may be a UUID or an
// address.
func addressed(op string, l, r *expr) (*expr, *expr, error) {
	if !l.isAddress() && !r.isAddress() || l.kind == r.kind {
		return l, r, nil
	}
	kind := mergedAddress(l.typ, r.typ).kind
	if !l.convertible(kind) || !r.convertible(kind) {
		return nil, nil, illegalTypes(op, l.typ, r.typ)
	}
	return asAddress(kind, l), asAddress(kind, r), nil
}

// sameAddresses makes the texts of a list the kind of value that they are combined
// with.
func sameAddresses(op string, args []*expr) ([]*expr, error) {
	if err := mergeable(op, typesOf(args)...); err != nil {
		return nil, err
	}
	t := typ{}
	for _, a := range args {
		t = merge(t, a.typ)
	}
	if !t.isAddress() {
		return args, nil
	}
	out := make([]*expr, len(args))
	for i, a := range args {
		out[i] = asAddress(t.kind, a)
	}
	return out, nil
}

// betweenAddresses makes the operands of x BETWEEN y AND z the same kind of address.
func betweenAddresses(v []*expr) ([]*expr, error) {
	if err := mergeable("between", typesOf(v)...); err != nil {
		return nil, err
	}
	out := slices.Clone(v)
	for i := range out {
		for _, other := range v {
			var err error
			if out[i], _, err = addressed("between", out[i], other); err != nil {
				return nil, err
			}
		}
	}
	return out, nil
}

// refusesAddress has the functions that take no UUID or address, with the arguments for
// which that is so, and what MariaDB calls them.
var refusesAddress = func() map[string]refusal {
	out := map[string]refusal{}
	for args, names := range map[uint]string{
		1 << 0: "abs acos asin atan benchmark bit_count ceiling cos cot convert_tz date_format dayofyear degrees exp floor from_days from_unixtime get_lock hour " +
			"is_free_lock last_day last_insert_id ln log10 log2 microsecond minute quarter radians rand release_lock round second sec_to_time sign sin sqrt tan " +
			"time_format to_char to_days to_seconds truncate week year yearweek",
		1 << 1:   "json_length",
		1 << 2:   "locate",
		1<<4 - 1: "log makedate maketime period_add period_diff pow str_to_date timediff timestamp",
	} {
		for _, n := range strings.Fields(names) {
			out[n] = refusal{args, n}
		}
	}
	for name, like := range map[string]string{"ceil": "ceiling", "power": "pow", "atan2": "atan"} {
		out[name] = out[like]
	}
	out["atan"] = refusal{3, "atan"}
	out["atan2"] = out["atan"]
	for name, op := range map[string]string{"date": "cast_as_date", "time": "cast_as_time", "datediff": "to_days", "weekofyear": "week"} {
		out[name] = refusal{3, op}
	}
	return out
}()

type refusal struct {
	args uint
	op   string
}

// nativeAddresses are the functions that work on UUIDs and addresses themselves; others get
// their text.
var nativeAddresses = map[string]bool{"coalesce": true, "ifnull": true, "if": true, "nullif": true, "greatest": true, "least": true, "hex": true, "isnull": true}

// addressArguments prepares the arguments of a function.
func addressArguments(name string, args []*expr) ([]*expr, error) {
	some := false
	for _, a := range args {
		some = some || a.isAddress()
	}
	if !some {
		return args, nil
	}
	switch name {
	case "addtime", "subtime", "mod":
		op := name
		if name == "mod" {
			op = "MOD"
		}
		if len(args) == 2 {
			return nil, illegalTypes(op, args[0].typ, args[1].typ)
		}
	case "coalesce", "ifnull", "nullif", "greatest", "least":
		if name == "nullif" && len(args) == 2 && args[0].isText() {
			break // the result is that text
		}
		return sameAddresses(name, args)
	case "if":
		if len(args) == 3 {
			both, err := sameAddresses(name, args[1:])
			if err != nil {
				return nil, err
			}
			return []*expr{args[0], both[0], both[1]}, nil
		}
	case "hex", "is_ipv4_mapped", "is_ipv4_compat":
		return []*expr{addressBytes(args[0])}, nil
	}
	if nativeAddresses[name] {
		return args, nil
	}
	refused := refusesAddress[name]
	if name == "timestamp" && len(args) == 1 {
		refused.op = "cast_as_datetime"
	}
	out := make([]*expr, len(args))
	for i, a := range args {
		if a.isAddress() && refused.args&(1<<i) != 0 {
			return nil, illegalType(refused.op, a.typ)
		}
		if out[i] = a; a.isAddress() {
			out[i] = asText(a)
		}
	}
	return out, nil
}

// addressText returns e as text if it is a UUID or an address.
func addressText(e *expr) *expr {
	if e.isAddress() {
		return asText(e)
	}
	return e
}

// addressBytes returns e as binary text if it is a UUID or an address.
func addressBytes(e *expr) *expr {
	if !e.isAddress() {
		return e
	}
	_, size, _ := e.kind.AddressType().AddressKind()
	return apply(typ{kind: store.Bytes, length: size, notNull: e.notNull}, true, []*expr{e}, func(a []store.Value) (store.Value, error) {
		return store.BytesValue(a[0].AddressBytes()), nil
	})
}

// castAddress is what CAST(... AS UUID) becomes, see typeCuts.
var castAddress = map[string]store.Kind{"cast_as_uuid": store.UUID, "cast_as_inet6": store.Inet6, "cast_as_inet4": store.Inet4}

// asUUID gives e, which makes a UUID, the type that MariaDB has for it.
func (s *scope) asUUID(e *expr) *expr {
	if !s.session.maria() {
		return e
	}
	out := *e
	out.typ = addressType(store.UUID, true)
	out.eval = func(x *env) (store.Value, error) {
		v, err := e.eval(x)
		v, _ = toAddress(store.UUID, v)
		return v, err
	}
	return &out
}

func (s *scope) toAddress(kind store.Kind, arg ast.ExprNode) (*expr, error) {
	e, err := s.compile(arg)
	if err != nil {
		return nil, err
	}
	t := addressType(kind, e.notNull && e.convertible(kind) && e.isAddress())
	return applyIn(t, true, []*expr{e}, func(x *env, a []store.Value) (store.Value, error) {
		if x == nil {
			v, _ := toAddress(kind, a[0])
			return v, nil
		}
		return x.address(kind, a[0])
	}), nil
}

// castRefused checks CAST from a UUID or an address to another type.
func castRefused(e *expr, to byte, unsigned bool) error {
	if !e.isAddress() {
		return nil
	}
	op := map[byte]string{pmysql.TypeLonglong: "cast_as_signed", pmysql.TypeNewDecimal: "decimal_typecast", pmysql.TypeDate: "cast_as_date", pmysql.TypeDuration: "cast_as_time",
		pmysql.TypeDatetime: "cast_as_datetime", pmysql.TypeFloat: "float_typecast", pmysql.TypeDouble: "double_typecast"}[to]
	if op == "cast_as_signed" && unsigned {
		op = "cast_as_unsigned"
	}
	if op == "" {
		return nil
	}
	return illegalType(op, e.typ)
}

// operands checks the operands of an arithmetic or a bit operator.
func (s *scope) operands(op opcode.Op, v []*expr) error {
	l, r := v[0], v[len(v)-1]
	if !l.isAddress() && !r.isAddress() {
		return nil
	}
	if (op == opcode.Not || op == opcode.Not2) && s.clause == "where clause" {
		return nil // the condition is reversed
	}
	number := typ{kind: store.Int, length: 1}
	switch name := (map[opcode.Op]string{opcode.Plus: "+", opcode.Minus: "-", opcode.Mul: "*", opcode.Div: "/", opcode.Mod: "MOD", opcode.And: "&", opcode.Or: "|", opcode.Xor: "^",
		opcode.LeftShift: "<<", opcode.RightShift: ">>", opcode.BitNeg: "~"})[op]; op {
	case opcode.LogicAnd, opcode.LogicOr:
		if !l.isAddress() {
			l = r
		}
		return illegalTypes("<>", l.typ, number)
	case opcode.Not, opcode.Not2:
		return illegalTypes("=", l.typ, number)
	case opcode.And, opcode.Or, opcode.Xor, opcode.LeftShift, opcode.RightShift, opcode.BitNeg:
		if !l.isAddress() {
			l = r
		}
		return illegalType(name, l.typ)
	case opcode.Plus, opcode.Minus, opcode.Mul, opcode.Div, opcode.Mod:
		if len(v) == 1 {
			if op == opcode.Plus {
				return nil
			}
			return illegalType(name, l.typ)
		}
		return illegalTypes(name, l.typ, r.typ)
	}
	return nil
}

// assignAddress converts v for a column of type UUID, INET6 or INET4.
func assignAddress(c *store.Column, v store.Value, row int) (store.Value, error) {
	kind, _, _ := c.Type.AddressKind()
	if t := typeOf(v); !t.convertible(kind) && !(v.K == store.Inet6 && kind == store.Inet4) {
		return v, cannotCast(t, c)
	}
	out, ok := toAddress(kind, v)
	if !ok {
		return v, &mysql.MyError{Code: mysql.ER_TRUNCATED_WRONG_VALUE, State: "22007", Message: wrongAddress(kind, v) + " for column '" + c.Name + "' at row " + itoa(row)}
	}
	return out, nil
}

func cannotCast(t typ, c *store.Column) error {
	return mysql.NewError(erIllegalTypes, "Cannot cast '"+typeWord(t)+"' as '"+string(c.Type)+"' in assignment of `"+c.Name+"`")
}

// fromAddress prepares a UUID or an address for a column of another type.
func fromAddress(c *store.Column, v store.Value) (store.Value, error) {
	switch {
	case c.Binary:
		return store.BytesValue(v.AddressBytes()), nil
	case c.Type.IsText(), c.Type.IsList(), c.Type == store.JSONType:
		return store.StringValue(v.String()), nil
	}
	return v, cannotCast(typeOf(v), c)
}

// addressMark begins the only member of an ENUM that stands for the type whose name
// follows, which the parser does not know. A "(" at the end tells that a length was
// given.
const addressMark = "\x06"

// addressOf returns the type that a mark stands for.
func addressOf(elems []string) (typ store.ColumnType, length, isMark bool) {
	if len(elems) != 1 {
		return "", false, false
	}
	name, isMark := strings.CutPrefix(elems[0], addressMark)
	name, length = strings.CutSuffix(name, "(")
	return store.ColumnType(name), length, isMark
}

func addressColumn(t store.ColumnType, length bool, charsets []string) error {
	attribute := ""
	if length {
		attribute = "LENGTH"
	} else if slices.ContainsFunc(charsets, func(name string) bool { return name != "" }) {
		attribute = "CHARACTER SET"
	}
	if attribute == "" {
		return nil
	}
	return mysql.NewError(erUnsuitedToUse, "Data type '"+string(t)+"' doesn't support "+attribute+" attribute.")
}

// shownCasts returns a stored expression with the casts as they were written.
func shownCasts(text string) string {
	if !strings.Contains(text, "cast_as_") {
		return text
	}
	t := tokens{text: text}
	l := &lexer{text: text}
	for x := l.next(); x.kind != 0; x = l.next() {
		t.list = append(t.list, x)
	}
	var cuts []cut
	for i, x := range t.list {
		if _, isCast := castAddress[strings.ToLower(x.text)]; !isCast || x.kind != 'w' || !t.at(i+1, "(") {
			continue
		}
		if end := t.closing(i + 1); end < len(t.list) {
			cuts = append(cuts, cut{t.start(i), t.after(i), "cast"}, cut{t.start(end), t.start(end), " as " + strings.ToLower(x.text[len("cast_as_"):])})
		}
	}
	slices.SortStableFunc(cuts, func(a, b cut) int { return a.from - b.from })
	return applied(text, cuts)
}

var addressNames = []string{"UUID", "INET6", "INET4"}

// addressCuts replaces the types UUID, INET6 and INET4 with what the parser knows.
func addressCuts(t tokens) (cuts []cut) {
	isName := func(i int) bool { return i >= 0 && i < len(t.list) && t.list[i].isOne(addressNames...) }
	for i := range t.list {
		switch { // CAST(a AS UUID), CONVERT(a, UUID)
		case t.at(i, "CAST", "("):
			if j := t.closing(i + 1); j < len(t.list) && isName(j-1) && t.at(j-2, "AS") {
				cuts = append(cuts, cut{t.start(i), t.after(i), "cast_as_" + strings.ToLower(t.list[j-1].text)}, cut{t.start(j - 2), t.after(j - 1), ""})
			}
		case t.at(i, "CONVERT", "("):
			if j := t.closing(i + 1); j < len(t.list) && isName(j-1) && t.at(j-2, ",") && t.commas(i+1) == 1 {
				cuts = append(cuts, cut{t.start(i), t.after(i), "cast_as_" + strings.ToLower(t.list[j-1].text)}, cut{t.start(j - 2), t.after(j - 1), ""})
			}
		}
	}
	mark := func(i int) {
		text, last := addressMark+strings.ToLower(t.list[i].text), i
		if t.at(i+1, "(") {
			text, last = text+"(", t.closing(i+1)
		}
		if last < len(t.list) {
			cuts = append(cuts, cut{t.start(i), t.after(last), "ENUM('" + text + "')"})
		}
	}
	for _, i := range t.typePlaces() {
		if isName(i) {
			mark(i)
		}
	}
	return cuts
}

// commas counts those in the parenthesis that opens at token i, but not in others
// within it.
func (t tokens) commas(i int) (n int) {
	depth := 0
	for end := t.closing(i); i < end; i++ {
		switch {
		case t.at(i, "("):
			depth++
		case t.at(i, ")"):
			depth--
		case depth == 1 && t.at(i, ","):
			n++
		}
	}
	return n
}

// typePlaces returns the tokens of CREATE TABLE and ALTER TABLE at which the type of
// a column begins.
func (t tokens) typePlaces() (places []int) {
	name := func(i int) bool { return i < len(t.list) && (t.list[i].kind == 'w' || t.list[i].kind == 'q') }
	item := func(i int) { // of a list of definitions
		if name(i) && !(t.list[i].kind == 'w' && t.list[i].isOne("INDEX", "KEY", "UNIQUE", "PRIMARY", "FULLTEXT", "SPATIAL", "CONSTRAINT", "FOREIGN", "CHECK", "LIKE", "SELECT", "PERIOD")) && name(i+1) {
			places = append(places, i+1)
		}
	}
	list := func(open int) {
		end, depth := t.closing(open), 0
		for i := open; i < end; i++ {
			switch {
			case t.at(i, "("):
				if depth++; depth == 1 {
					item(i + 1)
				}
			case t.at(i, ")"):
				depth--
			case depth == 1 && t.at(i, ","):
				item(i + 1)
			}
		}
	}
	switch {
	case t.at(0, "CREATE"):
		i := 1
		for i < 4 && t.list[min(i, len(t.list)-1)].isOne("OR", "REPLACE", "TEMPORARY") {
			i++
		}
		if !t.at(i, "TABLE") {
			return nil
		}
		for ; i < len(t.list) && !t.at(i, "("); i++ {
			if t.list[i].isOne("SELECT", "LIKE") {
				return nil
			}
		}
		if i < len(t.list) {
			list(i)
		}
	case t.at(0, "ALTER", "TABLE"), t.at(0, "ALTER", "IGNORE", "TABLE"), t.at(0, "ALTER", "ONLINE", "TABLE"), t.at(0, "ALTER", "ONLINE", "IGNORE", "TABLE"):
		depth := 0
		for i := 2; i < len(t.list); i++ {
			switch {
			case t.at(i, "("):
				depth++
			case t.at(i, ")"):
				depth--
			}
			if depth > 0 || !t.list[i].isOne("ADD", "MODIFY", "CHANGE") || t.list[i].kind != 'w' {
				continue
			}
			j := i + 1
			if t.at(j, "COLUMN") {
				j++
			}
			switch {
			case t.at(j, "IF", "NOT", "EXISTS"):
				j += 3
			case t.at(j, "IF", "EXISTS"):
				j += 2
			}
			switch {
			case t.at(i, "CHANGE"):
				item(j + 1)
			case t.at(j, "("):
				list(j)
			default:
				item(j)
			}
		}
	}
	return places
}

// onlyHere tells whether an expression of t has something to do with the types that
// MySQL lacks.
func onlyHere(t *store.Table, text string) bool {
	if text == "" {
		return false
	}
	l := &lexer{text: text}
	for k := l.next(); k.kind != 0; k = l.next() {
		switch k.kind {
		case 'w':
			if name := strings.ToLower(k.text); castAddress[name] != 0 || name == "uuid_v4" || name == "uuid_v7" || storedOracle[name] && !strings.HasSuffix(name, "_oracle") {
				return true
			}
		case 'q':
			if i := t.Column(k.name()); i >= 0 && t.Columns[i].Type.IsAddress() {
				return true
			}
		}
	}
	return false
}
